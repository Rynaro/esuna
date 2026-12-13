#!/usr/bin/env python3
"""Compare archive paging through fresh processes and one resident process."""
import argparse
from contextlib import closing
import gzip
import io
import json
import os
from pathlib import Path
import random
import re
import selectors
import sqlite3
import statistics
import subprocess
import tempfile
import time

from task_bench import Run, bounded_int, executable, run, sha256


LIMIT = 4_000
FULL_LIMIT = 131_072
MAX_PAGES = 300
SEED = 1472026
CASES = (("tiny", 96, 8), ("large", 30_000, 275))
KEYS = (b"request=fix-1662", b"request=fix-2399")
CONTINUATION = re.compile(rb"--cursor ([A-Za-z0-9_-]{28})\n")


# Reproduce the synthetic corpus of the pre-implementation probe.
def fixture(rows, hits):
    randomizer = random.Random(SEED + rows)
    positions = {
        min(rows - 1, (i * rows // hits) + randomizer.randrange(rows // hits)): i
        for i in range(hits)
    }
    modules = ("storage", "query", "web", "mailer", "metrics", "worker", "billing")
    actions = ("processed", "accepted", "delayed", "retried", "finished", "resolved")
    children = ("main", "worker", "indexer", "background")
    messages = (
        "queue batch accepted",
        "decoded response and updated event counters",
        "loaded working set from local storage",
        "processed event and flushed pending records to the consumer",
        "scheduled follow-up after the configured retry delay",
    )
    output = bytearray()
    truth = bytearray()
    for row in range(rows):
        hit = positions.get(row)
        request = ("request=ordinary-%05d" % row).encode() if hit is None else KEYS[hit % 2]
        prefix = (
            f"2026-12-13T10:{row // 60 % 60:02}:{row % 60:02}.{row % 997:03}Z"
            f" {randomizer.choice(('INFO', 'INFO', 'DEBUG', 'WARN')):5}"
            f" {randomizer.choice(modules):<8} {randomizer.choice(actions)}"
            f" trace={randomizer.getrandbits(64):016x}"
            f" elapsed_us={randomizer.randrange(10, 300_000)}"
            f" service={randomizer.choice(children)} row={row:05d} "
        ).encode()
        suffix = f" message={randomizer.choice(messages)}".encode()
        ending = b"" if row == rows - 1 else b"\r\n" if row % 11 == 0 else b"\n"
        line = prefix + request + suffix + ending
        output.extend(line)
        if hit is not None:
            truth.extend(line)
    assert len(positions) == hits
    assert bytes(truth) == b"".join(row for row in output.splitlines(keepends=True)
                                    if any(key in row for key in KEYS))
    return bytes(output), bytes(truth)


def token(result):
    match = CONTINUATION.fullmatch(result.streams[1])
    return match[1].decode("ascii") if result.status == 3 and match else None


def independent(args, work, env, cap, timeout):
    calls, seen = [], set()
    page = ["--page"]
    for _ in range(MAX_PAGES):
        result = run([*args, "--max-bytes", str(cap), *page], env, work, timeout)
        calls.append(result)
        cursor = token(result)
        if cursor is None:
            return calls
        if cursor in seen:
            raise ValueError("independent paging repeated a cursor")
        seen.add(cursor)
        page = ["--cursor", cursor]
    raise ValueError("independent paging exceeded the page count limit")


def receive(child, ready, start, cap, timeout):
    streams = (bytearray(), bytearray())

    def read(key):
        try:
            chunk = os.read(key.fd, max(1, cap + 1 - sum(map(len, streams))))
        except BlockingIOError:
            return False
        if not chunk:
            ready.unregister(key.fileobj)
            return False
        streams[key.data].extend(chunk)
        if sum(map(len, streams)) > cap:
            raise ValueError("resident response exceeded its output cap")
        return True

    def result(status):
        return Run(tuple(map(bytes, streams)), status, (time.monotonic() - start) * 1000, ())

    deadline = start + timeout
    while ready.get_map():
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("timed out waiting for a resident response")
        for key, _ in ready.select(remaining):
            read(key)
        if CONTINUATION.fullmatch(streams[1]):
            # Esuna flushes stdout before writing the cursor. Any pending bytes
            # for this page are ready to read before the host asks for another.
            output = ready.get_map().get(child.stdout.fileno())
            if output:
                while read(output):
                    pass
            return result(3)  # Inferred from the cursor. The process is still running.
    return result(child.wait(timeout=max(0, deadline - time.monotonic())))


def resident(args, work, env, cap, timeout):
    calls, seen = [], set()
    start = time.monotonic()
    with subprocess.Popen(
        [*args, "--max-bytes", str(cap), "--page-session"], cwd=work, env=env,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        bufsize=0, start_new_session=True,
    ) as child, selectors.DefaultSelector() as ready:
        try:
            for index, stream in enumerate((child.stdout, child.stderr)):
                os.set_blocking(stream.fileno(), False)
                ready.register(stream, selectors.EVENT_READ, index)
            for _ in range(MAX_PAGES):
                result = receive(child, ready, start, cap, timeout)
                calls.append(result)
                cursor = token(result)
                if cursor is None:
                    return calls
                if cursor in seen:
                    raise ValueError("resident paging repeated a cursor")
                seen.add(cursor)
                start = time.monotonic()
                # Only one byte goes into an empty stdin pipe per response.
                os.write(child.stdin.fileno(), b"\n")
            raise ValueError("resident paging exceeded the page count limit")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


def verify(calls, expected, cap):
    if not calls or any(call.error for call in calls):
        raise ValueError("recovery was interrupted")
    for call in calls:
        if not call.streams[0] or sum(map(len, call.streams)) > cap:
            raise ValueError("response was empty or exceeded its output cap")
    for call in calls[:-1]:
        if token(call) is None or not call.streams[0].endswith(b"\n"):
            raise ValueError("invalid continuation response")
    if calls[-1].status != 0 or calls[-1].streams[1]:
        raise ValueError("recovery failed at the final response")
    if b"".join(call.streams[0] for call in calls) != expected:
        raise ValueError("recovery did not match the byte oracle")


def identity(calls):
    return [(call.status, *call.streams) for call in calls]


def summarize(trials, cap, resident_process=False):
    first = [calls[0].wall_ms for calls, _ in trials]
    subsequent = [call.wall_ms for calls, _ in trials for call in calls[1:]]
    total = [elapsed for _, elapsed in trials]
    return {
        "cap": cap,
        "first_median_ms": round(statistics.median(first), 3),
        "continuation_median_ms": round(statistics.median(subsequent), 3) if subsequent else None,
        "workflow_median_ms": round(statistics.median(total), 3),
        "responses_per_trial": [len(calls) for calls, _ in trials],
        "host_processes_per_trial": [1 if resident_process else len(calls) for calls, _ in trials],
        "workflow_ms_per_trial": [round(elapsed, 3) for elapsed in total],
        "trials": [
            [dict(call.record(cap), inferred_status=resident_process and i < len(calls) - 1)
             for i, call in enumerate(calls)]
            for calls, _ in trials
        ],
    }


def check_history(data_dir, archive_hash, calls):
    # Some SQLite builds need write access to recreate missing WAL sidecars.
    # Open the existing temporary database and prevent SQL from modifying it.
    url = (data_dir / "esuna.db").as_uri() + "?mode=rw"
    with closing(sqlite3.connect(url, uri=True)) as db:
        db.execute("PRAGMA query_only=ON")
        recorded = db.execute("SELECT recall_hash, via FROM recalls").fetchall()
    if recorded != [(archive_hash, "lines")] * len(calls):
        raise ValueError("history did not record each delivered page")


def compare(work, baseline, candidate, trials, name, rows, hits, timeout, history):
    work.mkdir()
    data, expected = fixture(rows, hits)
    literal_flags = [flag for key in KEYS for flag in ("--fixed-strings", key.decode())]
    packed = io.BytesIO()
    with gzip.GzipFile(fileobj=packed, mode="wb", filename="", mtime=0) as stream:
        stream.write(data)
    case = {"name": name, "rows": rows, "matching_rows": hits, "decoded_bytes": len(data),
            "decoded_sha256": sha256(data), "oracle_bytes": len(expected),
            "oracle_sha256": sha256(expected), "encodings": {}}
    for encoding, payload in (("plain", data), ("gzip", packed.getvalue())):
        archive_hash = case["decoded_sha256"][:16]
        suffix = ".raw" if encoding == "plain" else ".raw.gz"
        archive = work / (archive_hash + suffix)
        archive.write_bytes(payload)
        archive.chmod(0o400)
        modes = {
            "baseline_pages": (baseline, independent, LIMIT),
            "candidate_pages": (candidate, independent, LIMIT),
            "candidate_session": (candidate, resident, LIMIT),
            "baseline_large_cap": (baseline, independent, FULL_LIMIT),
        }
        all_calls = {label: [] for label in modes}
        for trial in range(trials):
            order = list(modes)
            random.Random(SEED + trial).shuffle(order)
            results = {}
            for label in order:
                binary, execute, cap = modes[label]
                args = [binary, "recall", archive, *literal_flags]
                with tempfile.TemporaryDirectory(prefix="home-", dir=work) as home:
                    data_dir = Path(home) / "data"
                    env = {"PATH": os.defpath, "HOME": home, "LC_ALL": "C",
                           "ESUNA_HISTORY": str(int(history)), "ESUNA_DATA_DIR": str(data_dir),
                           "ESUNA_RECALL_DIR": str(work),
                           "ESUNA_NO_PROJECT_FILTERS": "1"}
                    start = time.monotonic()
                    calls = execute(args, work, env, cap, timeout)
                    elapsed = (time.monotonic() - start) * 1000
                    results[label] = calls, elapsed
                    if history:
                        check_history(data_dir, archive_hash, calls)
            for label, (calls, elapsed) in results.items():
                verify(calls, expected, modes[label][2])
                all_calls[label].append((calls, elapsed))
            baseline_pages = identity(results["baseline_pages"][0])
            if any(identity(results[label][0]) != baseline_pages
                   for label in ("candidate_pages", "candidate_session")):
                raise ValueError("bounded response bytes or statuses changed")
            if len(results["baseline_large_cap"][0]) != 1:
                raise ValueError("larger-cap baseline did not fit in one response")
        if archive.read_bytes() != payload:
            raise ValueError("recall modified its input")
        case["encodings"][encoding] = {
            "encoded_bytes": len(payload),
            "encoded_sha256": sha256(payload),
            "arms": {label: summarize(calls, modes[label][2], modes[label][1] is resident)
                     for label, calls in all_calls.items()},
        }
    return case


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=executable, required=True)
    parser.add_argument("--candidate", type=executable, required=True)
    parser.add_argument("--trials", type=bounded_int(1, 30), default=7)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    parser.add_argument("--history", action="store_true",
                        help="include history writes and first-page DB initialization")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="esuna-session-eval-") as temp:
        cases = [compare(Path(temp) / name, args.baseline, args.candidate, args.trials,
                         name, rows, hits, args.timeout, args.history)
                 for name, rows, hits in CASES]
    print(json.dumps({
        "binary_sha256": {"baseline": sha256(Path(args.baseline).read_bytes()),
                          "candidate": sha256(Path(args.candidate).read_bytes())},
        "page_cap": LIMIT,
        "large_cap": FULL_LIMIT,
        "history": args.history,
        "seed": SEED,
        "cases": cases,
    }, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()

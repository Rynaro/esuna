#!/usr/bin/env python3
"""Compare known-key recovery on synthetic text and gzip archives."""

import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
import random
import re
import shutil
import statistics
import tempfile

from task_bench import bounded_int, executable, fixture_env, project, run, sha256
from task_fixtures import OMISSION


CASES = ("sparse-text", "sparse-gzip", "overlap", "partly-missing",
         "absent", "crowded-front", "crowded-middle")
CROWDED = ("run=8d93ab71", "run=1e804d22", "run=9ff4c103")


def make_case(name, seed):
    rng = random.Random(seed)
    normal = [f"run={rng.randrange(1 << 32):08x} state=processing" for _ in range(1800)]
    keys = ("job=b218ea", "job=5a80c0", "job=7328e1")
    endings = b"\n"
    compressed = name in {"sparse-gzip", "partly-missing", "crowded-middle"}
    final_newline = name != "overlap"
    if name == "overlap":
        keys = ("tag=[batch.47]+", "[batch.47]+", "-ref/é?")
        endings = b"\r\n"
        normal[344] += " tag=[batch.47]+"
        normal[999] += " alias=[batch.47]+"
        normal[-1] += " -ref/é?"
    elif name == "partly-missing":
        first, second = sorted(rng.sample(range(140, 1660), 2))
        normal[first] += " " + keys[0]
        normal[second] += " " + keys[2]
    elif name == "absent":
        pass
    elif name.startswith("crowded-"):
        keys = CROWDED
        common = "run=8d93ab71 state=retry reason=queue timeout attempt=remaining scope=worker"
        for i in rng.sample(range(95, 615), 105):
            normal[i] = common
        rare = rng.sample(range(720, 1080), 2)
        for i, key in zip(rare, keys[1:]):
            normal[i] += " " + key
        if name == "crowded-middle":
            for i in rng.sample(range(1110, 1710), 110):
                normal[i] = common
    else:
        for i, key in zip(rng.sample(range(160, 1630), len(keys)), keys):
            normal[i] += " " + key
    body = endings.join(
        f"relay-{n % 4}/events.log:{n}:handoff {payload}".encode()
        for n, payload in enumerate(normal, 1)
    )
    if final_newline:
        body += endings
    flags = (*keys, keys[0]) if name == "overlap" else keys
    return body, flags, compressed


def normalized_rows(data):
    return [row.rstrip(b"\r\n") for row in data.splitlines(keepends=True)]


def visible_rows(streams):
    return [row for piece in streams[0].split(OMISSION) for row in normalized_rows(piece)]


def is_subsequence(rows, source):
    remaining = iter(source)
    return all(any(source_row == row for source_row in remaining) for row in rows)


def valid_omission_hint(stderr, matches, retained):
    if stderr in (b"", b"esuna: matching lines omitted\n"):
        return True
    retained = iter(retained)
    next_row = next(retained, None)
    for number, row in matches:
        if row != next_row:
            expected = (f"esuna: matching lines omitted. Use --lines {number}:{number} "
                        "to read the first omitted archive line.\n")
            return stderr == expected.encode()
        next_row = next(retained, None)
    return False


def option_pairs(flag, values):
    return [arg for value in values for arg in (flag, value)]


def commands(archive, flags, cap, binaries):
    keys = tuple(dict.fromkeys(flags))
    baseline = [binaries["baseline"], "recall", archive]
    limit = ["--max-bytes", str(cap)]
    regex = "|".join(re.escape(key).replace(r"\-", "-") for key in keys)
    arms = {
        "repeat": [([*baseline, "--fixed-strings", key, *limit], (key,)) for key in keys],
        "regex": [([*baseline, "--grep", regex], keys)],
        "native-rg": [([binaries["rg"], "--no-config", "--color=never", "--no-heading",
                        "--no-filename", "--threads=1", "-z", "-F",
                        *option_pairs("-e", keys), "--", archive], keys)],
    }
    if "candidate" in binaries:
        arms["batch"] = [([binaries["candidate"], "recall", archive,
                           *option_pairs("--fixed-strings", flags), *limit], keys)]
    return arms


def check_call(arm, result, archive_rows, keys, cap):
    literals = tuple(key.encode() for key in keys)
    matches = [(number, row) for number, row in enumerate(archive_rows, 1)
               if any(literal in row for literal in literals)]
    expected = [row for _, row in matches]
    stdout, stderr = result.streams
    raw_rows = stdout.splitlines(keepends=True)
    shown = visible_rows(project(result.streams, cap))
    full_bytes = b"".join(expected)
    bounded = arm in {"repeat", "batch"}
    preserves_raw = is_subsequence(raw_rows, expected)
    preserves_visible = is_subsequence(shown, normalized_rows(full_bytes))
    if bounded:
        expected_exit = 1 if not expected else 3 if len(full_bytes) > cap else 0
        if expected_exit == 3:
            matches_stdout = preserves_raw and (bool(raw_rows) or all(len(row) > cap for row in expected))
            matches_stderr = valid_omission_hint(stderr, matches, raw_rows)
        else:
            matches_stdout = stdout == full_bytes
            matches_stderr = not stderr
    else:
        expected_exit = 1 if arm == "native-rg" and not expected else 0
        matches_stdout = (normalized_rows(stdout) == normalized_rows(full_bytes)
                          if arm == "native-rg" else stdout == full_bytes)
        matches_stderr = not stderr
    fits_cap = len(stdout) + len(stderr) <= cap
    record = result.record(cap)
    record.update(
        expected_exit=expected_exit,
        visible_rows=len(shown),
        visible_sha256=sha256(b"\n".join(shown)),
        raw_within_cap=fits_cap,
        stdout_exact_subsequence=preserves_raw,
        visible_rows_in_source_order=preserves_visible,
        command_checks_pass=(
            not result.error and result.status == expected_exit and matches_stdout
            and matches_stderr and preserves_visible and (fits_cap or not bounded)
        ),
    )
    return Counter(shown), record


def compare(name, trial, seed, work, binaries, cap, timeout):
    data, flags, compressed = make_case(name, seed)
    archive = work / ("archive.txt.gz" if compressed else "archive.txt")
    packed = gzip.compress(data, mtime=0) if compressed else data
    archive.write_bytes(packed)
    archive.chmod(0o400)
    env = fixture_env(work)
    env["ESUNA_HISTORY"] = "0"
    expected_by_key = {
        key: {row for row in normalized_rows(data) if key.encode() in row}
        for key in dict.fromkeys(flags)
    }
    oracle = set().union(*expected_by_key.values())
    present_keys = sum(bool(rows) for rows in expected_by_key.values())
    archive_rows = data.splitlines(keepends=True)
    refs = commands(archive, flags, cap, binaries)
    order = sorted(refs, key=lambda arm: sha256(f"{seed}:{arm}".encode()))
    reports = {}
    for arm in order:
        shown, calls = Counter(), []
        for argv, keys in refs[arm]:
            result = run(argv, env, work, timeout)
            selected, record = check_call(arm, result, archive_rows, keys, cap)
            # Repeated responses can overlap. Duplicates within any one remain visible to grading.
            shown |= selected
            calls.append(record)
        retained = shown.keys() & oracle
        covered = {key: len(retained & rows) for key, rows in expected_by_key.items()}
        covered_keys = [key for key, count in covered.items() if count]
        missing = len(oracle - retained)
        additional = len(shown.keys() - oracle)
        duplicates = sum(count - 1 for count in shown.values())
        reports[arm] = {
            "invocations": len(calls),
            "covered_keys": covered_keys,
            "visible_hits_by_key": covered,
            "whole_row_hits": len(retained),
            "missing_rows": missing,
            "extra_rows": additional,
            "duplicate_rows": duplicates,
            "exact_row_set": not (missing or additional or duplicates),
            "all_present_keys_covered": len(covered_keys) == present_keys if present_keys else None,
            "command_checks_pass": all(call["command_checks_pass"] for call in calls),
            "visible_bytes": sum(call["projected_bytes"] for call in calls),
            "wall_ms": round(sum(call["wall_ms"] for call in calls), 3),
            "calls": calls,
        }
    if archive.read_bytes() != packed:
        raise RuntimeError("lookup modified the input archive")
    return {
        "case": name, "trial": trial, "seed": seed, "format": "gzip" if compressed else "text",
        "flags": flags, "archive_sha256": sha256(data), "archive_bytes": len(data),
        "oracle_rows": len(oracle),
        "oracle_key_hits": {key: len(hits) for key, hits in expected_by_key.items()},
        "oracle_sha256": sha256(b"\n".join(sorted(oracle))),
        "arms": reports,
    }


def summarize(reports):
    summary = {}
    for arm in sorted(reports[0]["arms"]):
        items = [row["arms"][arm] for row in reports]
        summary[arm] = {
            "trials": len(items),
            "exact": sum(item["exact_row_set"] for item in items),
            "key_instances_covered": sum(len(item["covered_keys"]) for item in items),
            "present_key_trials": sum(item["all_present_keys_covered"] is not None for item in items),
            "all_present_keys_covered": sum(item["all_present_keys_covered"] is True for item in items),
            "whole_row_hits": sum(item["whole_row_hits"] for item in items),
            "command_checks_passed": sum(item["command_checks_pass"] for item in items),
            "invocations": sum(item["invocations"] for item in items),
            "visible_bytes": sum(item["visible_bytes"] for item in items),
            "median_workflow_ms": round(statistics.median(item["wall_ms"] for item in items), 3),
        }
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=executable, required=True)
    parser.add_argument("--candidate", type=executable)
    parser.add_argument("--host-bytes", type=bounded_int(128, 1048576), default=4000)
    parser.add_argument("--trials", type=bounded_int(1, 30), default=5)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    args = parser.parse_args()
    rg = shutil.which("rg")
    if not rg or not shutil.which("gzip"):
        parser.error("rg and gzip must be on PATH")
    binaries = {"baseline": args.baseline, "rg": executable(rg)}
    if args.candidate:
        binaries["candidate"] = args.candidate
    reports = []
    with tempfile.TemporaryDirectory(prefix="esuna-archive-probe-") as root:
        for trial in range(args.trials):
            for index, name in enumerate(CASES):
                work = Path(root) / f"{name}-{trial}"
                work.mkdir()
                seed = 2092409 + 47 * trial + index
                reports.append(compare(name, trial, seed, work, binaries,
                                       args.host_bytes, args.timeout))
    report = {
        "display_cap": args.host_bytes,
        "trials_per_case": args.trials,
        "binary_sha256": {name: sha256(Path(path).read_bytes()) for name, path in binaries.items()},
        "case_summary": {name: summarize([item for item in reports if item["case"] == name])
                         for name in CASES},
        "summary": summarize(reports),
        "runs": reports,
    }
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0 if all(arm["command_checks_pass"] for row in reports for arm in row["arms"].values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())

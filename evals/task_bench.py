#!/usr/bin/env python3
"""Run matched subprocess tasks against native commands and Esuna binaries."""

import argparse
import hashlib
import json
import os
import platform
import random
import re
import selectors
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

from task_fixtures import OMISSION, make_task
from task_metrics import paired_summary

BASELINE = "95d349bea834b5c26853bfad070db6502505face"
CASES = (
    "terse", "jest-fixture", "search-known", "search-ephemeral",
    "large-read", "repeat-edit", "slow-build", "slow-success",
)
PEER_FILTERS = {
    "rtk": {"jest-fixture", "jest-real", "search-known", "search-ephemeral"},
    "tokf": {"jest-fixture", "jest-real", "search-known", "search-ephemeral"},
}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def command_hash(argv):
    return sha256(json.dumps(argv, ensure_ascii=True).encode())


def project(streams, cap):
    """Apply one shared head/tail byte budget to stdout followed by stderr."""
    if sum(map(len, streams)) <= cap:
        return streams
    if cap <= len(OMISSION):
        return (b"", b"")
    stdout, stderr = streams
    boundary = b"\n" if stdout and stderr and not stdout.endswith(b"\n") else b""
    rendered = stdout + boundary + stderr
    head = (cap - len(OMISSION)) // 2
    tail = cap - len(OMISSION) - head
    first = rendered[:head].rpartition(b"\n")[0]
    last = rendered[-tail:]
    if rendered[-tail - 1:-tail] != b"\n":
        last = last.partition(b"\n")[2]
    return (first + OMISSION + last, b"")


@dataclass
class Run:
    streams: tuple
    status: object
    wall_ms: float
    events: tuple
    error: str = ""

    def record(self, cap):
        return {
            "exit": self.status,
            "wall_ms": round(self.wall_ms, 3),
            "stdout_bytes": len(self.streams[0]),
            "stderr_bytes": len(self.streams[1]),
            "projected_bytes": sum(map(len, project(self.streams, cap))),
            "stdout_sha256": sha256(self.streams[0]),
            "stderr_sha256": sha256(self.streams[1]),
            "error": self.error or None,
        }


def run(argv, env, cwd, timeout):
    start = time.monotonic()
    streams = (bytearray(), bytearray())
    events = []
    error = ""
    try:
        child = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                 start_new_session=True)
    except OSError as exc:
        return Run((b"", b""), None, (time.monotonic() - start) * 1000, (), exc.strerror)
    with child, selectors.DefaultSelector() as ready:
        ready.register(child.stdout, selectors.EVENT_READ, 0)
        ready.register(child.stderr, selectors.EVENT_READ, 1)
        try:
            while ready.get_map():
                remaining = timeout - (time.monotonic() - start)
                if remaining <= 0:
                    raise subprocess.TimeoutExpired(argv, timeout)
                for key, _ in ready.select(remaining):
                    chunk = os.read(key.fd, 65536)
                    if not chunk:
                        ready.unregister(key.fileobj)
                        continue
                    streams[key.data].extend(chunk)
                    events.append(((time.monotonic() - start) * 1000,
                                   len(streams[0]), len(streams[1])))
            child.wait(timeout=max(0, timeout - (time.monotonic() - start)))
        except subprocess.TimeoutExpired:
            error = "timeout"
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
    return Run(tuple(bytes(stream) for stream in streams), child.returncode,
               (time.monotonic() - start) * 1000, tuple(events), error)


def fixture_env(root):
    return {
        "PATH": f"{root / 'bin'}{os.pathsep}{os.environ.get('PATH', os.defpath)}",
        "HOME": str(root),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_DATA_HOME": str(root / "data"),
        "XDG_CACHE_HOME": str(root / "cache"),
        "ESUNA_CONFIG": str(root / "esuna.toml"),
        "ESUNA_RECALL_DIR": str(root / "recall"),
        "ESUNA_DATA_DIR": str(root / "data"),
        "ESUNA_HISTORY": "1",
        "ESUNA_NO_PROJECT_FILTERS": "1",
        "CI": "1",
        "NO_COLOR": "1",
        "LC_ALL": "C",
        "DO_NOT_TRACK": "1",
        "RTK_TELEMETRY_DISABLED": "1",
    }


def is_esuna(arm):
    return arm in ("baseline", "candidate", "streaming", "passthrough")


def invocation(arm, binary, command):
    if arm in ("native", "targeted"):
        return command
    if arm == "tokf":
        return (binary, "run", "--no-mask-exit-code", *command)
    return (binary, *command)


def follow_up(arm, binary, task, initial, root):
    """Select a known recovery action using only public hints and shown output."""
    combined = b"\n".join(initial)
    if is_esuna(arm):
        # Archive paths are accepted only inside this attempt's recall store.
        for entry in re.finditer(rb"(?m)^raw: (.*?) bytes=\d+", combined):
            path = Path(os.fsdecode(entry[1]))
            if path.parent == root / "recall" and task.recovery_pattern:
                return (binary, "recall", str(path), "--grep", task.recovery_pattern)
    if arm == "rtk":
        marker = re.search(rb"rtk recall ([a-f0-9]{8,64})\b", combined)
        if marker:
            selection = ("--grep", task.recovery_pattern) if task.recovery_pattern else ()
            return (binary, "recall", marker[1].decode("ascii"), *selection)
    if arm == "tokf":
        marker = re.search(rb"\xf0\x9f\x97\x9c(?:\xef\xb8\x8f)?#(\d+)\b", combined)
        if marker:
            return (binary, "raw", marker[1].decode("ascii"))
    if task.scoped_argv:
        return task.scoped_argv
    if task.name == "large-read":
        return ("grep", "-E", task.recovery_pattern, "schedule.txt")
    return ()


def outcomes(evidence, streams):
    return [item.visible_in(streams) for item in evidence]


def visible_time(run_result, evidence, cap):
    for elapsed, stdout, stderr in run_result.events:
        observed = (run_result.streams[0][:stdout], run_result.streams[1][:stderr])
        if all(outcomes(evidence, project(observed, cap))):
            return round(elapsed, 3)
    return None


def repeat_reference(streams):
    match = re.search(rb"esuna: identical to the previous run of this command "
                      rb"\(exit=-?\d+, \d+ lines, raw=([a-f0-9]{8})\)",
                      b"\n".join(streams))
    return match[1].decode("ascii") if match else None


def attempt(arm, binary, root, task, block, order, cap, timeout):
    calls, expected, first, recovered, projected, tool_bytes = [], 0, 0, 0, 0, 0
    all_statuses, elapsed, total_calls = True, 0.0, 0
    refreshed = True
    # A repeat may refer only to a successful first view within this session.
    prior = {}
    recovery_used = False
    env = fixture_env(root)
    if arm in ("candidate", "streaming"):
        env["ESUNA_JEST_ASSERTIONS"] = "1"
    if arm == "streaming":
        env["ESUNA_CARGO_LIVE_STDERR"] = "1"
    if arm == "passthrough":
        env["ESUNA_DISABLED"] = "1"
    for call_index, call in enumerate(task.calls):
        if call.edit:
            (root / call.edit[0]).write_text(call.edit[1] + "\n", encoding="utf-8")
        env["ESUNA_SESSION"] = call.session
        command = task.scoped_argv if arm == "targeted" else call.argv
        result = run(invocation(arm, binary, command), env, root, timeout)
        view = project(result.streams, cap)
        initial_checks = outcomes(call.evidence, view)
        direct_evidence = all(initial_checks)
        status_ok = result.status == call.status and not result.error
        if task.ephemeral:
            status_ok = status_ok and not (root / "events.log").exists()
        reference = repeat_reference(view)
        if call.session == "fresh" and reference:
            refreshed = False
            status_ok = False
        # Only the second, deliberately unchanged call may use prior evidence.
        # After all matched arms run, check the reference against the native
        # output digest for both calls before crediting the reuse.
        reuse = bool(reference and call_index == 1 and not call.edit
                     and prior.get(call.session))
        if status_ok and direct_evidence:
            prior[call.session] = True
        if not status_ok:
            initial_checks = [False] * len(initial_checks)
        stat = result.record(cap)
        stat.update({"argv_sha256": command_hash(command), "expected_exit": call.status,
                     "session": call.session, "status_matches": status_ok,
                     "repeat_reference": reference,
                     "previous_evidence_available": reuse,
                     "first_evidence_ms": visible_time(result, call.evidence, cap)
                         if status_ok and direct_evidence else None,
                     "expected_evidence": len(call.evidence),
                     "unprojected_evidence": sum(outcomes(call.evidence, result.streams))
                         if status_ok else 0,
                     "first_view_evidence": sum(initial_checks)})
        elapsed += result.wall_ms
        projected += stat["projected_bytes"]
        tool_bytes += stat["stdout_bytes"] + stat["stderr_bytes"]
        total_calls += 1
        after_checks = initial_checks
        if status_ok and not all(initial_checks) and not reuse and not recovery_used:
            recovery_argv = follow_up(arm, binary, task, view, root)
            if recovery_argv:
                recovery = run(recovery_argv, env, root, timeout)
                recovery_used = True
                stat["recovery"] = recovery.record(cap)
                stat["recovery"]["argv_sha256"] = command_hash(recovery_argv)
                elapsed += recovery.wall_ms
                projected += stat["recovery"]["projected_bytes"]
                tool_bytes += stat["recovery"]["stdout_bytes"] + stat["recovery"]["stderr_bytes"]
                total_calls += 1
                if not recovery.error and recovery.status == 0:
                    additions = outcomes(call.evidence, project(recovery.streams, cap))
                    after_checks = [left or right for left, right in zip(initial_checks, additions)]
        stat["after_recovery_evidence"] = sum(after_checks)
        expected += len(call.evidence)
        first += sum(initial_checks)
        recovered += sum(after_checks)
        all_statuses = all_statuses and status_ok
        calls.append(stat)
    return {
        "task": task.name, "family": task.family, "block": block, "order": order,
        "arm": arm, "original_argv_sha256": [command_hash(call.argv) for call in task.calls],
        "expected_evidence": expected, "first_view_evidence": first,
        "after_recovery_evidence": recovered, "scripted_pass": all_statuses and recovered == expected,
        "initial_statuses_match": all_statuses, "fresh_reference_check_passed": refreshed,
        "calls": calls, "tool_calls": total_calls, "wall_ms": round(elapsed, 3),
        "projected_bytes": projected, "presented_bytes": tool_bytes,
        "adapter": arm,
        "child_raw_equivalent_bytes": None, "provider_usage": None,
    }


def attach_native_sizes(rows):
    native = {(row["task"], row["block"]): row for row in rows if row["arm"] == "native"}
    for row in rows:
        reference = native[row["task"], row["block"]]
        if not reference["initial_statuses_match"] or row["arm"] == "targeted":
            continue
        row["child_raw_equivalent_bytes"] = sum(
            item["stdout_bytes"] + item["stderr_bytes"] for item in reference["calls"]
        )
        if row["arm"] == "tokf" and row["family"] == "search":
            same_outputs = all(
                original["stdout_sha256"] == actual["stdout_sha256"]
                and original["stderr_sha256"] == actual["stderr_sha256"]
                for original, actual in zip(reference["calls"], row["calls"])
            )
            if same_outputs:
                row["adapter"] = "tokf (observed native output)"
        for index, call in enumerate(row["calls"]):
            if call["previous_evidence_available"] and call["status_matches"]:
                current, previous = reference["calls"][index], reference["calls"][index - 1]
                reused = (current["stdout_sha256"] == previous["stdout_sha256"]
                          and call["repeat_reference"] == current["stdout_sha256"][:8])
                if reused:
                    count = call["expected_evidence"] - call["after_recovery_evidence"]
                    call["previous_evidence_reused"] = count
                    row["after_recovery_evidence"] += count
        row["scripted_pass"] = (row["initial_statuses_match"] and
                                row["after_recovery_evidence"] == row["expected_evidence"])


def summarize(rows):
    summary = []
    for task, arm in sorted({(row["task"], row["arm"]) for row in rows}):
        cohort = [row for row in rows if row["task"] == task and row["arm"] == arm]
        arrival = [call["first_evidence_ms"] for row in cohort for call in row["calls"]
                   if call["first_evidence_ms"] is not None]
        summary.append({
            "task": task,
            "arm": arm,
            "attempts": len(cohort),
            "scripted_passes": sum(row["scripted_pass"] for row in cohort),
            "complete_first_views": sum(row["first_view_evidence"] == row["expected_evidence"]
                                        for row in cohort),
            "median_first_evidence_ms": statistics.median(arrival) if arrival else None,
            "median_projected_bytes": statistics.median(row["projected_bytes"] for row in cohort),
            "median_wall_ms": statistics.median(row["wall_ms"] for row in cohort),
            "total_tool_calls": sum(row["tool_calls"] for row in cohort),
            "prior_evidence_reuses": sum(
                call.get("previous_evidence_reused", 0) > 0
                for row in cohort for call in row["calls"]
            ),
            "provider_cost_per_verified_solve": None,
        })
    return summary


def expansion(rows):
    native = {(row["task"], row["block"]): row for row in rows if row["arm"] == "native"}
    result = []
    for family in sorted({row["family"] for row in native.values()}):
        candidates = [row for row in rows if row["arm"] == "candidate" and row["family"] == family]
        comparable, latencies = [], []
        evidence_complete_pairs = 0
        for row in candidates:
            reference = native[row["task"], row["block"]]
            if row["scripted_pass"] and reference["scripted_pass"]:
                evidence_complete_pairs += 1
                for before, after in zip(reference["calls"], row["calls"]):
                    comparable.append(max(0, total_projected(before) - total_projected(after)))
            for lhs, rhs in zip(reference["calls"], row["calls"]):
                if lhs["first_evidence_ms"] is not None and rhs["first_evidence_ms"] is not None:
                    latencies.append(rhs["first_evidence_ms"] - lhs["first_evidence_ms"])
        frequency = 100 * sum(len(row["calls"]) for row in candidates) / len(native)
        eligible = evidence_complete_pairs == len(candidates) and bool(comparable)
        avoidable = statistics.median(comparable) if eligible else None
        result.append({
            "family": family,
            "calls_per_100_native_fixture_tasks": round(frequency, 3),
            "evidence_complete_pairs": evidence_complete_pairs,
            "total_pairs": len(candidates),
            "median_avoidable_projected_bytes_per_call": avoidable,
            "projected_score": round(frequency * avoidable, 3) if eligible else None,
            "median_candidate_first_evidence_delay_ms": (
                round(statistics.median(latencies), 3) if latencies else None),
        })
    return sorted(result, key=lambda row: (row["projected_score"] is None,
                                           -(row["projected_score"] or 0)))


def total_projected(call):
    return call["projected_bytes"] + call.get("recovery", {}).get("projected_bytes", 0)


def executable(path):
    path = Path(path).expanduser().resolve()
    if not path.is_file() or not os.access(path, os.X_OK):
        raise argparse.ArgumentTypeError(f"expected an executable file: {path}")
    return str(path)


def bounded_int(low, high):
    def parse(value):
        number = int(value)
        if low <= number <= high:
            return number
        raise argparse.ArgumentTypeError(f"expected an integer in {low}–{high}")
    return parse


def metadata(binary, root, timeout):
    output = run((binary, "--version"), fixture_env(root), root, timeout)
    return {
        "sha256": sha256(Path(binary).read_bytes()),
        "version": b"\n".join(output.streams).decode("utf-8", "replace").strip()[:500],
        "version_exit": output.status,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=executable, required=True,
                        help=f"release executable built at {BASELINE}")
    parser.add_argument("--candidate", type=executable, required=True)
    parser.add_argument("--rtk", type=executable, help="optional RTK OSS 1.3.0 executable")
    parser.add_argument("--tokf", type=executable, help="optional tokf 0.2.55 executable")
    parser.add_argument("--jest-bin", type=executable, help="optional real Jest 30.2.0 executable")
    parser.add_argument("--candidate-stream", action="store_true",
                        help="add same-binary streaming and bypass arms for slow tasks")
    parser.add_argument("--blocks", type=bounded_int(1, 30), default=5)
    parser.add_argument("--seed", type=int, default=20261212)
    parser.add_argument("--host-bytes", type=bounded_int(100, 1048576), default=4096)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    parser.add_argument("--json", type=Path, help="write the result to a file instead of stdout")
    args = parser.parse_args()
    rg = shutil.which("rg")
    if not rg:
        parser.error("ripgrep is required for search fixtures")
    binaries = {arm: getattr(args, arm) for arm in ("baseline", "candidate", "rtk", "tokf")
                if getattr(args, arm)}
    cases = (*CASES, "jest-real") if args.jest_bin else CASES
    rows, skipped, provenance = [], [], {}
    randomizer = random.Random(args.seed)
    with tempfile.TemporaryDirectory(prefix="esuna-task-") as directory:
        root = Path(directory)
        for arm, binary in binaries.items():
            version_root = root / ("version-" + arm)
            version_root.mkdir()
            provenance[arm] = metadata(binary, version_root, args.timeout)
        if args.jest_bin:
            version_root = root / "version-jest"
            version_root.mkdir()
            provenance["jest"] = metadata(args.jest_bin, version_root, args.timeout)
            manifest = Path(args.jest_bin).parent.parent / "package.json"
            if manifest.is_file():
                package = json.loads(manifest.read_text(encoding="utf-8"))
                if package.get("name") == "jest":
                    provenance["jest"]["package_version"] = package.get("version")
        for tool in ("cat", "grep", "rg"):
            if path := shutil.which(tool):
                provenance[tool] = {"sha256": sha256(Path(path).read_bytes())}
        for arm in ("rtk", "tokf"):
            for name in cases:
                if arm not in binaries or name not in PEER_FILTERS[arm]:
                    skipped.append({"arm": arm, "task": name, "reason": (
                        "no pinned executable supplied" if arm not in binaries
                        else "compatible command not validated")})
        if not args.jest_bin:
            skipped.append({"task": "jest-real", "reason": "no pinned Jest executable supplied"})
        for block in range(args.blocks):
            ordered_cases = list(cases)
            randomizer.shuffle(ordered_cases)
            for case_index, name in enumerate(ordered_cases):
                number = randomizer.randint(1000, 9499)
                arms = ["native", "baseline", "candidate"]
                arms += [arm for arm in ("rtk", "tokf")
                         if arm in binaries and name in PEER_FILTERS[arm]]
                if name == "search-known":
                    arms.append("targeted")
                if args.candidate_stream and name in ("slow-build", "slow-success"):
                    arms.extend(("streaming", "passthrough"))
                randomizer.shuffle(arms)
                for order, arm in enumerate(arms):
                    attempt_root = root / f"{block:02}-{case_index:02}-{order:02}"
                    attempt_root.mkdir()
                    task = make_task(name, attempt_root, number, rg, args.jest_bin)
                    executable_arm = "candidate" if arm in ("streaming", "passthrough") else arm
                    rows.append(attempt(arm, binaries.get(executable_arm), attempt_root, task,
                                        block, order, args.host_bytes, args.timeout))
    attach_native_sizes(rows)
    report = {
        "schema": 1,
        "source": "scripted-subprocesses-with-simulated-host-cap",
        "baseline_commit_expected": BASELINE,
        "platform": platform.platform(), "python": platform.python_version(),
        "seed": args.seed, "blocks": args.blocks, "host_bytes": args.host_bytes,
        "host_visibility": "simulated head and tail byte cap; not host or provider usage",
        "provider_cost": "unknown", "provenance": provenance, "skipped": skipped,
        "candidate_stream": args.candidate_stream,
        "attempts": rows, "summary": summarize(rows), "expansion": expansion(rows),
        "paired": paired_summary(rows, args.seed),
    }
    encoded = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.json:
        args.json.write_text(encoded, encoding="utf-8")
    else:
        print(encoded, end="")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Measure complete archive recovery under a shared per-command byte limit."""

import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
import re
import shutil
import statistics
import tempfile

from recall_bench import CASES, check_call, commands, make_case, option_pairs
from task_bench import bounded_int, executable, fixture_env, project, run, sha256
from task_fixtures import OMISSION

# The longest generated row is a numbered 109-byte crowded match.
FIXTURE_ROW_BYTES = 109
MIN_COMPARISON_CAP = FIXTURE_ROW_BYTES + 38  # Longest row plus one continuation record.
CURSOR = re.compile(rb"--cursor ([a-zA-Z0-9._-]+)\n")
WINDOW = r'''
set -o pipefail
"$1" recall "$2" --grep "$3" | "$4" -n "$5"
'''


def lines(data):
    """Split on LF alone, preserving each physical line's original bytes."""
    return re.findall(rb"[^\n]*\n|[^\n]+$", data)


def result_summary(calls, output, expected, valid, processes):
    recovered = lines(output)
    truth = lines(expected)
    recovered_rows = [row.removesuffix(b"\n").removesuffix(b"\r") for row in recovered]
    expected_rows = [row.removesuffix(b"\n").removesuffix(b"\r") for row in truth]
    actual_counts = Counter(recovered_rows)
    expected_counts = Counter(expected_rows)
    return {
        "calls": calls,
        "checks_pass": valid,
        "exact_ordered_bytes": output == expected,
        "exact_ordered_rows": recovered_rows == expected_rows,
        "exact_row_multiset": actual_counts == expected_counts,
        "missing_rows": sum((expected_counts - actual_counts).values()),
        "extra_rows": sum((actual_counts - expected_counts).values()),
        "recovered_rows": len(recovered),
        "recovered_bytes": len(output),
        "recovered_sha256": sha256(output),
        "commands": len(calls),
        "processes": len(calls) * processes,
        "emitted_bytes": sum(call["stdout_bytes"] + call["stderr_bytes"] for call in calls),
        "projected_bytes": sum(call["projected_bytes"] for call in calls),
        "continuation_bytes": sum(call.get("continuation_bytes", 0) for call in calls),
        "workflow_ms": round(sum(call["wall_ms"] for call in calls), 3),
    }


def window_recovery(base, archive, regex, env, work, cap, timeout, tools):
    # This declared fixture bound determines the window before any output is observed.
    width = cap // FIXTURE_ROW_BYTES
    calls, output = [], bytearray()
    valid = False
    for offset in range(0, 2_000, width):
        script = f"{offset + 1},{offset + width}p" if width > 1 else f"{offset + 1}p"
        result = run([tools["bash"], "-c", WINDOW, "recall-window",
                      base, archive, regex, tools["sed"], script], env, work, timeout)
        stdout, stderr = result.streams
        calls.append(result.record(cap))
        rows = len(lines(stdout))
        if result.error or result.status != 0 or stderr or len(stdout) > cap or rows > width:
            break
        output.extend(stdout)
        if rows < width:
            valid = True
            break
    return calls, output, valid


def page_recovery(candidate, archive, flags, env, work, cap, timeout, expected):
    args = [candidate, "recall", archive, *option_pairs("--fixed-strings", flags),
            "--max-bytes", str(cap)]
    calls, output, seen = [], bytearray(), set()
    page = ["--page"]
    delivered = 0
    valid = False
    for _ in range(2_000):
        result = run([*args, *page], env, work, timeout)
        stdout, stderr = result.streams
        calls.append(result.record(cap))
        if result.error or len(stdout) + len(stderr) > cap:
            break
        rows = lines(stdout)
        end = delivered + len(rows)
        if rows != expected[delivered:end]:
            break
        if result.status == 3:
            match = CURSOR.fullmatch(stderr)
            if not rows or end >= len(expected) or not match or match[1] in seen:
                break
            seen.add(match[1])
            calls[-1]["continuation_bytes"] = len(stderr)
            page = ["--cursor", match[1].decode("ascii")]
        elif result.status == 0 and rows and end == len(expected) and not stderr:
            output.extend(stdout)
            valid = True
            break
        elif result.status == 1 and len(calls) == 1 and not expected and not rows and not stderr:
            valid = True
            break
        else:
            break
        output.extend(stdout)
        delivered = end
    return calls, output, valid


def visible_output(streams, cap):
    stdout, _ = project(streams, cap)
    head, marker, tail = stdout.partition(OMISSION)
    if not marker:
        return stdout
    # The projection replaces the head fragment's last LF with the omission marker.
    return head + b"\n" + tail if head else tail


def compare(name, trial, seed, work, tools, cap, timeout):
    data, flags, compressed = make_case(name, seed)
    archive = work / ("archive.raw.gz" if compressed else "archive.raw")
    packed = gzip.compress(data, mtime=0) if compressed else data
    archive.write_bytes(packed)
    archive.chmod(0o400)
    env = fixture_env(work)
    env["ESUNA_HISTORY"] = "0"
    rows = lines(data)
    assert all(len(row) <= FIXTURE_ROW_BYTES for row in rows)
    patterns = tuple(key.encode() for key in dict.fromkeys(flags))
    matches = [row for row in rows if any(key in row for key in patterns)]
    expected = b"".join(matches)
    base = tools["baseline"]
    params = [base, "recall", archive, *option_pairs("--fixed-strings", flags),
              "--max-bytes", str(cap)]
    # Shared recall benchmark's escaped regular expression.
    lookup, keys = commands(archive, flags, cap, {"baseline": base, "rg": "rg"})["regex"][0]
    candidates = ["default", "regex", "grep-windows", "pages"]
    arms = {}
    for arm in sorted(candidates, key=lambda arm: sha256(f"{seed}:{arm}".encode())):
        if arm == "grep-windows":
            calls, output, valid = window_recovery(base, archive, lookup[-1], env, work, cap,
                                                   timeout, tools)
            processes = 2  # Exclude the shell launcher.
        elif arm == "pages":
            calls, output, valid = page_recovery(tools["candidate"], archive, flags, env, work,
                                                 cap, timeout, matches)
            processes = 1
        else:
            captured = run(params if arm == "default" else lookup, env, work, timeout)
            _, record = check_call("batch" if arm == "default" else "regex", captured, rows,
                                   keys, cap)
            valid = record["command_checks_pass"]
            calls = [record]
            output = visible_output(captured.streams, cap)
            processes = 1
        result = result_summary(calls, bytes(output), expected, valid, processes)
        if arm == "pages":
            result["checks_pass"] &= result["exact_ordered_bytes"]
        elif arm == "grep-windows":
            result["checks_pass"] &= result["exact_ordered_rows"]
        arms[arm] = result
    if archive.read_bytes() != packed:
        raise RuntimeError("lookup modified the input archive")
    return {"case": name, "trial": trial, "seed": seed, "gzip": compressed,
            "archive_sha256": sha256(data), "oracle_sha256": sha256(expected),
            "oracle_rows": len(matches), "oracle_bytes": len(expected), "arms": arms}


def summarize(reports):
    sums = ("checks_pass", "exact_ordered_bytes", "exact_ordered_rows", "exact_row_multiset",
            "commands", "processes", "emitted_bytes", "projected_bytes", "continuation_bytes",
            "missing_rows",
            "extra_rows", "recovered_rows", "recovered_bytes")
    summary = {}
    for arm in sorted(reports[0]["arms"]):
        items = [report["arms"][arm] for report in reports]
        summary[arm] = {key: sum(item[key] for item in items) for key in sums}
        summary[arm]["trials"] = len(items)
        summary[arm]["max_calls"] = max(item["commands"] for item in items)
        summary[arm]["median_workflow_ms"] = round(
            statistics.median(item["workflow_ms"] for item in items), 3)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, type=executable)
    parser.add_argument("--candidate", required=True, type=executable)
    parser.add_argument("--host-bytes", type=bounded_int(MIN_COMPARISON_CAP, 1048576),
                        default=4000, help="per-command display cap, also passed to bounded lookup. "
                        "Minimum 147 bytes fits a maximum-width fixture row and a cursor.")
    parser.add_argument("--trials", type=bounded_int(1, 30), default=5)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    args = parser.parse_args()
    tools = {"baseline": args.baseline, "candidate": args.candidate}
    for tool in ("bash", "sed"):
        path = shutil.which(tool)
        if not path:
            parser.error(f"{tool} must be on PATH")
        tools[tool] = executable(path)
    reports = []
    with tempfile.TemporaryDirectory(prefix="esuna-page-probe-") as temp:
        root = Path(temp)
        for trial in range(args.trials):
            for index, name in enumerate(CASES):
                work = root / f"{name}-{trial}"
                work.mkdir()
                seed = 2092409 + 47 * trial + index
                reports.append(compare(name, trial, seed, work, tools, args.host_bytes,
                                       args.timeout))
    report = {
        "display_cap": args.host_bytes,
        "fixtures_maximum_row_bytes": FIXTURE_ROW_BYTES,
        "grep_window_rows": args.host_bytes // FIXTURE_ROW_BYTES,
        "binary_sha256": {name: sha256(Path(path).read_bytes()) for name, path in tools.items()},
        "summary": summarize(reports),
        "case_summary": {name: summarize([r for r in reports if r["case"] == name])
                         for name in CASES},
        "runs": reports,
    }
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0 if all(arm["checks_pass"] for row in reports for arm in row["arms"].values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())

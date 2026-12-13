#!/usr/bin/env python3
"""Compare typed evidence recovery under a shared local display budget."""

import argparse
from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import random
import statistics
import sys
import tempfile

from task_bench import bounded_int, executable, fixture_env, metadata, project, run, sha256
from task_fixtures import OMISSION


CASES = ("json", "jsonl", "cargo", "ruff", "eslint")
LAYOUTS = ("sparse", "middle", "many", "repeated", "empty")
FIELDS = ("/id", "/details/key~1name", "/details/score")
SEVERITY_ORDER = {"error": 0, "warning": 1, "finding": 2}
RECOVERY_CAP = 800


def encoded(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()


def counted(findings):
    counts = Counter(encoded(finding) for finding in findings)
    rows = [dict(json.loads(key), count=count) for key, count in counts.items()]
    return sorted(rows, key=lambda row: SEVERITY_ORDER[row["severity"]])


@dataclass
class Fixture:
    source: bytes
    rows: list
    evidence_lines: dict
    total: int
    build_success: object = None


def make_records(units, targets, rng, fmt):
    records, rows, evidence = [], [], {}
    for index in range(units):
        record = {"id": f"id-{index:04}", "status": "failed", "tenant": True,
                  "payload": rng.choice(("detailed response ", "trace response ")) * 22}
        if index in targets:
            record["tenant"] = 1
            record["details"] = {"score": 2 ** 70 + index}
            expected = {FIELDS[0]: record["id"], FIELDS[2]: 2 ** 70 + index}
            if index % 3:
                value = None if index % 3 == 1 else f"ação {index}"
                record["details"]["key/name"] = value
                expected[FIELDS[1]] = value
            rows.append({"index": index, "fields": expected})
            evidence[encoded(record)] = [rows[-1]]
        records.append(record)
    if fmt == "jsonl":
        source = b"\n".join(map(encoded, records)) + b"\n"
    else:
        source = (b'{"items":[\n' + b",\n".join(map(encoded, records))
                  + b'\n],\n"kind":"ResultList"}\n')
    return Fixture(source, rows, evidence, units)


def make_diagnostics(fmt, units, targets, rng, layout):
    events, findings, evidence = [], [], {}
    success = not targets if fmt == "cargo" else None
    for index in range(units):
        # Cargo can have metadata-only events. Ruff and ESLint reports add
        # detail to actionable entries, so use repeated findings as noise.
        if index not in targets:
            if fmt == "cargo" and (layout != "repeated" or index % 5):
                events.append({"reason": "compiler-artifact", "target": {"name": f"lib{index}"},
                               "filenames": [f"artifact/{index}/" + "detail" * 55]})
                continue
            if not targets:
                break
            if fmt != "cargo" and layout not in ("many", "repeated") and 2 < index < units - 3:
                continue
        identity = index if index in targets else index % 3
        line = identity + 2
        column = 17 if index in targets or index % 2 else 23
        severity = "finding" if fmt == "ruff" else "error" if identity % 2 else "warning"
        path = f"src/module_{identity % 4}." + {"cargo": "rs", "ruff": "py", "eslint": "js"}[fmt]
        code = {"cargo": "E0308", "ruff": "F821", "eslint": "no-undef"}[fmt]
        message = f"unexpected field value {identity}"
        finding = {"path": path, "line": line, "column": column, "severity": severity,
                   "code": code, "message": message}
        payload = rng.choice(("expanded explanation ", "suggestion preview ")) * 23
        if fmt == "cargo":
            event = {"reason": "compiler-message", "message": {
                "message": message, "level": severity, "code": {"code": code},
                "spans": [{"file_name": path, "line_start": line, "column_start": column,
                           "is_primary": True}], "rendered": payload}}
        elif fmt == "ruff":
            event = {"filename": path, "location": {"row": line, "column": column},
                     "code": code, "message": message, "fix": {"message": payload}}
        else:
            event = {"filePath": path, "source": payload, "messages": [{
                "line": line, "column": column, "severity": 2 if severity == "error" else 1,
                "ruleId": code, "message": message}]}
        events.append(event)
        findings.append(finding)
        evidence[encoded(event)] = [finding]
    if fmt == "cargo":
        events.append({"reason": "build-finished", "success": success})
        source = b"\n".join(map(encoded, events)) + b"\n"
    else:
        source = b"[\n" + b",\n".join(map(encoded, events)) + b"\n]\n"
    return Fixture(source, counted(findings), evidence, len(findings), success)


def fixture(case, trial):
    rng = random.Random(f"esuna-v1-{case}-{trial}")
    layout = LAYOUTS[trial % len(LAYOUTS)]
    units = 5 if layout == "sparse" else 150 + rng.randrange(20)
    middle = range(units // 4, 3 * units // 4)
    if layout == "sparse":
        targets = {0, units - 1}
    elif layout == "empty":
        targets = set()
    elif layout == "middle":
        targets = set(rng.sample(middle, 8))
    else:
        targets = {0, units - 1, *rng.sample(middle, 45 if layout == "many" else 10)}
    maker = make_records if case in ("json", "jsonl") else make_diagnostics
    if maker is make_records:
        return maker(units, targets, rng, case)
    return maker(case, units, targets, rng, layout)


def scoped(case, path):
    """Recreate the requested evidence directly from input using standard Python."""
    data = Path(path).read_bytes()
    if case in ("jsonl", "cargo"):
        source = [json.loads(line) for line in data.splitlines() if line.strip()]
    else:
        source = json.loads(data)
    if case in ("json", "jsonl"):
        if case == "json":
            source = source["items"]
        for index, record in enumerate(source):
            if record["status"] != "failed" or type(record["tenant"]) is not int or record["tenant"] != 1:
                continue
            pointers = zip(FIELDS, ((record, "id"), (record["details"], "key/name"),
                                     (record["details"], "score")))
            fields = {p: container[key] for p, (container, key) in pointers if key in container}
            print(encoded({"index": index, "fields": fields}).decode())
        return
    findings = []
    for event in source:
        if case == "cargo":
            if event["reason"] == "build-finished":
                print(encoded({"build_success": event["success"]}).decode())
            if event["reason"] != "compiler-message":
                continue
            msg = event["message"]
            if msg["level"] not in ("error", "warning"):
                continue
            span = next(span for span in msg["spans"] if span["is_primary"])
            findings.append(dict(path=span["file_name"], line=span["line_start"],
                                 column=span["column_start"], severity=msg["level"],
                                 code=msg["code"]["code"], message=msg["message"]))
        elif case == "ruff":
            pos = event["location"]
            findings.append(dict(path=event["filename"], line=pos["row"], column=pos["column"],
                                 severity="finding", code=event["code"], message=event["message"]))
        else:
            for msg in event["messages"]:
                findings.append(dict(path=event["filePath"], line=msg["line"], column=msg["column"],
                                     severity="error" if msg["severity"] == 2 else "warning",
                                     code=msg["ruleId"], message=msg["message"]))
    for finding in counted(findings):
        print(encoded(finding).decode())


def visible_lines(response, cap):
    stdout, _ = project(response.streams, cap)
    return [line for chunk in stdout.split(OMISSION) for line in chunk.split(b"\n") if line]


def raw_visible(response, case, expected, cap):
    lines = visible_lines(response, cap)
    rows = [row for line in lines for row in expected.evidence_lines.get(line.removesuffix(b","), [])]
    success = any(line == encoded({"reason": "build-finished", "success": expected.build_success})
                  for line in lines)
    return rows if case in ("json", "jsonl") else counted(rows), success


def native_visible(response, expected, cap):
    rows = [json.loads(line) for line in visible_lines(response, cap)]
    if expected.build_success is not None:
        success = {"build_success": expected.build_success}
        return [row for row in rows if "build_success" not in row], success in rows
    return rows, True


def measure(rows, success, expected, complete_empty=True):
    all_rows = {encoded(row) for row in expected.rows}
    full = {encoded(row) for row in rows} & all_rows
    def identity(row):
        return encoded({key: value for key, value in row.items() if key != "count"})

    present = {identity(row) for row in rows} & {identity(row) for row in expected.rows}
    build_visible = expected.build_success is None or success
    return {"expected_rows": len(all_rows), "visible_rows": len(present),
            "exact_rows": len(full), "build_status_visible": build_visible,
            "complete": (full == all_rows and build_visible and (bool(all_rows) or complete_empty))}


def candidate_command(binary, case, path):
    options = [binary, "records" if case in ("json", "jsonl") else "diagnostics", path]
    options += ["--format", case]
    if case in ("json", "jsonl"):
        if case == "json":
            options += ["--at", "/items"]
        options += ["--where", "/status", '"failed"', "--where", "/tenant", "1"]
        for pointer in FIELDS:
            options += ["--select", pointer]
    return options


def check_page(result, expected, case, offset, cap):
    records = case in ("json", "jsonl")
    key = "rows" if records else "diagnostics"
    command = "records" if records else "diagnostics"
    raw, diagnostic = result.streams
    if result.error or diagnostic or len(raw) > cap or not raw.endswith(b"\n"):
        raise ValueError(f"{case} exceeded the cap or returned an invalid page")
    page = json.loads(raw)
    rows = page[key]
    end = offset + len(rows)
    omitted = len(expected.rows) - end
    anchors = {"schema": f"esuna.{command}.v1", "total": expected.total, "offset": offset,
               "returned": len(rows), "omitted": omitted, "next_offset": end if omitted else None}
    if records:
        anchors["matched"] = len(expected.rows)
    else:
        anchors.update(format=case, unique=len(expected.rows))
        if expected.build_success is not None:
            anchors["build_success"] = expected.build_success
    if (any(encoded(page.get(k)) != encoded(v) for k, v in anchors.items())
            or encoded(rows) != encoded(expected.rows[offset:end])
            or result.status != (3 if omitted else 0)):
        raise ValueError(f"{case} page at offset {offset} failed the evidence oracle")
    return rows, page["next_offset"], page.get("required_bytes")


def compare(work, tools, timeout, case, trial, cap):
    expected = fixture(case, trial)
    path = work / "fixture.raw"
    path.write_bytes(expected.source)
    env = dict(fixture_env(work), ESUNA_HISTORY="0", PYTHONIOENCODING="utf-8")
    command = candidate_command(tools["candidate"], case, path)
    arms = {
        "raw": [tools["baseline"], "recall", path],
        "scoped_python": [sys.executable, "-B", Path(__file__).resolve(), "--scoped", case, path],
        "esuna": [*command, "--max-bytes", str(cap)],
    }
    order = list(arms)
    random.Random(f"{case}-{trial}").shuffle(order)
    results = {arm: run(arms[arm], env, work, timeout) for arm in order}
    raw, native, candidate = (results[key] for key in arms)
    if raw.error or raw.status != 0 or raw.streams != (expected.source, b""):
        raise ValueError(f"{case} raw archive bytes changed")
    large_cap = sum(map(len, native.streams))
    if (native.error or native.status != 0 or native.streams[1]
            or encoded(native_visible(native, expected, large_cap)[0]) != encoded(expected.rows)
            or not native_visible(native, expected, large_cap)[1]):
        raise ValueError(f"{case} independent scoped control failed the oracle")
    first, _, _ = check_page(candidate, expected, case, 0, cap)
    visible_raw = raw_visible(raw, case, expected, cap)
    visible_native = native_visible(native, expected, cap)
    coverage = {
        "raw": measure(*visible_raw, expected, complete_empty=len(expected.source) <= cap),
        "scoped_python": measure(*visible_native, expected),
        "esuna": measure(first, True, expected),
    }

    total_calls, offset = 0, 0
    while True:
        page = run([*command, "--max-bytes", str(RECOVERY_CAP), "--offset", str(offset)],
                   env, work, timeout)
        total_calls += 1
        _, next_offset, _ = check_page(page, expected, case, offset, RECOVERY_CAP)
        if next_offset is None:
            break
        if next_offset <= offset:
            raise ValueError(f"{case} recovery did not advance")
        offset = next_offset
    if path.read_bytes() != expected.source:
        raise ValueError(f"{case} archive was modified")
    return {"case": case, "trial": trial + 1, "layout": LAYOUTS[trial % len(LAYOUTS)],
            "input_sha256": sha256(expected.source), "expected_sha256": sha256(encoded(expected.rows)),
            "source_rows": expected.total, "oracle_rows": len(expected.rows),
            "recovery_calls": total_calls,
            "arms": {arm: {**metric, **results[arm].record(cap)} for arm, metric in coverage.items()}}


def edge_cases(binary, work, timeout):
    env = dict(fixture_env(work), ESUNA_HISTORY="0")
    path = work / "edge.raw"
    for command, data in [
        (["records", "--format", "jsonl"], b'{"ok":1}\n{"incomplete":\n'),
        (["diagnostics", "--format", "cargo"], b'{"reason":"compiler-artifact"}\n{"bad":\n'),
        (["diagnostics", "--format", "ruff"], b'[{"filename":"sample.py","code":"F821",'
         b'"message":"missing name","location":{"row":1,"column":1}},{"filename":5}]'),
        (["diagnostics", "--format", "eslint"], b'[{"filePath":"sample.js","messages":[]},'
         b'{"filePath":5,"messages":[]}]'),
    ]:
        path.write_bytes(data)
        result = run([binary, *command, path], env, work, timeout)
        if result.error or result.status != 1 or result.streams[0] or not result.streams[1]:
            raise ValueError(f"{command[0]} emitted results before validating late input")
    source = {"message": "å" * 400}
    path.write_bytes(encoded(source))
    expected = Fixture(path.read_bytes(), [{"index": 0, "value": source}], {}, 1)
    command = [binary, "records", path, "--max-bytes"]
    response = run([*command, "256"], env, work, timeout)
    rows, offset, required = check_page(response, expected, "json", 0, 256)
    if rows or offset != 0 or required is None or required <= 256:
        raise ValueError("oversized record omitted its retry hint")
    retry = run([*command, str(required)], env, work, timeout)
    check_page(retry, expected, "json", 0, required)
    return {"late_invalid_rejected": 4, "oversized_record_retried": 1}


def summarize(results):
    summary = {}
    for name in results[0]["arms"]:
        rows = [item["arms"][name] for item in results]
        summary[name] = {key: sum(row[key] for row in rows) for key in (
            "complete", "expected_rows", "visible_rows", "exact_rows", "projected_bytes",
            "stdout_bytes", "stderr_bytes")}
        summary[name]["median_wall_ms"] = round(statistics.median(row["wall_ms"] for row in rows), 3)
    return summary


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "--scoped":
        scoped(*sys.argv[2:])
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=executable, required=True)
    parser.add_argument("--candidate", type=executable, required=True)
    parser.add_argument("--trials", type=bounded_int(1, 30), default=len(LAYOUTS))
    parser.add_argument("--host-bytes", type=bounded_int(256, 1_048_576), default=4000)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    args = parser.parse_args()
    tools = {"baseline": args.baseline, "candidate": args.candidate}
    with tempfile.TemporaryDirectory(prefix="esuna-structured-eval-") as temp:
        root = Path(temp)
        runs = []
        for case in CASES:
            for trial in range(args.trials):
                work = root / f"{case}-{trial}"
                work.mkdir()
                runs.append(compare(work, tools, args.timeout, case, trial, args.host_bytes))
        report = {
            "host_bytes": args.host_bytes,
            "recovery_cap": RECOVERY_CAP,
            "trials_per_case": args.trials,
            "binary_metadata": {name: metadata(path, root, args.timeout)
                                for name, path in tools.items()},
            "python_version": list(sys.version_info[:3]),
            "edge_cases": edge_cases(args.candidate, root, args.timeout),
            "summary": summarize(runs),
            "case_summary": {case: summarize([result for result in runs if result["case"] == case])
                             for case in CASES},
            "runs": runs,
        }
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()

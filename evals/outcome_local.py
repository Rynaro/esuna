#!/usr/bin/env python3
"""Collect first-response answers from local commands on independent fixtures."""

import argparse
import json
import platform
import re
import shutil
import tempfile
from dataclasses import dataclass
from pathlib import Path

from outcome_eval import arm_order
from task_bench import bounded_int, executable, fixture_env, invocation, metadata, project, run, sha256
from task_fixtures import ANSI, OMISSION, TEST_TITLE, launcher


JEST_ARGV = (
    "jest", "--runInBand", "--no-cache", "--no-color", "--expand",
    "--config", '{"testEnvironment":"node"}', "--runTestsByPath",
)
RG_ARGV = ("rg", "--color=never", "--no-heading", "--with-filename", "-n", "--fixed-strings")
SEARCH_RUNS_REFERENCE = "esuna-default"
DIFF_HEADER = re.compile(r"([+-]) (Expected|Received)\s+\1 (\d+)")
QUOTED = r'"(?:[^"\\]|\\.)*"'
DIFF_VALUE = re.compile(rf"([+-])\s+({QUOTED}): ({QUOTED}),?")
FRAME = re.compile(r"at [^(]+\((.+):([1-9]\d*):([1-9]\d*)\)")
NUMBERED_TITLE = re.compile(r"^\s*\d+\.\s+")
SEARCH_LINE = re.compile(r"(?:(.+?):)?([1-9]\d*):(.*)")


@dataclass(frozen=True)
class Task:
    id: str
    workflow: str
    kind: str
    prompt: str
    argv: tuple
    exit: int
    source_file: str = ""
    key: str = ""

    @property
    def scoped_argv(self):
        return (*RG_ARGV, self.key, self.source_file) if self.key else ()

    def answer(self, view, workspace):
        if self.kind == "jest":
            return jest_answer(view, workspace, self.argv[len(JEST_ARGV):])
        return search_answer(view, self.source_file, self.key)


def fragments(view):
    for stream in view:
        for fragment in ANSI.sub(b"", stream).split(OMISSION):
            yield fragment.decode("utf-8", errors="replace").splitlines()


def jest_groups(lines):
    suite, title, body, numbered = None, None, [], False
    for line in lines:
        name = TEST_TITLE.match(line)
        boundary = line.startswith(("FAIL ", "PASS ", "Test Suites:"))
        if boundary or name:
            if title and (suite or numbered):
                yield suite, title, body
            title, body, numbered = None, [], False
            if boundary:
                suite = None
                if line.startswith("FAIL "):
                    suite = re.sub(r" \([0-9.]+ s\)$", "", line[5:]).removeprefix("./")
            elif name:
                title = name[1].strip()
                numbered = bool(NUMBERED_TITLE.match(line))
        elif title:
            body.append(line)
    if title and (suite or numbered):
        yield suite, title, body


def parse_diff(suite, title, body, workspace_prefixes, public_suites):
    counts, values, keys = {}, {"-": [], "+": []}, {"-": [], "+": []}
    for line in body:
        line = line.strip()
        if match := DIFF_HEADER.fullmatch(line):
            sign, label, count = match.groups()
            if sign in counts or (sign, label) not in (("-", "Expected"), ("+", "Received")):
                return None
            counts[sign] = int(count)
        elif match := DIFF_VALUE.fullmatch(line):
            sign, key, value = match.groups()
            if sign not in counts:
                return None
            keys[sign].append(key)
            try:
                values[sign].append(json.loads(value))
            except json.JSONDecodeError:
                return None
        elif match := FRAME.fullmatch(line):
            path, row, column = match.groups()
            if suite is None:
                # Numbered reports may omit the suite heading. Their frame
                # must identify a public suite in this exact workspace.
                path = next((path[len(prefix):] for prefix in workspace_prefixes
                             if path.startswith(prefix)), None)
                if path not in public_suites:
                    continue
            else:
                path = path.removeprefix("./")
                if path != suite:
                    continue
            if (set(counts) == {"-", "+"} and keys["-"] == keys["+"] and keys["-"]
                    and all(len(items) == counts[sign] for sign, items in values.items())):
                return {"suite": path, "test": title, "expected": values["-"],
                        "received": values["+"], "location": f"{path}:{row}:{column}"}
            return None
    return None


def jest_answer(view, workspace=None, public_suites=()):
    workspace_prefixes = (
        (f"{workspace.absolute()}/", f"{workspace.resolve()}/")
        if workspace is not None else ()
    )
    return [
        entry for lines in fragments(view) for suite, title, body in jest_groups(lines)
        if (entry := parse_diff(suite, title, body, workspace_prefixes, public_suites)) is not None
    ]


def search_answer(view, path, key):
    answer = []
    for lines in fragments(view):
        for line in lines:
            if match := SEARCH_LINE.fullmatch(line):
                found_path, row, record = match.groups()
                # The command searched one public file. Some adapters show
                # row:text without printing that file on each result line.
                if (found_path or path).removeprefix("./") == path and key in record.split():
                    # Keep the full displayed record, including any visible truncation.
                    answer.append({"path": path, "line": int(row), "text": record})
    return answer


def jest_task(root, slug, cases):
    task_root = root / slug
    task_root.mkdir()
    files, answer = {}, []
    call = "  expect(received).toEqual(expected);"
    for suite, title, changes in cases:
        shared = {f"entry-{index:03}": f"steady fixture value {index:03}"
                  for index in range(65)}
        expected = {**shared, **{key: pair[0] for key, pair in changes.items()}}
        received = {**shared, **{key: pair[1] for key, pair in changes.items()}}
        row = len(files.get(suite, [])) + 4
        body = [
            f"test({json.dumps(title)}, () => {{",
            f"  const expected = {json.dumps(expected)};",
            f"  const received = {json.dumps(received)};",
            call,
            "});",
        ]
        files.setdefault(suite, []).extend(body)
        pairs = [changes[key] for key in sorted(changes)]
        answer.append({"suite": suite, "test": title,
                       "expected": [pair[0] for pair in pairs],
                       "received": [pair[1] for pair in pairs],
                       "location": f"{suite}:{row}:{call.index('toEqual') + 1}"})
    for suite, lines in files.items():
        source = task_root / suite
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text("\n".join(lines) + "\n", encoding="utf-8")
    task = Task(slug, "jest-diagnosis", "jest",
                "Report each failing test's suite, test title, expected and received changed "
                "string values in property order, and relative file:line:column stack location.",
                (*JEST_ARGV, *files), 1)
    return task, answer


def search_task(root, slug, path, key, value, row):
    task_root = root / slug
    task_root.mkdir()
    records = [f"ledger {index:04} waiting payload-{index:04}" for index in range(1, 2201)]
    record = f"ledger {row:04} {key} {value}"
    records[row - 1] = record
    (task_root / path).write_text("\n".join(records) + "\n", encoding="utf-8")
    task = Task(slug, "known-key-search", "search",
                f"Return the file, line number, and full record for key {key} in {path}.",
                (*RG_ARGV, "ledger", path), 0, path, key)
    return task, [{"path": path, "line": row, "text": record}]


def build_fixtures(root):
    root.mkdir()
    return (
        jest_task(root, "jest-dispatch", (
            ("checks/evening.test.js", "keeps the evening cutoff",
             {"entry-021": ("moonlit annex", "daybreak pier")}),
            ("checks/warehouse.test.js", "returns the reserved shelf",
             {"entry-035": ("silver locker", "copper alcove")}),
        )),
        jest_task(root, "jest-reconcile", (
            ("checks/transfer.test.js", "keeps the east allowance",
             {"entry-026": ("birch seven", "cedar four"),
              "entry-032": ("north receipt", "outer receipt")}),
            ("checks/transfer.test.js", "routes backorders to dispatch",
             {"entry-039": ("blue freight", "green courier")}),
        )),
        search_task(root, "search-docks", "docks.log", "DOCK-5B78", "berth-opal", 1036),
        search_task(root, "search-orders", "orders.log", "ORDER-1A96", "batch-lichen", 1149),
    )


def write_json(path, data):
    with path.open("x", encoding="utf-8") as handle:
        json.dump(data, handle, ensure_ascii=False, allow_nan=False, indent=2)
        handle.write("\n")
    return sha256(path.read_bytes())


def collect_attempt(task, case_dir, fixtures, arm, binaries, tools, cap, timeout, *,
                    search_runs=False):
    shutil.copytree(fixtures / task.id, case_dir)
    (case_dir / "bin").mkdir()
    for tool in ("rg", "jest", "node"):
        launcher(case_dir, tool, tools[tool])
    command = task.scoped_argv if arm == "targeted" else task.argv
    argv = invocation(arm, binaries.get(arm), command)
    env = fixture_env(case_dir)
    env["ESUNA_HISTORY"] = "0"
    if arm in ("esuna", SEARCH_RUNS_REFERENCE):
        env["ESUNA_JEST_ASSERTIONS"] = "1"
    if search_runs and arm == "esuna" and task.kind == "search":
        env["ESUNA_SEARCH_RUNS"] = "1"
    result = run(argv, env, case_dir, timeout)
    captured = result.record(cap)
    captured["command"] = list(command)
    if result.error == "timeout":
        status = "timeout"
    elif result.error or result.status != task.exit:
        status = "failed"
    else:
        status = "completed"
    answer = None
    if status == "completed":
        answer = task.answer(project(result.streams, cap), case_dir)
        captured["uncapped_groups"] = len(task.answer(result.streams, case_dir))
        captured["observed_groups"] = len(answer)
    return ({
        "status": status, "answer": answer,
        "elapsed_ms": captured["wall_ms"], "tool_calls": 1,
        "model_turns": None, "cost_usd_micros": None,
    }, captured)


def collect(args):
    work = args.out
    work.mkdir()
    fixtures = work / "fixtures"
    task_answers = build_fixtures(fixtures)
    tasks = [task for task, _ in task_answers]
    tools = {"rg": args.rg, "jest": args.jest_bin, "node": args.node}
    binaries = {arm: path for arm, path in (
        ("esuna", args.esuna), ("rtk", args.rtk), ("tokf", args.tokf)) if path}
    broad_arms = ["native", *binaries]
    with tempfile.TemporaryDirectory(prefix="esuna-outcomes-") as directory:
        sandbox = Path(directory)
        (sandbox / "bin").mkdir()
        launcher(sandbox, "node", args.node)
        pins = {name: metadata(path, sandbox, args.timeout)
                for name, path in (tools | binaries).items()}
        arms = {
            "native": " | ".join(f"{name} sha256:{pin['sha256']}"
                                 for name, pin in pins.items() if name in tools),
            "targeted": f"scoped native rg sha256:{pins['rg']['sha256']}",
        }
        for name in binaries:
            pin = pins[name]
            arms[name] = f"{pin['version']} sha256:{pin['sha256']}"
        arms["esuna"] += " ESUNA_JEST_ASSERTIONS=1"
        if args.search_runs:
            binaries[SEARCH_RUNS_REFERENCE] = binaries["esuna"]
            arms[SEARCH_RUNS_REFERENCE] = arms["esuna"]
            arms["esuna"] += " ESUNA_SEARCH_RUNS=1 (search only)"

        cache = "fresh-local-state"
        plan = {
            "schema": 1, "evidence": "scripted", "candidate": "esuna", "arms": arms,
            "runtime": {"host": f"local subprocesses on {platform.system()} {platform.machine()}",
                        "model": None, "effort": None,
                        "display_limit": f"{args.host_bytes}-byte simulated head/tail projection"},
            "caches": [cache], "blocks": args.blocks, "max_retries": 0, "seed": args.seed,
            "tasks": [{"id": task.id, "workflow": task.workflow, "kind": task.kind,
                       "arms": (broad_arms + (["targeted"] if task.key else [])
                                + ([SEARCH_RUNS_REFERENCE]
                                   if args.search_runs and task.kind == "search" else []))}
                      for task in tasks],
        }
        public_tasks = [{"id": task.id, "prompt": task.prompt, "kind": task.kind,
                         "fixture": f"fixtures/{task.id}", "first_command": task.argv,
                         **({"scoped_native_control": task.scoped_argv} if task.key else {})}
                        for task in tasks]
        write_json(work / "tasks.json", public_tasks)
        oracle_sha = write_json(work / "oracle.json", {
            "schema": 1, "answers": {task.id: answer for task, answer in task_answers},
        })
        plan_sha = write_json(work / "plan.json", plan)
        records, observations = [], []
        for block in range(args.blocks):
            for task in tasks:
                for order, arm in enumerate(arm_order(plan, task.id, cache, block)):
                    cell = {"task": task.id, "cache": cache, "block": block,
                            "arm": arm, "order": order}
                    case_dir = sandbox / f"{block:02d}-{task.id}-{order}"
                    submitted, observed = collect_attempt(
                        task, case_dir, fixtures, arm, binaries, tools, args.host_bytes, args.timeout,
                        search_runs=args.search_runs,
                    )
                    records.append({**cell, "attempts": [submitted]})
                    observations.append({**cell, **observed})
        write_json(work / "records.json", {"schema": 1, "plan_sha256": plan_sha,
                                         "oracle_sha256": oracle_sha, "records": records})
        write_json(work / "observations.json", {"tool_pins": pins, "attempts": observations})
    print(f"Wrote {len(records)} local scripted attempts to {work}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new directory for run artifacts")
    parser.add_argument("--esuna", type=executable, required=True)
    parser.add_argument("--jest-bin", type=executable, required=True)
    parser.add_argument("--rg", type=executable, default=shutil.which("rg"))
    parser.add_argument("--node", type=executable, default=shutil.which("node"))
    parser.add_argument("--rtk", type=executable)
    parser.add_argument("--tokf", type=executable)
    parser.add_argument(
        "--search-runs", action="store_true",
        help="enable ESUNA_SEARCH_RUNS=1 for Esuna search and add a same-binary default arm",
    )
    parser.add_argument("--blocks", type=bounded_int(1, 30), default=2)
    parser.add_argument("--seed", type=bounded_int(0, 2**64 - 1), default=20261213)
    parser.add_argument("--host-bytes", type=bounded_int(100, 1048576), default=4096)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    args = parser.parse_args()
    if not args.rg or not args.node:
        parser.error("rg and Node must be installed or supplied as explicit paths")
    try:
        collect(args)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

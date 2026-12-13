#!/usr/bin/env python3
"""Collect first-response answers from local commands on independent fixtures."""

import argparse
import json
import platform
import random
import re
import shlex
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
REGULAR_SEARCH_REFERENCE = "esuna-runs"
MULTI_FILE_REFERENCE = "esuna-baseline"
UNHINTED_SAMPLE = "esuna-sample"
PIPE_SEARCH_REFERENCE = "esuna-then"
DIFF_HEADER = re.compile(r"([+-]) (Expected|Received)\s+\1 (\d+)")
QUOTED = r'"(?:[^"\\]|\\.)*"'
DIFF_VALUE = re.compile(rf"([+-])\s+({QUOTED}): ({QUOTED}),?")
FRAME = re.compile(r"at [^(]+\((.+):([1-9]\d*):([1-9]\d*)\)")
NUMBERED_TITLE = re.compile(r"^\s*\d+\.\s+")
SEARCH_LINE = re.compile(r"(?:(.+?):)?([1-9]\d*):(.*)")
SEARCH_RECORD = re.compile(r"([1-9]\d*):(.*)")
ARCHIVE_RECEIPT = re.compile(r"raw: (.+?) bytes=[0-9]+ lines=[0-9]+ exit=[0-9]+(?: .*)?")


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
    source_files: tuple = ()
    focus: bool = False

    @property
    def scoped_argv(self):
        return (*RG_ARGV, self.key, *(self.source_files or (self.source_file,))) if self.key else ()

    def answer(self, view, workspace):
        if self.kind == "jest":
            return jest_answer(view, workspace, self.argv[len(JEST_ARGV):])
        if self.source_files:
            rows = named_search_rows(view, self.source_files)
            if self.focus:
                return [row for row in rows if self.key in row["text"]]
            return [row for row in rows if self.key in row["text"].split()]
        return search_answer(view, self.source_file, self.key)

    def wrapper_args(self, arm):
        if self.focus and arm == "esuna":
            return ("--focus", self.key, "--")
        if self.focus and arm == PIPE_SEARCH_REFERENCE:
            return ("--then", f"grep -F -e {shlex.quote(self.key)}", "--")
        return ()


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


def named_search_rows(view, paths):
    """Extract explicitly named rows using only paths from the public command."""
    prefixes = tuple((path, path + ":") for path in paths)
    for lines in fragments(view):
        for line in lines:
            line = line.removeprefix("./")
            hits = []
            for path, prefix in prefixes:
                if line.startswith(prefix) and (match := SEARCH_RECORD.fullmatch(line[len(prefix):])):
                    hits.append({"path": path, "line": int(match[1]), "text": match[2]})
            if len(hits) == 1:
                yield hits[0]


def visible_archive_receipt(view, workspace):
    recall = (workspace / "recall").resolve()
    for lines in fragments(view):
        for line in lines:
            if match := ARCHIVE_RECEIPT.fullmatch(line):
                path = Path(match[1])
                if path.is_absolute() and path.resolve().parent == recall and path.is_file():
                    return True
    return False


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
    records = [f"ledger {index:04} waiting payload-{index:04}" for index in range(1, 2201)]
    records[row - 1] = f"ledger {row:04} {key} {value}"
    return write_search_task(root, slug, "known-key-search", path, "ledger", key, records, row)


def write_search_task(root, slug, workflow, path, term, key, records, row):
    task_root = root / slug
    task_root.mkdir()
    (task_root / path).write_text("\n".join(records) + "\n", encoding="utf-8")
    task = Task(slug, workflow, "search",
                f"Return the file, line number, and full record for key {key} in {path}.",
                (*RG_ARGV, term, path), 0, path, key)
    return task, [{"path": path, "line": row, "text": records[row - 1]}]


def irregular_search_tasks(root):
    rng = random.Random(267345)
    count = 1700
    cases = [
        ("cycle", "sensors.log", "transmit", 783, "rechecking",
         [f"transmit channel={index % 37:02} frame={index % 53:02} queued"
          for index in range(count)], "queued", "rechecking"),
        ("colon", "route:west.log", "arrival", 851, "rerouted",
         [f"arrival trip={rng.randrange(50000):05} delay={index % 43:02} docked"
          for index in range(count)], "docked", "rerouted"),
        ("level", "tasks.log", "schedule", 926, "level=70",
         [f"schedule batch={rng.randrange(100000):05} level=20 duration={index % 53:02}"
          for index in range(count)], "level=20", "level=70"),
    ]
    for slug, path, term, row, key, records, previous, changed in cases:
        records[row - 1] = records[row - 1].replace(previous, changed)
        yield write_search_task(root, f"search-{slug}", "irregular-search",
                                path, term, key, records, row)

    ids = rng.sample(range(100000000, 999999999), count)
    records = [f"session id={ident} slot={rng.randrange(10000):04} open" for ident in ids]
    row = 887
    yield write_search_task(root, "search-opaque", "opaque-id-search", "sessions.log",
                            "session", f"id={ids[row - 1]}", records, row)


def write_search_files(root, slug, files):
    task_root = root / slug
    task_root.mkdir()
    for path, records in files.items():
        source = task_root / path
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text("\n".join(records) + "\n", encoding="utf-8")


def file_search_task(root, slug, workflow, term, files, expected_path, row, key):
    write_search_files(root, slug, files)
    task = Task(slug, workflow, "search",
                f"Return the file, line number, and full record for key {key}.",
                (*RG_ARGV, term, *files), 0, key=key, source_files=tuple(files))
    return task, [{"path": expected_path, "line": row, "text": files[expected_path][row - 1]}]


def multi_file_search_tasks(root):
    rng = random.Random(619387)
    left, right = "logs/early.log", "logs/late.log"
    sparse = "logs/relay.log"

    def noisy(state, count):
        return [f"sync packet={rng.randrange(90000):05d} slot={i % 43:02d} {state}"
                for i in range(count)]

    files = {left: noisy("queued", 700), sparse: ["sync relay=handoff-accepted route=west"],
             right: noisy("sent", 745)}
    yield file_search_task(root, "files-sparse", "multi-file-irregular", "sync",
                           files, sparse, 1, "relay=handoff-accepted")

    local_path = "logs/freight:west.log"
    files = {
        left: [f"freight batch={i % 171:03d} scanned" for i in range(650)],
        local_path: [f"freight crate={rng.randrange(90000):05d} seal=ready lane=river"
                     for _ in range(790)],
    }
    row = 417
    files[local_path][row - 1] = files[local_path][row - 1].replace("seal=ready", "seal=held")
    yield file_search_task(root, "files-layout", "multi-file-irregular", "freight",
                           files, local_path, row, "seal=held")

    files = {path: [f"probe channel={i % 29:02d} level={level} dt={rng.randrange(7000):04d}"
                    for i in range(count)]
             for path, level, count in ((left, 70, 710), (right, 20, 760))}
    row = 473
    files[right][row - 1] = files[right][row - 1].replace("level=20", "level=15")
    yield file_search_task(root, "files-level", "multi-file-irregular", "probe",
                           files, right, row, "level=15")

    files = {left: [f"index {i:04d} edge=west" for i in range(620)],
             right: [f"index {i:04d} edge=east" for i in range(630)]}
    row = 303
    files[left][row - 1] = files[left][row - 1].replace("edge=west", "edge=isolated")
    yield file_search_task(root, "files-predictable", "multi-file-predictable", "index",
                           files, left, row, "edge=isolated")

    ids = rng.sample(range(100000000, 999999999), 1550)
    files = {left: [f"session id={ident} slot={rng.randrange(7000):04d} open"
                    for ident in ids[:750]],
             right: [f"session id={ident} slot={rng.randrange(7000):04d} open"
                     for ident in ids[750:]]}
    row = 375
    yield file_search_task(root, "files-opaque", "multi-file-opaque", "session",
                           files, left, row, f"id={ids[row - 1]}")


def focus_search_tasks(root):
    rng = random.Random(173287)
    primary, secondary = "records/primary.log", "records/relay:west.log"

    def make_task(slug, workflow, term, key, files):
        write_search_files(root, slug, files)
        task = Task(
            slug, workflow, "search",
            f"Return the file, line number, and full record for every line containing "
            f"both {term!r} and {key!r}.",
            (*RG_ARGV, term, *files), 0, key=key, source_files=tuple(files), focus=True,
        )
        answers = [
            {"path": path, "line": number, "text": line}
            for path, rows in files.items()
            for number, line in enumerate(rows, 1)
            if term in line and key in line
        ]
        return task, answers

    opaque_ids = rng.sample(range(100000000, 999999999), 1320)
    files = {
        primary: [f"handoff slot={rng.randrange(9999):04d} id={ident} ready"
                  for ident in opaque_ids[:660]],
        secondary: [f"handoff slot={rng.randrange(9999):04d} id={ident} ready"
                    for ident in opaque_ids[660:]],
    }
    yield make_task("focus-opaque", "focus-opaque", "handoff", f"id={opaque_ids[329]}", files)

    files = {primary: [f"receipt counter={n:05d} state=open" for n in range(1, 1321)]}
    yield make_task("focus-predictable", "focus-predictable", "receipt", "counter=00643", files)

    key = "tag=[corr.47]+"
    files = {
        primary: [f"ingress slot={rng.randrange(9999):04d} tag=[corr.{n}]+ ready"
                  for n in range(100, 760)],
        secondary: [f"ingress slot={rng.randrange(9999):04d} tag=[corr.{n}]+ ready"
                    for n in range(760, 1420)],
    }
    files[primary][333] = f"ingress slot=5012 {key} ready"
    files[secondary][449] = f"egress slot=5034 {key} complete"
    yield make_task("focus-scope", "focus-scope", "ingress", key, files)

    key = "id=048190229"
    files = {
        primary: [f"refresh id={ident} ok" for ident in opaque_ids[:660]],
        secondary: [f"refresh id={ident} ok" for ident in opaque_ids[660:]],
    }
    for path, offset in ((primary, 255), (secondary, 394)):
        files[path][offset] = f"refresh {key} ok"
    yield make_task("focus-duplicate", "focus-duplicate", "refresh", key, files)


def build_fixtures(root, *, search_sample=False, search_files=False, search_focus=False):
    root.mkdir()
    if search_focus:
        return tuple(focus_search_tasks(root))
    if search_files:
        return tuple(multi_file_search_tasks(root))
    fixtures = (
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
    return fixtures + tuple(irregular_search_tasks(root)) if search_sample else fixtures


def write_json(path, data):
    with path.open("x", encoding="utf-8") as handle:
        json.dump(data, handle, ensure_ascii=False, allow_nan=False, indent=2)
        handle.write("\n")
    return sha256(path.read_bytes())


def collect_attempt(task, case_dir, fixtures, arm, binaries, tools, cap, timeout, *,
                    search_mode=None):
    shutil.copytree(fixtures / task.id, case_dir)
    (case_dir / "bin").mkdir()
    for tool, executable in tools.items():
        launcher(case_dir, tool, executable)
    command = task.scoped_argv if arm == "targeted" else task.argv
    wrapper = task.wrapper_args(arm)
    argv = invocation(arm, binaries.get(arm), (*wrapper, *command))
    env = fixture_env(case_dir)
    env["ESUNA_HISTORY"] = "0"
    if "jest" in tools and arm in ("esuna", SEARCH_RUNS_REFERENCE, REGULAR_SEARCH_REFERENCE):
        env["ESUNA_JEST_ASSERTIONS"] = "1"
    if search_mode is not None and task.kind == "search":
        env["ESUNA_SEARCH_RUNS"] = search_mode
    result = run(argv, env, case_dir, timeout)
    captured = result.record(cap)
    captured["command"] = list(command)
    if wrapper:
        captured["wrapper_args"] = list(wrapper)
    if result.error == "timeout":
        status = "timeout"
    elif result.error or result.status != task.exit:
        status = "failed"
    else:
        status = "completed"
    answer = None
    if status == "completed":
        view = project(result.streams, cap)
        answer = task.answer(view, case_dir)
        captured["uncapped_groups"] = len(task.answer(result.streams, case_dir))
        captured["observed_groups"] = len(answer)
        if task.source_files:
            rows = list(named_search_rows(view, task.source_files))
            captured["visible_files"] = sorted({row["path"] for row in rows})
            if task.focus:
                term = task.argv[len(RG_ARGV)]
                captured["visible_context_rows"] = sum(
                    term in row["text"] and task.key not in row["text"] for row in rows
                )
                captured["visible_archive_receipt"] = visible_archive_receipt(view, case_dir)
    return ({
        "status": status, "answer": answer,
        "elapsed_ms": captured["wall_ms"], "tool_calls": 1,
        "model_turns": None, "cost_usd_micros": None,
    }, captured)


def collect(args):
    search_only = args.search_files or args.search_focus
    work = args.out
    work.mkdir()
    fixtures = work / "fixtures"
    task_answers = build_fixtures(fixtures, search_sample=args.search_sample,
                                  search_files=bool(args.search_files),
                                  search_focus=bool(args.search_focus))
    tasks = [task for task, _ in task_answers]
    tools = {"rg": args.rg}
    if not search_only:
        tools.update(jest=args.jest_bin, node=args.node)
    if args.search_focus:
        tools["grep"] = args.grep
    binaries = {arm: path for arm, path in (
        ("esuna", args.esuna), ("rtk", args.rtk), ("tokf", args.tokf)) if path}
    broad_arms = ["native", *binaries]
    if search_only:
        binaries[MULTI_FILE_REFERENCE] = search_only
    with tempfile.TemporaryDirectory(prefix="esuna-outcomes-") as directory:
        sandbox = Path(directory)
        (sandbox / "bin").mkdir()
        if not search_only:
            launcher(sandbox, "node", args.node)
        pins = {name: metadata(path, sandbox, args.timeout)
                for name, path in (tools | binaries).items()}
        arms = {
            "native": " | ".join(f"{name} sha256:{pin['sha256']}"
                                 for name, pin in pins.items() if name in tools and name != "grep"),
            "targeted": f"scoped native rg sha256:{pins['rg']['sha256']}",
        }
        for name in binaries:
            pin = pins[name]
            arms[name] = f"{pin['version']} sha256:{pin['sha256']}"
        if not search_only:
            arms["esuna"] += " ESUNA_JEST_ASSERTIONS=1"
        search_modes, search_references = {}, []
        if args.search_focus:
            search_references.extend((UNHINTED_SAMPLE, MULTI_FILE_REFERENCE, PIPE_SEARCH_REFERENCE))
            binaries[UNHINTED_SAMPLE] = binaries["esuna"]
            binaries[PIPE_SEARCH_REFERENCE] = binaries[MULTI_FILE_REFERENCE]
            arms[UNHINTED_SAMPLE] = arms["esuna"] + " ESUNA_SEARCH_RUNS=sample"
            arms[PIPE_SEARCH_REFERENCE] = (
                f"{arms[MULTI_FILE_REFERENCE]} --then | grep sha256:{pins['grep']['sha256']}"
            )
            arms[MULTI_FILE_REFERENCE] += " ESUNA_SEARCH_RUNS=sample"
            arms["esuna"] += " --focus"
            search_modes.update({UNHINTED_SAMPLE: "sample", MULTI_FILE_REFERENCE: "sample"})
        elif args.search_runs or args.search_sample or args.search_files:
            mode = "1" if args.search_runs else "sample"
            search_modes["esuna"] = mode
            binaries[SEARCH_RUNS_REFERENCE] = binaries["esuna"]
            arms[SEARCH_RUNS_REFERENCE] = arms["esuna"]
            search_references.append(SEARCH_RUNS_REFERENCE)
            if args.search_sample or args.search_files:
                binaries[REGULAR_SEARCH_REFERENCE] = binaries["esuna"]
                arms[REGULAR_SEARCH_REFERENCE] = arms["esuna"] + " ESUNA_SEARCH_RUNS=1 (search only)"
                search_modes[REGULAR_SEARCH_REFERENCE] = "1"
                search_references.append(REGULAR_SEARCH_REFERENCE)
            if args.search_files:
                arms[MULTI_FILE_REFERENCE] += " ESUNA_SEARCH_RUNS=sample (search only)"
                search_modes[MULTI_FILE_REFERENCE] = "sample"
                search_references.append(MULTI_FILE_REFERENCE)
            arms["esuna"] += f" ESUNA_SEARCH_RUNS={mode} (search only)"

        cache = "fresh-local-state"
        plan = {
            "schema": 1, "evidence": "scripted", "candidate": "esuna", "arms": arms,
            "runtime": {"host": f"local subprocesses on {platform.system()} {platform.machine()}",
                        "model": None, "effort": None,
                        "display_limit": f"{args.host_bytes}-byte simulated head/tail projection"},
            "caches": [cache], "blocks": args.blocks, "max_retries": 0, "seed": args.seed,
            "tasks": [{"id": task.id, "workflow": task.workflow, "kind": task.kind,
                       "arms": (broad_arms + (["targeted"] if task.key else [])
                                + (search_references if task.kind == "search" else []))}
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
                        search_mode=search_modes.get(arm),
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
    parser.add_argument("--jest-bin", type=executable)
    parser.add_argument("--rg", type=executable, default=shutil.which("rg"))
    parser.add_argument("--grep", type=executable, default=shutil.which("grep"))
    parser.add_argument("--node", type=executable, default=shutil.which("node"))
    parser.add_argument("--rtk", type=executable)
    parser.add_argument("--tokf", type=executable)
    search_modes = parser.add_mutually_exclusive_group()
    search_modes.add_argument(
        "--search-runs", action="store_true",
        help="enable ESUNA_SEARCH_RUNS=1 for Esuna search and add a same-binary default arm",
    )
    search_modes.add_argument(
        "--search-sample", action="store_true",
        help="add irregular fixtures and compare sampled, regular, and default Esuna search",
    )
    search_modes.add_argument(
        "--search-files", type=executable, metavar="BASELINE_ESUNA",
        help="run the multi-file search screen against a prior Esuna binary in sample mode",
    )
    search_modes.add_argument(
        "--search-focus", type=executable, metavar="BASELINE_ESUNA",
        help="compare explicit search focus with ordinary search and known-key controls",
    )
    parser.add_argument("--blocks", type=bounded_int(1, 30), default=2)
    parser.add_argument("--seed", type=bounded_int(0, 2**64 - 1), default=20261213)
    parser.add_argument("--host-bytes", type=bounded_int(100, 1048576), default=4096)
    parser.add_argument("--timeout", type=bounded_int(1, 120), default=15)
    args = parser.parse_args()
    if not args.rg:
        parser.error("rg must be installed or supplied as an explicit path")
    if args.search_focus and not args.grep:
        parser.error("grep must be installed or supplied as an explicit path for --search-focus")
    if not (args.search_files or args.search_focus) and (not args.jest_bin or not args.node):
        parser.error("supply --jest-bin and install Node or supply --node")
    try:
        collect(args)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

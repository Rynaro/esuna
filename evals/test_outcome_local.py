import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from outcome_eval import evaluate, load_json
from outcome_local import (
    RG_ARGV, build_fixtures, collect, combine_search_rows, jest_answer, named_search_rows, search_answer,
    visible_archive_receipt,
)
from task_bench import Run
from task_fixtures import OMISSION


FAILURE = (
    b"FAIL checks/cutoff.test.js (2.1 s)\n"
    b"  \xe2\x97\x8f keeps the gate open\n"
    b"    - Expected  - 2\n"
    b"    + Received  + 2\n"
    b'    -   "first": "north route",\n'
    b'    +   "first": "midtown route",\n'
    b'    -   "second": "open",\n'
    b'    +   "second": "closed",\n'
    b"      at Object.toEqual (checks/cutoff.test.js:4:20)\n"
)


class OutcomeAnswers(unittest.TestCase):
    def test_jest_associates_multiple_values_in_the_same_diff_and_frame(self):
        actual = jest_answer((b"", FAILURE))
        self.assertEqual(actual, [{
            "suite": "checks/cutoff.test.js",
            "test": "keeps the gate open",
            "expected": ["north route", "open"],
            "received": ["midtown route", "closed"],
            "location": "checks/cutoff.test.js:4:20",
        }])
        swapped = FAILURE.replace(b"north route", b"midtown route")
        self.assertNotEqual(jest_answer((b"", swapped)), actual)

    def test_jest_requires_same_fragment_title_and_suite_frame(self):
        for incomplete in (
            FAILURE.replace(b"      at", OMISSION + b"      at"),
            FAILURE.replace(b'    +   "second": "closed",\n', b""),
            FAILURE.replace(b"cutoff.test.js:4:20", b"unrelated.test.js:4:20"),
            FAILURE.replace(b'    +   "second": "closed",\n', b'  \xe2\x97\x8f unrelated\n'
                            b'    +   "second": "closed",\n'),
        ):
            with self.subTest(incomplete=incomplete):
                self.assertEqual(jest_answer((b"", incomplete)), [])
        self.assertEqual(jest_answer((b"", b"")), [])

    def test_numbered_jest_requires_a_public_suite_in_the_attempt_workspace(self):
        workspace = Path("/tmp/esuna-example/attempt")
        suite = "checks/cutoff.test.js"
        for base in (workspace, workspace.resolve()):
            with self.subTest(base=base):
                numbered = FAILURE.split(b"\n", 1)[1].replace(
                    b"  \xe2\x97\x8f", b"1."
                ).replace(suite.encode(), f"{base}/{suite}".encode())
                self.assertEqual(
                    jest_answer((numbered, b""), workspace, (suite,)),
                    jest_answer((FAILURE, b"")),
                )
                self.assertEqual(jest_answer((numbered, b""), workspace), [])
                wrong_root = numbered.replace(f"{base}/".encode(), f"{base}-other/".encode())
                self.assertEqual(jest_answer((wrong_root, b""), workspace, (suite,)), [])
                fragmented = numbered.replace(b"      at", OMISSION + b"      at")
                self.assertEqual(jest_answer((fragmented, b""), workspace, (suite,)), [])
                bullet = numbered.replace(b"1. ", b"  \xe2\x97\x8f ")
                self.assertEqual(jest_answer((bullet, b""), workspace, (suite,)), [])

    def test_search_accepts_only_named_file_and_exact_key(self):
        raw = (
            b"orders.log:6:ledger 0006 ORDER-48-extra unnecessary\n"
            b"orders.log:7:ledger 0007 ORDER-48 batch-lichen\n"
            b"elsewhere.log:8:ledger 0008 ORDER-48 batch-lake\n"
            b"orders.log:9:ledger 0009 OTHER-00 ORDER-48-extra\n"
        )
        answer = search_answer((raw, b""), "orders.log", "ORDER-48")
        self.assertEqual(answer, [{
            "path": "orders.log", "line": 7, "text": "ledger 0007 ORDER-48 batch-lichen",
        }])
        peer = b"7:ledger 0007 ORDER-48 batch-lichen\n"
        self.assertEqual(search_answer((peer, b""), "orders.log", "ORDER-48"), answer)
        self.assertEqual(search_answer((b"", b""), "orders.log", "ORDER-48"), [])

    def test_exported_tasks_and_separate_exact_answers(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "fixtures"
            tasks = build_fixtures(root)
            self.assertEqual(len({task.id for task, _ in tasks}), 4)
            for task, answer in tasks:
                for group in answer:
                    if task.kind == "search":
                        self.assertIn(task.key, task.prompt)
                        self.assertNotIn(group["text"], task.prompt)
                        lines = (root / task.id / group["path"]).read_text().splitlines()
                        self.assertEqual(lines[group["line"] - 1], group["text"])
                    else:
                        self.assertNotIn(group["test"], task.prompt)
                        source = (root / task.id / group["suite"]).read_text().splitlines()
                        _, row, column = group["location"].rsplit(":", 2)
                        self.assertTrue(source[int(row) - 1][int(column) - 1:].startswith("toEqual("))


class SearchRunsComparison(unittest.TestCase):
    def test_opt_in_matches_only_esuna_search_to_a_same_binary_reference(self):
        def execute(argv, env, cwd, timeout):
            stdout = b""
            if env.get("ESUNA_SEARCH_RUNS") == "1":
                matches = (cwd / argv[-1]).read_text().splitlines()
                stdout = "".join(f"{argv[-1]}:{line}:{body}\n"
                                 for line, body in enumerate(matches, 1)
                                 if " waiting " not in body).encode()
            return Run((stdout, b""), 1 if "jest" in argv else 0, 1, ())

        tools = dict(esuna="/pin/esuna", rtk="/pin/rtk", tokf="/pin/tokf", rg="/pin/rg",
                     node="/pin/node", jest_bin="/pin/jest")
        pin = dict(version="pinned version", sha256="a" * 64)

        def capture(root, search_runs):
            args = SimpleNamespace(out=root, blocks=1, seed=42, host_bytes=4096, timeout=15,
                                   search_runs=search_runs, search_sample=False,
                                   search_files=None, search_focus=None, search_batch=None, **tools)
            with (patch("outcome_local.launcher"),
                  patch("outcome_local.metadata", return_value=pin),
                  patch("outcome_local.run", side_effect=execute) as run,
                  patch("builtins.print")):
                collect(args)
            observations, _ = load_json(root / "observations.json")
            invocations = {(row["task"], row["arm"]): call.args
                           for row, call in zip(observations["attempts"], run.call_args_list)}
            return invocations

        with (tempfile.TemporaryDirectory() as directory,
              patch.dict(os.environ, {"ESUNA_SEARCH_RUNS": "1"})):
            old, new = (Path(directory) / mode for mode in ("old", "paired"))
            old_calls, calls = capture(old, False), capture(new, True)
            old_plan, _ = load_json(old / "plan.json")
            plan, plan_sha = load_json(new / "plan.json")
            oracle, oracle_sha = load_json(new / "oracle.json")
            ledger, _ = load_json(new / "records.json")
            self.assertEqual((old / "oracle.json").read_bytes(), (new / "oracle.json").read_bytes())
            self.assertEqual((old / "tasks.json").read_bytes(), (new / "tasks.json").read_bytes())

        reference = "esuna-default"
        self.assertNotIn(reference, old_plan["arms"])
        self.assertEqual(plan["arms"][reference], old_plan["arms"]["esuna"])
        self.assertEqual(plan["arms"]["esuna"],
                         plan["arms"][reference] + " ESUNA_SEARCH_RUNS=1 (search only)")
        self.assertEqual(plan["candidate"], "esuna")
        self.assertTrue(all("ESUNA_SEARCH_RUNS" not in env for _, env, _, _ in old_calls.values()))

        for before, task in zip(old_plan["tasks"], plan["tasks"]):
            self.assertEqual(task["id"], before["id"])
            is_search = task["kind"] == "search"
            self.assertEqual(task["arms"], before["arms"] + ([reference] if is_search else []))
            for arm in task["arms"]:
                argv, env, _, _ = calls[(task["id"], arm)]
                self.assertEqual(env.get("ESUNA_SEARCH_RUNS"),
                                 "1" if is_search and arm == "esuna" else None)
                previous_arm = "esuna" if arm == reference else arm
                self.assertEqual(argv, old_calls[(task["id"], previous_arm)][0])
            if is_search:
                self.assertEqual(calls[(task["id"], reference)][0], calls[(task["id"], "esuna")][0])

        report = evaluate(plan, oracle, ledger, plan_sha256=plan_sha, oracle_sha256=oracle_sha)
        self.assertTrue(report["complete"])
        comparison, = (item for item in report["comparisons"] if item["reference"] == reference)
        self.assertEqual(comparison["workflow"], "known-key-search")
        self.assertEqual(comparison["points"]["success_delta"], 1.0)
        self.assertEqual(comparison["decision"], "inconclusive")


class SearchSampleComparison(unittest.TestCase):
    def test_sample_adds_same_binary_controls_and_keeps_keys_out_of_broad_search(self):
        pin = dict(version="pinned version", sha256="a" * 64)
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "sample"
            args = SimpleNamespace(out=out, blocks=1, seed=42, host_bytes=4096, timeout=15,
                                   search_runs=False, search_sample=True, search_files=None,
                                   search_focus=None, search_batch=None,
                                   esuna="/pin/esuna",
                                   rtk="/pin/rtk", tokf="/pin/tokf", rg="/pin/rg", node="/pin/node",
                                   jest_bin="/pin/jest")
            with (patch.dict(os.environ, {"ESUNA_SEARCH_RUNS": "untrusted"}),
                  patch("outcome_local.launcher"),
                  patch("outcome_local.metadata", return_value=pin),
                  patch("outcome_local.run", return_value=Run((b"", b""), 0, 1, ())) as run,
                  patch("builtins.print")):
                collect(args)
            plan, _ = load_json(out / "plan.json")
            tasks, _ = load_json(out / "tasks.json")
            oracle, _ = load_json(out / "oracle.json")
            observations, _ = load_json(out / "observations.json")
            historical = build_fixtures(Path(directory) / "historical")

            self.assertEqual(len(tasks), 8)
            workflows = {task["id"]: task["workflow"] for task in plan["tasks"]}
            self.assertEqual([workflows[item["id"]] for item in tasks[4:]],
                             ["irregular-search"] * 3 + ["opaque-id-search"])
            self.assertEqual(set(workflows.values()),
                             {"jest-diagnosis", "known-key-search", "irregular-search",
                              "opaque-id-search"})
            for task, answer in historical:
                self.assertEqual(workflows[task.id], task.workflow)
                self.assertEqual(oracle["answers"][task.id], answer)
            keys = {}
            for item in tasks:
                if item["kind"] != "search":
                    continue
                key = item["scoped_native_control"][-2]
                keys[item["id"]] = key
                group, = oracle["answers"][item["id"]]
                source = out / item["fixture"] / group["path"]
                lines = source.read_text(encoding="utf-8").splitlines()
                self.assertEqual(sum(key in line.split() for line in lines), 1)
                self.assertEqual(lines[group["line"] - 1], group["text"])
                visible = f"{group['path']}:{group['line']}:{group['text']}\n".encode()
                self.assertEqual(search_answer((visible, b""), group["path"], key), [group])

        pin_prefix = plan["arms"]["esuna-default"]
        self.assertEqual(plan["arms"]["esuna"], pin_prefix + " ESUNA_SEARCH_RUNS=sample (search only)")
        self.assertEqual(plan["arms"]["esuna-runs"], pin_prefix + " ESUNA_SEARCH_RUNS=1 (search only)")
        seen = {}
        for slot, recorded in zip(observations["attempts"], run.call_args_list):
            task, arm = slot["task"], slot["arm"]
            argv, env, _, _ = recorded.args
            mode = {"esuna": "sample", "esuna-runs": "1"}.get(arm) if task in keys else None
            self.assertEqual(env.get("ESUNA_SEARCH_RUNS"), mode)
            seen[task, arm] = argv
            if task in keys and arm != "targeted":
                self.assertTrue(all(keys[task] not in arg for arg in argv), argv)
        for task in keys:
            self.assertEqual(seen[task, "esuna"], seen[task, "esuna-runs"])
            self.assertEqual(seen[task, "esuna"], seen[task, "esuna-default"])
            self.assertIn(keys[task], seen[task, "targeted"])
        for task in (item for item in plan["tasks"] if item["kind"] == "jest"):
            self.assertNotIn("esuna-runs", task["arms"])
            self.assertNotIn("esuna-default", task["arms"])

    def test_search_modes_are_mutually_exclusive(self):
        runner = Path(__file__).with_name("outcome_local.py")
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "out"
            for pair in (("--search-runs", "--search-sample"),
                         ("--search-runs", "--search-files", sys.executable),
                         ("--search-sample", "--search-files", sys.executable),
                         ("--search-files", sys.executable, "--search-focus", sys.executable),
                         ("--search-focus", sys.executable, "--search-batch", sys.executable)):
                with self.subTest(pair=pair):
                    result = subprocess.run(
                        [sys.executable, "-B", str(runner), "--esuna", sys.executable,
                         "--jest-bin", sys.executable, "--out", str(out), *pair],
                        capture_output=True, text=True, check=False,
                    )
                    self.assertEqual(result.returncode, 2)
                    self.assertIn("not allowed with argument", result.stderr)
                    self.assertFalse(out.exists())


class MultiFileSearchComparison(unittest.TestCase):
    def test_extracts_only_unambiguous_named_rows(self):
        shown = (
            b"route:west.log:7:freight seal=held\n"
            b"./logs/early.log:3:freight scanned\n"
            b"8:freight seal=held\n"
            b"/wrong/route:west.log:8:freight seal=held\n"
            b"route:west.log.bak:8:freight seal=held\n"
            b"logs/early.log:0:freight scanned\n"
        )
        self.assertEqual(list(named_search_rows((shown, b""), ("route:west.log", "logs/early.log"))),
                         [{"path": "route:west.log", "line": 7, "text": "freight seal=held"},
                          {"path": "logs/early.log", "line": 3, "text": "freight scanned"}])
        ambiguous = b"route:24:west.log:7:freight seal=held\n"
        self.assertEqual(list(named_search_rows((ambiguous, b""), ("route", "route:24:west.log"))),
                         [])

    def test_matched_modes_use_all_public_paths_and_separate_the_oracle(self):
        args = SimpleNamespace(blocks=1, seed=42, host_bytes=4096, timeout=15,
                               search_runs=False, search_sample=False,
                               search_files="/pin/baseline", search_focus=None, search_batch=None,
                               esuna="/pin/esuna", rg="/pin/rg",
                               rtk="/pin/rtk", tokf="/pin/tokf")
        expected_modes = {"esuna": "sample", "esuna-baseline": "sample", "esuna-runs": "1"}

        def pin(binary, cwd, timeout):
            return {"version": binary, "sha256": "a" * 64 if binary == args.esuna else "b" * 64}

        def execute(argv, env, cwd, timeout):
            pattern, *paths = argv[argv.index("--fixed-strings") + 1:]
            shown = [f"{path}:{index}:{text}\n".encode()
                     for path in paths
                     for index, text in enumerate((cwd / path).read_text().splitlines(), 1)
                     if pattern in text]
            return Run((b"".join(shown), b""), 0, 1, ())

        with tempfile.TemporaryDirectory() as directory:
            args.out = Path(directory) / "matched"
            with (patch.dict(os.environ, {"ESUNA_SEARCH_RUNS": "untrusted"}),
                  patch("outcome_local.launcher"),
                  patch("outcome_local.metadata", side_effect=pin),
                  patch("outcome_local.run", side_effect=execute) as run,
                  patch("builtins.print")):
                collect(args)
            plan, plan_sha = load_json(args.out / "plan.json")
            tasks, _ = load_json(args.out / "tasks.json")
            oracle, oracle_sha = load_json(args.out / "oracle.json")
            ledger, _ = load_json(args.out / "records.json")
            observations, _ = load_json(args.out / "observations.json")
            copies = Path(directory) / "recreated"
            build_fixtures(copies, search_files=True)

            self.assertEqual(set(observations["tool_pins"]), {"rg", "rtk", "tokf",
                                                             "esuna", "esuna-baseline"})
            self.assertIn("sha256:" + "a" * 64, plan["arms"]["esuna"])
            self.assertIn("sha256:" + "b" * 64, plan["arms"]["esuna-baseline"])
            self.assertEqual(len(tasks), 5)
            public = {task["id"]: task for task in tasks}

            for task in tasks:
                paths = task["first_command"][7:]
                key = task["scoped_native_control"][6]
                self.assertEqual(task["scoped_native_control"][7:], paths)
                target, = oracle["answers"][task["id"]]
                self.assertNotIn(target["path"], task["prompt"])
                self.assertNotIn(target["text"], task["prompt"])
                self.assertIn(target["path"], paths)
                self.assertGreaterEqual(len(paths), 2)
                for path in paths:
                    self.assertEqual((copies / task["id"] / path).read_bytes(),
                                     (args.out / task["fixture"] / path).read_bytes())
                self.assertEqual(sum(key in line.split()
                                     for path in paths
                                     for line in (copies / task["id"] / path).read_text().splitlines()),
                                 1)

            for slot, called in zip(observations["attempts"], run.call_args_list):
                task, arm = public[slot["task"]], slot["arm"]
                argv, env, _, _ = called.args
                self.assertEqual(env.get("ESUNA_SEARCH_RUNS"), expected_modes.get(arm))
                command = task["scoped_native_control" if arm == "targeted" else "first_command"]
                self.assertEqual(list(argv[-len(command):]), command)
                if arm == "targeted":
                    target, = oracle["answers"][task["id"]]
                    self.assertEqual(slot["visible_files"], [target["path"]])
                else:
                    self.assertNotIn(task["scoped_native_control"][6], argv)
                    self.assertTrue(slot["visible_files"])
                if arm in ("esuna", "esuna-runs", "esuna-default"):
                    self.assertEqual(argv[0], args.esuna)
                elif arm == "esuna-baseline":
                    self.assertEqual(argv[0], args.search_files)

        report = evaluate(plan, oracle, ledger, plan_sha256=plan_sha, oracle_sha256=oracle_sha)
        self.assertTrue(report["complete"])
        for arm in report["arms"]:
            if arm["arm"] == "targeted":
                self.assertEqual(arm["solves"], arm["recorded_slots"])


class FocusSearchComparison(unittest.TestCase):
    def test_focus_passes_explicit_key_and_grades_exact_broad_scope(self):
        args = SimpleNamespace(
            blocks=1, seed=42, host_bytes=131072, timeout=15,
            search_runs=False, search_sample=False, search_files=None, search_focus="/pin/baseline",
            search_batch=None,
            esuna="/pin/esuna", rg="/pin/rg", grep="/pin/grep", rtk="/pin/rtk", tokf="/pin/tokf",
        )

        def execute(argv, env, cwd, timeout):
            mode = argv[1] if argv[0] in (args.esuna, args.search_focus) else None
            term, *paths = argv[argv.index("--fixed-strings") + 1:]
            key = argv[2] if mode == "--focus" else None
            if mode == "--then":
                key = shlex.split(argv[2])[-1]
            shown = [
                f"{path}:{number}:{text}\n".encode()
                for path in paths
                for number, text in enumerate((cwd / path).read_text().splitlines(), 1)
                if term in text and (not key or key in text or mode == "--focus" and number == 1)
            ]
            if mode == "--focus":
                archive = cwd / "recall" / "synthetic.raw.gz"
                archive.parent.mkdir()
                archive.touch()
                shown.append(f"raw: {archive} bytes=400000 lines=1320 exit=0\n".encode())
            return Run((b"".join(shown), b""), 0, 1, ())

        with tempfile.TemporaryDirectory() as directory:
            args.out = Path(directory) / "focus"
            pins = {"version": "synthetic", "sha256": "a" * 64}
            with (patch.dict(os.environ, {"ESUNA_SEARCH_RUNS": "untrusted"}),
                  patch("outcome_local.launcher"),
                  patch("outcome_local.metadata", return_value=pins),
                  patch("outcome_local.run", side_effect=execute) as run,
                  patch("builtins.print")):
                collect(args)
            plan, plan_sha = load_json(args.out / "plan.json")
            tasks, _ = load_json(args.out / "tasks.json")
            oracle, oracle_sha = load_json(args.out / "oracle.json")
            ledger, _ = load_json(args.out / "records.json")
            observations, _ = load_json(args.out / "observations.json")
            public = {task["id"]: task for task in tasks}
            self.assertEqual(len(tasks), 4)
            self.assertEqual(set(observations["tool_pins"]),
                             {"rg", "grep", "esuna", "esuna-baseline", "rtk", "tokf"})
            self.assertEqual(len(observations["attempts"]), 32)
            expected_modes = {"esuna-sample": "sample", "esuna-baseline": "sample"}
            calls = zip(observations["attempts"], run.call_args_list)
            for observed, called in calls:
                argv, env, _, _ = called.args
                task = public[observed["task"]]
                arm = observed["arm"]
                scope = task["first_command"]
                term, *paths = scope[len(RG_ARGV):]
                key, *literal_paths = task["scoped_native_control"][len(RG_ARGV):]
                self.assertEqual(paths, literal_paths)
                self.assertIn(term, task["prompt"])
                self.assertIn(key, task["prompt"])
                self.assertNotIn(key, scope)
                for group in oracle["answers"][task["id"]]:
                    self.assertNotIn(group["path"], task["prompt"])
                self.assertEqual(env.get("ESUNA_SEARCH_RUNS"), expected_modes.get(arm))
                self.assertNotIn("ESUNA_JEST_ASSERTIONS", env)
                command = task["scoped_native_control"] if arm == "targeted" else scope
                self.assertEqual(observed["command"], command)
                self.assertEqual(list(argv[-len(command):]), command)
                if arm == "esuna":
                    self.assertEqual(argv[0], args.esuna)
                    self.assertEqual(observed["wrapper_args"], ["--focus", key, "--"])
                    self.assertTrue(observed["visible_archive_receipt"])
                    self.assertGreater(observed["visible_context_rows"], 0)
                elif arm == "esuna-then":
                    self.assertEqual(argv[0], args.search_focus)
                    self.assertEqual(shlex.split(observed["wrapper_args"][1]),
                                     ["grep", "-F", "-e", key])
                    self.assertFalse(observed["visible_archive_receipt"])
                    self.assertEqual(observed["visible_context_rows"], 0)
                else:
                    self.assertNotIn("wrapper_args", observed)
                    self.assertNotIn(key, argv[:-(len(command))])
                if arm in ("esuna", "esuna-then"):
                    self.assertEqual(list(argv[1:4]), observed["wrapper_args"])

        report = evaluate(plan, oracle, ledger, plan_sha256=plan_sha, oracle_sha256=oracle_sha)
        self.assertTrue(report["complete"])
        solves = {(arm["workflow"], arm["arm"]): arm["solves"] for arm in report["arms"]}
        self.assertEqual(len(oracle["answers"]["focus-duplicate"]), 2)
        for task in public:
            self.assertEqual(solves[task, "esuna"], 1)
            self.assertEqual(solves[task, "esuna-then"], 1)
            self.assertEqual(solves[task, "targeted"], int(task != "focus-scope"))

    def test_visible_receipt_requires_an_archive_in_this_attempt(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory) / "attempt"
            recall = workspace / "recall"
            recall.mkdir(parents=True)
            inside = recall / "synthetic.raw.gz"
            outside = workspace.parent / "other.raw.gz"
            outside.touch()
            for path in (inside, outside):
                receipt = f"raw: {path} bytes=10000 lines=400 exit=0\n".encode()
                self.assertFalse(visible_archive_receipt((receipt, b""), workspace))
            inside.touch()
            receipt = f"raw: {inside} bytes=10000 lines=400 exit=0\n".encode()
            self.assertTrue(visible_archive_receipt((receipt, b""), workspace))


class BatchSearchComparison(unittest.TestCase):
    def test_repeated_displays_preserve_each_displays_maximum_row_count(self):
        shared = {"path": "events.log", "line": 17, "text": "handoff id=252"}
        other = {"path": "events.log", "line": 18, "text": "handoff id=253"}
        conflict = dict(shared, text="handoff id=254")
        one_each = [shared, other]
        duplicate = [shared, shared]

        self.assertEqual(combine_search_rows([one_each, [shared]]), one_each)
        self.assertEqual(combine_search_rows([one_each, duplicate]), [shared, other, shared])
        self.assertEqual(combine_search_rows([duplicate, one_each]), [shared, shared, other])
        self.assertEqual(combine_search_rows([[shared], [conflict]]), [shared, conflict])

    def test_batch_controls_use_public_literals_and_count_individual_calls(self):
        args = SimpleNamespace(
            blocks=1, seed=42, host_bytes=4096, timeout=15,
            search_runs=False, search_sample=False, search_files=None, search_focus=None,
            search_batch="/pin/baseline", esuna="/pin/esuna", rg="/pin/rg", grep="/pin/grep",
            rtk=None, tokf=None,
        )

        def execute(argv, env, cwd, timeout):
            offset = argv.index("--fixed-strings") + 1
            if argv[offset] == "-e":
                boundary = argv.index("--", offset)
                keys = argv[offset + 1:boundary:2]
                term, paths = "", argv[boundary + 1:]
            else:
                term, *paths = argv[offset:]
                keys = ()
                if argv[0] in (args.esuna, args.search_batch):
                    if argv[1] == "--focus":
                        keys = argv[2:argv.index("--"):2]
                    elif argv[1] == "--then":
                        keys = shlex.split(argv[2])[-1].splitlines()
            rows = [
                f"{path}:{number}:{line}\n".encode()
                for path in paths
                for number, line in enumerate((cwd / path).read_text().splitlines(), 1)
                if term in line and (not keys or any(key in line for key in keys))
            ]
            return Run((b"".join(rows), b""), 0, 2, ())

        with tempfile.TemporaryDirectory() as directory:
            args.out = Path(directory) / "batch"
            pin = {"version": "synthetic", "sha256": "a" * 64}
            with (patch("outcome_local.launcher"),
                  patch("outcome_local.metadata", return_value=pin),
                  patch("outcome_local.run", side_effect=execute),
                  patch("builtins.print")):
                collect(args)
            plan, plan_sha = load_json(args.out / "plan.json")
            oracle, oracle_sha = load_json(args.out / "oracle.json")
            ledger, _ = load_json(args.out / "records.json")
            observations, _ = load_json(args.out / "observations.json")
            tasks, _ = load_json(args.out / "tasks.json")

        public = {task["id"]: task for task in tasks}
        self.assertEqual(len(public), 4)
        self.assertEqual(len(oracle["answers"]["batch-overlap"]), 2)
        for observed, record in zip(observations["attempts"], ledger["records"]):
            task = public[observed["task"]]
            literals = task["focus_literals"]
            arm = observed["arm"]
            distinct = list(dict.fromkeys(literals))
            calls = observed["calls"]
            expected_count = len(distinct) if arm == "esuna-repeated" else 1
            self.assertEqual(len(calls), expected_count)
            self.assertEqual(observed["command_calls"], expected_count)
            self.assertEqual(observed["broad_search_calls"],
                             0 if arm == "targeted" else expected_count)
            self.assertEqual(record["attempts"][0]["tool_calls"], expected_count)
            self.assertEqual(record["attempts"][0]["elapsed_ms"], expected_count * 2)
            self.assertEqual(observed["projected_bytes"], sum(c["projected_bytes"] for c in calls))
            self.assertTrue(all(c["projected_bytes"] <= args.host_bytes for c in calls))
            self.assertEqual(observed["command"], task["scoped_native_control"] if arm == "targeted"
                             else task["first_command"])
            for key in literals:
                self.assertIn(key, task["prompt"])
                self.assertNotIn(key, task["first_command"])
            if arm == "esuna":
                self.assertEqual(calls[0]["wrapper_args"][1:-1:2], literals)
            elif arm == "esuna-repeated":
                self.assertEqual([c["wrapper_args"][1] for c in calls], distinct)
            elif arm == "esuna-then":
                self.assertEqual(shlex.split(calls[0]["wrapper_args"][1])[-1].splitlines(), literals)
            else:
                self.assertNotIn("wrapper_args", calls[0])
        report = evaluate(plan, oracle, ledger, plan_sha256=plan_sha, oracle_sha256=oracle_sha)
        solves = {(arm["workflow"], arm["arm"]): arm["solves"] for arm in report["arms"]}
        for task in tasks:
            for arm in ("esuna", "esuna-repeated", "esuna-then"):
                self.assertEqual(solves[task["id"], arm], 1)
            self.assertEqual(solves[task["id"], "targeted"], int(task["id"] != "batch-scope"))


if __name__ == "__main__":
    unittest.main()

import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from outcome_eval import evaluate, load_json
from outcome_local import build_fixtures, collect, jest_answer, search_answer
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
                                   search_runs=search_runs, **tools)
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


if __name__ == "__main__":
    unittest.main()

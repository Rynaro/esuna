import tempfile
import unittest
from pathlib import Path

from outcome_local import build_fixtures, jest_answer, search_answer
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


if __name__ == "__main__":
    unittest.main()

import hashlib
import sys
import tempfile
import unittest
from pathlib import Path

from task_bench import attach_native_sizes, expansion, project, run, visible_time
from task_fixtures import Evidence, OMISSION, exact
from task_metrics import bootstrap, difference, matched_rows


class ProjectionTests(unittest.TestCase):
    def test_projection_keeps_only_complete_lines_and_honors_cap(self):
        stdout = b"first\n" + b"removed-a\n" * 20
        stderr = b"removed-b\n" * 20 + b"last\n"
        projected = project((stdout, stderr), 54)
        self.assertLessEqual(sum(map(len, projected)), 54)
        self.assertEqual(projected, (b"first" + OMISSION + b"last\n", b""))
        self.assertEqual(project((b"one\n", b"two\n"), 8), (b"one\n", b"two\n"))
        self.assertEqual(project((stdout, stderr), 2), (b"", b""))

    def test_evidence_stays_in_test_scope(self):
        correct = "  ● delivery\n- Monday\n+ Tuesday\nsrc/test.js:8:22\n".encode()
        evidence = Evidence(("- Monday", r"\+ Tuesday", r"src/test.js:8:22"),
                            "delivery")
        self.assertTrue(evidence.visible_in((correct, b"")))
        self.assertFalse(evidence.visible_in((
            "  ● delivery\n- Monday\n  ● another test\n+ Tuesday\nsrc/test.js:8:22\n".encode(),
            b"",
        )))
        self.assertFalse(evidence.visible_in((
            "  ● delivery\n- Monday".encode() + OMISSION + b"+ Tuesday\nsrc/test.js:8:22\n",
            b"",
        )))

    def test_evidence_timestamp_precedes_process_completion(self):
        with tempfile.TemporaryDirectory() as directory:
            argv = (sys.executable, "-c",
                    "import sys, time; print('early', file=sys.stderr, flush=True); "
                    "time.sleep(0.2); sys.exit(7)")
            result = run(argv, {}, Path(directory), 3)
        self.assertEqual(result.status, 7)
        first_seen = visible_time(result, (exact("early"),), 100)
        self.assertIsNotNone(first_seen)
        self.assertGreater(result.wall_ms - first_seen, 100)


class MatchedTests(unittest.TestCase):
    def row(self, arm, passed, wall=100, calls=None, visible=20):
        return {
            "task": "controlled", "family": "read", "block": 0, "arm": arm,
            "scripted_pass": passed, "wall_ms": wall, "projected_bytes": visible,
            "initial_statuses_match": True, "expected_evidence": 1,
            "after_recovery_evidence": 1 if passed else 0,
            "calls": calls or [{"first_evidence_ms": None, "projected_bytes": visible}],
        }

    def test_counts_failed_attempt_time_and_requires_matched_identity(self):
        native = self.row("native", True)
        candidate = self.row("candidate", True, 50)
        second_native = {**native, "block": 1}
        second_candidate = {**candidate, "block": 1, "scripted_pass": False, "wall_ms": 200}
        matched = matched_rows([native, candidate, second_native, second_candidate], "native",
                               "candidate")
        self.assertEqual(difference(matched), (-0.5, 2.5))
        self.assertIsNone(bootstrap([matched], 1))
        self.assertEqual(matched_rows([native, second_candidate], "native", "candidate"), [])
        with self.assertRaises(ValueError):
            matched_rows([native, native], "native", "candidate")

    def test_reuse_must_match_prior_and_current_native_digest(self):
        digest = hashlib.sha256(b"prior").hexdigest()
        raw = {"stdout_sha256": digest, "stdout_bytes": 5, "stderr_bytes": 0,
               "previous_evidence_available": False}
        native = self.row("native", True, calls=[raw, raw])
        reuse = {"previous_evidence_available": True, "expected_evidence": 1,
                 "status_matches": True, "after_recovery_evidence": 0,
                 "repeat_reference": digest[:8]}
        candidate = self.row("candidate", False, calls=[raw, reuse])
        attach_native_sizes([native, candidate])
        self.assertTrue(candidate["scripted_pass"])
        reuse["repeat_reference"] = "deadbeef"
        candidate["after_recovery_evidence"] = 0
        attach_native_sizes([native, candidate])
        self.assertFalse(candidate["scripted_pass"])

    def test_expansion_uses_task_denominator_and_failed_pairs_are_ineligible(self):
        native = self.row("native", True, visible=80)
        candidate = self.row("candidate", True, visible=20)
        score = expansion([native, candidate])[0]
        self.assertEqual(score["calls_per_100_native_fixture_tasks"], 100)
        self.assertEqual(score["projected_score"], 6000)
        candidate["calls"][0]["recovery"] = {"projected_bytes": 50}
        self.assertEqual(expansion([native, candidate])[0]["projected_score"], 1000)
        candidate["scripted_pass"] = False
        self.assertIsNone(expansion([native, candidate])[0]["projected_score"])


if __name__ == "__main__":
    unittest.main()

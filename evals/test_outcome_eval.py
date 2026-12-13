"""Acceptance tests for paired offline outcomes and decision boundaries."""

import hashlib
import itertools
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from outcome_eval import adverse_cluster_upper, arm_order, evaluate


GOOD_JEST = [
    {"suite": "paths.test.js", "test": "one", "expected": ["a"], "received": ["b"],
     "location": "paths.test.js:10:4"},
    {"suite": "paths.test.js", "test": "two", "expected": ["c"], "received": ["d"],
     "location": "paths.test.js:20:4"},
]
GOOD_SEARCH = [{"path": "records.txt", "line": 3, "text": "id=9 zone=west"}]
SOURCE = "1" * 64
SOURCES = itertools.count()


def encoded(value):
    return json.dumps(value, sort_keys=True).encode()


def digest(value):
    return hashlib.sha256(encoded(value)).hexdigest()


def attempt(answer, *, elapsed=100, charge=None, status="completed", host=False):
    result = {
        "status": status, "answer": answer, "elapsed_ms": elapsed, "tool_calls": 2,
        "model_turns": 3 if host else None, "cost_usd_micros": charge,
    }
    if host:
        source = hashlib.sha256(str(next(SOURCES)).encode()).hexdigest()
        result.update(source_sha256=source,
                      usage={"uncached_input": 250, "cache_read": 40,
                             "cache_write": 10, "output": 20})
    return result


def dataset(*, tasks=1, blocks=1, evidence="scripted", caches=("cold",)):
    host = evidence == "host"
    plan = {
        "schema": 1, "evidence": evidence, "candidate": "esuna", "seed": 27,
        "arms": {"native": "native-v1", "esuna": "esuna-v1", "peer": "peer-v1"},
        "runtime": {"host": "runner-v1", "model": "model-v1" if host else None,
                    "effort": "medium" if host else None, "display_limit": "4096 bytes"},
        "caches": list(caches), "blocks": blocks, "max_retries": 1,
        "tasks": [{"id": f"case-{i}", "workflow": "jest-diagnosis", "kind": "jest",
                   "arms": ["native", "esuna"]} for i in range(tasks)],
    }
    answers = {}
    for i, task in enumerate(plan["tasks"]):
        if i:
            # Vary literal facts and locations across the test task clusters.
            key = [dict(group, expected=[f"planned {i * (group_index + 1)}"],
                        received=[f"observed {i * (group_index + 3)}"],
                        location=f"paths.test.js:{i * 21 + group_index + 1}:4")
                   for group_index, group in enumerate(GOOD_JEST)]
        else:
            key = GOOD_JEST
        answers[task["id"]] = key
        if host:
            task["fixture_sha256"] = digest(key)
    oracle = {"schema": 1, "answers": answers}
    if host:
        plan["confirmatory"] = {
            "min_tasks": 20, "min_blocks": 5, "oracle_sha256": digest(oracle),
            "spend_cap_usd_micros": 20_000_000,
        }
    records = {
        "schema": 1, "plan_sha256": digest(plan), "oracle_sha256": digest(oracle),
        "records": [],
    }
    if host:
        records["protected_checks"] = {"passed": True, "sha256": SOURCE}
    for task, cache, block in itertools.product(plan["tasks"], caches, range(blocks)):
        for order, arm in enumerate(arm_order(plan, task["id"], cache, block)):
            records["records"].append({
                "task": task["id"], "cache": cache, "block": block,
                "arm": arm, "order": order,
                "attempts": [attempt(answers[task["id"]], host=host,
                                     charge=900 if host else None)],
            })
    return plan, oracle, records


def run(plan, oracle, records):
    return evaluate(plan, oracle, records, plan_sha256=digest(plan),
                    oracle_sha256=digest(oracle))


def arm(report, name, cache="cold", workflow="jest-diagnosis"):
    return next(row for row in report["arms"]
                if (row["arm"], row["cache"], row["workflow"]) == (name, cache, workflow))


class OutcomeTests(unittest.TestCase):
    def test_exact_jest_groups_and_order_independence(self):
        plan, oracle, records = dataset()
        rows = {row["arm"]: row for row in records["records"]}
        swapped = [dict(GOOD_JEST[0], expected=["c"]), dict(GOOD_JEST[1], expected=["a"])]
        rows["esuna"]["attempts"] = [attempt(list(reversed(GOOD_JEST)))]
        rows["native"]["attempts"] = [attempt(swapped)]
        report = run(plan, oracle, records)
        self.assertEqual(arm(report, "esuna")["solves"], 1)
        self.assertEqual(arm(report, "native")["solves"], 0)
        self.assertEqual({slot["arm"]: slot["solved"] for slot in report["slots"]},
                         {"esuna": True, "native": False})
        for invalid in ([GOOD_JEST[0]], [GOOD_JEST[0], GOOD_JEST[0]],
                        [dict(GOOD_JEST[0], location="paths.test.js:20:4"), GOOD_JEST[1]],
                        [dict(GOOD_JEST[0], received=["'b'"]), GOOD_JEST[1]]):
            rows["native"]["attempts"] = [attempt(invalid)]
            self.assertEqual(arm(run(plan, oracle, records), "native")["solves"], 0)

    def test_search_checks_exact_line_number_and_record(self):
        plan, oracle, records = dataset()
        plan["tasks"][0].update(kind="search", workflow="known-key-search")
        oracle["answers"]["case-0"] = GOOD_SEARCH
        records.update(plan_sha256=digest(plan), oracle_sha256=digest(oracle))
        for row in records["records"]:
            answer = GOOD_SEARCH if row["arm"] == "native" else [dict(GOOD_SEARCH[0], line=4)]
            row["attempts"] = [attempt(answer)]
        report = run(plan, oracle, records)
        self.assertEqual(arm(report, "native", workflow="known-key-search")["solves"], 1)
        self.assertEqual(arm(report, "esuna", workflow="known-key-search")["solves"], 0)

    def test_failed_retry_accounting_and_cache_separation(self):
        plan, oracle, records = dataset(evidence="host", caches=("cold", "warm"))
        row = next(row for row in records["records"] if row["arm"] == "esuna"
                   and row["cache"] == "cold")
        row["attempts"] = [attempt(None, elapsed=31, charge=200, status="timeout", host=True),
                           attempt(GOOD_JEST, elapsed=100, charge=900, host=True)]
        report = run(plan, oracle, records)
        cold = arm(report, "esuna")
        self.assertEqual(cold["solves"], 1)
        self.assertEqual(cold["attempts"], 2)
        self.assertEqual(cold["retries"], 1)
        self.assertEqual(cold["cost_usd_micros_per_solve"], 1100)
        self.assertEqual(cold["elapsed_ms_per_solve"], 131)
        self.assertEqual(cold["tool_calls"], 4)
        self.assertEqual(cold["model_turns"], 6)
        self.assertEqual(cold["usage"]["uncached_input"], 500)
        self.assertEqual(arm(report, "esuna", "warm")["attempts"], 1)
        self.assertIn("insufficient_tasks", report["comparisons"][0]["reasons"])
        row["attempts"][0]["cost_usd_micros"] = None
        self.assertIsNone(arm(run(plan, oracle, records), "esuna")["cost_usd_micros"])
        row["attempts"] = [attempt(None, status="aborted", charge=100, host=True)]
        aborted = arm(run(plan, oracle, records), "esuna")
        self.assertEqual(aborted["solves"], 0)
        self.assertIsNone(aborted["cost_usd_micros_per_solve"])
        self.assertEqual(aborted["cost_usd_micros"], 100)

    def test_missing_duplicate_and_wrong_order(self):
        plan, oracle, records = dataset()
        removed = records["records"].pop()
        report = run(plan, oracle, records)
        self.assertFalse(report["complete"])
        self.assertEqual(len(report["missing"]), 1)
        self.assertIn("missing_slots", report["comparisons"][0]["reasons"])
        records["records"].extend([removed, removed])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            run(plan, oracle, records)
        records["records"].pop()
        removed["order"] = 2
        with self.assertRaisesRegex(ValueError, "order"):
            run(plan, oracle, records)

    def test_invalid_provenance_and_retries_are_rejected(self):
        plan, oracle, records = dataset()
        records["oracle_sha256"] = "a" * 64
        with self.assertRaisesRegex(ValueError, "oracle"):
            run(plan, oracle, records)
        records["oracle_sha256"] = digest(oracle)
        row = records["records"][0]
        row["attempts"] *= 2
        with self.assertRaisesRegex(ValueError, "after a verified solve"):
            run(plan, oracle, records)
        row["attempts"] = [attempt(GOOD_JEST, charge=5)]
        with self.assertRaisesRegex(ValueError, "scripted"):
            run(plan, oracle, records)
        row["attempts"] = [attempt(GOOD_JEST, elapsed=float("nan"))]
        with self.assertRaisesRegex(ValueError, "elapsed_ms"):
            run(plan, oracle, records)

    def test_host_gate_requires_correctness_and_adequate_independent_tasks(self):
        plan, oracle, records = dataset(tasks=74, blocks=5, evidence="host")
        rows = [row for row in records["records"] if row["arm"] == "esuna"]
        for row in rows:
            row["attempts"] = [attempt(oracle["answers"][row["task"]],
                                       elapsed=85, charge=900, host=True)]
        comparison = run(plan, oracle, records)["comparisons"][0]
        self.assertEqual(comparison["quality"], "passed")
        self.assertEqual(comparison["decision"], "advantage_in_sample")
        changed = rows[0]["attempts"][0]
        changed["model_turns"] = None
        comparison = run(plan, oracle, records)["comparisons"][0]
        self.assertEqual(comparison["quality"], "passed")
        self.assertEqual(comparison["decision"], "inconclusive")
        self.assertIn("telemetry_missing", comparison["reasons"])
        changed["model_turns"] = 3
        changed["usage"]["cache_write"] = None
        self.assertIn("telemetry_missing",
                      run(plan, oracle, records)["comparisons"][0]["reasons"])
        changed["usage"]["cache_write"] = 0
        records["protected_checks"]["passed"] = False
        self.assertEqual(run(plan, oracle, records)["comparisons"][0]["quality"], "failed")
        records["protected_checks"]["passed"] = True
        for row in rows[:75]:
            row["attempts"] = [attempt([], elapsed=20, charge=18, host=True)]
        comparison = run(plan, oracle, records)["comparisons"][0]
        self.assertEqual(comparison["quality"], "failed")
        self.assertNotEqual(comparison["decision"], "advantage_in_sample")

    def test_one_mildly_adverse_cluster_does_not_remove_quality_guard(self):
        plan, oracle, records = dataset(evidence="host", tasks=20, blocks=5)
        for row in records["records"]:
            if row["arm"] == "esuna":
                answer = oracle["answers"][row["task"]]
                if row["task"] == "case-0" and row["block"] == 0:
                    answer = []
                row["attempts"] = [attempt(answer, elapsed=70, charge=650, host=True)]
        comparison = run(plan, oracle, records)["comparisons"][0]
        self.assertAlmostEqual(comparison["points"]["success_delta"], -0.01)
        self.assertLess(comparison["confidence_95"]["success_delta"][0], -0.05)
        self.assertEqual(comparison["quality"], "inconclusive")
        self.assertEqual(comparison["decision"], "inconclusive")

    def test_exact_binomial_bound_includes_sparse_and_large_samples(self):
        self.assertAlmostEqual(adverse_cluster_upper(0, 74), 1 - 0.025 ** (1 / 74))
        self.assertEqual(adverse_cluster_upper(20, 20), 1.0)
        bound = adverse_cluster_upper(1, 20)
        tail = sum(math.comb(20, k) * bound**k * (1 - bound)**(20 - k) for k in (0, 1))
        self.assertAlmostEqual(tail, 0.025)
        self.assertTrue(0.5 < adverse_cluster_upper(5_000, 10_000) < 0.52)

    def test_duplicate_trace_and_known_spend_over_cap_with_unknown_charge(self):
        plan, oracle, records = dataset(evidence="host")
        left, right = (row["attempts"][0] for row in records["records"])
        previous = right["source_sha256"]
        right["source_sha256"] = left["source_sha256"]
        with self.assertRaisesRegex(ValueError, "duplicate host attempt source"):
            run(plan, oracle, records)
        right["source_sha256"] = previous
        left["cost_usd_micros"] = 20_000_001
        right["cost_usd_micros"] = None
        report = run(plan, oracle, records)
        self.assertEqual(report["spend_status"], "exceeded")
        self.assertIsNone(report["observed_spend_usd_micros"])
        self.assertIn("spend_cap_exceeded", report["comparisons"][0]["reasons"])

    def test_duplicate_fixtures_cannot_be_counted_as_separate_host_tasks(self):
        plan, oracle, records = dataset(evidence="host", tasks=2)
        self.assertTrue(run(plan, oracle, records)["complete"])
        first, second = plan["tasks"]
        self.assertNotEqual(first["id"], second["id"])
        del second["fixture_sha256"]
        records["plan_sha256"] = digest(plan)
        with self.assertRaisesRegex(ValueError, "needs a valid fixture_sha256"):
            run(plan, oracle, records)
        second["fixture_sha256"] = first["fixture_sha256"]
        records["plan_sha256"] = digest(plan)
        with self.assertRaisesRegex(ValueError, "duplicate host task fixture"):
            run(plan, oracle, records)

    def test_scripted_and_synthetic_stay_non_promotional(self):
        for evidence in ("scripted", "synthetic"):
            plan, oracle, records = dataset(evidence=evidence, tasks=20, blocks=5)
            comparison = run(plan, oracle, records)["comparisons"][0]
            self.assertEqual(comparison["decision"], "inconclusive")
            self.assertIn("non_host_evidence", comparison["reasons"])

    def test_cli_checks_raw_file_digest_and_output(self):
        plan, oracle, records = dataset()
        cli = Path(__file__).with_name("outcome_eval.py")
        with tempfile.TemporaryDirectory() as temp:
            paths = [Path(temp) / name for name in ("plan", "oracle", "records", "out")]
            for path, payload in zip(paths, (plan, oracle, records)):
                path.write_bytes(encoded(payload))
            argv = [sys.executable, "-B", str(cli), *map(str, paths[:3]), "--output", str(paths[3])]
            result = subprocess.run(argv, capture_output=True, check=True)
            self.assertEqual(result.stdout, b"")
            self.assertTrue(json.loads(paths[3].read_text())["complete"])
            paths[0].write_bytes(encoded(plan) + b"\n")
            failed = subprocess.run(argv, capture_output=True, check=False)
            self.assertEqual(failed.returncode, 2)
            self.assertIn(b"plan", failed.stderr)


if __name__ == "__main__":
    unittest.main()

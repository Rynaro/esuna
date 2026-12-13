import unittest

from task_bench import Run
from v1_bench import (CASES, FIELDS, check_page, counted, encoded, fixture, measure,
                      native_visible, raw_visible)


class V1BenchTests(unittest.TestCase):
    def test_fixtures_preserve_typed_values_and_repeats(self):
        for case in CASES:
            with self.subTest(case=case):
                example = fixture(case, 3)
                self.assertEqual(example, fixture(case, 3))
                if case in ("json", "jsonl"):
                    self.assertGreater(example.rows[0]["fields"][FIELDS[2]], 2 ** 64)
                    self.assertTrue(any(row["fields"].get(FIELDS[1], 1) is None
                                        for row in example.rows))
                    self.assertTrue(any(FIELDS[1] not in row["fields"] for row in example.rows))
                else:
                    self.assertGreater(example.total, len(example.rows))
                    self.assertEqual(sum(row["count"] for row in example.rows), example.total)
                sparse = fixture(case, 0)
                self.assertLess(len(sparse.source), 4000)
                self.assertGreater(len(sparse.rows), 0)
                self.assertEqual(fixture(case, 4).rows, [])

    def test_raw_coverage_requires_exact_repeat_count(self):
        example = fixture("ruff", 3)
        result = Run((example.source, b""), 0, 1.0, ())
        full = measure(*raw_visible(result, "ruff", example, len(example.source)), example)
        bounded = measure(*raw_visible(result, "ruff", example, 4000), example)
        self.assertTrue(full["complete"])
        self.assertLess(bounded["exact_rows"], bounded["visible_rows"])
        self.assertFalse(bounded["complete"])

    def test_all_positive_controls_fit_and_expose_the_expected_raw_evidence(self):
        for case in CASES:
            with self.subTest(case=case):
                example = fixture(case, 0)
                response = Run((example.source, b""), 0, 1.0, ())
                visible = measure(*raw_visible(response, case, example, 4000), example)
                self.assertTrue(visible["complete"])
                self.assertEqual(visible["exact_rows"], len(example.rows))

    def test_python_control_scores_only_complete_visible_lines(self):
        example = fixture("cargo", 2)
        status = encoded({"build_success": example.build_success})
        stdout = b"\n".join([status, *map(encoded, example.rows)]) + b"\n"
        result = Run((stdout, b""), 0, 1.0, ())
        self.assertEqual(native_visible(result, example, len(stdout)), (example.rows, True))
        bounded, visible = native_visible(result, example, 1000)
        self.assertTrue(visible)
        self.assertGreater(len(bounded), 0)
        self.assertLess(len(bounded), len(example.rows))

    def test_page_checker_rejects_reordered_records_wrong_count_and_status(self):
        example = fixture("json", 1)
        page = {"schema": "esuna.records.v1", "total": example.total, "matched": len(example.rows),
                "offset": 0, "returned": 2, "omitted": len(example.rows) - 2, "next_offset": 2,
                "rows": example.rows[:2]}

        def response(value, status=3):
            return Run((encoded(value) + b"\n", b""), status, 1.0, ())

        self.assertEqual(check_page(response(page), example, "json", 0, 4000),
                         (example.rows[:2], 2, None))
        for wrong in [response(dict(page, rows=page["rows"][::-1])),
                      response(dict(page, matched=True)), response(page, 0)]:
            with self.assertRaises(ValueError):
                check_page(wrong, example, "json", 0, 4000)

    def test_counted_rows_group_by_location_and_prioritize_errors(self):
        warning = {"severity": "warning", "path": "src/main.rs", "line": 4}
        error = dict(warning, severity="error")
        moved = dict(error, line=5)
        self.assertEqual(counted([warning, error, moved, error]),
                         [dict(error, count=2), dict(moved, count=1), dict(warning, count=1)])


if __name__ == "__main__":
    unittest.main()

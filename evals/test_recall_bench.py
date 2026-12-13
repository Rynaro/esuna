import unittest

from recall_bench import CROWDED, check_call, make_case, normalized_rows, summarize
from task_bench import Run, sha256


def captured(stdout, stderr=b"", status=0, error=""):
    return Run((stdout, stderr), status, 1.2, (), error)


class RecallBenchTests(unittest.TestCase):
    def test_fixture_digest_and_archive_endings(self):
        data, keys, compressed = make_case("overlap", 2092411)
        self.assertEqual(sha256(data), "6f7f18d74bd73e6191df6530a3e44a4cc9bb8a54887f4881e1742a7e1fd20929")
        self.assertIn(b"\r\n", data)
        self.assertFalse(data.endswith(b"\n"))
        self.assertEqual(keys[0], keys[-1])
        self.assertFalse(compressed)

    def test_unbounded_projection_and_bounded_selection_measure_different_outputs(self):
        common = b"run=8d93ab71 " + b"x" * 51
        rare = [key.encode() + b"\r\n" for key in CROWDED[1:]]
        rows = [common + str(i).encode() + b"\n" for i in range(7)]
        ordered = [*rows[:4], *rare, *rows[4:]]
        all_rows = captured(b"".join(ordered))
        shown, report = check_call("regex", all_rows, ordered, CROWDED, 200)
        self.assertTrue(report["command_checks_pass"])
        self.assertFalse(report["raw_within_cap"])
        self.assertEqual(set(shown), {rows[0].rstrip(), rows[-1].rstrip()})
        self.assertTrue(report["stdout_exact_subsequence"])
        self.assertLessEqual(report["projected_bytes"], 200)

        selected = captured(b"".join([rows[0], *rare]), status=3)
        shown, report = check_call("batch", selected, ordered, CROWDED, 200)
        self.assertEqual(list(shown), normalized_rows(selected.streams[0]))
        self.assertTrue(report["command_checks_pass"])
        self.assertTrue(report["raw_within_cap"])
        self.assertTrue(report["stdout_exact_subsequence"])

    def test_strict_controls_check_complete_raw_or_normalized_output(self):
        rows = [b"job=8\r\n", b"job=8 another"]
        line_ending_changed = captured(b"job=8\r\njob=8 another\n")
        _, native = check_call("native-rg", line_ending_changed, rows, ("job=8",), 4000)
        _, regex = check_call("regex", line_ending_changed, rows, ("job=8",), 4000)
        self.assertTrue(native["command_checks_pass"])
        self.assertFalse(native["stdout_exact_subsequence"])
        self.assertFalse(regex["command_checks_pass"])
        for result in (captured(rows[0]), captured(b"".join(reversed(rows))),
                       captured(b"".join(rows), b"failed\n"), captured(b"", error="timeout")):
            _, invalid = check_call("regex", result, rows, ("job=8",), 4000)
            self.assertFalse(invalid["command_checks_pass"])

    def test_bounded_checks_enforce_term_scope_and_exit(self):
        rows = [b"job=8\n", b"job=9\n"]
        for result in (captured(b"job=9\n"), captured(b"job=8\n", status=3),
                       captured(b"job=8\n", b"unexpected\n"), captured(b"", status=1)):
            _, invalid = check_call("repeat", result, rows, ("job=8",), 4000)
            self.assertFalse(invalid["command_checks_pass"])
        _, no_hit = check_call("batch", captured(b"", status=1), rows, ("missing",), 4000)
        self.assertTrue(no_hit["command_checks_pass"])
        self.assertTrue(no_hit["raw_within_cap"])

    def test_no_present_keys_is_not_a_coverage_success(self):
        absent = {
            "exact_row_set": True, "covered_keys": [], "all_present_keys_covered": None,
            "whole_row_hits": 0, "command_checks_pass": True, "invocations": 1,
            "visible_bytes": 0, "wall_ms": 1.0,
        }
        counts = summarize([{"arms": {"batch": absent}}])["batch"]
        self.assertEqual(counts["exact"], 1)
        self.assertEqual(counts["present_key_trials"], 0)
        self.assertEqual(counts["all_present_keys_covered"], 0)
        self.assertEqual(counts["key_instances_covered"], 0)

    def test_bounded_omission_delivers_a_whole_row_if_one_fits(self):
        oversized = b"job=8 " + b"x" * 225 + b"\n"
        fits = b"job=8 done\n"
        for arm in ("batch", "repeat"):
            status_only = captured(b"", status=3)
            _, empty = check_call(arm, status_only, [oversized, fits], ("job=8",), 160)
            _, valid = check_call(arm, captured(fits, status=3), [oversized, fits], ("job=8",), 160)
            _, all_oversized = check_call(arm, status_only, [oversized], ("job=8",), 160)
            self.assertFalse(empty["command_checks_pass"])
            self.assertTrue(valid["command_checks_pass"])
            self.assertTrue(all_oversized["command_checks_pass"])

    def test_omission_hint_refers_to_first_omitted_physical_row(self):
        oversized = b"job=8 " + b"x" * 225 + b"\n"
        fits = b"job=8 done\n"
        rows = [b"noise\n", oversized, fits, oversized]
        short = b"esuna: matching lines omitted\n"
        long = b"esuna: matching lines omitted. Use --lines 2:2 to read the first omitted archive line.\n"
        for hint, valid in ((short, True), (long, True), (short + b"trailing", False),
                            (long.replace(b"2:2", b"4:4"), False),
                            (long.replace(b"2:2", b"1:1"), False)):
            with self.subTest(hint=hint):
                _, report = check_call("batch", captured(fits, hint, 3), rows, ("job=8",), 160)
                self.assertEqual(report["command_checks_pass"], valid)


if __name__ == "__main__":
    unittest.main()

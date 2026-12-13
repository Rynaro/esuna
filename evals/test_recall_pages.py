import unittest
from pathlib import Path
from unittest.mock import patch

from recall_pages import page_recovery, visible_output, window_recovery
from task_bench import Run


def result(stdout, stderr=b"", status=0):
    return Run((stdout, stderr), status, 1.0, ())


class RecallPagesTests(unittest.TestCase):
    def pages(self, expected, *responses, cap=4000):
        with patch("recall_pages.run", side_effect=responses) as run:
            calls, output, valid = page_recovery(
                "candidate", Path("archive"), ("key=A", "key=B"), {}, Path("."), cap, 10,
                expected,
            )
        return calls, bytes(output), valid, [call.args[0] for call in run.call_args_list]

    def test_pages_preserve_multiplicity_order_and_exact_cap(self):
        row = b"key=A\r\n"
        final = b"key=B"
        cursor = b"--cursor abc.def\n"
        cap = len(row) + len(cursor)
        calls, output, valid, invocations = self.pages(
            [row, row, final], result(row, cursor, 3), result(row + final), cap=cap,
        )
        self.assertTrue(valid)
        self.assertEqual(output, row + row + final)
        self.assertEqual(calls[0]["projected_bytes"], cap)
        self.assertEqual(calls[0]["continuation_bytes"], len(cursor))
        self.assertEqual(invocations[0][-1:], ["--page"])
        self.assertEqual(invocations[1][-2:], ["--cursor", "abc.def"])
        self.assertEqual(invocations[0][3:-1], invocations[1][3:-2])

    def test_pages_reject_invalid_progress(self):
        row = b"key=A\n"
        cursor = b"--cursor abc.def\n"
        for responses in (
            [result(b"", cursor, 3)],
            [result(row, cursor, 3), result(row, cursor, 3)],
            [result(b"", b"--max-bytes 68\n", 3)],
            [result(row, cursor, 3), result(b"", status=1)],
            [result(row, cursor, 3), result(row)],
            [result(row, cursor, 3), result(row + row, b"", 1)],
        ):
            with self.subTest(responses=responses):
                self.assertFalse(self.pages([row] * 3, *responses)[2])
        self.assertFalse(self.pages([row] * 3, result(row, cursor, 3),
                                    cap=len(row) + len(cursor) - 1)[2])

    def test_compact_cursor_leaves_room_for_two_maximum_width_rows(self):
        row = b"x" * 108 + b"\n"
        token = b"A" * 28
        cursor = b"--cursor " + token + b"\n"
        calls, output, valid, invocations = self.pages(
            [row] * 3, result(row * 2, cursor, 3), result(row), cap=256,
        )
        self.assertTrue(valid)
        self.assertEqual(output, row * 3)
        self.assertEqual(calls[0]["projected_bytes"], 256)
        self.assertEqual(calls[0]["continuation_bytes"], 38)
        self.assertEqual(invocations[1][-2:], ["--cursor", token.decode("ascii")])

    def test_pages_reject_mid_line_boundaries(self):
        self.assertFalse(self.pages([b"key=A\n", b"key=B"], result(b"key=", b"--cursor tok\n", 3),
                                    result(b"A\nkey=B"))[2])
        self.assertTrue(self.pages([], result(b"", status=1))[2])

    def test_projection_does_not_create_blank_record_with_empty_head(self):
        tail = b"key=B\r\n"
        output = visible_output((b"x" * 100 + b"\n" + tail, b""), 80)
        self.assertEqual(output, tail)

    def test_fixed_width_uses_public_row_bound_and_short_window_stop(self):
        row = b"x" * 108 + b"\n"
        with patch("recall_pages.run", side_effect=[result(row * 36), result(row)]) as run:
            calls, output, valid = window_recovery(
                "baseline", Path("archive"), "key", {}, Path("."), 4000, 10,
                {"bash": "bash", "sed": "sed"},
            )
        self.assertTrue(valid)
        self.assertEqual(output, row * 37)
        self.assertEqual([call.args[0][-1] for call in run.call_args_list], ["1,36p", "37,72p"])
        self.assertEqual([call["projected_bytes"] for call in calls], [3924, 109])


if __name__ == "__main__":
    unittest.main()

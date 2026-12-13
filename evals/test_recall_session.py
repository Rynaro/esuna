from contextlib import closing
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest

from recall_session import CASES, LIMIT, check_history, fixture, identity, resident, summarize, verify
from task_bench import Run, sha256


CURSOR = b"--cursor " + b"A" * 28 + b"\n"


class RecallSessionTests(unittest.TestCase):
    def drive(self, source, cap, timeout=5):
        with tempfile.TemporaryDirectory() as work:
            return resident([sys.executable, "-B", "-c", source], Path(work),
                            {"PATH": os.defpath, "HOME": work}, cap, timeout)

    def test_fixture_matches_the_frozen_large_archive(self):
        _, rows, hits = CASES[1]
        archive, oracle = fixture(rows, hits)
        self.assertEqual(len(archive), 5_681_632)
        self.assertEqual(len(oracle), 50_308)
        self.assertEqual(len(oracle.splitlines()), 275)
        self.assertEqual(sha256(archive),
                         "4e8f9d596f8b41ebb017abfb46564319c09ee8d2b5ff9159045804cca9d8d1d2")
        self.assertEqual(sha256(oracle),
                         "40dbec5a8f0422e30b3ef2dd0ef2474328395b3bdc171ff29ea59bdf46bc92da")

    def test_drains_both_pipes_and_sends_one_lf_per_cursor(self):
        # The first response exceeds typical pipe capacity. Its cursor takes
        # multiple writes to distinguish full lines from partial reads.
        rows = b"first\r\n" * 16_384
        final = b"final line without newline"
        calls = self.drive(f"""
import sys
sys.stdout.buffer.write(b'first\\r\\n' * 16_384)
sys.stdout.buffer.flush()
sys.stderr.buffer.write({CURSOR[:17]!r})
sys.stderr.buffer.flush()
sys.stderr.buffer.write({CURSOR[17:]!r})
sys.stderr.buffer.flush()
assert sys.stdin.buffer.read(1) == b'\\n'
sys.stdout.buffer.write({final!r})
""", len(rows) + len(CURSOR))
        self.assertEqual(identity(calls), [(3, rows, CURSOR), (0, final, b"")])
        verify(calls, rows + final, len(rows) + len(CURSOR))
        report = summarize([(calls, 210)], len(rows) + len(CURSOR), resident_process=True)
        self.assertEqual(report["host_processes_per_trial"], [1])
        self.assertEqual(report["responses_per_trial"], [2])
        self.assertEqual([call["inferred_status"] for call in report["trials"][0]], [True, False])

    def test_silent_child_times_out(self):
        with self.assertRaises(TimeoutError):
            self.drive("import sys\nsys.stdin.buffer.read()", LIMIT, timeout=0.05)

    def test_excess_combined_output_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "exceeded"):
            self.drive("""
import sys
sys.stdout.buffer.write(b'a' * 256)
sys.stdout.buffer.flush()
sys.stderr.buffer.write(b'\\n')
""", 256)

    def test_oracle_checks_whole_line_boundaries_and_final_status(self):
        row = b"first\r\n"
        last = b"tail"
        for first, final in (
            (Run((b"first", CURSOR), 3, 1, ()), Run((b"\r\n" + last, b""), 0, 1, ())),
            (Run((row, CURSOR), 3, 1, ()), Run((last, b""), 1, 1, ())),
            (Run((row, CURSOR), 3, 1, ()), Run((b"fake", b""), 0, 1, ())),
        ):
            with self.subTest(final=final), self.assertRaises(ValueError):
                verify([first, final], row + last, LIMIT)

    def test_history_checks_checkpointed_wal_without_sidecars(self):
        calls = [Run((b"first\n", CURSOR), 3, 1, ()), Run((b"last", b""), 0, 1, ())]
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            path = root / "esuna.db"
            with self.assertRaises(sqlite3.OperationalError):
                check_history(root, "abcd", calls)
            self.assertFalse(path.exists())
            with closing(sqlite3.connect(path)) as db:
                self.assertEqual(db.execute("PRAGMA journal_mode=WAL").fetchone(), ("wal",))
                db.execute("CREATE TABLE recalls(recall_hash TEXT, via TEXT)")
                db.executemany("INSERT INTO recalls VALUES (?, ?)", [("abcd", "lines")] * 2)
                db.commit()
                self.assertEqual(db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone(), (0, 0, 0))
            for suffix in ("-wal", "-shm"):
                path.with_name(path.name + suffix).unlink(missing_ok=True)
            check_history(root, "abcd", calls)
            with self.assertRaisesRegex(ValueError, "did not record each delivered page"):
                check_history(root, "abcd", calls[:-1])


if __name__ == "__main__":
    unittest.main()

"""Exercise native and hook-selected pipelines while the FIFO writer stays open."""

import errno
import json
import os
import select
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path


ESUNA = Path(sys.argv.pop(1)).resolve()
DEADLINE_SECONDS = 5


def esuna(args, cwd, env, payload=None):
    return subprocess.run(
        [ESUNA, *args],
        input=payload,
        capture_output=True,
        cwd=cwd,
        env=env,
        timeout=DEADLINE_SECONDS,
    )


def claude_command(command, cwd, env):
    hook_payload = json.dumps({
        "tool_name": "Bash", "tool_input": {"command": command},
    }).encode()
    result = esuna(["hook", "claude"], cwd, env, hook_payload)
    if result.returncode != 0 or result.stderr:
        raise AssertionError(f"Claude hook failed: {result}")
    if not result.stdout:
        return command
    return json.loads(result.stdout)["hookSpecificOutput"]["updatedInput"]["command"]


def run_while_writer_open(test, command, cwd, env, payload, expected):
    fifo = cwd / "event-feed"
    os.mkfifo(fifo)
    with subprocess.Popen(
        ["/bin/sh", "-c", command],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=cwd,
        env=env,
        start_new_session=True,
    ) as child:
        writer = None
        try:
            deadline = time.monotonic() + DEADLINE_SECONDS
            while writer is None:
                try:
                    writer = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
                except OSError as error:
                    if error.errno != errno.ENXIO or time.monotonic() >= deadline:
                        raise
                    test.assertIsNone(child.poll(), "pipeline exited before opening the FIFO")
                    time.sleep(0.01)

            os.write(writer, payload)
            first = b""
            deadline = time.monotonic() + DEADLINE_SECONDS
            while len(first) < len(expected):
                remaining = max(0, deadline - time.monotonic())
                ready, _, _ = select.select([child.stdout], [], [], remaining)
                test.assertTrue(ready, f"{command!r} withheld stdout while the writer was open")
                part = os.read(child.stdout.fileno(), len(expected) - len(first))
                test.assertTrue(part, f"{command!r} closed stdout before delivering its result")
                first += part
            test.assertEqual(first, expected)

            # Receiving the expected output acknowledges the first write. Keep
            # the writer open and pace further writes so producers can see EPIPE.
            deadline = time.monotonic() + DEADLINE_SECONDS
            while child.poll() is None:
                test.assertLess(time.monotonic(), deadline, f"{command!r} waited for FIFO EOF")
                try:
                    os.write(writer, payload)
                except (BrokenPipeError, BlockingIOError):
                    pass
                try:
                    child.wait(timeout=0.01)
                except subprocess.TimeoutExpired:
                    pass
            rest, stderr = child.communicate(timeout=DEADLINE_SECONDS)
            test.assertEqual((child.returncode, first + rest, stderr), (0, expected, b""))
        except BaseException:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait(timeout=DEADLINE_SECONDS)
            raise
        finally:
            if writer is not None:
                os.close(writer)


class EarlyPipeline(unittest.TestCase):
    def test_native_and_claude_preserve_early_output_and_exit(self):
        cases = [
            ("cat event-feed | head -n 1", b"match\n", b"match\n"),
            ("cat event-feed | head -c 1", b"\x00\xff\n", b"\x00"),
            ("grep --line-buffered match event-feed | grep -m 1 match", b"match\n", b"match\n"),
        ]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = {key: value for key, value in os.environ.items() if not key.startswith("ESUNA_")}
            env.update({
                "HOME": str(root),
                "XDG_CONFIG_HOME": str(root / "config"),
                "XDG_DATA_HOME": str(root / "data"),
                "CLAUDE_CONFIG_DIR": str(root / "claude"),
                "LC_ALL": "C",
                "PATH": f"{ESUNA.parent}{os.pathsep}{os.defpath}",
            })
            finite = "git diff | tail -50"
            expected_rewrite = "esuna --then 'tail -50' git diff"
            control = esuna(["rewrite", "--", finite], root, env)
            self.assertEqual(
                (control.returncode, control.stdout.strip()), (3, expected_rewrite.encode()),
            )
            self.assertEqual(claude_command(finite, root, env), expected_rewrite)
            for index, (command, payload, expected) in enumerate(cases):
                for branch in ("native", "claude"):
                    with self.subTest(command=command, branch=branch):
                        cwd = root / f"{index}-{branch}"
                        cwd.mkdir()
                        effective = (
                            claude_command(command, cwd, env) if branch == "claude" else command
                        )
                        run_while_writer_open(self, effective, cwd, env, payload, expected)
                with self.subTest(command=command, branch="rewrite"):
                    direct = esuna(["rewrite", "--", command], root, env)
                    self.assertEqual((direct.returncode, direct.stdout, direct.stderr), (1, b"", b""))


if __name__ == "__main__":
    unittest.main()

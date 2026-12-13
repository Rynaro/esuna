"""Deterministic fixtures and evidence checks for the executable task benchmark."""

import json
import re
import shlex
import sys
from dataclasses import dataclass
from pathlib import Path

ANSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
OMISSION = b"\n[... simulated host omitted bytes ...]\n"
TEST_TITLE = re.compile(r"^\s*(?:●\s+|\d+\.\s+)(.+)$")


@dataclass(frozen=True)
class Evidence:
    lines: tuple
    title: str = ""

    def visible_in(self, streams):
        for stream in streams:
            for fragment in ANSI.sub(b"", stream).split(OMISSION):
                lines = fragment.decode("utf-8", errors="replace").splitlines()
                sections = [lines] if not self.title else self.sections(lines)
                for section in sections:
                    remaining = iter(section)
                    if all(any(re.fullmatch(pattern, line) for line in remaining)
                           for pattern in self.lines):
                        return True
        return False

    def sections(self, lines):
        current = None
        for line in lines:
            title = TEST_TITLE.match(line)
            if title or re.match(r"^\s*FAIL\s+\S", line):
                if current is not None:
                    yield current
                current = None
                if title and title[1].replace(" › ", " ").strip() == self.title:
                    current = []
            elif current is not None:
                current.append(line)
        if current is not None:
            yield current


@dataclass(frozen=True)
class Call:
    argv: tuple
    evidence: tuple
    status: int = 0
    session: str = "original"
    edit: tuple = ()


@dataclass(frozen=True)
class Task:
    name: str
    family: str
    calls: tuple
    recovery_pattern: str = ""
    scoped_argv: tuple = ()
    ephemeral: bool = False


def exact(line):
    return Evidence((re.escape(line),))


def shim(root, name, script, *args):
    launcher(root, name, sys.executable, "-c", script, *args)


def launcher(root, name, *argv):
    path = root / "bin" / name
    path.write_text("#!/bin/sh\nexec " + shlex.join(argv) + ' "$@"\n', encoding="utf-8")
    path.chmod(0o700)


def jest_fixture(root, number, jest_bin=None):
    blocks, evidence, paths = [], [], []
    for area, description in (("shipping", "retains delivery window"),
                              ("billing", "retains payment schedule")):
        name = f"src/{area}.test.js"
        expected = f"{area} planned {number}"
        received = f"{area} observed {number * 7}"
        key = "schedule"
        rows = [f'    "setting {index:02}": "unchanged value",' for index in range(20)]
        changed_at = 8 + number % 5
        if jest_bin:
            before = {f"setting {i:02}": "unchanged value" for i in range(48)}
            key = "setting 24"
            before[key] = expected
            after = {**before, key: received}
            (root / "src").mkdir(exist_ok=True)
            # One edit surrounded by exact unchanged rows in the expanded Jest diff.
            (root / name).write_text(
                f"const expected = {json.dumps(before)};\n"
                f"const received = {json.dumps(after)};\n"
                f"test({json.dumps(f'{area} {description}')}, "
                "() => { expect(received).toEqual(expected); });\n",
                encoding="utf-8",
            )
            title = f"{area} {description}"
            line = 3
            paths.append(name)
        else:
            title = f"{area} › {description}"
            line = 17 + changed_at
            blocks += [
                f"FAIL {name}", f"  ● {title}", "",
                "    expect(received).toEqual(expected) // deep equality", "",
                "- Expected  - 1", "+ Received  + 1", "", "  Object {",
                *rows[:changed_at], f'-   "schedule": "{expected}",',
                f'+   "schedule": "{received}",', *rows[changed_at:], "  }", "",
                f"      at Object.toEqual ({name}:{line}:21)", "",
            ]
        evidence.append(Evidence((
            rf'\s*-\s*"{key}": "' + re.escape(expected) + r'",?\s*',
            rf'\s*\+\s*"{key}": "' + re.escape(received) + r'",?\s*',
            rf".*{re.escape(name)}:{line}:\d+\)?\s*",
        ), title.replace(" › ", " ")))
    args = ("jest", "--runInBand", "--no-color", "--no-cache", "--expand")
    if jest_bin:
        launcher(root, "jest", str(jest_bin))
        args += ("--config", '{"testEnvironment":"node"}', "--runTestsByPath", *paths)
    else:
        blocks += ["File                           | % Stmts | % Lines |"]
        blocks += [f" src/module{row:02}.js                  |     100 |     100 |"
                   for row in range(36)]
        blocks += ["Test Suites: 2 failed, 2 total", "Tests:       2 failed, 2 total",
                   "Snapshots:   0 total", "Ran all test suites."]
        (root / "jest.log").write_text("\n".join(blocks) + "\n", encoding="utf-8")
        shim(root, "jest",
             "import sys; from pathlib import Path\n"
             "sys.stderr.buffer.write(Path('jest.log').read_bytes()); sys.exit(1)")
    pattern = rf'^\s*● |^\s*\d+\.\s|^\s*FAIL |^\s*[-+]\s*"{key}"|^\s+at '
    return Task("jest-real" if jest_bin else "jest-fixture", "jest",
                (Call(args, tuple(evidence), 1),), recovery_pattern=pattern)


def search_fixture(root, number, rg, ephemeral):
    count, position = 3000, 1400 + number % 180
    selector = "released_timetable" if ephemeral else f"reference{number}"
    record = f"auditrecord {position:04} {selector} slot-{number * 13}"
    lines = [f"auditrecord {i:04} pending review " + "abcdefghij" * 5
             for i in range(1, count + 1)]
    lines[position - 1] = record
    (root / "events.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    if ephemeral:
        # The producer removes its own input after the read. Each matched arm
        # gets an identical fresh copy, and recovery may only use prior output.
        shim(root, "rg", "import pathlib, subprocess, sys\n"
             "child = subprocess.run(sys.argv[1:]); pathlib.Path('events.log').unlink()\n"
             "sys.exit(child.returncode)", rg)
    common = ("rg", "--color=never", "--no-heading", "-n", "--fixed-strings")
    # Output presentations differ on line-number prefixes. The required
    # evidence is the exact entire record, still associated with its key.
    evidence = Evidence((rf".*{re.escape(record)}",))
    broad = (*common, "auditrecord", "events.log")
    scoped = () if ephemeral else (*common, selector, "events.log")
    return Task("search-ephemeral" if ephemeral else "search-known", "search",
                (Call(broad, (evidence,)),), re.escape(selector), scoped, ephemeral)


def read_fixture(root, number):
    record = f"release-window = SLOT-{number}"
    lines = [f"Record {i:04} says the normal schedule is unchanged"
             for i in range(2400)]
    lines[1199] = record
    (root / "schedule.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return Task("large-read", "read",
                (Call(("cat", "schedule.txt"), (exact(record),)),),
                "^release-window = ")


def repeat_fixture(root, number):
    keep = f"test chooses_window_{number} ... FAILED"
    changed = f"test chooses_window_{number + 1} ... FAILED"
    script = "import sys; from pathlib import Path\n" \
             "print(Path('result').read_text())\n" \
             "for i in range(80): print(f'test ordinary_{i} ... ok')\n" \
             "for i in range(6): print(f'error: repeated test diagnostic in module {i}')\n" \
             "print('test result: FAILED. 80 passed; 1 failed'); sys.exit(101)"
    (root / "esuna.toml").write_text('[collapse]\nmode = "marker"\n', encoding="utf-8")
    shim(root, "cargo", script)
    command = ("cargo", "test")
    return Task("repeat-edit", "repeat", (
        Call(command, (exact(keep),), 101, edit=("result", keep)),
        Call(command, (exact(keep),), 101),
        Call(command, (exact(keep),), 101, "fresh"),
        Call(command, (exact(changed),), 101, "fresh", edit=("result", changed)),
    ))


def slow_fixture(root, number, success):
    record = (
        f"warning: source window {number} at src/window.rs:91:7"
        if success else f"error: source window {number} rejected at src/window.rs:91:7"
    )
    # The diagnostic is observable well before completion in a native pipe.
    # Delay is deliberate and identical for every arm.
    script = "import sys, time\n" \
             "print('starting buffered build', flush=True); time.sleep(0.03)\n" \
             "print(sys.argv[1], file=sys.stderr, flush=True); time.sleep(0.30)\n" \
             "for i in range(120): print(f'test ordinary_{i} ... ok')\n" \
             "print(sys.argv[2]); sys.exit(int(sys.argv[3]))"
    status, verdict = (0, "ok") if success else (101, "FAILED")
    failures = 0 if success else 1
    shim(root, "cargo", script, record,
         f"test result: {verdict}. 120 passed; {failures} failed", str(status))
    return Task("slow-success" if success else "slow-build", "slow",
                (Call(("cargo", "test"), (exact(record),), status),))


def make_task(name, root, number, rg, jest_bin=None):
    (root / "bin").mkdir()
    if name == "terse":
        record = f"release staged-{number}"
        (root / "result.txt").write_text(record + "\n", encoding="utf-8")
        return Task(name, "terse", (Call(("cat", "result.txt"), (exact(record),)),))
    if name.startswith("jest-"):
        return jest_fixture(root, number, jest_bin if name == "jest-real" else None)
    if name.startswith("search-"):
        return search_fixture(root, number, rg, name == "search-ephemeral")
    if name == "large-read":
        return read_fixture(root, number)
    if name == "repeat-edit":
        return repeat_fixture(root, number)
    if name in ("slow-build", "slow-success"):
        return slow_fixture(root, number, name == "slow-success")
    raise ValueError(f"unknown task {name}")

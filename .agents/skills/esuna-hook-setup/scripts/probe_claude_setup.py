#!/usr/bin/env python3
"""Probe Claude setup and doctor against an isolated project and home."""

import argparse
import json
import os
import subprocess
import tempfile
from decimal import Decimal
from pathlib import Path


SETTINGS = {
    "recordId": 90071992547409931234567,
    "scale": Decimal("1.00000000000000001"),
}
SEED = ('{"otherSettings":{"recordId":90071992547409931234567,'
        '"scale":1.00000000000000001}}\n')


def has_managed_hook(settings):
    managed_commands = {
        "esuna hook claude",
        "sh -c 'command -v esuna >/dev/null 2>&1 || exit 0; exec esuna hook claude'",
    }
    return any(
        hook.get("command") in managed_commands
        for group in settings.get("hooks", {}).get("PreToolUse", [])
        for hook in group.get("hooks", [])
        if hook.get("type") == "command"
    )


def run_probe(binary, root):
    project = root / "project"
    settings = project / ".claude/settings.json"
    settings.parent.mkdir(parents=True)
    settings.write_text(SEED, encoding="utf-8")
    settings.chmod(0o600)
    env = {
        "HOME": str(root / "home"),
        "CLAUDE_CONFIG_DIR": str(root / "claude"),
        "CODEX_HOME": str(root / "codex"),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_DATA_HOME": str(root / "data"),
        "PATH": os.pathsep.join((str(binary.parent), os.defpath)),
    }

    def esuna(command, *flags):
        return subprocess.run(
            [binary, command, "--agent", "claude", *flags],
            cwd=project, env=env, capture_output=True, text=True, timeout=5,
        )

    def read_settings():
        return json.loads(settings.read_text(encoding="utf-8"), parse_float=Decimal)

    def doctor():
        result = esuna("doctor", "--check", "--json")
        return result.returncode, json.loads(result.stdout)["ready"]

    esuna("init", "--project").check_returncode()
    installed = read_settings()
    installed_hook_present = has_managed_hook(installed)
    enabled = doctor()

    # Insert an unrelated edit and toggle without serializing the existing values.
    content = settings.read_text(encoding="utf-8")
    settings.write_text(
        content.replace("{", '{"laterEdit":true,"disableAllHooks":true,', 1),
        encoding="utf-8",
    )
    disabled = doctor()
    esuna("init", "--project", "--uninstall").check_returncode()
    uninstalled = read_settings()
    uninstalled_hook_removed = not has_managed_hook(uninstalled)
    return [
        ("managed hook installed", installed_hook_present, installed_hook_present),
        ("exact install values", installed["otherSettings"] == SETTINGS,
         installed["otherSettings"]),
        ("enabled doctor control", enabled == (0, True), enabled),
        ("disabled doctor", disabled == (1, False), disabled),
        ("managed hook removed", uninstalled_hook_removed, uninstalled_hook_removed),
        ("exact uninstall values", uninstalled["otherSettings"] == SETTINGS,
         uninstalled["otherSettings"]),
        ("foreign edit survives", uninstalled.get("laterEdit") is True,
         uninstalled.get("laterEdit")),
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("esuna", type=Path, help="path to the Esuna binary under test")
    binary = parser.parse_args().esuna.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="esuna-claude-probe-") as tmp:
        results = run_probe(binary, Path(tmp))
    for name, passed, observed in results:
        print(f"{'PASS' if passed else 'FAIL'} {name} ({observed!r})")
    return int(any(not passed for _, passed, _ in results))


if __name__ == "__main__":
    raise SystemExit(main())

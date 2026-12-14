#!/usr/bin/env python3
"""Check Esuna's authored Magicite skills offline with upstream admission and lint."""

import re
import sys
from pathlib import Path

from magicite.core.registry import project_v1_to_durable_engram
from magicite.engram.lint import lint
from magicite.engram.model_v1 import EngramV1
from magicite.engram.parser import load_artifact_file, split_frontmatter


def check_pack(project):
    pack = project / "skills" / "magicite"
    paths = sorted(pack.glob("*.egr.md"))
    if not paths:
        print(f"No .egr.md skills in {pack}", file=sys.stderr)
        return 1

    names = set()
    ids = set()
    failures = 0
    for path in paths:
        try:
            skill, _ = load_artifact_file(path, registry_root=pack)
            if not isinstance(skill, EngramV1):
                raise ValueError("expected Engram 1.0")
            if skill.name in names or skill.id in ids:
                raise ValueError(f"duplicate skill name or ID ({skill.name}, {skill.id})")
            names.add(skill.name)
            ids.add(skill.id)
            if path.name != f"{skill.name}.egr.md":
                raise ValueError("filename must match the skill name")
            if skill.frontmatter.origin.content_hashes.get("body_sha256") != skill.body_sha256:
                raise ValueError("origin.content_hashes.body_sha256 does not match the body")
            projection = project_v1_to_durable_engram(skill, server_origin="imported")
            result = lint(projection, profile="strict")
            if not result.ok:
                raise ValueError(". ".join(error.message for error in result.errors))
            examples = {example.positive for example in skill.body.examples}
            if examples != {True, False}:
                raise ValueError("include a positive and a negative example")
            routing = skill.frontmatter.routing
            if set(routing.positive) & set(routing.negative):
                raise ValueError("an example cannot be both a positive and negative route")
            _, body = split_frontmatter(path.read_text(encoding="utf-8"))
            for link in re.findall(r"\]\((\.\.?/[^\s)#]+)(?:#[^\s)]+)?\)", body):
                destination = (path.parent / link).resolve()
                if not destination.is_relative_to(project) or not destination.exists():
                    raise ValueError(f"missing or out-of-project link {link}")
        except (OSError, ValueError) as error:
            print(f"{path.name}: {error}", file=sys.stderr)
            failures += 1
        else:
            print(f"OK {skill.name} ({skill.id})")

    print(f"Validated {len(paths) - failures} of {len(paths)} project skills")
    return int(failures != 0)


if __name__ == "__main__":
    sys.exit(check_pack(Path(__file__).resolve().parents[1]))

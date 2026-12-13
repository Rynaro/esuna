#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

manifest_version() {
    awk '
        /^\[/ { package = ($0 == "[package]") }
        package && /^version[[:space:]]*=/ { split($0, part, "\""); print part[2]; exit }
    ' "$root/Cargo.toml"
}

version=$(manifest_version)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "Expected a stable version in Cargo.toml"

archive_name() {
    case "$1" in
        x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu | x86_64-apple-darwin | aarch64-apple-darwin)
            printf 'esuna-v%s-%s\n' "$version" "$1"
            ;;
        *) fail "Unsupported release target $1" ;;
    esac
}

checksum() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1"
    else
        shasum -a 256 "$1"
    fi
}

check_archive() (
    cd -- "$1"
    local archive=$2.tar.gz expected actual
    [[ -f $archive && -f $archive.sha256 ]] || fail "Missing archive or checksum for $2"
    expected=$(cat "$archive.sha256")
    actual=$(checksum "$archive")
    [[ $expected == "$actual" ]] || fail "Checksum mismatch for $archive"
)

smoke_test() {
    python3 -I - "$1" "$version" "$2" <<'PY'
import json
import os
from pathlib import Path
import subprocess
import sys

binary, version, temp = sys.argv[1:]
temp = Path(temp)
workspace, home = temp / "workspace", temp / "home"
workspace.mkdir()
home.mkdir()
env = {"HOME": str(home), "PATH": os.defpath, "ESUNA_HISTORY": "0"}


def run(*args, payload=None):
    options = {"stdin": subprocess.DEVNULL} if payload is None else {"input": payload}
    return subprocess.run([binary, *args], cwd=workspace, env=env, check=True,
                          capture_output=True, **options).stdout


assert run("--version") == f"esuna {version}\n".encode()
run("filters", "test")
records = json.loads(run("records", "--select", "/id", payload=b'[{"id":42}]'))
assert records["schema"] == "esuna.records.v1"
assert records["rows"] == [{"index": 0, "fields": {"/id": 42}}]
diagnostics = json.loads(run(
    "diagnostics", "--format", "ruff",
    payload=(b'[{"filename":"demo.py","location":{"row":1,"column":2},'
             b'"code":"F401","message":"unused import"}]'),
))
assert diagnostics["schema"] == "esuna.diagnostics.v1"
assert diagnostics["diagnostics"] == [
    {"severity": "finding", "code": "F401", "message": "unused import",
     "path": "demo.py", "line": 1, "column": 2, "count": 1},
]
doctor = json.loads(run("doctor", "--json"))
assert doctor["schema"] == "esuna.doctor.v1"
assert doctor["version"] == version
assert not doctor["ready"]
assert {host["agent"] for host in doctor["hosts"]} == {"claude", "codex", "cursor", "opencode"}
assert run("init", "--agent", "all", "--dry-run")
assert not list(workspace.iterdir())
assert not list(home.iterdir())
PY
}

verify_package() {
    local output=$1 name=$2 unpacked=$3
    check_archive "$output" "$name"
    mkdir -p -- "$unpacked"
    tar -xzf "$output/$name.tar.gz" -C "$unpacked"
    local package=$unpacked/$name
    [[ -x $package/esuna && -f $package/LICENSE && -f $package/README.md &&
        -f $package/CHANGELOG.md && -f $package/docs/COMPATIBILITY.md ]] ||
        fail "Incomplete release tree for $name"
    smoke_test "$package/esuna" "$unpacked"
}

stage_docs() (
    cd -- "$root"
    local destination=$1
    local file parent
    for file in \
        LICENSE README.md CHANGELOG.md \
        docs/COMPATIBILITY.md docs/FILTERS.md docs/HOOKS.md docs/REFERENCE.md docs/ROADMAP.md \
        docs/research/2026-12-12-competitive-landscape.md \
        assets/esuna.png assets/output-comparison.svg \
        hooks/claude/esuna-rewrite.sh hooks/claude/settings.snippet.json \
        hooks/codex/esuna-rewrite.sh hooks/cursor/esuna-rewrite.sh hooks/opencode/esuna.ts \
        evals/{README,LOCAL_BENCHMARK,OUTCOMES}.md evals/pricing.toml \
        evals/{outcome_eval,outcome_local,recall_bench,recall_pages,recall_session,v1_bench,task_bench,task_fixtures,task_metrics}.py \
        evals/runs/{README.md,_example-esuna-1.json,_example-raw-1.json} \
        evals/{scenarios,sessions}/{cargo-failure,docker-build-fail,file-read-large,git-diff-large,git-fs-flow,grep-flood,infra-flow,js-flow,js-jest-fail,repeat-test-loop,ruby-flow,ruby-rspec-fail,rust-flow,terraform-plan-large}.json \
        tests/fixtures/git-status.txt
    do
        [[ -f $file && ! -L $file ]] || fail "Expected a regular package file at $file"
        parent=$file
        while [[ $parent == */* ]]; do
            parent=${parent%/*}
            [[ ! -L $parent ]] || fail "Unexpected symlink in package source $parent"
        done
        mkdir -p -- "$destination/$(dirname -- "$file")"
        cp -p -- "$file" "$destination/$file"
    done
)

case "${1:-}" in
    version)
        [[ $# -le 2 ]] || fail "usage: $0 version [TAG]"
        if [[ $# == 2 && $2 != "v$version" ]]; then
            fail "Tag $2 does not match Cargo.toml version v$version"
        fi
        printf '%s\n' "$version"
        ;;
    package)
        [[ $# == 4 ]] || fail "usage: $0 package TARGET BINARY OUTPUT_DIR"
        name=$(archive_name "$2")
        [[ -x $3 && -f $3 ]] || fail "Expected a built executable at $3"
        mkdir -p -- "$4"
        output=$(CDPATH='' cd -- "$4" && pwd)
        for asset in "$name.tar.gz" "$name.tar.gz.sha256"; do
            [[ ! -e $output/$asset ]] || fail "Package asset already exists at $output/$asset"
        done
        temp_dir=$(mktemp -d "$output/.esuna-package.XXXXXXXX")
        trap 'rm -rf -- "$temp_dir"' EXIT
        mkdir -p -- "$temp_dir/stage/$name"
        cp -p -- "$3" "$temp_dir/stage/$name/esuna"
        stage_docs "$temp_dir/stage/$name"
        (
            cd -- "$temp_dir"
            COPYFILE_DISABLE=1 tar -czf "$name.tar.gz" -C stage "$name"
            checksum "$name.tar.gz" > "$name.tar.gz.sha256"
        )
        verify_package "$temp_dir" "$name" "$temp_dir/unpacked"
        mv -- "$temp_dir/$name.tar.gz" "$temp_dir/$name.tar.gz.sha256" "$output/"
        printf '%s/%s.tar.gz\n' "$output" "$name"
        ;;
    check | verify)
        [[ $# == 3 ]] || fail "usage: $0 $1 TARGET OUTPUT_DIR"
        name=$(archive_name "$2")
        output=$(CDPATH='' cd -- "$3" && pwd)
        if [[ $1 == check ]]; then
            check_archive "$output" "$name"
        else
            temp_dir=$(mktemp -d)
            trap 'rm -rf -- "$temp_dir"' EXIT
            verify_package "$output" "$name" "$temp_dir"
        fi
        ;;
    *) fail "usage: $0 version|package|check|verify ..." ;;
esac

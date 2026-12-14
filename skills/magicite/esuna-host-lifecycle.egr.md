---
{
  "spec": "engram/1.0",
  "name": "esuna-host-lifecycle",
  "id": "egr_f1202a05",
  "version": 1,
  "intent": {
    "does": "Verify safe Esuna hook install and removal and effective readiness in isolated host configurations.",
    "use_when": "Changing esuna init, esuna doctor, host scopes, config preservation, or matching hook identities.",
    "not_when": "The project is installing Magicite itself or the behavior occurs during a shell command after hook activation."
  },
  "risk": {
    "filesystem": "write-project",
    "subprocess": {
      "mode": "declared-tools",
      "tools": [
        "cargo",
        "esuna",
        "python3"
      ]
    },
    "network": {
      "mode": "none",
      "destinations": []
    },
    "secrets": "none"
  },
  "routing": {
    "positive": [
      "verify init and uninstall preserve high precision settings",
      "make Esuna doctor report disableAllHooks correctly",
      "test Esuna host setup across isolated global and project scopes"
    ],
    "negative": [
      "install protected Magicite custody",
      "reproduce esuna rewrite buffering a FIFO",
      "manage actual global Codex settings"
    ],
    "body_digest": "db267d755601a9788b6844e34bbbe587c3d8d6a9e53d8e0283caa9fad662ced4"
  },
  "origin": {
    "channel": "authored",
    "verification_status": "pending",
    "content_hashes": {
      "body_sha256": "db267d755601a9788b6844e34bbbe587c3d8d6a9e53d8e0283caa9fad662ced4"
    }
  }
}
---
## Procedure
1. Read [the host config table](../../docs/HOOKS.md#install-with-esuna-init), [#19](https://github.com/Rynaro/esuna/issues/19) and [#22](https://github.com/Rynaro/esuna/issues/22). Use [init integration tests](../../tests/init.rs) and `cargo test --locked --offline --test init`. Seed a temporary project and temporary home, with relevant config root overrides such as `CODEX_HOME` set to isolated directories. Include a foreign hook and unrelated settings. Use dummy config only.
2. Snapshot file inventory, bytes, Unix modes and symlink targets. Verify dry run writes nothing. Test install twice for idempotence, expected owner hook location and unrelated entries. Compare exact numeric values using an independent precision-preserving reader. Include `90071992547409931234567` and `1.00000000000000001`. Check clean uninstall restores original bytes and mode `0600`. Separately change unrelated values after install and ensure uninstall keeps those edits.
3. Put a malformed or symlink target last in an all-agent installation and assert every original and backup remains untouched. These cases exercise complete preflight validation. Each write is atomic per file, so a later write failure has a separate contract.
4. For readiness, use `esuna doctor --agent claude --check` and `esuna doctor --agent claude --check --json`. Test disabled hooks, user and project scope combinations with contrasting values, and controls for the supported hosts. Assert status, machine-readable reason, no filesystem writes and no sentinel secret in the report. Follow authoritative scope precedence for the version being tested and state any managed or local scope the check cannot inspect.
5. Return the synthetic root matrix, before and after comparisons, exit states and any scope limitations. On 0.15.0, a matching Claude hook with `disableAllHooks: true` can still appear ready. For #22 the expected result is exit 1 and `ready: false`. For #19, compare precision-sensitive values before and after the complete lifecycle.

## Pitfalls
- An installed hook entry alone cannot establish that the host will run it.

## Examples
+ "verify init and uninstall preserve high precision settings"
- "install protected Magicite custody"

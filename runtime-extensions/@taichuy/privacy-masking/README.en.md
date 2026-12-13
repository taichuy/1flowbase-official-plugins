# Privacy Masking

Official `1flowbase` control-plane plugin for hot-path privacy redaction with three settings tabs: **Masking Rules**, **Masking Subjects**, and **Masking Logs**.

## Highlights

- **Masking Rules**: 12 built-in redaction rules (PEM private keys, prefixed cloud/AI API keys, JWTs, connection string passwords, secret assignments, CJK prose secrets, email, CN mobile with order-ID false-positive guard, CN ID checksum, bank card Luhn, crypto private keys, public IPv4), linear-time custom regex rules, workspace allowlist, and live masking/restoration preview.
- **Masking Subjects**: Browse all model instances or Agent-Flows by type, search by name or ID, filter by status, or select multiple rows to configure together. Use **Add Masking Subject** to choose a type and search unconfigured objects. Changing the type clears unsaved selections. Turning on a new row enables all active rules and output restoration. Disabling preserves the binding; clearing it leaves the original target intact. Per-subject toggles for **Model Provider Instances (`model_provider_instance`)** and **Agent-Flows (`agent_flow`)**, per-subject bidirectional restoration toggle (default ON), and sequential routing-chain execution (`agent_flow -> model_provider_instance`) with LIFO streaming restoration.
- **Masking Logs**: Structured zero-plaintext audit logs with masked context snippets, keyset pagination, and filtering by subject kind, placeholder kind, and Flow Run ID.

Starting with 0.1.4, the plugin owns workspace settings, custom rules and modified builtins, subject bindings, and rule selections through generic PluginData v1. The Host receives only complete snapshots for execution. Read-only operations can display a non-empty legacy `workspace_config.policy_json` without write permission. The first edit operation or publication retry migrates it under the workspace lock. After validation it commits the migration marker and removes the legacy document in the same transaction, without publishing. An empty workspace does not publish defaults automatically. New settings are stored in `workspace_settings`; edits do not touch the legacy `workspace_config`, whose fields remain NOT NULL for rollback.

## Agent log masking (`agent_logs`)

`GET …/subjects` lists saved `agent_logs` bindings. `GET …/subjects?view=candidates` lists unbound entries with `binding: null`. Use `PUT` or `DELETE` on `…/subjects/agent_logs/{subject_id}`. The global ID `all` covers every collection source. Log masking is one-way: `restore_output` is always `false`.

One global subject covers every source. Upgrade the host to a build supporting `agent_logs` masking before installing this version. Existing logs are unchanged.

## Build and install (Linux x86-64)

Check out the plugin repository next to the matching Host repository, named `1flowbase` so Cargo can resolve the relative SDK dependency. Install Rust with the `x86_64-unknown-linux-gnu` target, Node.js, and `tar`. Run the following from `runtime-extensions/@taichuy/privacy-masking`:

```bash
host="$(cd ../../../../1flowbase && pwd)"
out="$PWD/target/pkg-out"
cargo test --locked -j 2
cargo build --locked -j 2 --release --target x86_64-unknown-linux-gnu
node "$host/scripts/node/plugin/cli.js" package . \
  --runtime-binary "$PWD/target/x86_64-unknown-linux-gnu/release/privacy-masking" \
  --target x86_64-unknown-linux-gnu --out "$out"
sha256sum "$out/1flowbase@privacy-masking@0.1.4@linux-amd64.1flowbasepkg"
```

1. With an account that can install plugins, open **Settings → Extension Center** and upload the `.1flowbasepkg`. The command above produces an unsigned development package. Only acknowledge the Host's risk prompts in an isolated test environment; use a trusted, signed package for production. **A same-family upload may switch the active version; confirm the cutover conditions below first.**
2. In the Extension Center, a **Root** user must explicitly enable the installed version and review and grant permissions to its managed contributions: `privacy.subjects.read` (subjects, built-in rules, and caller context), `privacy.policy.sync` (policy sync and preview), and `privacy.logs.read` (audit logs). Grant the baseline contribution permissions declared in the manifest as applicable: `service.execute` and either `plugin_data.owned.read` or `plugin_data.owned.write` as applicable (write includes read). Then open **Settings → Privacy Masking** and verify the active workspace.

## Verify model and Agent-Flow subjects

1. Use a test workspace, a test model instance, and an upstream test provider that echoes input. Enable masking and the built-in email rule. In **Masking Rules → Live Preview**, check that the synthetic address `privacy-check@acme-corp.org` becomes a placeholder. No real credentials are needed. The built-in email rule leaves RFC 2606 reserved domains (`example.com`, `example.net`, `example.org`, and domains ending in `.example`, `.test`, `.invalid`, or `.localhost`) unmasked, so do not use them for this check.
2. In **Masking Subjects → Add Masking Subject**, select the test model instance and enable masking and confirm that output restoration is on by default. Call that instance directly with the same test address. Verify that the upstream request contains the placeholder instead of the test value, and that the echoed placeholder is restored in the user-visible response.
3. In **Masking Subjects → Add Masking Subject**, select a published Agent-Flow using that instance and enable masking and confirm that output restoration is on by default. Send the test value through the flow, inspect the upstream request and user-visible response, then query **Masking Logs** by subject type and Flow Run ID. Logs must contain masked context and match metadata only, never the original test value. To verify both subjects independently along the same route, assign different rules to the flow and model instance and use inputs that match each rule. A value already masked by the first subject will not match the same rule again downstream.

## Disable, revoke, and roll back

- When Root disables the installation or revokes `privacy.policy.sync`, the Host removes the installation's published policy. New calls should stop applying it immediately, without restarting or waiting for cache expiry. Revoking `privacy.subjects.read` or `privacy.logs.read` immediately denies the operations that require that permission; it does not itself remove the published policy. When re-enabling, review the grants and explicitly save the desired workspace configuration to publish a new policy, then verify both subject types again.
- Saving commits plugin data and increments `revision` before attempting Host publication. If sync fails or `published_revision` cannot be confirmed, the page shows **Saved, not yet applied** and offers **Retry publication**; no re-entry is needed. Failed sync does not roll back the edit. The workspace lock serializes plugin processes in the same Linux network namespace, not across nodes. Selection switches use a revision pointer and transactional Upsert, not a SQL composite unique or foreign key.

### Admin operations: import and rollback

All paths are relative to `/api/console/managed-services/privacy-masking`. Use an authorized console session with its CSRF credentials. The Host session supplies workspace scope; import's `workspace_id` only prevents selecting the wrong workspace.

- **One-time historical authoring import:** Do not save or publish an empty workspace first. Export the edit snapshot read-only and reconcile it against the runtime snapshot. `POST /policy/import` takes `{"workspace_id":"<target workspace>","policy":{"enabled":true,"allowlist":[],"rules":[...],"subject_bindings":[...]},"builtin_override_ids":["<builtin ID to keep explicitly>"]}`. Omit `builtin_override_ids` unless a known explicit setting equals the current catalog default and must remain explicit. Import writes plugin data only. Use the **same input file** to retry an interrupted import; already configured workspaces reject import. Verify `GET /state` before sending `POST /publication/retry` (body `{}`); check `pending=false` and `published_revision=revision`.
- **Before switching to an old package that reads the legacy document:** While 0.1.4 is still active, call `POST /policy/rollback-export` (body `{}`). This writes the saved policy to `policy_json` and `config_updated_at` without publishing or clearing normalized data. Repeat in each configured workspace and confirm success before switching. The old `string` field is subject to PluginData v1's 64 KiB limit; do not truncate to force a rollback.
- **Stop before switching if incompatible:** Some experimental Host builds refuse generic `sync_policy` while old authoring rows exist. 0.1.4 neither bypasses this guard nor reads, edits, or deletes those tables. Establish compatibility and a controlled window for import and verification before enabling; uploading a same-family package may switch the active version, so upload is not a preflight check.

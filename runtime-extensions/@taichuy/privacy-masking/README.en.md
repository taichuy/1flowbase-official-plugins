# Privacy Masking

Official `1flowbase` control-plane plugin for hot-path privacy redaction with three settings tabs: **Masking Rules**, **Masking Subjects**, and **Masking Logs**.

## Highlights

- **Masking Rules**: 12 built-in redaction rules (PEM private keys, prefixed cloud/AI API keys, JWTs, connection string passwords, secret assignments, CJK prose secrets, email, CN mobile with order-ID false-positive guard, CN ID checksum, bank card Luhn, crypto private keys, public IPv4), linear-time custom regex rules, workspace allowlist, and live masking/restoration preview.
- **Masking Subjects**: Per-subject toggles for **Model Provider Instances (`model_provider_instance`)** and **Agent-Flows (`agent_flow`)**, per-subject bidirectional restoration toggle (default ON), and sequential routing-chain execution (`agent_flow -> model_provider_instance`) with LIFO streaming restoration.
- **Masking Logs**: Structured zero-plaintext audit logs with masked context snippets, keyset pagination, and filtering by subject kind, placeholder kind, and Flow Run ID.

## Build and install (Linux x86-64)

Check out the plugin repository next to the matching Host repository, named `privacy-masking-host` so Cargo can resolve the relative SDK dependency. Install Rust with the `x86_64-unknown-linux-gnu` target, Node.js, and `tar`. Run the following from `runtime-extensions/@taichuy/privacy-masking`:

```bash
host="$(cd ../../../../privacy-masking-host && pwd)"
out="$PWD/target/pkg-out"
cargo test --locked --all-targets
cargo build --locked --release --target x86_64-unknown-linux-gnu
node "$host/scripts/node/plugin/cli.js" package . \
  --runtime-binary "$PWD/target/x86_64-unknown-linux-gnu/release/privacy-masking" \
  --target x86_64-unknown-linux-gnu --out "$out"
sha256sum "$out/1flowbase@privacy-masking@0.1.0@linux-amd64.1flowbasepkg"
```

1. With an account that can install plugins, open **Settings → Extension Center** and upload the `.1flowbasepkg`. The command above produces an unsigned development package. Only acknowledge the Host's risk prompts in an isolated test environment; use a trusted, signed package for production. **Uploading does not activate the plugin or grant permissions.**
2. In the Extension Center, a **Root** user must explicitly enable the installed version and review and grant permissions to its managed contributions: `privacy.subjects.read` (subjects, built-in rules, and caller context), `privacy.policy.sync` (policy sync and preview), and `privacy.logs.read` (audit logs). Grant the baseline contribution permissions declared in the manifest as applicable: `service.execute` and `plugin_data.owned.write`. Then open **Settings → Privacy Masking** and verify the active workspace.

## Verify both subject types

1. Use a test workspace, a test model instance, and an upstream test provider that echoes input. Enable masking and the built-in email rule. In **Masking Rules → Live Preview**, check that the synthetic address `privacy-check@acme-corp.org` becomes a placeholder. No real credentials are needed. The built-in email rule leaves RFC 2606 reserved domains (`example.com`, `example.net`, `example.org`, and domains ending in `.example`, `.test`, `.invalid`, or `.localhost`) unmasked, so do not use them for this check.
2. In **Masking Subjects → Model Instances**, enable masking for the test instance and confirm that output restoration is on by default. Call that instance directly with the same test address. Verify that the upstream request contains the placeholder instead of the test value, and that the echoed placeholder is restored in the user-visible response.
3. In **Masking Subjects → Agent Flows**, enable masking for a published flow using that instance and confirm that output restoration is on by default. Send the test value through the flow, inspect the upstream request and user-visible response, then query **Masking Logs** by subject type and Flow Run ID. Logs must contain masked context and match metadata only, never the original test value. To verify both subjects independently along the same route, assign different rules to the flow and model instance and use inputs that match each rule. A value already masked by the first subject will not match the same rule again downstream.

## Disable, revoke, and roll back

- When Root disables the installation or revokes `privacy.policy.sync`, the Host removes the installation's published policy. New calls should stop applying it immediately, without restarting or waiting for cache expiry. Revoking `privacy.subjects.read` or `privacy.logs.read` immediately denies the operations that require that permission; it does not itself remove the published policy. When re-enabling, review the grants and explicitly save the desired workspace configuration to publish a new policy, then verify both subject types again.
- The plugin saves configuration to its collection before syncing with the Host. If the Host returns a sync error, the plugin deletes a newly inserted row or restores the exact previous `policy_json` and `config_updated_at`. If that rollback also fails, the plugin returns `privacy_policy_rollback_failed` instead of reporting success. Disable the installation or revoke policy sync, investigate storage, and reconcile the saved configuration with the active Host policy before restoring service. This is not a cross-store transaction: forced termination or a lost sync response can require manual recovery. Workspace locking covers plugin processes in the same Linux network namespace, not separate Host nodes.

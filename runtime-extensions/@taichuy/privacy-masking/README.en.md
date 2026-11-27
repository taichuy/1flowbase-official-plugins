# Privacy Masking

Official `1flowbase` control-plane plugin for hot-path privacy redaction with three settings tabs: **Masking Rules**, **Masking Subjects**, and **Masking Logs**.

## Highlights

- **Masking Rules**: 12 built-in redaction rules (PEM private keys, prefixed cloud/AI API keys, JWTs, connection string passwords, secret assignments, CJK prose secrets, email, CN mobile with order-ID false-positive guard, CN ID checksum, bank card Luhn, crypto private keys, public IPv4), linear-time custom regex rules, workspace allowlist, and live masking/restoration preview.
- **Masking Subjects**: Per-subject toggles for **Model Provider Instances (`model_provider_instance`)** and **Agent-Flows (`agent_flow`)**, per-subject bidirectional restoration toggle (default ON), and sequential routing-chain execution (`agent_flow -> model_provider_instance`) with LIFO streaming restoration.
- **Masking Logs**: Structured zero-plaintext audit logs with masked context snippets, keyset pagination, and filtering by subject kind, placeholder kind, and Flow Run ID.

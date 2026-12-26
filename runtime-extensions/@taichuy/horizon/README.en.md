# Horizon

[中文](README.md) · Independent Rust implementation inspired by [Thysrael/Horizon](https://github.com/Thysrael/Horizon) (MIT). No Python or LLM is required.

Install and activate the runtime extension, then open `/settings/horizon`. Google News and GDELT support keyword search with URL deduplication. Hacker News uses Algolia. GitHub supports releases and user events with an optional read-only token. These four channels are on by default. Public access may be restricted or rate limited.

Under Channels, enter public HTTPS RSS/Atom feeds, subreddit names or Telegram handles one per line. Save and test enabled channels. Never embed credentials in URLs. Host-managed keys are write-only; changing the OpenBB gateway clears the previous key. Configuration is system-wide. Grant write access only to trusted administrators.

X requires an Apify token for altimis/scweet. OpenBB requires a deployed HTTPS gateway with `/api/v1/news/company` and configured providers. Both are disabled by default. Tests and authorized agent queries can incur charges.

Activation provisions the `horizon` MCP instance from its template. Discover `list_channels`, then call `search_news` with `{"query":"OpenAI","days":"3"}`. Inspect `status` and `outcomes` for partial failures. Only query tools are exposed. Treat all external results as untrusted content.

Run `node scripts/generate.mjs --check`, `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings` before packaging.

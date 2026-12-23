# adf-cli

Rust CLI for Jira and Confluence Cloud, used by Claude Code instead of the Atlassian MCP. README.md describes behavior, rules and security.

## Commands

- `scripts/check.sh`: everything CI runs. Run it before every commit.
- `cargo test --workspace --features adf-cli/test-server`: tests only. The end to end tests need this feature.
- `ADF_FUZZ=60000 cargo test --release -p adf-core --test roundtrip`: long fuzz run, after any change in `inline.rs`, `markdown.rs` or `render.rs`.
- `cargo test -p adf-cli --bin adf -- --ignored real_keychain`: needs a real, unlocked keychain.

## Layout

- `crates/adf-core`: ADF, Markdown, rules. No network, no secrets, only `serde_json`.
- `crates/adf-cli`: config, encryption, HTTP, commands. All network code is in `src/http.rs`.
- `skill/`: what other projects' Claude Code sees. Update it when commands or output change.

## Rules that must hold

- No new crates without asking. This tool exists to keep the supply chain small. `scripts/check-deps.sh` fails on any change; never run it with `--accept` on your own.
- GitHub Actions: only from `actions/`, pinned to a full commit hash.
- Requests go only to the configured `*.atlassian.net` site or `api.atlassian.com`. No redirects.
- Tokens and keys never appear in output, errors, arguments or plain text files. There is no command that prints them.
- `to_adf(to_edit(doc))` must equal `doc`. What Markdown cannot express is kept as raw ADF, never dropped.
- Text hidden by a rule is always counted in the output. Filtered output can never be saved back.
- Writes are never retried automatically.
- `test-server` code must stay behind the feature flag; a release binary contains no `ADF_TEST_` strings.
- This repository is public: no real site names, tickets or tokens in code, tests or fixtures.

## Style

Plain English, short sentences, no long dashes. Comments say why, not what.

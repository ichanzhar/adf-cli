# adf

Read, search and write Jira and Confluence Cloud from the terminal. Made for Claude Code, as a replacement for the Atlassian MCP.

- **Reading rules.** Drop crossed-out text, highlight red text, hide bots. Claude sees only what matters, and is told when something was left out.
- **Safe edits.** Pages are edited as Markdown. Macros, column widths and ids that Markdown cannot express are kept.
- **Few dependencies.** 29 third-party crates, most of them for TLS. No telemetry, no self-update, no plugins.
- **Encrypted tokens.** AES-256-GCM, with the key in the system keychain, like the GitHub CLI.

## Install

From a release, once there is one (use `gh`: macOS blocks unsigned files downloaded with a browser):

```
gh release download --repo ichanzhar/adf-cli --pattern '*linux-x64*'   # or linux-arm64, macos-x64
gh attestation verify adf-*.tar.gz --repo ichanzhar/adf-cli   # built by this repo's workflow?
tar -xzf adf-*.tar.gz && install -m 755 adf-*/adf ~/.local/bin/
```

There is no release for Apple Silicon Macs, because GitHub rarely has a free runner for it. Build from source there.

From source, you need Rust 1.85 or newer and a C compiler (Xcode command line tools or gcc).

```
scripts/vendor.sh      # optional: keep all sources in the repo, build offline
scripts/install.sh     # builds and copies to ~/.local/bin
adf configure          # or: adf auth login
adf skill install      # adds the Claude Code skill, prints permission rules
```

Before Claude uses it, try a real ticket yourself: `adf rules test PAY-12` shows what each rule matches.

## Tokens

`adf configure` asks for tokens from https://id.atlassian.com/manage-profile/security/api-tokens. Tokens with scopes are safer, and each covers one app:

| Token | Scopes |
|---|---|
| Jira, read | `read:jira-work` |
| Confluence, read | `read:page:confluence`, `read:space:confluence` |
| Jira, write (optional) | `write:jira-work` |
| Confluence, write (optional) | `write:page:confluence` |

Skip the write tokens and `adf` cannot change anything, whatever Claude tries. Tokens expire after a year at most; run `adf configure` again then. Your rules are kept.

### Where things are kept

Token storage works like the GitHub CLI (`gh`), with one step added: the token itself is encrypted in `~/.adf/config.json`, and only the key to it is in the keychain.

| | Key is kept in |
|---|---|
| macOS | login Keychain, through `/usr/bin/security` |
| Linux desktop | GNOME Keyring or KWallet, through `/usr/bin/secret-tool` (`apt install libsecret-tools`) |
| Linux without a desktop | nowhere on disk: a passphrase, with `adf unlock` once per working day |

`adf status` shows which one is used. Unlike `gh`, `adf` never falls back to a plain text file and has no command that prints the token.

For stricter protection on Linux, use `adf configure --passphrase`. `adf lock` then forgets the key at once.

## Commands

`adf help` lists everything. The main ones:

```
adf read issue PAY-12
adf read search "project = PAY" --style bold,red,strike
adf read page 123456 --out page.md
adf write page 123456 --file page.md --dry-run
adf write comment PAY-12 --file note.md
```

## Rate limits

When Atlassian answers "too many requests", `adf` respects the time it reports (`Retry-After`, or else `X-RateLimit-Reset`):

- A read waits up to 30 seconds and tries again. With a longer wait it fails with exit code 6 and says when to come back.
- A write never waits and is never repeated. It fails with exit code 6.
- The time is saved in `~/.adf/blocked.*`, so later commands send nothing to that app before it. `adf status` shows it. Jira and Confluence are blocked separately, and a limit on writes to one issue blocks only Jira writes.
- A block lasts a day at most. To end one early, delete the file.

## Reading rules

In `~/.adf/config.json`. The first rule that matches wins.

```json
"rules": [
  {"match": {"strike": true}, "do": "drop"},
  {"match": {"color": "red", "bold": true}, "do": "highlight", "as": "critical"},
  {"match": {"color": "red"}, "do": "highlight", "as": "important"},
  {"match": {"node": "panel:warning"}, "do": "highlight"},
  {"match": {"author": "*bot*"}, "do": "drop"}
]
```

Put narrow rules first: bold red is above plain red here, otherwise it would never run.

**match**, all conditions must hold:

- `bold`, `italic`, `underline`, `strike`, `code`: true or false
- `color`, `background`: a name, `#rrggbb`, `any`, or a list. Names: red, orange, yellow, green, teal, blue, purple, pink, gray, black, white. Names go by hue, so dark red and pale red are both `red`. Dark gray text counts as `black`, because it is often just pasted text. `background` also matches colored table cells.
- `node`: an ADF type such as `emoji`, `mediaSingle`, `codeBlock`, `panel:info`, `extension:toc`. Cannot be combined with text styles.
- `author`: comment author. Alone, it applies to the whole comment.

**do**:

- `drop`: leave it out and count it in the `[hidden by rules: ...]` line
- `highlight`: wrap it in `<important>`, or the word in `as`
- `plain`: keep the text, remove the style
- `keep`: show it with its style

Highlighted text that is also crossed out stays marked as crossed out, unless the rule asked for `strike`.

**Other settings**: `default` (`keep` or `plain`) for text no rule matches, `comments` (`{"last": 10}` or `{"last": "all"}`), `max_chars` per part, and `profiles`, named sets for `--profile NAME`.

**Per repository**: a `.adf.json` file can hold the same settings. Its rules are tried before yours. It cannot set the site or tokens, so a cloned repository cannot redirect your credentials. It can hide text, which still shows up in the hidden count.

## Markdown dialect

Normal Markdown, plus:

| Write | Get |
|---|---|
| `[text]{color=red bold underline bg=yellow}` | styled text; also `italic`, `strike`, `sub`, `sup`, `#rrggbb` |
| `<https://link>` | smart link |
| `:::info` ... `:::` | panel: info, note, tip, success, warning, error |
| `:::expand Title` ... `:::` | expandable section |
| `- [ ] task` | task list |

Editable copies can also contain `{{adf:{...}}}`, code blocks marked `adf`, `:::adf {...}` and `%adf ...`. They carry what Markdown cannot. Every block is converted back and compared when the copy is made, so nothing is lost silently.

Not supported: underlined (`===`) headings, indented code blocks, uploading images.

## Security

What is protected:

- Tokens on disk are useless without the key. A copied `config.json` does not work on another machine.
- A token is tied to the site, email and purpose. Editing those in the config makes it unreadable, so it cannot be sent to another server.
- Requests go only to your site or `api.atlassian.com`, over HTTPS. Redirects are not followed.
- `configure` and `unlock` work only in a terminal, never from Claude's shell.
- The key is passed to the keychain through standard input, so it never shows up in the process list.
- Text from Atlassian is printed between markers with a random id. Invisible characters are removed and counted, and fake `<important>` tags are escaped.

What is not:

- **Any program running as you can ask the keychain for the key, normally without a prompt, and then decrypt the token.** This is the same as with `gh`. Read-only tokens limit the damage. With a passphrase on Linux, it is possible only while unlocked.
- Any program running as you can also run `adf` and get what it prints.
- Claude Code permission rules match command text and can be bypassed. The missing write token is the real limit.
- Text in tickets can still try to talk Claude into something. The skill tells Claude to treat it as information only.
- TLS uses the `ring` library, which has no post-quantum key exchange. `rustls` marks it as deprecated for that reason. The alternative adds a CMake build and more crates.

## Dependencies

`deps.allow` lists every approved crate and version. `scripts/check-deps.sh` fails when that list changes, and `scripts/install.sh` runs it first. To update:

1. Wait about two weeks after a release, unless it fixes a security problem.
2. `cargo update -p NAME`, then read the change at https://diff.rs
3. `scripts/check-deps.sh --accept` and commit `Cargo.lock` with `deps.allow`

`scripts/check.sh` runs everything CI should: dependencies, lints, tests, and `cargo deny` if installed.

## Pipelines

- **CI**: every push and pull request. Lints and tests on Linux and macOS (Intel), with a real keychain, and a build with the oldest supported Rust.
- **Audit**: weekly and when dependencies change. Vulnerabilities, licenses, crate sources.
- **Release**: change `version` in `Cargo.toml`, merge, then `git tag v0.2.0 && git push origin v0.2.0`. It builds three binaries (Linux x64 and arm64, macOS x64) with checksums and signed build records, and prepares a draft release for you to publish.
- **Dependabot**: suggests updates that are at least two weeks old. CI stays red until you approve the new list with `scripts/check-deps.sh --accept`.

Workflows use only GitHub's own actions, pinned to exact commits.

## Known limits

- Jira has no version check for descriptions and comments. `adf` compares the text right before saving, which leaves a gap of under a second. Confluence checks versions itself.
- Editing a comment needs its id, which `adf read issue` shows.
- Setting `--labels` replaces all labels.
- `--style` search reads all comments of every issue it checks.
- Only public certificates are trusted. On a network that inspects HTTPS with its own certificate, `adf` refuses to connect.
- Not included yet: status changes, new issue links, user lookup, Confluence comments and search.

## Layout

```
crates/adf-core   ADF, Markdown, rules. No network, no secrets.
crates/adf-cli    the adf command: config, encryption, HTTP, Jira, Confluence
skill/            the Claude Code skill and permission rules
scripts/          install, vendor, dependency check, CI check
```

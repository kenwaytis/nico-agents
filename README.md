# Nico Agents — v0.1.0

A small, single-process personal agent for a 2 vCPU / 4 GiB Linux host. It talks to
WeChat through the iLink bot protocol, calls DeepSeek (API key) or OpenAI Codex
(ChatGPT subscription), executes document tools and stores everything as files.

This is a personal-scale runtime, not a hardened multi-user service. Delivery is
not exactly-once; some failure modes require manual inspection.

## Install

```sh
cargo build --release
install -Dm755 target/release/nico-agents ~/.local/bin/nico-agents
```

The binary is self-contained. No database, Docker, Redis or external runtime is
needed. A user-level systemd unit is provided in [deploy/nico-agents.service](deploy/nico-agents.service).

## Layout and permissions

| Path | Purpose |
| --- | --- |
| `~/.config/nico-agents/config.toml` | configuration (no secrets) |
| `~/.local/share/nico-agents/credentials/` | keys, OAuth tokens, iLink state, quarantine (mode 0700/0600) |
| `~/.local/state/nico/sessions/` | JSONL conversation and tool records (mode 0700/0600) |
| `~/nico-documents/` | documents the agent may read (and create, if enabled) |

Credentials and documents must not overlap; Nico rejects a document root that
contains or is contained by the credentials directory. Credential files are
never exposed as documents. Keep the repository free of runtime data:
`.gitignore` excludes `.nico/`, `docs/`, `.env*` and common secret names.

## Configuration

`$XDG_CONFIG_HOME/nico-agents/config.toml` (default `~/.config/nico-agents/config.toml`).
`NICO_CONFIG` selects another file. Environment variables override the file.

```toml
provider = "deepseek"          # or "openai"
model = "deepseek-chat"        # for OpenAI use a model available to your account
reasoning_effort = "medium"    # OpenAI only; model-dependent
timeout_secs = 120             # 5..600
home = "/home/USER/.local/state/nico"
docs = "/home/USER/nico-documents"
```

Environment overrides: `NICO_PROVIDER`, `NICO_MODEL`, `NICO_REASONING_EFFORT`,
`NICO_TIMEOUT_SECS`, `NICO_HOME`, `NICO_DOCS`, `DEEPSEEK_MODEL`,
`DEEPSEEK_API_KEY` (takes precedence over the stored key), and the test/advanced
endpoint overrides `NICO_DEEPSEEK_BASE`, `NICO_OPENAI_BASE`,
`NICO_OPENAI_AUTH_BASE`. `NICO_ALLOW_WRITE=1` enables `write_doc`.

Switching provider or model keeps conversation text and user messages, but not
another provider's private reasoning or tool-call protocol data. OpenAI native
response items (including encrypted reasoning) are replayed only for the same
provider and model.

## Authentication

All credentials are entered in your own terminal and stored under the private
credentials directory. Never paste keys, QR codes or device codes into a chat.

```sh
# DeepSeek API key (hidden input), or export DEEPSEEK_API_KEY
nico-agents auth deepseek

# OpenAI ChatGPT subscription, device-code flow
nico-agents auth openai

# WeChat: renders a QR code; scan it with the owner account
nico-agents auth ilink
```

If OpenAI reports that the refresh outcome is uncertain or authentication is
required, run `auth openai` again. Do not run `auth openai` concurrently with a
model request. The iLink token is long-lived; re-run `auth ilink` after
authorization errors.

## CLI

```sh
nico-agents chat demo 'list the document directory'
echo 'continue' | nico-agents chat demo
```

The CLI streams model text, shares the same agent loop, configuration and
session store as the WeChat receiver, and prints intermediate text before tool
calls. Add a message as the second argument or on stdin.

## WeChat receiver

```sh
nico-agents serve
```

The receiver is single-instance (a file lock rejects a second copy), serial, and
owner-only. Only plain text messages are processed. It long-polls iLink,
retries transient network/server errors with capped exponential backoff, and
stops with a clear error on authentication failure. SIGINT and SIGTERM are
handled: the receiver exits promptly while idle, backing off, during a model
request, during tool execution, or while awaiting a send. A cancelled model turn
is not persisted; a cancelled send remains `sending_unknown` and is quarantined
on the next start, never resent automatically.

### Running as a user service

```sh
mkdir -p ~/.config/systemd/user
cp deploy/nico-agents.service ~/.config/systemd/user/
# edit paths if the binary or data directories differ
systemctl --user daemon-reload
systemctl --user enable --now nico-agents
systemctl --user status nico-agents
journalctl --user -u nico-agents -f
systemctl --user stop nico-agents
```

Run it as your normal user; root is not required. `ProtectHome=read-only` plus
explicit `ReadWritePaths` limits writes to the data, state and document
directories. Adjust those paths in the unit if you use different ones.

### Message lifecycle and quarantine

Each inbound message is persisted with its phase before work starts:
`received` → `processing` → `ready_to_send` → `sending_unknown` → `sent`.
Failed model turns, rejected sends and unknown send outcomes are isolated.

```sh
nico-agents quarantine list                 # names, phases, message ids
nico-agents quarantine show <name>          # full private record (JSON)
nico-agents quarantine discard <name>       # drop a record after handling it
nico-agents quarantine retry <name>         # requeue received / prepared replies
nico-agents quarantine retry <name> --force-unsafe
```

`retry` refuses `processing` and `sending_unknown` by default because tools may
already have run or the message may already have been delivered. `--force-unsafe`
explicitly accepts duplicate side effects. Stop the receiver before requeueing;
the message is handled on the next start.

The long-poll cursor advances only after a batch is processed, and processed
message ids are persisted before execution. A crash before the cursor save
redelivers the batch, but the seen list prevents re-execution. A crash during a
turn leaves `processing`, which is quarantined rather than repeated.

## Backup, restore and migration

Everything is plain files. Stop the service, then copy:

```sh
systemctl --user stop nico-agents
tar czf nico-backup.tgz \
  -C ~/.local/share nico-agents/credentials \
  -C ~/.local/state nico \
  -C ~/ nico-documents \
  -C ~/.config nico-agents
```

Restore the same directories on the target host (same layout and permissions),
install the binary, then start the service. Credentials, cursor, seen ids,
sessions and documents move together; no export/import step exists.

Corrupted session tail: Nico refuses to load a session with a truncated last
line rather than deleting data. Stop the service, copy the file, inspect the
last line, then either remove the partial final line or restore a backup. Tool
records live next to sessions as `<session>.tools.jsonl`.

## Data limits

Sessions are append-only JSONL, loaded from at most the trailing 1 MiB and last
20 turns. Files are not rotated yet. Tool start/finish events are in
`<session>.tools.jsonl`. There is no automatic context compaction, memory
extraction or archiving.

## Security notes

- Incoming messages, documents and tool output are untrusted data.
- `write_doc` is disabled unless `allow_write`/`NICO_ALLOW_WRITE` is enabled, and
  only creates new files (never overwrites).
- No shell tool exists. Tool access is limited to the document root via
  capability-based file descriptors.
- Directory contents must be trusted: hard links or bind mounts inside the
  document root could expose other files. Do not put secrets there.
- Session, tool and quarantine files contain sensitive conversation data.

## Verification status

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
and `cargo build --release` pass. The suite has 53 tests:

- DeepSeek and OpenAI HTTP/SSE: fragmented events, truncation, tool-call round
  trips through the real agent loop, HTTP errors, timeout, transient retry.
- OpenAI refresh: expiry, rotation, concurrent callers refreshing once, re-read
  after lock, failed refresh preserving credentials, uncertain refresh not
  retried, one 401 refresh-and-retry, repeated 401 asking for login.
- iLink: request headers/body, error classes, recovery of every phase,
  duplicates, lost-cursor redelivery, quarantine list/show/discard/retry, one
  bad message not blocking the next.
- Lifecycle: shutdown during long poll, backoff, model call, send; unknown send
  not resent after restart; transient outage recovery; model failure not
  stopping the service; binary SIGINT/SIGTERM; second receiver rejected.
- Isolation: 0700/0600 session and credential files, credential/document
  overlap rejection.

Live checks performed with the release binary: DeepSeek and OpenAI text calls
with cross-process continuation; WeChat document-tool replies on both providers
and continuation after receiver restart.

Finite soak test (mock provider and iLink, release binary): 16 continuous
messages, 16 model calls and 16 replies, an 8 s HTTP 503 outage followed by
automatic recovery, then SIGTERM. Measured: idle RSS ~5.5 MB, load RSS ~5.65 MB
(no growth across the run), idle CPU ~0.3%, load CPU ~0.5%, binary 5.9 MB,
SIGTERM exit ~0.05 s. Measurements are single-host and short-duration.

Not verified: a real (non-mock) OpenAI token refresh has not occurred yet; the
protocol path is covered by mocks and will refresh naturally when the access
token expires. Long outages beyond the test window are handled only by the
bounded backoff loop. Known limitations: at-most-once delivery for ambiguous
sends; text WeChat messages only; other-owner bind, media and multi-account are
out of scope; session files grow without rotation; no context compaction,
memory extraction or archiving.

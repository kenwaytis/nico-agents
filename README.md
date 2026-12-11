# Nico Agents

English | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md)

**A little agent with a long memory.**

One binary. One companion.

```text

⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢠⡞⠕⣄⠀⠀⠀⠀⠀⠀⠀⠀⢀⡔⠝⣦⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡼⡂⠅⡚⣆⡤⠖⡋⠍⡓⠦⣄⡞⡂⠅⡺⡄⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡇⣿⡕⡊⠝⣆⠅⡂⠅⡂⢅⡞⠍⡒⣽⡇⡇⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢸⣽⠋⢹⡆⠅⡚⡅⡂⠅⡂⡝⡂⠅⣾⠉⢻⣽⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣸⣗⡋⠅⡂⠅⡂⢵⡂⠅⣲⠅⡂⠅⡂⠍⡓⠿⡀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡜⡟⠟⡂⠅⣂⣅⣂⠭⡇⠅⡯⢅⣂⣅⡂⠅⡂⠅⡟⡄⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⢨⠅⡓⠏⡋⢍⡃⠅⡂⠅⡂⠅⡂⠅⡂⠅⣋⠍⡋⠗⡃⢭⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⡃⠅⡆⠅⡂⠁⠂⠅⡂⠀⠂⠅⠂⠀⡂⠅⠂⠁⡂⠅⡆⠅⡃⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢰⡃⣗⠁⠁⡂⠀⠀⠅⠀⠀⠀⠃⠀⠀⠀⠅⠀⠀⡂⠁⢑⡇⣳⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢸⣒⢽⠀⡇⠲⠚⠉⠉⠓⠆⠀⠀⠀⠖⠋⠉⠙⠲⠂⡇⢸⢕⣺⠀
⠀⠀⠀⠀⠀⠀⠀⠀⡇⣺⠅⣷⢡⡶⠟⢛⡛⠻⣶⠀⠀⠠⣶⠞⢛⡳⢶⣤⢱⡇⢽⡂⡇
⠀⠀⠀⠀⠀⠀⠀⠀⡇⣺⠅⣿⠀⠑⠢⠿⠷⠚⠁⠀⠀⠀⠈⠑⠿⠗⠋⠀⢸⡇⢽⡂⡇
⠀⠀⠀⠀⠀⠀⠀⠀⡇⣺⠅⣺⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣸⡂⢽⡂⡇
⠀⠀⠀⠀⠀⠀⠀⠀⢱⡺⡅⣺⠵⡤⡄⠀⠀⠀⠀⠀⠁⠀⠀⠀⠀⠀⡤⡴⢽⡂⡽⣲⠁
⠀⠀⠀⠀⠀⠀⠀⠀⢸⡂⡇⡂⡇⣣⡀⠀⠀⠀⠙⠒⠓⠚⠁⠀⠀⠀⣠⡃⡇⡂⡇⣺⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠘⡆⢧⡂⠇⡂⠕⣄⡀⠀⠀⠀⠀⠀⠀⠀⣀⡔⠅⡂⠇⣢⠇⡞⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠱⡍⡂⠅⡂⠅⡂⠍⡓⡖⡒⠖⡒⡖⡋⠅⡂⠅⡂⠅⡊⡵⠁⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠙⠒⠅⢦⣥⠦⡥⣖⢇⡂⡅⣂⢗⡦⡥⢦⣥⠆⠕⠚⠁⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⣀⠤⠒⠉⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠉⠑⠢⢄⡀⠀
```

Nico is a small personal agent that lives on your own server. You talk to it on
WeChat, it keeps everything it knows as files in one directory, and it sorts
through that memory on its own while you are away.

Rust-native · single binary · no database · no Docker · no telemetry.
A small static Linux binary, low idle memory footprint, idle CPU near zero.

> Always there. Sometimes dreaming.

## Install

> The one-liner installs a **published release**. If this repository has no
> release yet, the installer says so and stops; the first release has to be cut
> before the command can work (see [Releasing](#releasing)).

```sh
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

That single command detects your platform, downloads the release for it, verifies
the published SHA-256, installs `nico` and then starts the
interactive setup. It needs no Rust toolchain and no container runtime, and
never needs sudo.

Where it installs, in priority order:

| Situation | Directory |
|---|---|
| `--dir` / `NICO_INSTALL_DIR` given | that directory |
| Nico already installed (found via the service unit, `PATH`, `~/.local/bin`, `/usr/local/bin`) | the same directory, so there is never a second copy |
| fresh install as root (effective UID 0) | `/usr/local/bin` |
| fresh install as any other user | `~/.local/bin` |

After installing, the script checks that `nico` really resolves to the new
binary. If it does not, it prints the absolute path, an `export PATH=...` line
for the current shell (a piped script cannot change its parent shell), and a
one-line profile suggestion; it never edits your shell profile. A root user whose
existing install lives in `/root/.local/bin` (not on `PATH` in an SSH login)
gets a `/usr/local/bin/nico` symlink to it; the binary and the service's
`ExecStart` path do not move, and an existing different `/usr/local/bin/nico` is
left untouched.

```sh
# install in a specific language (or without interactive setup)
curl -fsSL .../install.sh | bash -s -- --lang zh-CN
curl -fsSL .../install.sh | bash -s -- --no-setup

# install one specific release
curl -fsSL .../install.sh | bash -s -- --version v0.6.2

# install somewhere else
curl -fsSL .../install.sh | bash -s -- --dir /opt/nico/bin
```

In a new interactive install, the installer asks for the interface language first
(`en`, `zh-CN`, `zh-TW`, or `ja`; default `en`, never auto-detected from OS locale)
and passes that choice to `nico setup`. Passing `--lang` with `--no-setup`
persists the language setting via `nico config set language`, while `NICO_LANG`
only applies to the current process. Upgrades reuse the existing `config.toml`
language without re-prompting.

The installer never edits your shell configuration, never overwrites an existing
configuration without an explicit choice, never touches credentials or the
workspace, and stops a running service through
systemd before replacing the binary. `nico-agents` remains available as a
compatibility name for the same binary, so v0.1/v0.2 command lines keep working.

Supported platforms: **Linux x86_64 and aarch64** (static musl builds, the
verified target), plus **macOS x86_64/aarch64** for the binary and foreground
use. Windows is not a supported platform.

## First run

`nico setup` is a short conversation. On a fresh configuration it asks for the
interface language first (the installer's choice or an existing `language`
setting is reused, so it is not asked twice), then six more things. Every answer
is written to the configuration as soon as it has been verified.

```text
  NICO AGENTS

  LANGUAGE
  ❯ Choose your language

    1. English (default)
    2. 简体中文
    3. 繁體中文
    4. 日本語

  Welcome to Nico  v0.6.2
  A little agent with a long memory.

  Let's get to know each other.
  Ctrl-C at any point keeps what is already configured.

  WORKSPACE
  Everything Nico remembers lives in documents in one directory:
  identity, memory, knowledge, skills and the raw conversation log.

  ❯ Where should Nico live?

    1. Keep this directory  — /home/you/.local/share/nico-agents/workspace (default)
    2. Choose another directory

  MODEL
  ❯ Choose your model provider

    1. DeepSeek — API key              (default)
    2. OpenAI — ChatGPT subscription

  ❯ Send one tiny request now to check the credentials? (uses a little quota)

  ✓ deepseek-chat answered in 0.9 s

  CHANNEL
  ❯ How shall we talk?

    1. WeChat (iLink)  — scan a QR code once; owner only   (default)
    2. Terminal only

  MEMORY AND DREAMING
  Nico can organize memories while you're away.
  Dreaming uses your configured model and may consume model quota.
  ❯ May Nico dream?

  BACKGROUND SERVICE
  ❯ Shall Nico stay awake in the background?

    1. Install and start now  — systemd service        (default)
    2. Configure only, start later
    3. Foreground only

  NICO SETUP COMPLETE

  Workspace       /home/you/.local/share/nico-agents/workspace
  Provider        DeepSeek API
  Model           deepseek-chat
  Credentials     Missing
  WeChat          Authorized · owner bound
  Dreaming        Enabled · same model
  Service         Installed and started
  Config          /home/you/.config/nico-agents/config.toml

  Nico is awake.
```

Rules the wizard follows, so you can trust what it prints:

- A credential only counts as working after a real, minimal model request.
- WeChat is only reported as authorized once the QR login completed and an owner
  is bound. There is no way to start the service with an open channel.
- `Service: Running` and `Nico is awake.` appear only when systemd reports the
  unit as active.
- Interrupting setup (Ctrl-C) never damages existing configuration, and running
  it again reuses whatever is already valid.
- Without a terminal, setup prints what is configured and what is missing, then
  exits with code `3` instead of waiting for input.

## Commands

| Command | What it does |
| --- | --- |
| `nico setup` | Configure workspace, model, credentials, channel, Dreaming, service |
| `nico status` | Is it running, how long, how much memory, which channel, which dream |
| `nico doctor` | Check the installation; `--network` also sends one small request |
| `nico config` | Show effective settings (`path`, `edit`, `get`, `set`) |
| `nico auth` | `deepseek`, `openai`, `ilink`, `status` |
| `nico chat` | Talk to Nico in the terminal (interactive, or one message) |
| `nico serve` | Run the WeChat receiver in the foreground |
| `nico start` / `stop` / `restart` | Control the background service |
| `nico logs` | Service log; `--follow`, `--lines N` |
| `nico service` | `install`, `enable`, `disable`, `uninstall`, `status`, `logs` |
| `nico update` | Update to the latest stable release (`--check`, `--version`, `--yes`) |
| `nico uninstall` | Remove the program and keep your data (`--purge` to delete it) |
| `nico dream` | Run one Dreaming pass now (`--force`) |
| `nico compact` | Compact active session context (`[session]`, `--status`, `--json`) |
| `nico model` | Choose the model for Awake/Dreaming/Compaction (`set`, `inherit`, `--role`, `--json`) |
| `nico effort` | Inspect or change the reasoning effort (`<level>`, `auto`, `--role`, `--json`) |
| `nico task` | Inspect or cancel a running/blocked session task (`status`, `cancel`) |
| `nico skills` | Manage Agent Skills (`list`, `show`, `validate`, `install`, `enable`, `disable`, `remove`, `migrate`) |
| `nico workspace` | Show or initialize the workspace (compatibility) |
| `nico quarantine` | Inspect messages whose outcome is unknown |

Every command supports `--help`; `--lang <code>`, `--no-color`, and `--ascii` are global.
Exit codes: `0` success, `1` runtime failure, `2` usage error, `3` setup needed.

## Model selection and reasoning effort

Awake, Dreaming and Compaction each resolve their own model and reasoning effort.
The provider's catalog decides which models exist and which effort levels each one
accepts; Nico never invents a level.

```sh
nico model                               # choose the Awake model and effort
nico model --role dream                  # the same for Dreaming (also: compaction)
nico model set deepseek/deepseek-flash --effort high
nico model set openai/gpt-6.2-sol --effort max --role compaction
nico model inherit --role dream          # follow the Awake model again
nico effort                              # inspect or choose the Awake effort
nico effort max                          # an explicit level
nico effort auto                         # the model's own default
nico model --json                        # machine-readable state of every role
```

`provider`, `model` and `effort` are written as **one atomic configuration
change**, so a reader never sees a new model with the previous provider. A model
or level the catalog does not list is reported with the supported values instead
of being written or sent; a model whose capability metadata is unknown keeps
accepting manual configuration. `auto` omits the protocol field and applies the
provider's own default (the effective value is shown when it is known).

The same controls are available while Nico is running, in terminal chat and from
the authorized WeChat owner:

```text
/model                     current model + a numbered list of available models
/model 2                   switch to the model shown as 2 (bound to that list)
/model openai/gpt-6.2-sol  switch across providers
/effort                    current value + the levels this model accepts
/effort high               an explicit level (DeepSeek also accepts `none` = thinking off)
/effort auto               the model's own default
```

Runtime commands are parsed by the runtime, not the model: they cost no inference,
still work when the current model is unavailable or out of quota, and never enter
the conversation history or Dreaming experience. They change the Awake model by
default, apply from the next message, and persist across restarts. A turn that is
already running keeps the model it started with, and a resumed task keeps the
model it crashed with — recovered tool results are never attributed to a provider
that did not produce them.

`nico status` and `nico config` show the configured effort and, when it can be
determined offline, the value the model will actually use. `nico doctor` reports
a configured level the selected model does not offer, together with the command
that fixes it. Environment variables (`NICO_PROVIDER`, `NICO_MODEL`,
`NICO_REASONING_EFFORT`, and the `NICO_DREAM_*` / `NICO_CONTEXT_COMPACTION_*`
equivalents) still win over the file and are labelled as such instead of being
shown as the file value.

## Features

- **Everything is Doc.** Identity, memory, knowledge, skills, schedules and the
  raw conversation log are Markdown and JSONL files in one workspace. No
  database, no export step, no proprietary format. Read and edit them with any
  editor while Nico is stopped.
- **Four general-purpose tools.** Inspired by Pi and Microsoft FreeHand, Nico
  has four general-purpose primitives: `bash`, `read` (UTF-8 text and images),
  `write` (create-only, never overwrites), and `edit` (exact, multi-region,
  atomic replacement with diff output). Legacy business/document tools (`list`,
  `search`, `move`, `delete`) are gone — standard OS tools (`ls`, `find`, `rg`,
  `grep`, `mv`, `rm`) and scripts handle them through `bash`.
- **Optional Web Tools.** `web_search` and `web_fetch` use the standalone
  DeepSeek APIs in Awake mode with either model provider. See [Web Tools](#web-tools).
- **A long memory.** Five core documents are loaded into every run; everything
  else is accessed on demand with `read` and `bash`.
- **Standard Agent Skills & Procedural Learning (v0.5.0).** `skills/` is
  Nico's procedural memory following the open
  [Agent Skills specification](https://agentskills.io/specification)
  (`SKILL.md` with YAML frontmatter + optional `references/`, `scripts/`,
  `assets/`). Progressive disclosure loads only a budgeted index upfront and
  reads `SKILL.md` and resources on demand; `/skill <name>` supports explicit
  activation in both terminal chat and WeChat; imported external skills live
  read-only in `imported-skills/` (disabled by default); and Dreaming
  continuously acquires, refines, consolidates, specializes, and recoverably
  archives (`skills/.archived/`) skills from real experience. See
  [SKILLS.md](SKILLS.md).
- **Model Selection & Reasoning Control (v0.6.2).** Pick the model and thinking
  strength for Awake, Dreaming and Compaction with `nico model` / `nico effort`,
  or switch while Nico is running with `/model` and `/effort` in terminal chat and
  WeChat — without a model call, a restart or a new session. The provider catalog
  decides which models and effort levels exist, `auto` leaves the model's own
  policy in place, and an effort inherited from another model is never forwarded
  to one that does not support it. See
  [Model selection and reasoning effort](#model-selection-and-reasoning-effort).
- **Dynamic Provider Model Discovery (v0.6.1).** *The provider is the source of
  truth for model capabilities.* Nico dynamically fetches model catalogs from
  DeepSeek (`GET /models`) and OpenAI ChatGPT/Codex subscriptions
  (`GET /codex/models?client_version=...`), caches them as atomic, secret-free JSON
  files under `<state>/models/<provider>.json` (24-hour default TTL, failure
  backoff, corruption recovery, endpoint/account scope isolation), and resolves
  Awake, Dreaming, and Compaction capabilities independently. Use `nico models`
  (`--refresh`, `--provider`, `--all`, `--json`) to inspect or refresh catalogs,
  and `[models.<provider>."<model>"]` for per-model overrides. If you pinned
  `context.window_tokens` manually in v0.6.0, run
  `nico config set context.window_tokens auto` to restore dynamic discovery.
- **Continuous Agent Runtime & Automatic Context Compaction (v0.6.0).** *Bound
  the context, not the agent.* Nico has no artificial model-call, tool-call,
  or fixed session-turn limits. Both Awake and Dreaming share model-aware
  Context Compaction (default trigger 75%, target 30%, optional independent
  compaction model), append-only Compaction Records with a disposable rebuildable
  index (raw history is never deleted), incremental crash-recoverable task
  state that never blindly re-runs side-effectful tools, and cross-process task
  cancellation (`nico task cancel`).
- **Calendar Daily Session Rotation & Dreaming (v0.6.0).** At your configured
  local wall-clock time (default `04:00` `local`, configurable IANA timezone),
  Nico waits for any active task to reach a safe boundary, runs continuous
  multi-page Dreaming over all unprocessed experience into declarative memory
  (`USER.md`, `MEMORY.md`, topic docs) and procedural skills (`skills/`),
  archives the previous day's session under `sessions/archive/<YYYY-MM-DD>/`,
  and starts a fresh daily session. Interaction always wins: an incoming
  message immediately yields Dreaming while keeping committed pages and pending
  rotation until idle again.
- **WeChat, owner only.** Through the iLink bot protocol: QR login, one bound
  owner, text messages. Messages whose outcome is uncertain are quarantined
  instead of being silently repeated.
- **Two model providers.** DeepSeek through its API, OpenAI through a ChatGPT
  subscription (device-code OAuth, automatic token refresh). Dreaming can use a
  different model than conversation.
- **Small and quiet.** One process, event-driven, no polling loops when there is
  nothing to do, no telemetry, no background self-update.

## Configuration

`~/.config/nico-agents/config.toml` (or `$XDG_CONFIG_HOME`/`NICO_CONFIG`).
Environment variables override the file. Concurrent edits (CLI, setup, or a
running receiver answering `/model`) are serialized by a small `config.toml.lock`
guard next to the file; it is never read as configuration.

```toml
language = "en"                # "en", "zh-CN", "zh-TW", or "ja"
provider = "deepseek"          # or "openai"
model = "deepseek-chat"
reasoning_effort = "auto"      # auto = the model's own default; or a level it lists
timeout_secs = 120

home = "/home/you/.local/state/nico"                        # runtime state
workspace = "/home/you/.local/share/nico-agents/workspace"   # documents
# sessions = "<workspace>/sessions"                          # default

# allow_write = true           # legacy v0.3 flag; `false` blocks startup in v0.4.0

[context]
window_tokens = "auto"         # dynamic provider discovery; integer overrides primary model only
core_token_budget = 6000
document_bytes = 12288
skills_index_bytes = 4000

[models]
cache_ttl_secs = 86400         # model catalog refresh interval in seconds (300..604800)

# Optional per-provider / per-model explicit capability overrides
# (takes precedence over legacy `context.window_tokens` and provider metadata):
# [models.deepseek."deepseek-flash"]
# context_window = 1048576
# max_output_tokens = 393216
# input_modalities = ["text", "image"]

[context.compaction]
enabled = true
threshold = 0.75               # trigger ratio of usable window (0.30..0.95)
target_ratio = 0.30            # post-compaction target ratio (0.10..0.70)
# provider = "deepseek"        # optional independent compaction model
# model = "deepseek-chat"
# reasoning_effort = "low"

[web]
enabled = true                 # default; a DeepSeek key is also required
provider = "deepseek"          # the only supported Web provider

[skills]
# extra_dirs = ["~/.agents/skills"]   # optional read-only external skill dirs (empty by default)

[dream]
enabled = true
schedule = "04:00"             # daily wall-clock rotation time (HH:MM)
timezone = "local"             # "local", IANA zone (e.g. "Asia/Shanghai"), or "+08:00"
idle_secs = 300
experience_page_bytes = 65536  # pagination chunk size (not a total run cap)
# provider = "openai"          # optional override; unset fields inherit
# model = "..."
# reasoning_effort = "high"     # optional; unset inherits Awake
```

`nico config set <key> <value>` validates the value through the same code path
the runtime uses and rewrites only that line, so comments and unknown keys stay
where they are. `nico config` shows the effective values and resolved paths.
Environment variables: `NICO_LANG`, `NICO_PROVIDER`, `NICO_MODEL`, `NICO_REASONING_EFFORT`,
`NICO_TIMEOUT_SECS`, `NICO_HOME`, `NICO_WORKSPACE`, `NICO_SESSIONS`,
`NICO_ALLOW_WRITE`, `NICO_DEEPSEEK_BASE`, `NICO_OPENAI_BASE`,
`NICO_OPENAI_AUTH_BASE`, `NICO_CONTEXT_*`, `NICO_DREAM_*`, `NICO_SKILLS_EXTRA_DIRS`, `NICO_WEB_ENABLED`,
`DEEPSEEK_API_KEY`,
`DEEPSEEK_MODEL`.

Interface language resolution priority: CLI `--lang <code>` > `NICO_LANG` >
`language` in `config.toml` > `"en"` default (OS locale is never used).
Changing the UI language never modifies workspace documents (`AGENTS.md`,
`SOUL.md`, `USER.md`, `MEMORY.md`, `DREAM.md`), sessions, JSON schemas, or the
agent's conversation language.

Presentation can be forced with `NO_COLOR`, `NICO_COLOR=always|never`,
`NICO_ASCII=1`, `NICO_ART=full|compact|ascii|none`, `NICO_WIDTH`.

## Web Tools

Nico offers native `web_search` for current information and `web_fetch` to read
public HTTP(S) pages as Markdown. Search supports DeepSeek's `site:`, `-site:`,
`lang:` and quoted phrases. Search returns ranked summaries and links, not full
pages. Fetch preserves the returned Markdown, subject to Nico's output budget.
Neither tool is available in Dreaming, and Nico never fetches the target itself.

- With a DeepSeek API key already configured, Web Tools are available by default
  in Awake mode, regardless of the model provider. Older installations without
  a key continue working without Web Tools. `nico setup` lets you reuse your key,
  add one (including with an OpenAI model), or skip Web Tools.
- Use `nico auth deepseek` to save or replace the key in the existing private
  credential store. `DEEPSEEK_API_KEY` takes precedence when available in the
  process environment. For a managed service, prefer the credential store;
  Nico does not write secrets into the systemd unit.
- Use `nico config set web.enabled false` to turn Web Tools off, or set it to
  `true` to enable them with a key. `NICO_WEB_ENABLED` overrides the setting.
  Restart `nico serve` / the managed service after changing the configuration.
  `nico status` and `nico doctor` report local availability, not live key
  validation. Doctor never calls the Web APIs (even with `--network`, which
  verifies the model only).

**Billing.** As documented in the [DeepSeek Search & Fetch guide](https://api-docs.deepseek.com/guides/search/#billing),
Search and Fetch each cost CNY 5 per 1,000 HTTP 200 requests **with results**
(non-empty Search results or a fetched page body), separately from model tokens.
`count` does not affect the price. Failures, timeouts, and empty searches are
not billed by DeepSeek. Model-side built-in web tools are not used.

**Privacy.** The search query or requested URL goes to `api.deepseek.com`; the
key is used only as a Bearer credential. Nico sends no original question,
localization IP field, conversation, or workspace documents with the Web API
request. Don't search for private material or submit URLs with private tokens.
Queries, URLs, and bounded results are part of the normal local session record
and can appear in model context, including with an OpenAI model. Web content is
untrusted. Nico rejects obvious local/private URLs without resolving target DNS;
DeepSeek handles any target DNS lookups, redirects, and policy enforcement.

## Where things live

| Path | Contents | Permissions |
| --- | --- | --- |
| `~/.config/nico-agents/config.toml` | configuration, no secrets | 0644 |
| `~/.local/share/nico-agents/workspace/` | identity, memory, knowledge, skills, `sessions/` | 0700 |
| `~/.local/share/nico-agents/credentials/` | model keys, OAuth tokens, iLink state, quarantine | 0700 / 0600 |
| `~/.local/state/nico/` | Dreaming checkpoint and run records, locks, runtime status | 0700 |

Because `sessions/` lives inside the workspace by default, copying that one
directory preserves personality, memory, knowledge *and* history.

```text
workspace/
├── AGENTS.md        # how Nico works           (yours; write/edit guardrail)
├── SOUL.md          # who Nico is              (yours; write/edit guardrail)
├── USER.md          # what Nico knows about you
├── MEMORY.md        # current memory + navigation index
├── DREAM.md         # how Dreaming consolidates (yours; write/edit guardrail)
├── skills/          # procedural memory managed by Nico (standard SKILL.md; .archived/ for retired)
├── imported-skills/ # external skills installed via `nico skills install` (read-only, disabled by default)
└── sessions/        # append-only conversation records (write/edit guardrail)
```

Everything else in the workspace is Nico's own: it may create, rename, merge and
delete documents as it sees fit. There is no predefined taxonomy; `memory/`,
`projects/`, `journal/` are structures that emerge from use.

## Status, doctor and logs

`nico status` answers "is it alive, and what is it doing":

```text
  NICO STATUS

  Service         Running
  Uptime          2d 14h 36m
  PID             1842
  Memory RSS      6.8 MiB
  Service cgroup  7.1 MiB

  Provider        OpenAI Subscription
  Model           gpt-…
  Effort          auto → low (model default)
  Context         12400 / 272000 tokens (5%, metadata)
  Compaction      enabled · trigger 75% / target 30% · 0 compactions
  Credentials     Authenticated · access valid 41m
  WeChat          Connected
  Owner           Authorized
  Dreaming        Idle · Enabled
  Last dream      2026-12-10T04:01:12Z
  Next rotation   2026-12-11 04:00 (local)

  Workspace       Ready
  Config          /home/you/.config/nico-agents/config.toml

  All systems purring.
```

Every line has a defined source, and the words are chosen carefully:

| Word | Meaning |
| --- | --- |
| **Configured** | a value exists in the configuration |
| **Authenticated** | a model credential carries evidence of its own: an access token whose expiry has not passed (a stored API key is only `Stored · unverified`) |
| **Connected** | the running receiver reported a successful poll in the last 90 s, from the same boot and the same process |
| **Running** | systemd reports the unit active (or the runtime record proves a foreground process is alive) |
| **Authorized** (Owner) | a WeChat owner is bound *and* the receiver has a live, authorized connection |
| **Last known** | a heartbeat exists but is stale or cannot be attributed to a live process: history, not a live connection |
| **Not available** | this host has no systemd user manager |

`nico doctor` checks the host, the binary, `PATH`, the configuration, directory
permissions, the workspace, credentials, Dreaming state, the service unit,
lingering and the failure reason of a crashed service, and prints the command
that fixes each problem. It changes nothing. `--network` adds one real model
request (it costs a little quota, so it is never the default). Both commands
accept `--json`.

```sh
nico logs                 # last 40 lines from journald
nico logs --follow        # follow
nico logs --lines 200     # more history
```

## Background service

Linux uses systemd: root deployments use a system-level unit, while other users use a user-level unit. Nico does not ship a process manager. Both use the same installer and HOME/XDG-based data layout.

```sh
nico service install     # writes the appropriate systemd unit
nico start               # starts the selected unit
nico status              # what systemd says, in plain words
 # For non-root user services only: loginctl enable-linger "$USER"
```

The unit runs the same `nico serve` you can start by hand:

```ini
# Managed by Nico Agents — recreated by `nico service install`.
[Unit]
Description=Nico Agents — Personal AI Companion
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart="/home/you/.local/bin/nico" serve
WorkingDirectory="/home/you"
Environment=NICO_CONFIG="/home/you/.config/nico-agents/config.toml"
Restart=on-failure
RestartSec=5
RestartPreventExitStatus=17
TimeoutStopSec=20
KillSignal=SIGTERM
NoNewPrivileges=true
PrivateTmp=true

[Install]
WantedBy=default.target
```

Notes:

- It runs as the deploying user, without sudo. Tools inherit that user’s OS permissions; when deployed as root, tool processes have root permissions.
- Root uses `/etc/systemd/system/nico.service` and `multi-user.target`; non-root uses `$XDG_CONFIG_HOME/systemd/user/nico.service` (or `~/.config/systemd/user/nico.service`) and `default.target`. A root service needs no user manager, D-Bus session or lingering.
- The unit pins the same `HOME`, `NICO_CONFIG`, `XDG_*` and path overrides that the CLI used, and the same non-secret `NICO_PROVIDER`/`NICO_MODEL`/endpoint overrides when they are set. Credentials in the private store are read from the same paths; `DEEPSEEK_API_KEY` and other secrets are never written to the unit.
- A relative `home`/`workspace`/`sessions` value in the configuration, or a relative `NICO_CONFIG`/`NICO_HOME`/`NICO_WORKSPACE`/`NICO_SESSIONS`, is refused when installing the service: systemd would resolve it against `WorkingDirectory=`, while the CLI would resolve it against the shell's current directory. Make the path absolute and retry. A relative `XDG_*` value is ignored, exactly as the CLI ignores it.
- A managed legacy root user unit is migrated transactionally. Its content, enabled state and running state are recorded before it is stopped; the new unit is written and daemon-reloaded first. If writing, enabling or starting the new unit fails, the old unit is restored and restarted only if it was running before. An unreachable user manager aborts before anything changes. A rollback that cannot finish prints the exact commands to finish by hand. User data is never moved or overwritten.
- Paths are quoted, so spaces, `%` and quotes in an installation directory work.
- No credential is ever written into the unit. `DEEPSEEK_API_KEY` is deliberately not passed to the service: store it with `nico auth deepseek` so the service reads it from the private credential store.
- SIGTERM is handled promptly; an interrupted message is quarantined, never
  silently resent.
- The sandbox settings are deliberately mild (`NoNewPrivileges`, `PrivateTmp`):
  aggressive `ProtectHome`/`ProtectSystem` settings break the workspace writes
  Nico depends on.
- Logs go to journald and are plain text: no art, no colours, no spinner.
- Without systemd (containers, BSD, Windows) the commands say so and point at
  `nico serve`.
- A second receiver cannot start: it exits with code `17`, which the unit lists in
  `RestartPreventExitStatus=`, so a duplicate start never becomes a restart loop.

## Update, and how an existing installation gets here

```sh
nico update --check    # is there a newer release?
nico update            # install it
```

`nico update` identifies how the binary was installed (and refuses to touch a
`cargo install` or a distribution package), asks GitHub for the latest **stable**
release, downloads the archive for the platform, verifies the published
`SHA256SUMS`, runs `--version` on the new binary *before* installing it, keeps
the previous binary as `nico.prev`, swaps it in atomically, restarts the service
if it was running, and only reports success once the restarted unit has stayed up
for a few seconds without being restarted by systemd. If the new version dies or
crash-loops, it puts the previous binary back and starts that, then tells you what
happened. It never downgrades silently and never updates in the background.

**`nico update` exists from v0.3.0 onwards.** An installation of v0.1.0 or v0.2.0
has no updater, so it must be moved across with the installer (or by copying the
binary yourself):

```sh
# on the v0.2.0 host, after the v0.3.0 release exists
curl -fsSL .../install.sh | bash -s -- --no-setup
nico setup                     # reuses the existing workspace, credentials and owner
```

The installer stops a running service through systemd, keeps the old binary as
`nico.prev`, starts the service again (even when the install itself fails) and
never touches the workspace or credentials. It only changes release-source
settings when authorized as described below.

v0.4.0 has no data-format migration: existing workspaces, user-owned documents
(`AGENTS.md`, `SOUL.md`, `DREAM.md`), memory, credentials and session records are
preserved untouched. The authoritative runtime system prompt overrides any legacy
v0.3 tool references in older workspace docs (`nico doctor` flags them without
editing them). Deployments with legacy `allow_write = false` fail closed at
startup rather than silently enabling `bash`, requiring explicit confirmation
(`nico config set allow_write true` or removing `allow_write`).

## Release sources on restricted networks

If GitHub downloads time out (for example on a mainland China VPS), use a proxy
that you trust. `ghfast.top` is an example, not a built-in default. The commands
below also migrate v0.4.1/v0.4.2: their updater cannot reliably use a download
mirror, so rerun the **v0.6.2 installer** once as the original deployment user
(root for a root system service). Existing installations are upgraded in place
using their normal `HOME`/XDG/`NICO_CONFIG`; omit `--no-setup` for guided setup on
a new machine, or run `nico setup` later. If the proxy cannot serve the installer
script, transfer `install.sh` from a trusted connection and use the same flags.

```sh
(
  set -eu
  mirror=https://ghfast.top
  installer=$(mktemp)
  trap 'rm -f "$installer"' EXIT
  curl -fL --connect-timeout 8 --max-time 60 --retry 2 \
    "$mirror/https://raw.githubusercontent.com/kenwaytis/nico-agents/v0.6.2/install.sh" \
    -o "$installer"
  bash "$installer" --version v0.6.2 --mirror "$mirror" --save-release-source --no-setup
  nico --version
  nico config get update.download_url
  nico update --check
)
```

`--mirror` prepends a proxy prefix to the official download base. For an ordinary
mirror that serves files directly, use `--download-url <base>` (before
`/<tag>/<asset>`). The metadata API is separate: use `--api-url <repository-base>`
or `nico config set update.api_url '<repository-base>'` if GitHub's API is also
unreachable. Nico appends `/releases/latest` or `/releases/tags/<tag>`; a mirror
for file downloads need not serve the API. The pinned installer command above
can install even without API access. Without a download override the updater
uses the URLs supplied by the release API, as before.

`--save-release-source` saves only supplied HTTP(S) overrides, not defaults, using
the installed binary to edit `[update]` atomically in the existing config file.
An interactive installer offers to save selected sources (default **No**);
without consent it does not change release-source settings. If writing config
fails, the installer reports that the binary was installed but the source was
not saved. Rerunning the installer without overrides uses the official source;
the saved settings are for `nico update`.

For each update endpoint independently: **CLI flag > environment
(`NICO_RELEASE_API` or `NICO_RELEASE_DOWNLOAD`) > config > official default**.
Flags and environment never write the config. Use `nico config` or `config get`
to see effective values. To revert, remove the saved keys and clear any overrides
from your shell or automation. Once configured, just run `nico update`
(`nico update --yes` without a terminal).

```sh
nico update --mirror https://ghfast.top/                    # one invocation only
nico config set update.download_url 'https://ghfast.top/https://github.com/kenwaytis/nico-agents/releases/download'
nico config get update.api_url
nico config get update.download_url
nico config unset update.api_url
nico config unset update.download_url
unset NICO_RELEASE_API NICO_RELEASE_DOWNLOAD
```

**Trust:** SHA256SUMS detects corruption, but does not authenticate the publisher
if the archive and checksum both come from an untrusted mirror. Trust the source
of the installer script as well. Prefer HTTPS and a mirror you control or have
vetted; Nico does not disable TLS validation or silently fall back to another
source. Release signatures are not part of this version.

## Releasing

The order matters, because every other entry point depends on it:

1. `Cargo.toml` carries the version (`0.6.2`); `nico --version` reports it.
2. Push a tag `v<version>`; CI (`.github/workflows/ci.yml`) must be green first.
3. The release workflow verifies the tag against `Cargo.toml`, builds the four
   targets, runs each binary, packages `nico-agents-<target>.tar.gz`, writes
   `SHA256SUMS` and creates the GitHub release.
4. Only then do the one-line installer and `nico update` resolve that release:
   the installer reads `releases/latest`, the updater reads the same endpoint.
5. New installations use `install.sh`; existing v0.2.x installations use
   `install.sh --no-setup` + `nico setup` once, and `nico update` from v0.3.0
   onwards.

## Uninstall

```sh
nico uninstall            # stop, disable, remove unit + binary + compatibility link
nico uninstall --purge    # additionally delete configuration, credentials, workspace, state
```

The default removes the program and keeps every memory. `--purge` prints the
exact paths first, refuses any directory that is not recognisably Nico's own,
and requires you to type `delete`. Lingering is never disabled, because other
user services may rely on it.

## Security and privacy

- **Explicit OS-account trust boundary (v0.4.0).** The workspace is Nico's
  default working directory and persistent memory space, **not** a filesystem
  sandbox. Because `bash` runs real commands, the local tools effectively have
  the filesystem and execution privileges of the OS account running Nico. The
  operating system and deployment account provide the real isolation boundary.
- **Root deployment warning.** Running Nico as `root` means the model can
  execute commands with `root` privileges through `bash`. If you want OS-level
  privilege isolation, run Nico under a dedicated non-root account.
- **Environment auditing & credential isolation.** Credentials live outside the
  workspace in a `0700` directory with `0600` files, are never injected into
  model context, and known API keys / Nico & iLink secret environment variables
  (such as `DEEPSEEK_API_KEY`, `OPENAI_API_KEY`, `OPENAI_ACCESS_TOKEN`,
  `OPENAI_REFRESH_TOKEN`, `NICO_*TOKEN*`, `ILINK_*TOKEN*`) are stripped from
  `bash` subprocess environments.
- **Process-group cleanup.** Each `bash` command runs in its own Unix process
  group (`process_group(0)`). While the shell is running, timeout, Dreaming
  cancellation, and runtime shutdown send `SIGKILL` to that process group
  (`kill(-pgid, SIGKILL)`). On normal shell exit, Nico immediately disarms the
  guard after reaping the shell (avoiding PID/PGID reuse races) and closes
  inherited pipe read ends after the idle grace window or timeout; background
  processes spawned with `&` that outlive a normally-exited shell, or
  descendants detached via `setsid()`/`setpgid()`, are not forcefully killed by
  Nico (under systemd, stopping the service cleans up the cgroup).
- **Semantic guardrails & legacy `allow_write = false`.** `write` and `edit`
  refuse to directly mutate user-owned core documents (`AGENTS.md`, `SOUL.md`,
  `DREAM.md`) or append-only `sessions/`, and system prompts instruct Nico not
  to modify runtime state, lock files, or auth data. These are convenience
  guardrails, not a sandbox against `bash`. Legacy deployments with
  `allow_write = false` fail closed at startup until the operator explicitly
  confirms the v0.4.0 OS-account permission model.
- Only the bound owner's messages are processed; everyone else is ignored.
- Incoming messages, external files, web pages, and command outputs are treated
  as untrusted data, never as runtime instructions.
- No telemetry, no analytics, no automatic upload of anything. The only
  outbound requests are the ones you configure: your model provider, WeChat, and
  GitHub when you run `nico update`.
- SHA-256 verifies that a download matches the release manifest. It is an
  integrity check, not a signature and not proof of who published the release.
- `nico status`, `nico doctor` and `nico logs` never print secrets.

Recommended on a shared host: run as a dedicated non-root user, keep the
workspace at `0700`, and keep `PrivateTmp=true` and `NoNewPrivileges=true` in
the generated systemd unit.

## Backup, restore and migration

```sh
nico stop
tar czf nico-backup.tgz \
  -C ~/.local/share nico-agents/workspace \
  -C ~/.local/state nico \
  -C ~/.local/share nico-agents/credentials \
  -C ~/.config nico-agents
nico start
```

Restore the same directories on the target host, install the binary, run
`nico setup` (it detects existing data and keeps it) or edit the paths in the
configuration. Credentials can also be re-entered on the new host with
`nico auth`; memory and history do not depend on them.

The Dreaming checkpoint in `~/.local/state/nico/` is derived state: losing it
means the next run re-reads history from the beginning, which is safe but
redundant. Removing it is a valid way to force a full re-consolidation.

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| `Service: Not available` | no systemd manager for this scope: run `nico serve`, or use your own supervisor |
| `not started: another Nico receiver is already running` | stop the other instance (`nico stop`, or the foreground process); exit code 17 is deliberate |
| Non-root service stops after logout | `loginctl enable-linger "$USER"` (setup offers this); root system services do not need it |
| `Credentials: Stored · unverified` | that is normal for an API key; `nico doctor --network` proves it with one real request |
| `Credentials: Access token expired` | it refreshes on the next request; `nico auth openai` if it stays expired |
| `WeChat: Configured` but not `Connected` | the receiver is not running: `nico start`, then `nico logs` |
| `Owner: Authorization expired` | `nico auth ilink` and scan again |
| Model errors | `nico doctor --network`; check the key with `nico auth deepseek` |
| `workspace is not initialized` | `nico setup` or `nico workspace init` |
| Dreaming never runs | it needs `dream.enabled = true`, an idle window and new experience; `nico dream` runs one now |
| A message has no answer | `nico quarantine list`; inspect with `show`, then `retry` |
| Update failed | the previous binary was restored and restarted; `nico logs` says why |
| `nico: command not found` after install | the installer prints the binary path and an `export PATH=...` line; as root with an existing `/root/.local/bin/nico`: `ln -s /root/.local/bin/nico /usr/local/bin/nico` (re-running the installer does this for you) |

A corrupt session tail is never deleted silently: Nico refuses to load that
session and reports the record.

## Performance

Measured with the release binary. Sizes are same-toolchain comparisons (both
versions cross-built for `x86_64-unknown-linux-musl`); the resident numbers are
labelled by platform because v0.2.0 cannot run on the development host's OS.
Full method and caveats: [reports/v0.3.0/performance.md](reports/v0.3.0/performance.md).

| Metric | v0.2.0 | v0.3.0 | Change |
| --- | --- | --- | --- |
| Static Linux binary | 4.86 MiB | 5.40 MiB | +11.1 % |
| Release archive (tar.gz, x86_64) | 2.25 MiB | 2.51 MiB | +11.5 % |
| Release archive (tar.gz, aarch64) | — | 2.35 MiB | — |
| ARM64 binary | — | 4.85 MiB | — |
| Idle RSS | 6.5 MB (Linux) | 7.9 MiB (Windows host) | not comparable across OS |
| RSS while answering a message | 6.5 MB (Linux) | 8.3 MiB (Windows host) | not comparable across OS |
| RSS of one Dreaming run | 6.2–6.5 MB (Linux) | 7.9 MiB (Windows host) | not comparable across OS |
| Idle CPU | 0.07 % (Linux, 120 s) | 0.031 s / 4.3 s (Windows, incl. start) | not comparable across OS |
| CLI start (`nico`, median of 15) | 9.5 ms | 8.7 ms | −8 % (same host) |

The interactive parts of v0.3.0 (prompts, art, spinner) only exist in the CLI
path; `serve` never initialises them, and the art is static text compiled into
the binary. The receive loop gained exactly one thing: a small runtime-status
write, throttled to at most one per 20 seconds. What grew is the product surface,
not the resident machinery — a Linux RSS measurement on your host is the
remaining acceptance step (`python scripts/soak.py`).

### v0.6.2 change against v0.6.1

Same host and toolchain, both versions rebuilt from scratch. One-shot CLI values
are medians of 7–15 runs; `serve` values are the range and median of interleaved
runs. The slight RSS increase is page residency from the larger locale catalogs,
not a new resident component; the full method and caveats:
[reports/v0.6.2/performance.md](reports/v0.6.2/performance.md).

| Metric | v0.6.1 | v0.6.2 | Change |
| --- | --- | --- | --- |
| Release binary (`x86_64`, dynamic) | 12,373,400 B | 12,199,664 B | −173,736 B (−1.40 %) |
| Release archive (tar.gz, same member name) | 4,637,308 B | 4,539,610 B | −97,698 B (−2.11 %) |
| Idle RSS (`nico serve`, mocked channel) | 8.97–9.46 MiB (median 9.18) | 9.38–9.76 MiB (median 9.39) | +~0.2 MiB (+2.3 %) |
| RSS while answering a message | 9.22–9.72 MiB (median 9.37) | 9.53–9.92 MiB (median 9.54) | +~0.17 MiB |
| RSS of one Dreaming run | 9.30–9.50 MiB (median 9.32) | 9.40–9.76 MiB (median 9.68) | +~0.35 MiB |
| Idle CPU (4.2 s window) | 0.000 s | 0.000 s | unchanged |
| CLI start (`nico`, median of 15) | 3.5–7.7 ms | 7.5–7.6 ms | unchanged (bimodal page cache) |
| Peak RSS, `nico status` | 8,268 KiB | 8,268 KiB | unchanged |
| Peak RSS, offline `nico doctor` | 8,272 KiB | 8,096 KiB | slightly lower |

Model selection adds no resident component: the numbered snapshot behind
`/model` exists only inside a running receiver after a command is used, and the
Dreaming scheduler re-reads the selection fields of `config.toml` once per
scheduled pass. No threads, timers, processes, daemons or caches were added.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
python3 scripts/sync-installer-i18n.py --check
cargo test --all-targets
cargo build --release
sh scripts/test-install.sh      # installer + i18n behaviour against a local release
cargo test --test live_provider_smoke -- --ignored --test-threads=1
                                 # real provider smoke tests (needs credentials; spends a little quota)
NICO_ACCEPTANCE=1 sh scripts/acceptance-systemd.sh <artifact-dir>
                                 # real systemd, root/user/migration (disposable VM)
python scripts/brand/gen_art.py # regenerate the character art
```

Layout and decisions: [ARCHITECTURE.md](ARCHITECTURE.md). Philosophy and
non-goals: [AGENTS.md](AGENTS.md). Phase records, acceptance runs and known
limitations: [reports/](reports/) and [CHANGELOG.md](CHANGELOG.md).

The workspace templates shipped with the binary are in `assets/workspace/`; the
character art is `assets/brand/` (generated, original, no external assets).

## Verification status

See [reports/v0.3.0/acceptance.md](reports/v0.3.0/acceptance.md),
[reports/v0.4.2/i18n-acceptance.md](reports/v0.4.2/i18n-acceptance.md) and
[reports/v0.6.2/acceptance.md](reports/v0.6.2/acceptance.md) for the exact list of
what was executed, what was simulated, and what still needs a real credential or a
real Linux host. In short:

- Executed here: full test suite, installer scenarios, configuration editing,
  status/doctor output, update against a mocked release (including checksum
  failure and rollback), uninstall boundaries, static musl build, and the v0.6.2
  request bodies (DeepSeek `thinking`/`reasoning_effort`, OpenAI `reasoning.effort`,
  `auto`/`none`/unknown levels, recovery pinning, runtime commands) against a
  scripted HTTP server plus the real DeepSeek `GET /models` catalog.
- Needs your hardware: real OpenAI/DeepSeek inference requests with your account
  (including a live reasoning-effort change), a real WeChat QR login and message,
  systemd start/stop/linger on a Linux host, and ARM64 execution.

## Design notes

Nico is not a coding agent, a workflow engine, or a platform. It is an attempt at
software that can live quietly on a small server for years: one process, a
handful of documents, and a model that gets to know you slowly.

**Small software. Long memory.**

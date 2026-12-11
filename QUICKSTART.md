# Nico Agents — quick start

Nico is a small personal agent that lives on your own server: one binary, one
workspace directory, WeChat as the channel, and a long memory kept as plain
Markdown.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

The installer lets you choose an interface language first when run interactively (`en`, `zh-CN`, `zh-TW`, `ja`; English by default, never auto-detected from OS locale), downloads the release for your platform, verifies its SHA-256, installs `nico` and then runs the interactive setup. No sudo, no Rust toolchain, no Docker. The directory is `/usr/local/bin` for root, `~/.local/bin` for other users, or the existing installation's directory when Nico is already installed (`--dir` overrides all). If `nico` is not found afterwards, the installer prints the absolute path and the `export PATH=...` line to use. Root and ordinary users run the same command; configuration and memory follow that user's HOME/XDG directories.

> **Security note (v0.4.0):** Nico includes a general-purpose `bash` tool that runs with the OS permissions of the deploying user. Running as `root` means Nico can execute commands with `root` privileges; use a dedicated non-root account if you want OS-level isolation.

Install in a chosen language, without the setup step, or a specific release:

```sh
curl -fsSL .../install.sh | bash -s -- --lang zh-CN
curl -fsSL .../install.sh | bash -s -- --no-setup
curl -fsSL .../install.sh | bash -s -- --version v0.6.2
```

Switch or inspect the interface language at any time (priority: `--lang` > `NICO_LANG` > `config.toml` > `en`):

```sh
nico config set language ja
nico --lang zh-TW status
```

## If GitHub downloads time out

Use a proxy you trust (here `ghfast.top` is only an example). This works for a
first installation and is the one-time migration for v0.4.1/v0.4.2 when their
updater cannot reach GitHub. Run as the original deployment user and keep the
original HOME/XDG/`NICO_CONFIG` (root for a root-managed service).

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

Run `nico setup` after a fresh install. On an existing installation, the script
preserves your setup and reuses the installed binary's directory. After the
migration, run `nico update` as usual, or `nico update --yes` in automation.
To change only this run: `nico update --mirror https://ghfast.top/`. For separate
API configuration, removing a saved source, and the SHA-256 trust limitation,
see [Release sources on restricted networks](README.md#release-sources-on-restricted-networks).

## After the first run

```sh
nico status          # is it running, context usage, compaction, next rotation
nico models          # inspect or refresh dynamically discovered provider models
nico model           # choose the model and reasoning effort for Awake
nico effort          # inspect or choose the reasoning effort
nico compact         # manually compact active session context (or --status)
nico task status     # inspect running/blocked tasks (`nico task cancel` to stop)
nico logs --follow   # the service log
nico doctor          # what is misconfigured, and what to do about it
nico skills list     # inspect learned and imported Agent Skills
nico config          # every effective setting and the paths behind it
nico update          # move to the latest release
nico uninstall       # remove the program, keep the memories
```

## Switching model and reasoning effort

`nico model` chooses the model for Awake, Dreaming or Compaction from the live
provider catalog, together with the reasoning levels that model actually
supports; `nico effort` changes only the strength. You can also switch while
Nico is running, from terminal chat or WeChat (only the authorized owner):

```text
/model                     current model + a numbered list (bound to that list)
/model 2                   switch to the model shown as 2
/model openai/gpt-6.2-sol  switch across providers
/effort high               an explicit level
/effort auto               the model's own default
```

Runtime commands cost no inference and never enter the conversation history or
Dreaming experience. A running task keeps the model it started with, and all
changes persist across restarts. `auto` (the default) leaves the model's own
policy in place; a level the provider does not list for that model is reported
instead of being sent. `nico status`, `nico config` and `nico doctor` show the
configured and effective values. See
[Model selection and reasoning effort](README.md#model-selection-and-reasoning-effort).

## Agent Skills & Procedural Learning

Skills (`<workspace>/skills/`) are Nico's procedural memory following the open
[Agent Skills specification](https://agentskills.io/specification). Nico learns
and refines skills from real experience during Dreaming, discovers them via
progressive disclosure without restarting, and lets you invoke any enabled skill
explicitly with `/skill <name> [message]` in `nico chat` or WeChat. Import
third-party skills safely into read-only `imported-skills/` with
`nico skills install <local-dir>` and enable them after review with
`nico skills enable <name>`. See [SKILLS.md](SKILLS.md) for the full guide.

## Optional: search or read the web

With a DeepSeek API key, `web_search` and `web_fetch` are available in Awake
mode with either an OpenAI or DeepSeek model. Add a key through `nico setup`
or `nico auth deepseek`; an existing DeepSeek key is reused. Turn Web Tools off
with `nico config set web.enabled false` and restart any running service.
`nico doctor` reports configuration without exercising either Web API.

DeepSeek receives the query or URL, and results become part of your conversation
history and model context. Do not send private data or secret URLs. Search and
Fetch each cost CNY 5 per 1,000 successful requests with results under the
[published pricing](https://api-docs.deepseek.com/guides/search/#billing).
See the [Web Tools guide](README.md#web-tools) for details.

## Where things live

| Path | Contents |
| --- | --- |
| `~/.config/nico-agents/config.toml` | configuration (never secrets) |
| `~/.local/share/nico-agents/workspace/` | identity, memory, knowledge, skills, conversation records |
| `~/.local/share/nico-agents/credentials/` | keys, tokens and channel state (0700) |
| `~/.local/state/nico/` | Dreaming checkpoint, model catalog cache, run records, locks |

Everything except the credentials is a document you can read and edit with any
text editor, without Nico running.

## Documentation

The full manual — configuration, general-purpose tools (`bash`, `read`, `write`, `edit`), Dreaming, security, backup and
troubleshooting — is the repository README:

https://github.com/kenwaytis/nico-agents#readme

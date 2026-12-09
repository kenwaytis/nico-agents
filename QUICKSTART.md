# Nico Agents — quick start

Nico is a small personal agent that lives on your own server: one binary, one
workspace directory, WeChat as the channel, and a long memory kept as plain
Markdown.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

The installer downloads the release for your platform, verifies its SHA-256,
installs `~/.local/bin/nico` and then runs the interactive setup. No sudo, no
Rust toolchain, no Docker. Root and ordinary users run the same command; configuration and memory follow that user's HOME/XDG directories.

Install without the setup step, or a specific release:

```sh
curl -fsSL .../install.sh | bash -s -- --no-setup
curl -fsSL .../install.sh | bash -s -- --version v0.3.1
```

## After the first run

```sh
nico status          # is it running, and what is it doing?
nico logs --follow   # the service log
nico doctor          # what is misconfigured, and what to do about it
nico config          # every effective setting and the paths behind it
nico update          # move to the latest release
nico uninstall       # remove the program, keep the memories
```

## Where things live

| Path | Contents |
| --- | --- |
| `~/.config/nico-agents/config.toml` | configuration (never secrets) |
| `~/.local/share/nico-agents/workspace/` | identity, memory, knowledge, skills, conversation records |
| `~/.local/share/nico-agents/credentials/` | keys, tokens and channel state (0700) |
| `~/.local/state/nico/` | Dreaming checkpoint, run records, locks |

Everything except the credentials is a document you can read and edit with any
text editor, without Nico running.

## Documentation

The full manual — configuration, document tools, Dreaming, security, backup and
troubleshooting — is the repository README:

https://github.com/kenwaytis/nico-agents#readme

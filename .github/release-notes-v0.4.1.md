# Nico Agents v0.4.1 — Installation UX

Fixes `-bash: nico: command not found` after installing as root on a VPS. No runtime, tool, memory or Dreaming changes.

### Install directory

| Situation | Directory |
|---|---|
| `--dir` given | that directory |
| Nico already installed | the same directory (no second copy) |
| fresh install as root | `/usr/local/bin` |
| fresh install as another user | `~/.local/bin` |

### Upgrades

- Existing installs are found even when their directory is not on `PATH` (service unit, `~/.local/bin`, `/usr/local/bin`); they are upgraded in place, with `nico.prev` kept and the systemd unit untouched.
- Root with `/root/.local/bin/nico`: re-running the installer adds a `/usr/local/bin/nico` symlink. Fix by hand: `ln -s /root/.local/bin/nico /usr/local/bin/nico`.
- The installer reports whether `nico` really resolves to the new binary, and otherwise prints the absolute path and `export PATH=...`. It never edits shell profiles.
- A failed install restores the previous binary. Workspace, config, credentials and memory are never touched.
- `nico update` now works on `/usr/local/bin` installs; `nico doctor` understands a PATH symlink.

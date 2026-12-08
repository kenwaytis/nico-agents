# v0.2.0 Deployment

Verified steps for the first production deployment on the target host. The
acceptance workspace from the real-model run is **not** imported: deployment always
starts from a clean workspace initialized by the binary.

## 0. Preconditions

- Linux with a user-level systemd session (root not required).
- The repository checked out and built once: `cargo build --release`.
- Optional but recommended: a previous binary to roll back to.

## 1. Back up what exists, then install the binary

The backup must finish **before** the binary is replaced. `install(1)` overwrites
in place, so copy the current binary aside first and verify the copy:

```sh
# 1a. back up the running binary (if any) and the config
stamp=$(date +%Y%m%d-%H%M%S)
if [ -x ~/.local/bin/nico-agents ]; then
  cp -p ~/.local/bin/nico-agents ~/.local/bin/nico-agents.prev-"$stamp"
  cmp -s ~/.local/bin/nico-agents ~/.local/bin/nico-agents.prev-"$stamp" \
    && echo "binary backed up: nico-agents.prev-$stamp"
fi
[ -f ~/.config/nico-agents/config.toml ] \
  && cp -p ~/.config/nico-agents/config.toml ~/.config/nico-agents/config.toml.prev-"$stamp"

# 1b. install the new build and confirm it runs
install -Dm755 target/release/nico-agents ~/.local/bin/nico-agents
~/.local/bin/nico-agents 2>&1 | head -3      # prints usage; proves the binary starts
```

If step 1a printed no confirmation, stop: there is no rollback copy.

## 2. Configuration (clean workspace, sessions inside it)

`~/.config/nico-agents/config.toml`:

```toml
provider = "deepseek"
model = "deepseek-chat"
reasoning_effort = "medium"
timeout_secs = 120

home = "/home/paidax/.local/state/nico"          # runtime state only
workspace = "/home/paidax/nico-workspace"        # documents, skills, history
# sessions defaults to <workspace>/sessions; set it explicitly only for another layout

allow_write = true

[context]
core_token_budget = 6000
document_bytes = 12288
skills_index_bytes = 4000

[dream]
enabled = true
interval_secs = 86400      # daily cycle
idle_secs = 300            # only when the user has been quiet
# Dreaming inherits the Awake provider/model unless set here:
# provider = "deepseek"
# model = "deepseek-chat"
```

The defaults for `SOUL.md`, `AGENTS.md` and `DREAM.md` are used as shipped; they are
created by `workspace init` and are read-only for the agent afterwards.

## 3. Initialize the workspace and check it

```sh
nico-agents workspace init
nico-agents workspace status
```

Expected: five documents plus `skills/` and `sessions/` created; the status shows
the resolved paths, the per-document context budget (AWake ≈3.4k of 6000 tokens),
skills 0, Dreaming enabled with `last status -` and `positions 0`. The workspace must
be empty of history at this point — do **not** copy the acceptance workspace from
`/tmp/nico-acceptance`; it contains fictional test data.

## 4. Credentials

The existing private store is reused (`~/.local/share/nico-agents/credentials/`):
`deepseek.key`, `openai.json`, `ilink.json`, `ilink-state.json`. Re-enter only what
is missing or expired:

```sh
nico-agents auth deepseek    # only if deepseek.key is missing
nico-agents auth openai      # only if the subscription needs re-login
nico-agents auth ilink       # only after a WeChat authorization error
```

## 5. Install and start the service

```sh
mkdir -p ~/.config/systemd/user
cp deploy/nico-agents.service ~/.config/systemd/user/
# edit the unit if binary or directories differ, then verify the syntax:
systemd-analyze --user verify ~/.config/systemd/user/nico-agents.service

loginctl enable-linger "$USER"                 # keeps it running without login
systemctl --user daemon-reload
systemctl --user enable --now nico-agents
systemctl --user status nico-agents            # active (running)
journalctl --user -u nico-agents -n 20         # "Nico WeChat receiver started."
```

`ReadWritePaths` in the unit must contain the workspace, `~/.local/state/nico` and
`~/.local/share/nico-agents`.

## 6. Verify the running deployment

```sh
loginctl show-user "$USER" -p Linger                    # Linger=yes
systemctl --user show -p MainPID --value nico-agents    # one PID
nico-agents quarantine list                             # empty
nico-agents workspace status                            # positions 0, last status -
```

Then send one WeChat message from the owner's phone. Expected: a reply within the
model latency, and `journalctl --user -u nico-agents -f` shows no quarantine line.
The session record appears under `~/nico-workspace/sessions/`.

## 7. Upgrading later (restart path)

Verified on the development host (systemd 262): a temporary unit with the same
service settings was started, the binary file was replaced in place, and
`systemctl --user restart` produced a new `MainPID` while the previous process
exited on SIGTERM and the new one logged the receiver start line. `Linger=yes` is
already enabled on that host, which is what step 5 sets up for headless VPS use.


```sh
# 1. back up as in step 1a, install the new binary (step 1b)
systemctl --user restart nico-agents
systemctl --user show -p MainPID --value nico-agents    # PID changed
journalctl --user -u nico-agents -n 20                  # new start message
```

The unit sends SIGTERM and waits up to 15 s; the receiver exits promptly while
idle, backing off, in a model call, in a tool call or awaiting a send. A message
interrupted mid-turn is quarantined rather than resent, exactly as on a cold start.

## 8. Backup and migration

```sh
systemctl --user stop nico-agents
tar czf nico-backup.tgz \
  -C ~ nico-workspace \
  -C ~/.local/state nico \
  -C ~/.local/share nico-agents/credentials \
  -C ~/.config nico-agents
systemctl --user start nico-agents
```

Restore the same directories on the target host, update absolute paths in the
config, install the binary, start the service. Credentials may be re-entered
instead of copied; memory and history do not depend on them. Because sessions live
inside the workspace, the workspace directory alone is the personal archive; the
state directory only holds derived Dreaming bookkeeping.

## 9. Rollback

```sh
systemctl --user stop nico-agents
install -Dm755 ~/.local/bin/nico-agents.prev-<stamp> ~/.local/bin/nico-agents
cp ~/.config/nico-agents/config.toml.prev-<stamp> ~/.config/nico-agents/config.toml
systemctl --user start nico-agents
```

A v0.1.0 binary can read v0.2.0 session records (same JSONL format) and ignores the
new documents; rolling back loses no history but also loses Dreaming until the
upgrade is repeated.

## 10. Post-deployment checklist

- [ ] `systemctl --user status nico-agents` → active (running)
- [ ] `loginctl show-user "$USER" -p Linger` → `Linger=yes`
- [ ] `journalctl --user -u nico-agents` → start line, no errors after the first message
- [ ] `nico-agents quarantine list` → empty
- [ ] One WeChat message answered; `~/nico-workspace/sessions/` has a record
- [ ] `nico-agents workspace status` → checkpoint advances after the first Dreaming
      (wait for the daily cycle, or run `nico-agents dream` manually once there is
      experience)
- [ ] `du -sh ~/nico-workspace` is small (kilobytes per conversation)

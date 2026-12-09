# Nico Agents v0.4.0 — General-purpose Tools

Nico Agents v0.4.0 simplifies the tool layer from seven specialized document tools down to **four general-purpose, composable tools** — `bash`, `read`, `write`, and `edit` — inspired by Pi (`pi-mono`) and Microsoft FreeHand.

**Everything is Doc** returns to what it was meant to be: Nico's data, memory, and persistence philosophy, carried by the workspace and system prompt rather than tool-API restrictions.

### Highlights

- **7 document tools → 4 general-purpose tools**: `list`, `search`, `move`, and `delete` have been removed with no compatibility aliases. Strictly four native tools are exposed to the model: `bash`, `read`, `write`, and `edit`.
- **Pi-inspired tool design**:
  - **Stateless `bash`**: fresh non-interactive Bash per call with the workspace as working directory (no persistent shell session), combined stdout/stderr, default 120 s / max 600 s timeout, Unix process-group cleanup (`kill(-pgid, SIGKILL)`) on timeout / Dreaming cancellation / shutdown while the shell is active (on normal shell exit, the guard disarms immediately after reaping to avoid PID/PGID reuse races, and inherited pipe readers close after the idle grace window or timeout; background children spawned with `&` that outlive a normally-exited shell or detach via `setsid()`/`setpgid()` are not forcefully killed by Nico, while systemd stops clean up the cgroup), bounded streaming UTF-8 tail truncation (2000 lines / 32 KiB) with private (`0o600`) temp-file spill (10 MiB cap, bounded ring + stale/shutdown cleanup), and audited child environments stripping API keys and Nico/iLink secrets.
  - **Multimodal `read`**: relative & absolute paths, fixed-chunk streaming UTF-8 pagination (`offset`/`limit`) with bounded memory and scan limits, non-blocking rejection of directories/FIFOs/devices and binary files, and **native image reading** (PNG, JPEG, GIF, WebP, BMP→PNG) with pre-decode dimension & memory caps (16384 px / 32 MP / 128 MiB) plus pure-Rust auto-resizing (max 2000×2000 / 2 MiB base64) and coordinate-mapping hints.
  - **Create-only `write`**: atomic `O_CREAT | O_EXCL` file creation with automatic parent directories; refuses to overwrite existing files.
  - **Exact multi-edit `edit`**: `{ path, edits: [{ oldText, newText }] }` matching against a single snapshot with no speculative fuzzy matching, UTF-8 BOM & CRLF preservation, overlap/ambiguity rejection, stale-read & concurrent-modification checks, permission preservation, and concise windowed diffs.
- **Native multimodal provider support**:
  - OpenAI Codex Responses delivers images natively via `function_call_output` arrays (`input_text` + `input_image`).
  - Known text-only models (such as `deepseek-chat`, `deepseek-reasoner`, `o1-mini`, `o3-mini`) fail fast locally with a recoverable message; unknown or future models attempt multimodal delivery and automatically degrade to text-only fallback on HTTP 400/422 image rejection.
  - Base64 image payloads are stripped before writing `<session>.jsonl` and `<session>.tools.jsonl` so history stays compact.

### Breaking Changes & Security Model

- **Explicit OS-account trust boundary**: Workspace path confinement (`cap-std`) has been removed. The workspace is Nico's default working directory and persistent memory space, **not** a filesystem sandbox. All tools execute with the deploying OS account's permissions.
- **Root deployment warning**: Running Nico as `root` means the model can execute commands with `root` privileges via `bash`. Existing root deployments remain supported, and `install.sh`, `nico setup`, and `nico doctor` display an explicit warning. Use a dedicated non-root account if you want OS-level privilege isolation.
- **Legacy `allow_write = false` fails closed**: v0.3.x deployments configured with `allow_write = false` (or `NICO_ALLOW_WRITE=false`) **refuse to start** in v0.4.0 rather than silently granting arbitrary `bash` execution. Confirm the new OS-account permission model explicitly with `nico config set allow_write true` (or remove `allow_write`), or stay on v0.3.1 if you require a read-only document agent.
- **WeChat owner-binding hardening**: Empty owner IDs are rejected on login and startup, and recovered pending messages whose sender does not match the currently bound owner are quarantined instead of executed.

### Upgrade & Compatibility

- **Existing Workspace, long-term memory, credentials, Dreaming checkpoints, and systemd units are preserved untouched.**
- User-owned documents (`AGENTS.md`, `SOUL.md`, `DREAM.md`) are never overwritten; the authoritative runtime system prompt overrides any legacy v0.3 tool references, and `nico doctor` reports a non-destructive notice if old tool guidance is still present.
- Historical v0.1–v0.3 session logs (including past `list`, `search`, `move`, `delete`, and old `edit` calls) continue to load and replay cleanly without re-registering or re-executing removed tools.

### Install & Upgrade

Fresh install:

```bash
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

Upgrade an existing v0.3.x installation:

```bash
nico update
```

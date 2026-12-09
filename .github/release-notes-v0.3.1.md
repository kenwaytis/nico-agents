Nico now treats root and non-root deployments as first-class citizens. Install and run Nico directly on your VPS without creating a separate Linux user or passing additional flags.

### What's new

- Root and non-root users now share the same installation command.
- Root deployments use system-level systemd services, without requiring a user session or lingering.
- Existing root user services can migrate to system services, with best-effort failure recovery and preservation of existing data.
- Improved service environment handling, path consistency, and installer reliability.
- Verified installation, upgrades, service management, migration, and automatic startup on Debian 12 and Debian 13.

### Installation

```bash
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

Existing installations can be updated using the same command.

The legacy `--allow-root` flag remains accepted for backward compatibility.

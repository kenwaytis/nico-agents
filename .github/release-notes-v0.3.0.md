# Nico Agents v0.3.0

**A little agent with a long memory.**

Meet Nico: a Rust-native personal agent designed to stay close, remember, and make its home alongside you.

**One binary. One companion.**

- Connect through WeChat, with OpenAI subscription authentication or the DeepSeek API.
- Keep conversations and long-term memory in your own workspace. **Everything is Doc**: inspectable, portable files are the foundation of Nico's persistent knowledge.
- Let Nico process memories through background dreaming: **Always there. Sometimes dreaming.**
- Get started with interactive setup and Nico's original terminal mascot.
- Manage a Linux user service with systemd, update Nico in place, or uninstall while keeping your data by default.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

Prebuilt binaries are available for Linux and macOS on x86_64 and ARM64. The installer verifies the published SHA-256 checksum before installing.

Real-world VPS deployment, service lifecycle, provider authentication, and WeChat owner binding should be verified in your own environment. See the project documentation for setup and platform details.

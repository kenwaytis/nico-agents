## Nico Agents v0.4.3 — Release Source Management

The previous updater could find a release but then download `SHA256SUMS` and the
binary directly from GitHub even when `NICO_RELEASE_DOWNLOAD` was set. Nico now
uses the selected download base for both files. An unconfigured installation
still follows GitHub's official asset URLs.

- Use `nico update --mirror <proxy-prefix>` for one invocation, or
  `nico config set update.download_url <base>` to save a download source.
  `update.api_url` independently selects the Release API repository base.
- `nico config get update.download_url` and `nico config get update.api_url`
  show the effective values. Clear environment overrides and use `nico config
  unset update.download_url` / `nico config unset update.api_url` to restore
  official defaults.
- For each source, priority is CLI > environment > saved configuration > default.
  The installer can save supplied sources with consent, including unattended
  `--save-release-source --no-setup` installs. No third-party default.
- Bounded network requests and retries, clearer errors, SHA-256 verification,
  atomic replacement, and service rollback. Prompts and errors are available
  in English, 简体中文, 繁體中文, and 日本語.

### Upgrading in a restricted network

Re-run the **v0.4.3 installer** once for v0.4.1 or v0.4.2 when the old updater
cannot reach GitHub. Keep the deployment user and environment so Nico finds
its existing binary and config. Then `nico update` uses the saved source.

[English](https://github.com/kenwaytis/nico-agents/blob/v0.4.3/README.md#release-sources-on-restricted-networks) · [简体中文](https://github.com/kenwaytis/nico-agents/blob/v0.4.3/README.zh-CN.md) · [繁體中文](https://github.com/kenwaytis/nico-agents/blob/v0.4.3/README.zh-TW.md) · [日本語](https://github.com/kenwaytis/nico-agents/blob/v0.4.3/README.ja.md)

Use a trusted source for the installer and the release. A checksum from the
same untrusted mirror as the archive does not authenticate the publisher.

#!/bin/sh
# Nico Agents installer.
#
#   curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
#
# The script only distributes and installs the binary: it selects the interface
# language (when interactive and unconfigured), detects the platform, downloads
# the matching release archive, verifies the published checksum, installs it
# (see "Where it installs") and then hands over to `nico setup`, which owns
# every configuration question. Nothing here writes configuration directly,
# and nothing here reads standard input: safe to pipe.
#
# Options:
#   --lang <code>      interface language: en, zh-CN, zh-TW, ja
#   --version <tag>    install a specific release (for example v0.4.3)
#   --no-setup         install only; do not start the interactive setup
#   --dir <path>       install into <path> instead of the default directory
#   --mirror <prefix>  proxy prefix for official GitHub Release assets
#   --api-url <base> / --download-url <base>   override each release endpoint
#   --save-release-source   save the explicitly supplied release endpoints
#   -h, --help         show this help
#
# Where it installs, in priority order:
#   1. --dir / NICO_INSTALL_DIR
#   2. the directory of an existing Nico installation (found through the
#      service unit, PATH and the historical default directories)
#   3. /usr/local/bin for root, ~/.local/bin for everyone else
#
# Environment:
#   NICO_LANG              interface language for this invocation
#   NICO_INSTALL_DIR       same as --dir
#   NICO_VERSION           same as --version
#   NICO_NO_SETUP=1        same as --no-setup
#   NICO_RELEASE_API       GitHub API base, for a mirror
#   NICO_RELEASE_DOWNLOAD  release download base, for a mirror

set -eu

REPO="${NICO_REPO:-kenwaytis/nico-agents}"
OFFICIAL_API="https://api.github.com/repos/${REPO}"
OFFICIAL_DOWNLOAD="https://github.com/${REPO}/releases/download"
API_BASE="${NICO_RELEASE_API:-}"
DOWNLOAD_BASE="${NICO_RELEASE_DOWNLOAD:-}"
ARG_DOWNLOAD=0
MIRROR=""
ARG_MIRROR=0
EMPTY_SOURCE_FLAG=""
SAVE_SOURCE=0
INSTALL_DIR="${NICO_INSTALL_DIR:-}"
# Where root gets its command entry. The variables below exist so the installer
# can be tested without touching the real system directories.
SYSTEM_BIN_DIR="${NICO_SYSTEM_BIN_DIR:-/usr/local/bin}"
SYSTEM_UNIT_DIR="${NICO_SYSTEM_UNIT_DIR:-/etc/systemd/system}"
VERSION="${NICO_VERSION:-}"
DO_SETUP=1
BINARY_NAME="nico"
COMPAT_NAME="nico-agents"

if [ "${NICO_NO_SETUP:-0}" = "1" ]; then
    DO_SETUP=0
fi

# --- output ----------------------------------------------------------------

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != "dumb" ]; then
    COLOR=1
else
    COLOR=0
fi

case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
    *UTF-8* | *utf8* | *UTF8* | *utf-8*) UNICODE=1 ;;
    *) UNICODE=0 ;;
esac

paint() {
    # paint <colour> <text>
    if [ "$COLOR" = "1" ]; then
        printf '\033[%sm%s\033[0m' "$1" "$2"
    else
        printf '%s' "$2"
    fi
}

purple() { paint '38;5;183' "$1"; }
green() { paint '38;5;157' "$1"; }
yellow() { paint '38;5;229' "$1"; }
red() { paint '38;5;217' "$1"; }
dim() { paint '38;5;246' "$1"; }
bold() { paint '1' "$1"; }
pink() { paint '38;5;218' "$1"; }

mark() {
    if [ "$UNICODE" = "1" ]; then
        printf '  %s' "$(green '✓')"
    else
        printf '  %s' "$(green 'ok')"
    fi
}

say() { printf '%s\n' "$*"; }
step() { say "$(mark) $*"; }
warn() {
    if [ "$UNICODE" = "1" ]; then
        say "  $(yellow '!') $*"
    else
        say "  $(yellow 'warn') $*"
    fi
}
fail() {
    if [ "$UNICODE" = "1" ]; then
        say "  $(red '✗') $*" >&2
    else
        say "  $(red 'error') $*" >&2
    fi
}
die() {
    fail "$*"
    exit 1
}

# --- i18n ------------------------------------------------------------------

# --- BEGIN GENERATED I18N (do not edit; run scripts/sync-installer-i18n.py) ---
i18n_raw() {
    case "${INSTALL_LANG:-en}:$1" in
        en:installer.checksum_verified) printf '%s' 'Checksum verified' ;;
        en:installer.command_entry) printf '%s' 'Command entry: {link}' ;;
        en:installer.dir_default) printf '%s' 'default' ;;
        en:installer.dir_default_root) printf '%s' 'default for root' ;;
        en:installer.dir_existing) printf '%s' 'existing installation' ;;
        en:installer.dir_requested) printf '%s' 'requested' ;;
        en:installer.downloaded) printf '%s' 'Downloaded {asset}' ;;
        en:installer.err_archive_unreadable) printf '%s' 'the downloaded archive is not readable' ;;
        en:installer.err_bad_lang) printf '%s' 'unsupported language `{value}`; supported: en, zh-CN, zh-TW, ja' ;;
        en:installer.err_candidate_no_run) printf '%s' 'the downloaded binary does not run; nothing was installed' ;;
        en:installer.err_cannot_install) printf '%s' 'cannot install the binary into {dir}' ;;
        en:installer.err_cannot_stop_legacy) printf '%s' 'cannot stop the legacy user service; stop it with `systemctl --user stop nico.service`' ;;
        en:installer.err_cannot_stop_service) printf '%s' 'cannot stop nico.service; stop it yourself or use `nico update`' ;;
        en:installer.err_cannot_unpack) printf '%s' 'cannot unpack {asset}' ;;
        en:installer.err_cannot_write) printf '%s' 'cannot write to {dir}' ;;
        en:installer.err_checksum_mismatch) printf '%s' 'checksum mismatch for {asset} (expected {expected}, got {actual}); nothing was installed' ;;
        en:installer.err_download_asset) printf '%s' 'download failed: {url} (no release asset for {target} in {version}?)' ;;
        en:installer.err_download_sums) printf '%s' 'download failed: {url} (the release is missing its checksum file)' ;;
        en:installer.err_missing_binary) printf '%s' 'the archive does not contain a regular file named `{name}`' ;;
        en:installer.err_missing_checksum_tool) printf '%s' 'sha256sum or shasum is required to verify the download' ;;
        en:installer.err_missing_tool) printf '%s' '{tool} is required but was not found' ;;
        en:installer.err_mkdir) printf '%s' 'cannot create {dir}' ;;
        en:installer.err_mktemp) printf '%s' 'cannot create a temporary directory' ;;
        en:installer.err_needs_value) printf '%s' '{flag} needs a value' ;;
        en:installer.err_no_home) printf '%s' 'HOME is not set; use --dir to choose an install directory' ;;
        en:installer.err_not_writable) printf '%s' '{dir} is not writable (use --dir with a directory you own)' ;;
        en:installer.err_release_tag) printf '%s' 'invalid release tag; use a version such as v0.4.3' ;;
        en:installer.err_removed_broken) printf '%s' 'the installed binary does not run; it was removed' ;;
        en:installer.err_resolve_version) printf '%s' 'cannot determine the latest release from {api} (network, proxy or rate limit?). Pass --version v0.4.3 to choose one.' ;;
        en:installer.err_restored) printf '%s' 'the installed binary does not run; the previous version {prev} was restored' ;;
        en:installer.err_source_conflict) printf '%s' 'use either --mirror or --download-url, not both' ;;
        en:installer.err_source_missing) printf '%s' '--save-release-source needs at least one explicit HTTP(S) release source' ;;
        en:installer.err_source_save) printf '%s' 'Nico was installed, but release sources could not be saved with {path}; use v0.4.3 or later and check the configuration above' ;;
        en:installer.err_source_url) printf '%s' 'invalid release base URL for {source}; use an absolute HTTP(S) URL without a query or fragment' ;;
        en:installer.err_sums_missing) printf '%s' 'SHA256SUMS does not list {asset}' ;;
        en:installer.err_unexpected_entry) printf '%s' 'the archive contains an unexpected entry: {member}' ;;
        en:installer.err_unexpected_type) printf '%s' 'the archive contains an unexpected entry type: {entry}' ;;
        en:installer.err_unknown_option) printf '%s' 'unknown option: {opt} (try --help)' ;;
        en:installer.err_unsafe_path) printf '%s' 'the archive contains an unsafe path: {member}' ;;
        en:installer.err_unsupported_arch) printf '%s' 'unsupported CPU architecture: {arch} (Nico supports x86_64 and aarch64)' ;;
        en:installer.err_unsupported_os) printf '%s' 'unsupported operating system: {os} (Nico supports Linux and macOS)' ;;
        en:installer.err_version_mismatch) printf '%s' 'the downloaded binary reports {got} but the release is {expected}; nothing was installed' ;;
        en:installer.install_dir) printf '%s' 'Install directory: {dir} {reason}' ;;
        en:installer.installed) printf '%s' 'Installed {new} to {path}' ;;
        en:installer.lets_meet) printf '%s' 'Let'"'"'s get to know each other.' ;;
        en:installer.no_terminal) printf '%s' 'No terminal, so setup was skipped.' ;;
        en:installer.path_cannot_modify) printf '%s' 'This script cannot change your current shell. Run, in that shell:' ;;
        en:installer.path_permanent) printf '%s' 'To make it permanent (nothing was written for you):' ;;
        en:installer.platform) printf '%s' 'Platform: {os} {arch}' ;;
        en:installer.prerelease_warn) printf '%s' '{version} looks like a pre-release. It is installed only because you named it.' ;;
        en:installer.prev_service_restarted) printf '%s' 'Previous service started again' ;;
        en:installer.reinstalled) printf '%s' 'Reinstalled {new} in {path}' ;;
        en:installer.release) printf '%s' 'Release: {version}' ;;
        en:installer.release_api) printf '%s' 'Release API: {url}' ;;
        en:installer.release_download) printf '%s' 'Release download: {url}' ;;
        en:installer.release_prompt) printf '%s' 'Save these supplied sources for future updates (replacing these settings)? [y/N]' ;;
        en:installer.release_trust) printf '%s' 'Save only sources you trust. A checksum from the same source does not authenticate the publisher.' ;;
        en:installer.root_hint) printf '%s' 'Use a dedicated non-root account if you want OS-level isolation.' ;;
        en:installer.root_warn) printf '%s' 'Running as root: Nico'"'"'s bash tool executes commands with root privileges.' ;;
        en:installer.run_new_with) printf '%s' 'Run the new one with: {path}' ;;
        en:installer.service_restarted) printf '%s' 'Service restarted' ;;
        en:installer.stopping_legacy) printf '%s' 'Stopping the legacy user service' ;;
        en:installer.stopping_service) printf '%s' 'Stopping the running service' ;;
        en:installer.summary_binary) printf '%s' 'Binary:    {path}' ;;
        en:installer.summary_get_started) printf '%s' 'Get started:' ;;
        en:installer.summary_installed) printf '%s' 'Nico Agents v{version} installed successfully.' ;;
        en:installer.tagline) printf '%s' 'A little agent with a long memory.' ;;
        en:installer.unpacked) printf '%s' 'Unpacked' ;;
        en:installer.upgraded) printf '%s' 'Upgraded {prev} → {new} in {path}' ;;
        en:installer.usage) printf '%s' 'Nico Agents installer

Usage: install.sh [options]

Options:
  --lang <code>      interface language: en, zh-CN, zh-TW, ja
  --version <tag>    install a specific release (for example v0.4.3)
  --api-url <base>    release API repository base (before /releases/latest)
  --download-url <base>  release download base (before /<tag>/<asset>)
  --mirror <prefix>   prefix the official download base with a trusted proxy URL
  --save-release-source  save supplied HTTP(S) sources for future updates (v0.4.3+)
  --no-setup         install only; do not start the interactive setup
  --dir <path>       install into <path> instead of the default directory
  -h, --help         show this help

The installer downloads a prebuilt binary, verifies the published SHA-256 and
installs it. Install directory: --dir, else the directory of an existing Nico,
else /usr/local/bin for root and ~/.local/bin for other users. It never needs
sudo, never edits your shell configuration and never overwrites configuration,
credentials or memories.
' ;;
        en:installer.warn_backup) printf '%s' 'could not keep a copy of the previous binary' ;;
        en:installer.warn_compat_create) printf '%s' 'could not create the {name} compatibility link (existing commands keep working as {bin})' ;;
        en:installer.warn_compat_refresh) printf '%s' 'could not refresh the {name} compatibility link (existing commands keep working as {bin})' ;;
        en:installer.warn_compat_untouched) printf '%s' '{path} is not Nico; left untouched' ;;
        en:installer.warn_entry_exists) printf '%s' '{entry} already exists and is not this installation; left untouched' ;;
        en:installer.warn_lang_unsupported_old) printf '%s' 'The installed version ({version}) does not support language settings; continuing without --lang.' ;;
        en:installer.warn_legacy_disable) printf '%s' 'could not disable the legacy user service; it may start at boot' ;;
        en:installer.warn_legacy_fallback) printf '%s' 'the system service did not start; the previous user service is running again' ;;
        en:installer.warn_legacy_reenable) printf '%s' 'the legacy user service could not be re-enabled' ;;
        en:installer.warn_not_on_path) printf '%s' '`{bin}` is not on your PATH yet ({dir} is missing from it)' ;;
        en:installer.warn_other_copy) printf '%s' 'another Nico copy exists at {path}; it was not touched' ;;
        en:installer.warn_service_did_not_restart) printf '%s' 'the service did not restart; run `nico logs` or `nico status`' ;;
        en:installer.warn_service_not_restarted) printf '%s' 'the service could not be restarted; run `nico status` and `nico logs`' ;;
        en:installer.warn_shadowed) printf '%s' '`{bin}` currently runs {found}, not the copy just installed' ;;
        zh-CN:installer.checksum_verified) printf '%s' '校验和已验证' ;;
        zh-CN:installer.command_entry) printf '%s' '命令入口：{link}' ;;
        zh-CN:installer.dir_default) printf '%s' '默认路径' ;;
        zh-CN:installer.dir_default_root) printf '%s' 'root 默认路径' ;;
        zh-CN:installer.dir_existing) printf '%s' '已有安装位置' ;;
        zh-CN:installer.dir_requested) printf '%s' '已指定' ;;
        zh-CN:installer.downloaded) printf '%s' '已下载 {asset}' ;;
        zh-CN:installer.err_archive_unreadable) printf '%s' '无法读取下载的压缩包' ;;
        zh-CN:installer.err_bad_lang) printf '%s' '不支持的语言 `{value}`；支持：en、zh-CN、zh-TW、ja' ;;
        zh-CN:installer.err_candidate_no_run) printf '%s' '下载的程序无法运行；未安装任何内容' ;;
        zh-CN:installer.err_cannot_install) printf '%s' '无法将程序安装到 {dir}' ;;
        zh-CN:installer.err_cannot_stop_legacy) printf '%s' '无法停止旧的用户级服务；请先运行 `systemctl --user stop nico.service`' ;;
        zh-CN:installer.err_cannot_stop_service) printf '%s' '无法停止 nico.service；请手动停止或使用 `nico update`' ;;
        zh-CN:installer.err_cannot_unpack) printf '%s' '无法解压 {asset}' ;;
        zh-CN:installer.err_cannot_write) printf '%s' '无法写入 {dir}' ;;
        zh-CN:installer.err_checksum_mismatch) printf '%s' '{asset} 校验和不匹配（预期 {expected}，实际 {actual}）；未安装任何内容' ;;
        zh-CN:installer.err_download_asset) printf '%s' '下载失败：{url}（{version} 中可能没有 {target} 对应的文件？）' ;;
        zh-CN:installer.err_download_sums) printf '%s' '下载失败：{url}（该版本缺少校验和文件）' ;;
        zh-CN:installer.err_missing_binary) printf '%s' '压缩包中缺少名为 `{name}` 的常规文件' ;;
        zh-CN:installer.err_missing_checksum_tool) printf '%s' '需要 sha256sum 或 shasum 来校验下载文件' ;;
        zh-CN:installer.err_missing_tool) printf '%s' '需要 {tool}，但未找到该命令' ;;
        zh-CN:installer.err_mkdir) printf '%s' '无法创建 {dir}' ;;
        zh-CN:installer.err_mktemp) printf '%s' '无法创建临时目录' ;;
        zh-CN:installer.err_needs_value) printf '%s' '{flag} 需要一个值' ;;
        zh-CN:installer.err_no_home) printf '%s' '未设置 HOME；请使用 --dir 指定安装目录' ;;
        zh-CN:installer.err_not_writable) printf '%s' '{dir} 不可写（请用 --dir 指定你有权限的目录）' ;;
        zh-CN:installer.err_release_tag) printf '%s' '无效的发布标签；请使用类似 v0.4.3 的版本号' ;;
        zh-CN:installer.err_removed_broken) printf '%s' '新安装的程序无法运行；已将其移除' ;;
        zh-CN:installer.err_resolve_version) printf '%s' '无法从 {api} 获取最新版本（可能是网络、代理或限流原因）。可传入 --version v0.4.3 指定版本。' ;;
        zh-CN:installer.err_restored) printf '%s' '新安装的程序无法运行；已自动恢复为上一版本 {prev}' ;;
        zh-CN:installer.err_source_conflict) printf '%s' '--mirror 与 --download-url 只能选用其一' ;;
        zh-CN:installer.err_source_missing) printf '%s' '--save-release-source 需要至少一个显式指定的 HTTP(S) 发布源' ;;
        zh-CN:installer.err_source_save) printf '%s' 'Nico 已安装，但未能通过 {path} 保存发布源；请使用 v0.4.3 或更高版本，并检查上述配置错误' ;;
        zh-CN:installer.err_source_url) printf '%s' '{source} 的发布源地址无效；请使用不带查询参数或片段的绝对 HTTP(S) 地址' ;;
        zh-CN:installer.err_sums_missing) printf '%s' 'SHA256SUMS 中未列出 {asset}' ;;
        zh-CN:installer.err_unexpected_entry) printf '%s' '压缩包包含未预期的条目：{member}' ;;
        zh-CN:installer.err_unexpected_type) printf '%s' '压缩包包含异常的条目类型：{entry}' ;;
        zh-CN:installer.err_unknown_option) printf '%s' '未知选项：{opt}（请查看 --help）' ;;
        zh-CN:installer.err_unsafe_path) printf '%s' '压缩包包含不安全路径：{member}' ;;
        zh-CN:installer.err_unsupported_arch) printf '%s' '不支持的 CPU 架构：{arch}（Nico 支持 x86_64 和 aarch64）' ;;
        zh-CN:installer.err_unsupported_os) printf '%s' '不支持的操作系统：{os}（Nico 支持 Linux 和 macOS）' ;;
        zh-CN:installer.err_version_mismatch) printf '%s' '下载的程序报告版本为 {got}，但发布版本为 {expected}；未安装任何内容' ;;
        zh-CN:installer.install_dir) printf '%s' '安装目录：{dir} {reason}' ;;
        zh-CN:installer.installed) printf '%s' '已安装 {new} 到 {path}' ;;
        zh-CN:installer.lets_meet) printf '%s' '让我们先互相认识一下吧。' ;;
        zh-CN:installer.no_terminal) printf '%s' '未检测到终端，已跳过交互式配置。' ;;
        zh-CN:installer.path_cannot_modify) printf '%s' '安装脚本无法修改当前 shell 的环境。请在该 shell 中运行：' ;;
        zh-CN:installer.path_permanent) printf '%s' '如需永久生效（本脚本不会自动改动你的配置文件）：' ;;
        zh-CN:installer.platform) printf '%s' '平台：{os} {arch}' ;;
        zh-CN:installer.prerelease_warn) printf '%s' '{version} 为预发布版本，仅因你明确指定而安装。' ;;
        zh-CN:installer.prev_service_restarted) printf '%s' '已重新启动原来的服务' ;;
        zh-CN:installer.reinstalled) printf '%s' '已在 {path} 重新安装 {new}' ;;
        zh-CN:installer.release) printf '%s' '版本：{version}' ;;
        zh-CN:installer.release_api) printf '%s' '发布查询 API：{url}' ;;
        zh-CN:installer.release_download) printf '%s' '发布下载源：{url}' ;;
        zh-CN:installer.release_prompt) printf '%s' '保存这些发布源供以后更新使用（替换对应配置项）？[y/N]' ;;
        zh-CN:installer.release_trust) printf '%s' '只保存您信任的发布源；同一来源提供的校验和无法证明发布者身份。' ;;
        zh-CN:installer.root_hint) printf '%s' '如需系统级权限隔离，请改用专用的非 root 账户。' ;;
        zh-CN:installer.root_warn) printf '%s' '当前以 root 运行：Nico 的 bash 工具会以 root 权限执行命令。' ;;
        zh-CN:installer.run_new_with) printf '%s' '请用此路径运行新版本：{path}' ;;
        zh-CN:installer.service_restarted) printf '%s' '服务已重启' ;;
        zh-CN:installer.stopping_legacy) printf '%s' '正在停止旧的用户级服务' ;;
        zh-CN:installer.stopping_service) printf '%s' '正在停止运行中的服务' ;;
        zh-CN:installer.summary_binary) printf '%s' '程序路径：{path}' ;;
        zh-CN:installer.summary_get_started) printf '%s' '开始使用：' ;;
        zh-CN:installer.summary_installed) printf '%s' 'Nico Agents v{version} 安装成功。' ;;
        zh-CN:installer.tagline) printf '%s' '一只记性很好的小助手。' ;;
        zh-CN:installer.unpacked) printf '%s' '已解压' ;;
        zh-CN:installer.upgraded) printf '%s' '已将 {path} 从 {prev} 升级至 {new}' ;;
        zh-CN:installer.usage) printf '%s' 'Nico Agents 安装程序

用法：install.sh [选项]

选项：
  --lang <code>      界面语言：en、zh-CN、zh-TW、ja
  --version <tag>    安装指定版本（例如 v0.4.3）
  --api-url <base>    发布 API 仓库基址（不含 /releases/latest）
  --download-url <base>  发布下载基址（不含 /<tag>/<asset>）
  --mirror <prefix>   在官方下载基址前加上可信代理前缀
  --save-release-source  保存指定的 HTTP(S) 发布源供后续更新（v0.4.3 起）
  --no-setup         仅安装程序，不启动交互式配置向导
  --dir <path>       安装到指定目录 <path>
  -h, --help         显示本帮助

安装程序会下载预编译二进制文件，校验官方发布的 SHA-256 后进行安装。
安装目录优先级：--dir > 已有 Nico 所在目录 > root 用户默认 /usr/local/bin、
普通用户默认 ~/.local/bin。无需 sudo，绝不修改 shell 配置文件，也绝不会覆盖
已有配置、凭据或记忆。
' ;;
        zh-CN:installer.warn_backup) printf '%s' '未能保留旧版本程序的备份' ;;
        zh-CN:installer.warn_compat_create) printf '%s' '未能创建兼容链接 {name}（仍可直接使用 {bin}）' ;;
        zh-CN:installer.warn_compat_refresh) printf '%s' '未能刷新兼容链接 {name}（仍可直接使用 {bin}）' ;;
        zh-CN:installer.warn_compat_untouched) printf '%s' '{path} 不是 Nico 程序；已保持原样' ;;
        zh-CN:installer.warn_entry_exists) printf '%s' '{entry} 已存在且不属于当前安装；已保持原样' ;;
        zh-CN:installer.warn_lang_unsupported_old) printf '%s' '当前安装的版本（{version}）不支持界面语言参数；将按默认方式继续。' ;;
        zh-CN:installer.warn_legacy_disable) printf '%s' '未能停用旧的用户级服务；开机时它可能仍会启动' ;;
        zh-CN:installer.warn_legacy_fallback) printf '%s' '系统服务未能启动；已重新拉起原来的用户级服务' ;;
        zh-CN:installer.warn_legacy_reenable) printf '%s' '无法重新启用旧的用户级服务' ;;
        zh-CN:installer.warn_not_on_path) printf '%s' '`{bin}` 尚未加入你的 PATH（缺少 {dir}）' ;;
        zh-CN:installer.warn_other_copy) printf '%s' '{path} 处存在另一个 Nico 副本；未做改动' ;;
        zh-CN:installer.warn_service_did_not_restart) printf '%s' '服务未能重启；请运行 `nico logs` 或 `nico status`' ;;
        zh-CN:installer.warn_service_not_restarted) printf '%s' '服务未能重启；请运行 `nico status` 和 `nico logs`' ;;
        zh-CN:installer.warn_shadowed) printf '%s' '当前 `{bin}` 指向 {found}，而不是刚刚安装的版本' ;;
        zh-TW:installer.checksum_verified) printf '%s' '校驗碼已驗證' ;;
        zh-TW:installer.command_entry) printf '%s' '指令入口：{link}' ;;
        zh-TW:installer.dir_default) printf '%s' '預設路徑' ;;
        zh-TW:installer.dir_default_root) printf '%s' 'root 預設路徑' ;;
        zh-TW:installer.dir_existing) printf '%s' '現有安裝位置' ;;
        zh-TW:installer.dir_requested) printf '%s' '已指定' ;;
        zh-TW:installer.downloaded) printf '%s' '已下載 {asset}' ;;
        zh-TW:installer.err_archive_unreadable) printf '%s' '無法讀取下載的壓縮檔' ;;
        zh-TW:installer.err_bad_lang) printf '%s' '不支援的語言 `{value}`；支援：en、zh-CN、zh-TW、ja' ;;
        zh-TW:installer.err_candidate_no_run) printf '%s' '下載的程式無法執行；未安裝任何內容' ;;
        zh-TW:installer.err_cannot_install) printf '%s' '無法將程式安裝至 {dir}' ;;
        zh-TW:installer.err_cannot_stop_legacy) printf '%s' '無法停止舊的使用者層級服務；請先執行 `systemctl --user stop nico.service`' ;;
        zh-TW:installer.err_cannot_stop_service) printf '%s' '無法停止 nico.service；請手動停止或使用 `nico update`' ;;
        zh-TW:installer.err_cannot_unpack) printf '%s' '無法解壓縮 {asset}' ;;
        zh-TW:installer.err_cannot_write) printf '%s' '無法寫入 {dir}' ;;
        zh-TW:installer.err_checksum_mismatch) printf '%s' '{asset} 校驗碼不符（預期 {expected}，實際 {actual}）；未安裝任何內容' ;;
        zh-TW:installer.err_download_asset) printf '%s' '下載失敗：{url}（{version} 中可能沒有 {target} 對應的檔案？）' ;;
        zh-TW:installer.err_download_sums) printf '%s' '下載失敗：{url}（該版本缺少校驗碼檔案）' ;;
        zh-TW:installer.err_missing_binary) printf '%s' '壓縮檔中缺少名為 `{name}` 的常規檔案' ;;
        zh-TW:installer.err_missing_checksum_tool) printf '%s' '需要 sha256sum 或 shasum 來驗證下載檔案' ;;
        zh-TW:installer.err_missing_tool) printf '%s' '需要 {tool}，但找不到該指令' ;;
        zh-TW:installer.err_mkdir) printf '%s' '無法建立 {dir}' ;;
        zh-TW:installer.err_mktemp) printf '%s' '無法建立暫存目錄' ;;
        zh-TW:installer.err_needs_value) printf '%s' '{flag} 需要一個值' ;;
        zh-TW:installer.err_no_home) printf '%s' '未設定 HOME；請使用 --dir 指定安裝目錄' ;;
        zh-TW:installer.err_not_writable) printf '%s' '{dir} 無法寫入（請用 --dir 指定你有權限的目錄）' ;;
        zh-TW:installer.err_release_tag) printf '%s' '發布標籤無效；請使用類似 v0.4.3 的版本號' ;;
        zh-TW:installer.err_removed_broken) printf '%s' '新安裝的程式無法執行；已將其移除' ;;
        zh-TW:installer.err_resolve_version) printf '%s' '無法從 {api} 取得最新版本（可能是網路、代理或限流問題）。可傳入 --version v0.4.3 指定版本。' ;;
        zh-TW:installer.err_restored) printf '%s' '新安裝的程式無法執行；已自動復原為上一版本 {prev}' ;;
        zh-TW:installer.err_source_conflict) printf '%s' '--mirror 與 --download-url 只能擇一使用' ;;
        zh-TW:installer.err_source_missing) printf '%s' '--save-release-source 需要至少一個明確指定的 HTTP(S) 發布來源' ;;
        zh-TW:installer.err_source_save) printf '%s' 'Nico 已安裝，但無法透過 {path} 儲存發布來源；請使用 v0.4.3 或更新版本並檢查上述設定錯誤' ;;
        zh-TW:installer.err_source_url) printf '%s' '{source} 的發布來源網址無效；請使用不含查詢參數或片段的絕對 HTTP(S) 網址' ;;
        zh-TW:installer.err_sums_missing) printf '%s' 'SHA256SUMS 中未列出 {asset}' ;;
        zh-TW:installer.err_unexpected_entry) printf '%s' '壓縮檔包含未預期的項目：{member}' ;;
        zh-TW:installer.err_unexpected_type) printf '%s' '壓縮檔包含異常的項目類型：{entry}' ;;
        zh-TW:installer.err_unknown_option) printf '%s' '未知選項：{opt}（請查看 --help）' ;;
        zh-TW:installer.err_unsafe_path) printf '%s' '壓縮檔包含不安全路徑：{member}' ;;
        zh-TW:installer.err_unsupported_arch) printf '%s' '不支援的 CPU 架構：{arch}（Nico 支援 x86_64 與 aarch64）' ;;
        zh-TW:installer.err_unsupported_os) printf '%s' '不支援的作業系統：{os}（Nico 支援 Linux 與 macOS）' ;;
        zh-TW:installer.err_version_mismatch) printf '%s' '下載的程式回報版本為 {got}，但發行版本為 {expected}；未安裝任何內容' ;;
        zh-TW:installer.install_dir) printf '%s' '安裝目錄：{dir} {reason}' ;;
        zh-TW:installer.installed) printf '%s' '已安裝 {new} 至 {path}' ;;
        zh-TW:installer.lets_meet) printf '%s' '讓我們先互相認識一下吧。' ;;
        zh-TW:installer.no_terminal) printf '%s' '未偵測到終端機，已略過互動式設定。' ;;
        zh-TW:installer.path_cannot_modify) printf '%s' '安裝指令碼無法修改目前 shell 的環境。請在該 shell 中執行：' ;;
        zh-TW:installer.path_permanent) printf '%s' '若需永久生效（本指令碼不會自動更動你的設定檔）：' ;;
        zh-TW:installer.platform) printf '%s' '平台：{os} {arch}' ;;
        zh-TW:installer.prerelease_warn) printf '%s' '{version} 為預發行版本，僅因你明確指定而安裝。' ;;
        zh-TW:installer.prev_service_restarted) printf '%s' '已重新啟動原本的服務' ;;
        zh-TW:installer.reinstalled) printf '%s' '已在 {path} 重新安裝 {new}' ;;
        zh-TW:installer.release) printf '%s' '版本：{version}' ;;
        zh-TW:installer.release_api) printf '%s' '發布查詢 API：{url}' ;;
        zh-TW:installer.release_download) printf '%s' '發布下載來源：{url}' ;;
        zh-TW:installer.release_prompt) printf '%s' '儲存這些發布來源供日後更新使用（取代對應設定）？[y/N]' ;;
        zh-TW:installer.release_trust) printf '%s' '僅儲存您信任的發布來源；同一來源提供的雜湊值無法證明發布者身分。' ;;
        zh-TW:installer.root_hint) printf '%s' '若需系統層級的權限隔離，請改用專用的非 root 帳戶。' ;;
        zh-TW:installer.root_warn) printf '%s' '目前以 root 執行：Nico 的 bash 工具會以 root 權限執行指令。' ;;
        zh-TW:installer.run_new_with) printf '%s' '請用此路徑執行新版本：{path}' ;;
        zh-TW:installer.service_restarted) printf '%s' '服務已重新啟動' ;;
        zh-TW:installer.stopping_legacy) printf '%s' '正在停止舊的使用者層級服務' ;;
        zh-TW:installer.stopping_service) printf '%s' '正在停止執行中的服務' ;;
        zh-TW:installer.summary_binary) printf '%s' '程式路徑：{path}' ;;
        zh-TW:installer.summary_get_started) printf '%s' '開始使用：' ;;
        zh-TW:installer.summary_installed) printf '%s' 'Nico Agents v{version} 安裝成功。' ;;
        zh-TW:installer.tagline) printf '%s' '一隻記性很好的小助手。' ;;
        zh-TW:installer.unpacked) printf '%s' '已解壓縮' ;;
        zh-TW:installer.upgraded) printf '%s' '已將 {path} 從 {prev} 升級至 {new}' ;;
        zh-TW:installer.usage) printf '%s' 'Nico Agents 安裝程式

用法：install.sh [選項]

選項：
  --lang <code>      介面語言：en、zh-CN、zh-TW、ja
  --version <tag>    安裝指定版本（例如 v0.4.3）
  --api-url <base>    發布 API 儲存庫基本網址（不含 /releases/latest）
  --download-url <base>  發布下載基本網址（不含 /<tag>/<asset>）
  --mirror <prefix>   在官方下載基本網址前加上可信代理前綴
  --save-release-source  儲存指定的 HTTP(S) 發布來源供後續更新（v0.4.3 起）
  --no-setup         僅安裝程式，不啟動互動式設定精靈
  --dir <path>       安裝至指定目錄 <path>
  -h, --help         顯示此說明

安裝程式會下載預編譯執行檔，驗證官方發布的 SHA-256 後進行安裝。
安裝目錄優先順序：--dir > 現有 Nico 所在目錄 > root 預設 /usr/local/bin、
一般使用者預設 ~/.local/bin。不需 sudo，絕不修改 shell 設定檔，也絕不會覆寫
現有設定、憑證或記憶。
' ;;
        zh-TW:installer.warn_backup) printf '%s' '未能保留舊版本程式的備份' ;;
        zh-TW:installer.warn_compat_create) printf '%s' '未能建立相容連結 {name}（仍可直接使用 {bin}）' ;;
        zh-TW:installer.warn_compat_refresh) printf '%s' '未能重新整理相容連結 {name}（仍可直接使用 {bin}）' ;;
        zh-TW:installer.warn_compat_untouched) printf '%s' '{path} 並非 Nico 程式；已保持原樣' ;;
        zh-TW:installer.warn_entry_exists) printf '%s' '{entry} 已存在且不屬於目前安裝；已保持原樣' ;;
        zh-TW:installer.warn_lang_unsupported_old) printf '%s' '目前安裝的版本（{version}）不支援介面語言參數；將以預設方式繼續。' ;;
        zh-TW:installer.warn_legacy_disable) printf '%s' '未能停用舊的使用者層級服務；開機時它可能仍會啟動' ;;
        zh-TW:installer.warn_legacy_fallback) printf '%s' '系統服務未能啟動；已重新拉起原本的使用者層級服務' ;;
        zh-TW:installer.warn_legacy_reenable) printf '%s' '無法重新啟用舊的使用者層級服務' ;;
        zh-TW:installer.warn_not_on_path) printf '%s' '`{bin}` 尚未加入你的 PATH（缺少 {dir}）' ;;
        zh-TW:installer.warn_other_copy) printf '%s' '{path} 處存在另一個 Nico 副本；未做更動' ;;
        zh-TW:installer.warn_service_did_not_restart) printf '%s' '服務未能重新啟動；請執行 `nico logs` 或 `nico status`' ;;
        zh-TW:installer.warn_service_not_restarted) printf '%s' '服務未能重新啟動；請執行 `nico status` 與 `nico logs`' ;;
        zh-TW:installer.warn_shadowed) printf '%s' '目前 `{bin}` 指向 {found}，而非剛剛安裝的版本' ;;
        ja:installer.checksum_verified) printf '%s' 'チェックサムを検証しました' ;;
        ja:installer.command_entry) printf '%s' 'コマンド登録: {link}' ;;
        ja:installer.dir_default) printf '%s' '標準パス' ;;
        ja:installer.dir_default_root) printf '%s' 'root の標準パス' ;;
        ja:installer.dir_existing) printf '%s' '既存の配置先' ;;
        ja:installer.dir_requested) printf '%s' '指定パス' ;;
        ja:installer.downloaded) printf '%s' '{asset} をダウンロードしました' ;;
        ja:installer.err_archive_unreadable) printf '%s' 'ダウンロードしたアーカイブを読み取れません' ;;
        ja:installer.err_bad_lang) printf '%s' '未対応の言語 `{value}` です。対応: en, zh-CN, zh-TW, ja' ;;
        ja:installer.err_candidate_no_run) printf '%s' 'ダウンロードしたバイナリが動作しません。インストールを中止しました' ;;
        ja:installer.err_cannot_install) printf '%s' '{dir} にバイナリをインストールできません' ;;
        ja:installer.err_cannot_stop_legacy) printf '%s' '旧ユーザーサービスを停止できません。`systemctl --user stop nico.service` で停止してください' ;;
        ja:installer.err_cannot_stop_service) printf '%s' 'nico.service を停止できません。手動で停止するか `nico update` をお使いください' ;;
        ja:installer.err_cannot_unpack) printf '%s' '{asset} を展開できません' ;;
        ja:installer.err_cannot_write) printf '%s' '{dir} に書き込めません' ;;
        ja:installer.err_checksum_mismatch) printf '%s' '{asset} のチェックサムが一致しません（期待: {expected}、実際: {actual}）。インストールは中止されました' ;;
        ja:installer.err_download_asset) printf '%s' 'ダウンロード失敗: {url}（{version} に {target} 用のアセットがありませんか？）' ;;
        ja:installer.err_download_sums) printf '%s' 'ダウンロード失敗: {url}（チェックサムファイルが見つかりません）' ;;
        ja:installer.err_missing_binary) printf '%s' 'アーカイブに通常ファイル `{name}` が含まれていません' ;;
        ja:installer.err_missing_checksum_tool) printf '%s' 'ダウンロードの検証に sha256sum または shasum が必要です' ;;
        ja:installer.err_missing_tool) printf '%s' '{tool} が必要ですが見つかりません' ;;
        ja:installer.err_mkdir) printf '%s' '{dir} を作成できません' ;;
        ja:installer.err_mktemp) printf '%s' '一時ディレクトリを作成できません' ;;
        ja:installer.err_needs_value) printf '%s' '{flag} には値が必要です' ;;
        ja:installer.err_no_home) printf '%s' 'HOME が設定されていません。--dir でインストール先を指定してください' ;;
        ja:installer.err_not_writable) printf '%s' '{dir} に書き込めません（--dir で書き込み可能なディレクトリを指定してください）' ;;
        ja:installer.err_release_tag) printf '%s' '無効なリリースタグです。v0.4.3 のようなバージョンを指定してください' ;;
        ja:installer.err_removed_broken) printf '%s' 'インストールしたバイナリが動作しないため削除しました' ;;
        ja:installer.err_resolve_version) printf '%s' '{api} から最新リリースを取得できません（ネットワーク、プロキシ、またはレート制限）。--version v0.4.3 のように指定してください。' ;;
        ja:installer.err_restored) printf '%s' 'インストールしたバイナリが動作しないため、以前のバージョン {prev} に復元しました' ;;
        ja:installer.err_source_conflict) printf '%s' '--mirror と --download-url は同時に指定できません' ;;
        ja:installer.err_source_missing) printf '%s' '--save-release-source には少なくとも一つの HTTP(S) 配信元の明示指定が必要です' ;;
        ja:installer.err_source_save) printf '%s' 'Nico はインストール済みですが、{path} で配信元を保存できませんでした。v0.4.3 以降を使い、上記の設定エラーを確認してください' ;;
        ja:installer.err_source_url) printf '%s' '{source} のベース URL が無効です。クエリとフラグメントを含まない絶対 HTTP(S) URL を指定してください' ;;
        ja:installer.err_sums_missing) printf '%s' 'SHA256SUMS に {asset} が記載されていません' ;;
        ja:installer.err_unexpected_entry) printf '%s' 'アーカイブに予期しないファイルが含まれています: {member}' ;;
        ja:installer.err_unexpected_type) printf '%s' 'アーカイブに予期しないエントリ種別が含まれています: {entry}' ;;
        ja:installer.err_unknown_option) printf '%s' '不明なオプションです: {opt}（--help を参照）' ;;
        ja:installer.err_unsafe_path) printf '%s' 'アーカイブに安全でないパスが含まれています: {member}' ;;
        ja:installer.err_unsupported_arch) printf '%s' '未対応の CPU アーキテクチャです: {arch}（x86_64 と aarch64 に対応しています）' ;;
        ja:installer.err_unsupported_os) printf '%s' '未対応の OS です: {os}（Linux と macOS に対応しています）' ;;
        ja:installer.err_version_mismatch) printf '%s' 'ダウンロードしたバイナリは {got} を返しましたが、リリースは {expected} です。インストールを中止しました' ;;
        ja:installer.install_dir) printf '%s' 'インストール先: {dir} {reason}' ;;
        ja:installer.installed) printf '%s' '{new} を {path} にインストールしました' ;;
        ja:installer.lets_meet) printf '%s' 'それでは、初期設定を始めましょう。' ;;
        ja:installer.no_terminal) printf '%s' 'ターミナルがないため、セットアップをスキップしました。' ;;
        ja:installer.path_cannot_modify) printf '%s' 'このスクリプトから現在のシェル環境は変更できません。次のコマンドを実行してください:' ;;
        ja:installer.path_permanent) printf '%s' '恒久的に設定するには以下を実行してください（設定ファイルは自動変更していません）:' ;;
        ja:installer.platform) printf '%s' 'プラットフォーム: {os} {arch}' ;;
        ja:installer.prerelease_warn) printf '%s' '{version} はプレリリース版です。明示指定されたためインストールします。' ;;
        ja:installer.prev_service_restarted) printf '%s' '以前のサービスを再び起動しました' ;;
        ja:installer.reinstalled) printf '%s' '{path} に {new} を再インストールしました' ;;
        ja:installer.release) printf '%s' 'リリース: {version}' ;;
        ja:installer.release_api) printf '%s' 'リリース API: {url}' ;;
        ja:installer.release_download) printf '%s' 'リリースの配信元: {url}' ;;
        ja:installer.release_prompt) printf '%s' '指定された配信元を今後の更新用に保存しますか（該当設定を上書き）？ [y/N]' ;;
        ja:installer.release_trust) printf '%s' '信頼できる配信元だけを保存してください。同じ配信元のチェックサムは発行元を証明しません。' ;;
        ja:installer.root_hint) printf '%s' 'OS レベルの分離が必要な場合は専用の非 root アカウントをご利用ください。' ;;
        ja:installer.root_warn) printf '%s' 'root で実行中: Nico の bash ツールは root 権限でコマンドを実行します。' ;;
        ja:installer.run_new_with) printf '%s' '新しい方を実行するにはこちらを使ってください: {path}' ;;
        ja:installer.service_restarted) printf '%s' 'サービスを再起動しました' ;;
        ja:installer.stopping_legacy) printf '%s' '旧ユーザーサービスを停止中' ;;
        ja:installer.stopping_service) printf '%s' '稼働中のサービスを停止中' ;;
        ja:installer.summary_binary) printf '%s' 'バイナリ:  {path}' ;;
        ja:installer.summary_get_started) printf '%s' 'はじめ方:' ;;
        ja:installer.summary_installed) printf '%s' 'Nico Agents v{version} のインストールが完了しました。' ;;
        ja:installer.tagline) printf '%s' '記憶力のよい小さなエージェント。' ;;
        ja:installer.unpacked) printf '%s' '展開しました' ;;
        ja:installer.upgraded) printf '%s' '{path} を {prev} → {new} にアップグレードしました' ;;
        ja:installer.usage) printf '%s' 'Nico Agents インストーラー

使い方: install.sh [オプション]

オプション:
  --lang <code>      表示言語: en、zh-CN、zh-TW、ja
  --version <tag>    指定したリリースをインストール（例: v0.4.3）
  --api-url <base>    リポジトリ API のベース URL（/releases/latest は含めない）
  --download-url <base>  配信元のベース URL（/<tag>/<asset> は含めない）
  --mirror <prefix>   公式配信 URL に信頼できるプロキシの接頭辞を付ける
  --save-release-source  指定した HTTP(S) 配信元を今後の更新用に保存（v0.4.3 以降）
  --no-setup         インストールのみ行い、初期設定を開始しない
  --dir <path>       デフォルト以外のディレクトリにインストール
  -h, --help         このヘルプを表示

このインストーラーはビルド済みバイナリをダウンロードし、公開 SHA-256 を検証して
配置します。配置先の優先順は --dir、既存 Nico の場所、root なら /usr/local/bin、
一般ユーザーなら ~/.local/bin です。sudo やシェル設定の変更は行わず、設定や
認証情報、記憶を上書きすることもありません。
' ;;
        ja:installer.warn_backup) printf '%s' '以前のバイナリのバックアップを残せませんでした' ;;
        ja:installer.warn_compat_create) printf '%s' '互換リンク {name} を作成できませんでした（コマンドは {bin} として利用できます）' ;;
        ja:installer.warn_compat_refresh) printf '%s' '互換リンク {name} を更新できませんでした（コマンドは {bin} として利用できます）' ;;
        ja:installer.warn_compat_untouched) printf '%s' '{path} は Nico ではないためそのまま残しました' ;;
        ja:installer.warn_entry_exists) printf '%s' '{entry} はすでに存在し、このインストールではないためそのまま残しました' ;;
        ja:installer.warn_lang_unsupported_old) printf '%s' 'インストールしたバージョン（{version}）は言語オプションに未対応のため、--lang なしで続行します。' ;;
        ja:installer.warn_legacy_disable) printf '%s' '旧ユーザーサービスを無効化できませんでした。起動時に自動開始される可能性があります' ;;
        ja:installer.warn_legacy_fallback) printf '%s' 'システムサービスが起動しなかったため、以前のユーザーサービスを再開しました' ;;
        ja:installer.warn_legacy_reenable) printf '%s' '旧ユーザーサービスを再有効化できませんでした' ;;
        ja:installer.warn_not_on_path) printf '%s' '`{bin}` がまだ PATH に通っていません（{dir} が含まれていません）' ;;
        ja:installer.warn_other_copy) printf '%s' '{path} に別の Nico が存在します（変更していません）' ;;
        ja:installer.warn_service_did_not_restart) printf '%s' 'サービスが再起動しませんでした。`nico logs` または `nico status` を確認してください' ;;
        ja:installer.warn_service_not_restarted) printf '%s' 'サービスを再起動できませんでした。`nico status` と `nico logs` を確認してください' ;;
        ja:installer.warn_shadowed) printf '%s' '現在の `{bin}` は今インストールしたものではなく {found} を指しています' ;;
        *) printf '%s' "$1" ;;
    esac
}
# --- END GENERATED I18N ---

replace_var() {
    _rv_text="$1"
    _rv_pat="{$2}"
    _rv_val="$3"
    case "$_rv_text" in
        *"$_rv_pat"*)
            _rv_pre="${_rv_text%%"$_rv_pat"*}"
            _rv_post="${_rv_text#*"$_rv_pat"}"
            printf '%s%s%s' "$_rv_pre" "$_rv_val" "$_rv_post"
            ;;
        *)
            printf '%s' "$_rv_text"
            ;;
    esac
}

msg() {
    _msg_key="$1"
    shift
    _msg_text="$(i18n_raw "$_msg_key")"
    if [ "$_msg_text" = "$_msg_key" ] && [ "${INSTALL_LANG:-en}" != "en" ]; then
        _saved_lang="$INSTALL_LANG"
        INSTALL_LANG="en"
        _msg_text="$(i18n_raw "$_msg_key")"
        INSTALL_LANG="$_saved_lang"
    fi
    for _kv in "$@"; do
        _k="${_kv%%=*}"
        _v="${_kv#*=}"
        _msg_text="$(replace_var "$_msg_text" "$_k" "$_v")"
    done
    printf '%s' "$_msg_text"
}

normalize_lang() {
    _nl_raw="$(printf '%s' "$1" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' | tr '[:upper:]_' '[:lower:]-')"
    case "$_nl_raw" in
        en) printf 'en' ;;
        zh-cn) printf 'zh-CN' ;;
        zh-tw) printf 'zh-TW' ;;
        ja) printf 'ja' ;;
        *) return 1 ;;
    esac
}

usage() {
    printf '%s\n' "$(msg "installer.usage")"
}

# --- arguments -------------------------------------------------------------

ARG_LANG=""
EXPLICIT_LANG=0
SHOW_HELP=0
MISSING_FLAG=""
BAD_OPT=""

while [ $# -gt 0 ]; do
    case "$1" in
        --lang)
            if [ $# -lt 2 ]; then
                MISSING_FLAG="--lang"
                break
            fi
            ARG_LANG="$2"
            EXPLICIT_LANG=1
            shift 2
            ;;
        --lang=*)
            ARG_LANG="${1#*=}"
            EXPLICIT_LANG=1
            shift
            ;;
        --version)
            if [ $# -lt 2 ]; then
                MISSING_FLAG="--version"
                break
            fi
            VERSION="$2"
            shift 2
            ;;
        --version=*)
            VERSION="${1#*=}"
            shift
            ;;
        --dir)
            if [ $# -lt 2 ]; then
                MISSING_FLAG="--dir"
                break
            fi
            INSTALL_DIR="$2"
            shift 2
            ;;
        --dir=*)
            INSTALL_DIR="${1#*=}"
            shift
            ;;
        --api-url | --download-url | --mirror | --api-url=* | --download-url=* | --mirror=*)
            _flag="${1%%=*}"
            case "$1" in
                *=*) _value="${1#*=}"; shift ;;
                *)
                    if [ "$#" -lt 2 ]; then MISSING_FLAG="$_flag"; break; fi
                    _value="$2"; shift 2 ;;
            esac
            if [ -z "$_value" ]; then EMPTY_SOURCE_FLAG="$_flag"; fi
            case "$_flag" in
                --api-url) API_BASE="$_value" ;;
                --download-url) DOWNLOAD_BASE="$_value"; ARG_DOWNLOAD=1 ;;
                --mirror) MIRROR="$_value"; ARG_MIRROR=1 ;;
            esac
            ;;
        --save-release-source)
            SAVE_SOURCE=1
            shift
            ;;
        --no-setup)
            DO_SETUP=0
            shift
            ;;
        --allow-root)
            shift
            ;;
        -h | --help)
            SHOW_HELP=1
            shift
            ;;
        *)
            BAD_OPT="$1"
            break
            ;;
    esac
done

# Detect an existing configuration so upgrades keep the operator's language
# without re-prompting, and without relying on the OS locale.
EXISTING_CONFIG="${NICO_CONFIG:-${XDG_CONFIG_HOME:-${HOME:-}/.config}/nico-agents/config.toml}"
HAS_EXISTING_CONFIG=0
EXISTING_LANG=""
if [ -n "${HOME:-}${NICO_CONFIG:-}${XDG_CONFIG_HOME:-}" ] && [ -s "$EXISTING_CONFIG" ]; then
    HAS_EXISTING_CONFIG=1
    _raw_lang="$(awk '
        /^[[:space:]]*\[/ { exit }
        /^[[:space:]]*language[[:space:]]*=/ {
            val = $0
            sub(/^[^=]*=[[:space:]]*/, "", val)
            sub(/[[:space:]]*(#.*)?$/, "", val)
            gsub(/^["'\'']|["'\'']$/, "", val)
            print val
            exit
        }
    ' "$EXISTING_CONFIG" 2>/dev/null || true)"
    if [ -n "$_raw_lang" ]; then
        EXISTING_LANG="$(normalize_lang "$_raw_lang" || true)"
    fi
fi

# Resolve initial language: --lang > NICO_LANG > config.toml > en.
INSTALL_LANG="en"
if [ -n "$EXISTING_LANG" ]; then
    INSTALL_LANG="$EXISTING_LANG"
fi
if [ -n "${NICO_LANG:-}" ]; then
    if ! _env_lang="$(normalize_lang "$NICO_LANG")"; then
        INSTALL_LANG="en"
        die "$(msg "installer.err_bad_lang" "value=$NICO_LANG")"
    fi
    INSTALL_LANG="$_env_lang"
fi
if [ "$EXPLICIT_LANG" = "1" ]; then
    if ! _flag_lang="$(normalize_lang "$ARG_LANG")"; then
        die "$(msg "installer.err_bad_lang" "value=$ARG_LANG")"
    fi
    INSTALL_LANG="$_flag_lang"
fi

if [ "$SHOW_HELP" = "1" ]; then
    usage
    exit 0
fi
if [ -n "$MISSING_FLAG" ]; then
    die "$(msg "installer.err_needs_value" "flag=$MISSING_FLAG")"
fi
if [ -n "$BAD_OPT" ]; then
    die "$(msg "installer.err_unknown_option" "opt=$BAD_OPT")"
fi

# Preserve proxy path prefixes (including embedded https://) and remove only
# trailing slashes. file:/// inputs remain usable for offline, one-shot installs.
trim_base() {
    _base="$1"
    while [ "${_base%/}" != "$_base" ]; do _base="${_base%/}"; done
    printf '%s' "$_base"
}

if [ -n "$EMPTY_SOURCE_FLAG" ]; then
    die "$(msg "installer.err_needs_value" "flag=$EMPTY_SOURCE_FLAG")"
fi
if [ "$ARG_MIRROR" = 1 ] && [ "$ARG_DOWNLOAD" = 1 ]; then
    die "$(msg "installer.err_source_conflict")"
fi
if [ "$ARG_MIRROR" = 1 ]; then
    case "$MIRROR" in
        http://?* | https://?*) DOWNLOAD_BASE="$(trim_base "$MIRROR")/$OFFICIAL_DOWNLOAD" ;;
        *) die "$(msg "installer.err_source_url" "source=--mirror")" ;;
    esac
fi

validate_base() {
    _authority="${1#*://}"
    _authority="${_authority%%/*}"
    case "$_authority" in *@*) die "$(msg "installer.err_source_url" "source=$2")" ;; esac
    case "$1" in
        *[[:space:][:cntrl:]]* | *'?'* | *'#'* | *'\'*) ;;
        http://?* | https://?*) [ -n "$_authority" ] && return 0 ;;
        file:///?*) return 0 ;;
    esac
    die "$(msg "installer.err_source_url" "source=$2")"
}

# Save only supplied HTTP(S) overrides, never an inferred or file:// source.
SAVE_API=""
SAVE_DOWNLOAD=""
if [ -n "$API_BASE" ]; then
    validate_base "$API_BASE" NICO_RELEASE_API/--api-url
    API_BASE="$(trim_base "$API_BASE")"
    case "$API_BASE" in http://* | https://*) SAVE_API="$API_BASE" ;; esac
fi
if [ -n "$DOWNLOAD_BASE" ]; then
    validate_base "$DOWNLOAD_BASE" NICO_RELEASE_DOWNLOAD/--download-url
    DOWNLOAD_BASE="$(trim_base "$DOWNLOAD_BASE")"
    case "$DOWNLOAD_BASE" in http://* | https://*) SAVE_DOWNLOAD="$DOWNLOAD_BASE" ;; esac
fi
if [ "$SAVE_SOURCE" = 1 ] && [ -z "$SAVE_API$SAVE_DOWNLOAD" ]; then
    die "$(msg "installer.err_source_missing")"
fi
API_BASE="${API_BASE:-$OFFICIAL_API}"
DOWNLOAD_BASE="${DOWNLOAD_BASE:-$OFFICIAL_DOWNLOAD}"

# --- language selection (first interactive step) ---------------------------

has_controlling_tty() {
    [ -t 1 ] && ( : </dev/tty ) 2>/dev/null
}

prompt_language() {
    if [ "$UNICODE" = "1" ]; then
        _prompt_sym="$(pink '❯')"
    else
        _prompt_sym="$(pink '>')"
    fi
    say ""
    say "  $(bold "$(purple 'LANGUAGE')")"
    say "  $_prompt_sym $(bold 'Choose your language')"
    say ""
    say "    $(purple '1'). $(bold 'English') $(dim '(default)')"
    say "    $(purple '2'). $(bold '简体中文')"
    say "    $(purple '3'). $(bold '繁體中文')"
    say "    $(purple '4'). $(bold '日本語')"
    say ""
    while :; do
        printf '  Select [1]: ' >/dev/tty
        if ! IFS= read -r _ans </dev/tty; then
            INSTALL_LANG="en"
            return 0
        fi
        _ans="$(printf '%s' "$_ans" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' | tr '[:upper:]_' '[:lower:]-')"
        case "$_ans" in
            "" | 1 | en | english)
                INSTALL_LANG="en"
                EXPLICIT_LANG=1
                return 0
                ;;
            2 | zh-cn)
                INSTALL_LANG="zh-CN"
                EXPLICIT_LANG=1
                return 0
                ;;
            3 | zh-tw)
                INSTALL_LANG="zh-TW"
                EXPLICIT_LANG=1
                return 0
                ;;
            4 | ja | japanese)
                INSTALL_LANG="ja"
                EXPLICIT_LANG=1
                return 0
                ;;
            *)
                say "  $(red '!') Please enter 1-4 (or press Enter for English)." >/dev/tty
                ;;
        esac
    done
}

if [ "$DO_SETUP" = "1" ] && [ "$EXPLICIT_LANG" = "0" ] &&
    [ -z "${NICO_LANG:-}" ] && [ "$HAS_EXISTING_CONFIG" = "0" ] &&
    has_controlling_tty; then
    prompt_language
fi

# --- preconditions ---------------------------------------------------------

say ""
say "  $(purple 'NICO AGENTS')"
say "  $(dim "$(msg "installer.tagline")")"
say ""

# Match the existing service scope during binary replacement. A legacy root
# user unit is kept in that scope until the new CLI migrates it; the installer
# never changes the scope itself, so it cannot disagree with `nico service
# install` about which instance is current.
SYSTEMCTL_SCOPE="--user"
LEGACY_UNIT=""
LEGACY_IS_OURS=0
if [ "$(id -u)" = 0 ]; then
    warn "$(msg "installer.root_warn")"
    say "    $(dim "$(msg "installer.root_hint")")"
    SYSTEMCTL_SCOPE=""
    LEGACY_UNIT="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user/nico.service"
    if [ -f "$LEGACY_UNIT" ] && grep -q '^# Managed by Nico Agents' "$LEGACY_UNIT"; then
        LEGACY_IS_OURS=1
    fi
    if [ ! -e "$SYSTEM_UNIT_DIR/nico.service" ] && [ "$LEGACY_IS_OURS" = 1 ]; then
        SYSTEMCTL_SCOPE="--user"
    fi
fi
systemctl_nico() { systemctl ${SYSTEMCTL_SCOPE:+$SYSTEMCTL_SCOPE} "$@"; }

# --- install directory -----------------------------------------------------

# A file counts as Nico only when it runs and says so; a same-named program from
# somewhere else is never adopted or overwritten.
is_nico() {
    [ -f "$1" ] && [ -x "$1" ] || return 1
    probe="$("$1" --version 2>/dev/null </dev/null | head -n 1)" || return 1
    case "$probe" in
        nico\ [0-9]* | nico-agents\ [0-9]*) return 0 ;;
        *) return 1 ;;
    esac
}

# Follows symlinks to the file that really holds the program, so an update
# replaces the binary and never a link pointing at it.
real_path() {
    rp="$1"
    hops=0
    while [ -L "$rp" ] && [ "$hops" -lt 20 ]; do
        target="$(readlink "$rp")" || break
        case "$target" in
            /*) rp="$target" ;;
            *) rp="$(dirname "$rp")/$target" ;;
        esac
        hops=$((hops + 1))
    done
    rdir="$(cd "$(dirname "$rp")" 2>/dev/null && pwd -P)" || {
        printf '%s' "$rp"
        return 0
    }
    printf '%s/%s' "$rdir" "$(basename "$rp")"
}

# The ExecStart binary of a unit this program wrote.
unit_binary() {
    [ -f "$1" ] && grep -q '^# Managed by Nico Agents' "$1" || return 1
    sed -n 's/^ExecStart="\{0,1\}\([^" ]*\)"\{0,1\} .*/\1/p' "$1" | head -n 1
}

# Existing installation, most authoritative first: the service that is running,
# then what PATH finds, then the directories earlier releases installed into.
# PATH alone is not enough: a root login shell often has no ~/.local/bin in it.
EXISTING_BIN=""
OTHER_COPIES=""
find_existing() {
    candidates=""
    if [ "$(id -u)" = 0 ]; then
        candidates="$(unit_binary "$SYSTEM_UNIT_DIR/nico.service" || true)"
    fi
    candidates="$candidates
$(unit_binary "${XDG_CONFIG_HOME:-${HOME:-}/.config}/systemd/user/nico.service" || true)
$(command -v nico 2>/dev/null || true)
$(command -v nico-agents 2>/dev/null || true)
${HOME:-}/.local/bin/nico
${HOME:-}/.local/bin/nico-agents
$SYSTEM_BIN_DIR/nico
$SYSTEM_BIN_DIR/nico-agents"
    old_ifs="$IFS"
    IFS='
'
    for candidate in $candidates; do
        IFS="$old_ifs"
        [ -n "$candidate" ] || continue
        case "$candidate" in /*) ;; *) continue ;; esac
        found="$(real_path "$candidate")"
        is_nico "$found" || continue
        if [ -z "$EXISTING_BIN" ]; then
            EXISTING_BIN="$found"
        elif [ "$found" != "$EXISTING_BIN" ]; then
            case "
$OTHER_COPIES
" in
                *"
$found
"*) ;;
                *) OTHER_COPIES="$OTHER_COPIES
$found" ;;
            esac
        fi
        IFS='
'
    done
    IFS="$old_ifs"
}

if [ -n "$INSTALL_DIR" ]; then
    DIR_REASON="$(msg "installer.dir_requested")"
else
    find_existing
    if [ -n "$EXISTING_BIN" ]; then
        INSTALL_DIR="$(dirname "$EXISTING_BIN")"
        DIR_REASON="$(msg "installer.dir_existing")"
    elif [ "$(id -u)" = 0 ]; then
        INSTALL_DIR="$SYSTEM_BIN_DIR"
        DIR_REASON="$(msg "installer.dir_default_root")"
    else
        [ -n "${HOME:-}" ] || die "$(msg "installer.err_no_home")"
        INSTALL_DIR="$HOME/.local/bin"
        DIR_REASON="$(msg "installer.dir_default")"
    fi
fi
step "$(msg "installer.install_dir" "dir=$INSTALL_DIR" "reason=$(dim "($DIR_REASON)")")"

for tool in curl tar; do
    command -v "$tool" >/dev/null 2>&1 || die "$(msg "installer.err_missing_tool" "tool=$tool")"
done
CHECKSUM_TOOL=""
if command -v sha256sum >/dev/null 2>&1; then
    CHECKSUM_TOOL="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
    CHECKSUM_TOOL="shasum"
else
    die "$(msg "installer.err_missing_checksum_tool")"
fi

# --- platform --------------------------------------------------------------

OS="$(uname -s 2>/dev/null || echo unknown)"
ARCH="$(uname -m 2>/dev/null || echo unknown)"
case "$OS" in
    Linux) OS_NAME="Linux" ;;
    Darwin) OS_NAME="macOS" ;;
    *) die "$(msg "installer.err_unsupported_os" "os=$OS")" ;;
esac
case "$ARCH" in
    x86_64 | amd64) ARCH_NAME="x86_64" ;;
    aarch64 | arm64) ARCH_NAME="aarch64" ;;
    *) die "$(msg "installer.err_unsupported_arch" "arch=$ARCH")" ;;
esac
case "$OS_NAME/$ARCH_NAME" in
    Linux/x86_64) TARGET="x86_64-unknown-linux-musl" ;;
    Linux/aarch64) TARGET="aarch64-unknown-linux-musl" ;;
    macOS/x86_64) TARGET="x86_64-apple-darwin" ;;
    macOS/aarch64) TARGET="aarch64-apple-darwin" ;;
esac
step "$(msg "installer.platform" "os=$OS_NAME" "arch=$ARCH_NAME")"

# --- release ---------------------------------------------------------------

release_get() {
    _url="$1"
    shift
    case "$_url" in
        https://*) _redirect_protocols='=https' ;;
        *) _redirect_protocols='=http,https' ;;
    esac
    curl -q -fsSL --globoff --proto '=http,https,file' --proto-redir "$_redirect_protocols" \
        --max-redirs 10 --connect-timeout 8 --retry 2 --retry-connrefused \
        --retry-max-time 45 -H 'user-agent: nico-installer' "$@" "$_url"
}

resolve_version() {
    if [ -n "$VERSION" ]; then
        case "$VERSION" in
            v*) printf '%s' "$VERSION" ;;
            *) printf 'v%s' "$VERSION" ;;
        esac
        return 0
    fi
    body="$(release_get "${API_BASE}/releases/latest" --max-time 25)" || return 1
    # Only the tag name is needed; avoid depending on a JSON parser.
    tag="$(printf '%s' "$body" |
        grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' |
        head -n 1 |
        sed -e 's/.*"\([^"]*\)"$/\1/')"
    case "$tag" in
        v[0-9]*) printf '%s' "$tag" ;;
        *) return 1 ;;
    esac
}

if ! VERSION="$(resolve_version)"; then
    die "$(msg "installer.err_resolve_version" "api=${API_BASE}")"
fi
case "$VERSION" in
    *[!a-zA-Z0-9.+-]*) die "$(msg "installer.err_release_tag")" ;;
    v[0-9]*) ;;
    *) die "$(msg "installer.err_release_tag")" ;;
esac
case "$VERSION" in
    *-*)
        warn "$(msg "installer.prerelease_warn" "version=$VERSION")"
        ;;
esac
step "$(msg "installer.release" "version=$VERSION")"

# --- download --------------------------------------------------------------

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t nico)" || die "$(msg "installer.err_mktemp")"
SERVICE_WAS_RUNNING=0
LEGACY_WAS_RUNNING=0
LEGACY_WAS_ENABLED=0
SERVICE_RESTARTED=0
INSTALL_SUCCEEDED=0

# Whatever happens after the old service was stopped, put it back. A failed
# install, a failed checksum or Ctrl-C must not leave the operator with a
# working installation that is silently not running. A running legacy unit is
# started again only when the current scope cannot be started, so two Nico
# instances never run at once.
restore_service() {
    # A failed update must leave the enabled state as it was, even when no
    # service was running at the time.
    if [ "$INSTALL_SUCCEEDED" = "0" ] && [ "$SERVICE_RESTARTED" = "0" ] &&
        [ "$LEGACY_WAS_ENABLED" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ] &&
        [ "$SERVICE_WAS_RUNNING" = "0" ] && [ "$LEGACY_WAS_RUNNING" = "0" ] &&
        ! systemctl is-enabled --quiet nico.service >/dev/null 2>&1; then
        systemctl --user enable nico.service >/dev/null 2>&1 ||
            warn "$(msg "installer.warn_legacy_reenable")"
    fi
    [ "$SERVICE_RESTARTED" = "0" ] || return 0
    if [ "$SERVICE_WAS_RUNNING" = "1" ] || [ "$LEGACY_WAS_RUNNING" = "1" ]; then
        if systemctl_nico start nico.service 2>/dev/null; then
            say "$(mark) $(msg "installer.prev_service_restarted")"
        elif [ "$LEGACY_WAS_RUNNING" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ] &&
            { [ "$LEGACY_WAS_ENABLED" = "0" ] ||
                systemctl is-enabled --quiet nico.service >/dev/null 2>&1 ||
                systemctl --user enable nico.service 2>/dev/null; } &&
            systemctl --user start nico.service 2>/dev/null; then
            warn "$(msg "installer.warn_legacy_fallback")"
        else
            warn "$(msg "installer.warn_service_not_restarted")"
        fi
    fi
}

cleanup() {
    restore_service
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT HUP INT TERM

ASSET="${BINARY_NAME}-agents-${TARGET}.tar.gz"
ASSET_URL="${DOWNLOAD_BASE}/${VERSION}/${ASSET}"
SUM_URL="${DOWNLOAD_BASE}/${VERSION}/SHA256SUMS"

if ! release_get "$ASSET_URL" --max-time 120 -o "$TMP_DIR/$ASSET"; then
    die "$(msg "installer.err_download_asset" "url=$ASSET_URL" "target=$TARGET" "version=$VERSION")"
fi
step "$(msg "installer.downloaded" "asset=$(dim "$ASSET")")"

if ! release_get "$SUM_URL" --max-time 25 -o "$TMP_DIR/SHA256SUMS"; then
    die "$(msg "installer.err_download_sums" "url=$SUM_URL")"
fi

# --- verify ----------------------------------------------------------------

EXPECTED="$(grep -E "[[:space:]]\*?(\./)?${ASSET}\$" "$TMP_DIR/SHA256SUMS" | head -n 1 | awk '{print $1}')"
[ -n "$EXPECTED" ] || die "$(msg "installer.err_sums_missing" "asset=$ASSET")"
if [ "$CHECKSUM_TOOL" = "sha256sum" ]; then
    ACTUAL="$(sha256sum "$TMP_DIR/$ASSET" | awk '{print $1}')"
else
    ACTUAL="$(shasum -a 256 "$TMP_DIR/$ASSET" | awk '{print $1}')"
fi
[ "$ACTUAL" = "$EXPECTED" ] || die "$(msg "installer.err_checksum_mismatch" "asset=$ASSET" "expected=$EXPECTED" "actual=$ACTUAL")"
step "$(msg "installer.checksum_verified")"

# --- unpack safely ---------------------------------------------------------

# Names are checked for traversal and for belonging to the expected set, and
# entry *types* are checked as well: a symlink or a device node named `nico`
# would otherwise pass a name-only filter and be followed by `cp`. The listing is
# read from a file rather than a pipe so that a failure aborts this shell and
# not just a subshell.
tar -tvzf "$TMP_DIR/$ASSET" >"$TMP_DIR/members" || die "$(msg "installer.err_archive_unreadable")"
while IFS= read -r entry; do
    [ -n "$entry" ] || continue
    case "$entry" in
        -*) ;;
        d*) ;;
        *) die "$(msg "installer.err_unexpected_type" "entry=$entry")" ;;
    esac
    member="$(printf '%s' "$entry" | awk '{print $NF}')"
    case "$member" in
        ./*) member="${member#./}" ;;
    esac
    case "$member" in
        /* | ../* | */../* | */..) die "$(msg "installer.err_unsafe_path" "member=$member")" ;;
        "$BINARY_NAME" | "$BINARY_NAME"/* | README* | QUICKSTART* | LICENSE* | SHA256SUMS) ;;
        *) die "$(msg "installer.err_unexpected_entry" "member=$member")" ;;
    esac
done <"$TMP_DIR/members"

mkdir -p "$TMP_DIR/unpacked"
if ! tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR/unpacked"; then
    die "$(msg "installer.err_cannot_unpack" "asset=$ASSET")"
fi
[ -f "$TMP_DIR/unpacked/$BINARY_NAME" ] && [ ! -L "$TMP_DIR/unpacked/$BINARY_NAME" ] ||
    die "$(msg "installer.err_missing_binary" "name=$BINARY_NAME")"
chmod 755 "$TMP_DIR/unpacked/$BINARY_NAME"
step "$(msg "installer.unpacked")"

# --- install ---------------------------------------------------------------

# Compare with what is installed, so the operator knows what is happening.
PREVIOUS=""
if [ -x "$INSTALL_DIR/$BINARY_NAME" ]; then
    PREVIOUS="$("$INSTALL_DIR/$BINARY_NAME" --version 2>/dev/null | awk '{print $2}' || true)"
fi

mkdir -p "$INSTALL_DIR" || die "$(msg "installer.err_mkdir" "dir=$INSTALL_DIR")"
[ -w "$INSTALL_DIR" ] || die "$(msg "installer.err_not_writable" "dir=$INSTALL_DIR")"

# Same directory, same filesystem: the rename is atomic, so an interrupted
# install leaves either the old or the new binary, never a half-written one.
TEMP_BIN="$INSTALL_DIR/.$BINARY_NAME.new.$$"
if ! cp "$TMP_DIR/unpacked/$BINARY_NAME" "$TEMP_BIN"; then
    rm -f "$TEMP_BIN"
    die "$(msg "installer.err_cannot_write" "dir=$INSTALL_DIR")"
fi
chmod 755 "$TEMP_BIN"

# Prove the candidate runs *before* replacing anything, exactly like `nico
# update` does, and require it to report the version that was asked for. Doing
# this before stopping the service keeps the outage limited to the swap itself.
NEW_VERSION="$("$TEMP_BIN" --version 2>/dev/null | awk '{print $2}' || true)"
if [ -z "$NEW_VERSION" ]; then
    rm -f "$TEMP_BIN"
    die "$(msg "installer.err_candidate_no_run")"
fi
if [ "$NEW_VERSION" != "${VERSION#v}" ]; then
    rm -f "$TEMP_BIN"
    die "$(msg "installer.err_version_mismatch" "got=$NEW_VERSION" "expected=${VERSION#v}")"
fi

# A running service must be stopped through systemd, not replaced underneath.
# When an interrupted migration left both units behind, both are stopped so the
# new binary is never written while any Nico process still maps it.
SERVICE_WAS_RUNNING=0
LEGACY_WAS_RUNNING=0
if command -v systemctl >/dev/null 2>&1 &&
    systemctl_nico is-active --quiet nico.service >/dev/null 2>&1; then
    SERVICE_WAS_RUNNING=1
    say "$(mark) $(msg "installer.stopping_service")"
    if ! systemctl_nico stop nico.service; then
        SERVICE_WAS_RUNNING=0
        rm -f "$TEMP_BIN"
        die "$(msg "installer.err_cannot_stop_service")"
    fi
fi
if [ "$LEGACY_IS_OURS" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ]; then
    if systemctl --user is-active --quiet nico.service >/dev/null 2>&1; then
        LEGACY_WAS_RUNNING=1
        say "$(mark) $(msg "installer.stopping_legacy")"
        if ! systemctl --user stop nico.service; then
            LEGACY_WAS_RUNNING=0
            rm -f "$TEMP_BIN"
            die "$(msg "installer.err_cannot_stop_legacy")"
        fi
    fi
    # A migration was interrupted. Keep the old unit from starting at the next
    # boot while the system unit owns the deployment; a fallback re-enables it.
    if systemctl --user is-enabled --quiet nico.service >/dev/null 2>&1; then
        LEGACY_WAS_ENABLED=1
        systemctl --user disable nico.service >/dev/null 2>&1 ||
            warn "$(msg "installer.warn_legacy_disable")"
    fi
fi

# Keep the previous binary, so an upgrade can be undone with a single mv.
if [ -n "$PREVIOUS" ]; then
    cp -p "$INSTALL_DIR/$BINARY_NAME" "$INSTALL_DIR/$BINARY_NAME.prev" ||
        warn "$(msg "installer.warn_backup")"
fi

mv -f "$TEMP_BIN" "$INSTALL_DIR/$BINARY_NAME" || {
    rm -f "$TEMP_BIN"
    die "$(msg "installer.err_cannot_install" "dir=$INSTALL_DIR")"
}

# One binary, one compatibility link: existing `nico-agents` deployments keep
# working. A same-named file that is neither a link nor a Nico is left alone.
COMPAT_PATH="$INSTALL_DIR/$COMPAT_NAME"
if [ ! -e "$COMPAT_PATH" ] && [ ! -L "$COMPAT_PATH" ]; then
    ln -s "$BINARY_NAME" "$COMPAT_PATH" 2>/dev/null ||
        warn "$(msg "installer.warn_compat_create" "name=$COMPAT_NAME" "bin=$BINARY_NAME")"
elif [ -L "$COMPAT_PATH" ] || is_nico "$COMPAT_PATH"; then
    rm -f "$COMPAT_PATH"
    ln -s "$BINARY_NAME" "$COMPAT_PATH" 2>/dev/null ||
        warn "$(msg "installer.warn_compat_refresh" "name=$COMPAT_NAME" "bin=$BINARY_NAME")"
else
    warn "$(msg "installer.warn_compat_untouched" "path=$COMPAT_PATH")"
fi

NEW_VERSION="$("$INSTALL_DIR/$BINARY_NAME" --version 2>/dev/null | awk '{print $2}' || true)"
if [ -z "$NEW_VERSION" ]; then
    # Undo the swap: the operator must never be left with a binary that cannot run.
    if [ -n "$PREVIOUS" ] && [ -f "$INSTALL_DIR/$BINARY_NAME.prev" ] &&
        cp -p "$INSTALL_DIR/$BINARY_NAME.prev" "$INSTALL_DIR/.$BINARY_NAME.rollback.$$" &&
        mv -f "$INSTALL_DIR/.$BINARY_NAME.rollback.$$" "$INSTALL_DIR/$BINARY_NAME"; then
        die "$(msg "installer.err_restored" "prev=$PREVIOUS")"
    fi
    rm -f "$INSTALL_DIR/.$BINARY_NAME.rollback.$$"
    [ -n "$PREVIOUS" ] || rm -f "$INSTALL_DIR/$BINARY_NAME"
    die "$(msg "installer.err_removed_broken")"
fi
if [ -n "$PREVIOUS" ] && [ "$PREVIOUS" != "$NEW_VERSION" ]; then
    step "$(msg "installer.upgraded" "prev=$PREVIOUS" "new=$NEW_VERSION" "path=$(dim "$INSTALL_DIR/$BINARY_NAME")")"
elif [ -n "$PREVIOUS" ]; then
    step "$(msg "installer.reinstalled" "new=$NEW_VERSION" "path=$(dim "$INSTALL_DIR/$BINARY_NAME")")"
else
    step "$(msg "installer.installed" "new=$NEW_VERSION" "path=$(dim "$INSTALL_DIR/$BINARY_NAME")")"
fi

if [ "$SERVICE_WAS_RUNNING" = "1" ] || [ "$LEGACY_WAS_RUNNING" = "1" ]; then
    if systemctl_nico start nico.service 2>/dev/null; then
        SERVICE_RESTARTED=1
        step "$(msg "installer.service_restarted")"
    elif [ "$LEGACY_WAS_RUNNING" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ] &&
        { [ "$LEGACY_WAS_ENABLED" = "0" ] ||
            systemctl is-enabled --quiet nico.service >/dev/null 2>&1 ||
            systemctl --user enable nico.service 2>/dev/null; } &&
        systemctl --user start nico.service 2>/dev/null; then
        LEGACY_WAS_RUNNING=0
        SERVICE_RESTARTED=1
        warn "$(msg "installer.warn_legacy_fallback")"
    else
        warn "$(msg "installer.warn_service_did_not_restart")"
    fi
fi

INSTALL_SUCCEEDED=1

# --- PATH ------------------------------------------------------------------

INSTALLED_BIN="$INSTALL_DIR/$BINARY_NAME"
INSTALLED_REAL="$(real_path "$INSTALLED_BIN")"
LINKED_AT=""

resolves_to_installed() {
    found="$(command -v "$BINARY_NAME" 2>/dev/null || true)"
    [ -n "$found" ] && [ "$(real_path "$found")" = "$INSTALLED_REAL" ]
}

# Root login shells (Debian over SSH) may not have the install directory on PATH.
# A symlink in the system bin directory gives `nico` a place to be found without
# moving the binary, so the service's ExecStart path stays as it is. Nothing
# already there is overwritten.
link_entry() {
    # link_entry <name> -> prints nothing; returns 0 when the name now resolves to us
    entry="$SYSTEM_BIN_DIR/$1"
    if [ -L "$entry" ] && [ "$(real_path "$entry")" = "$(real_path "$INSTALL_DIR/$1")" ]; then
        return 0
    fi
    if [ -e "$entry" ] || [ -L "$entry" ]; then
        warn "$(msg "installer.warn_entry_exists" "entry=$entry")"
        return 1
    fi
    ln -s "$INSTALL_DIR/$1" "$entry" 2>/dev/null
}

if [ "$(id -u)" = 0 ] && [ "$INSTALL_DIR" != "$SYSTEM_BIN_DIR" ] && ! resolves_to_installed &&
    [ -d "$SYSTEM_BIN_DIR" ] && [ -w "$SYSTEM_BIN_DIR" ]; then
    if link_entry "$BINARY_NAME"; then
        step "$(msg "installer.command_entry" "link=$(dim "$SYSTEM_BIN_DIR/$BINARY_NAME → $INSTALLED_BIN")")"
        if [ -e "$INSTALL_DIR/$COMPAT_NAME" ] || [ -L "$INSTALL_DIR/$COMPAT_NAME" ]; then
            link_entry "$COMPAT_NAME" || true
        fi
    fi
fi

for other in $(printf '%s' "$OTHER_COPIES" | tr '\n' ' '); do
    [ "$other" = "$INSTALLED_REAL" ] || warn "$(msg "installer.warn_other_copy" "path=$other")"
done

NICO_READY=0
if resolves_to_installed; then
    NICO_READY=1
else
    found="$(command -v "$BINARY_NAME" 2>/dev/null || true)"
    if [ -n "$found" ]; then
        warn "$(msg "installer.warn_shadowed" "bin=$BINARY_NAME" "found=$found")"
        say "    $(msg "installer.run_new_with" "path=$(dim "$INSTALLED_BIN")")"
    else
        warn "$(msg "installer.warn_not_on_path" "bin=$BINARY_NAME" "dir=$INSTALL_DIR")"
    fi
    case "${SHELL:-}" in
        */zsh) PROFILE="~/.zshrc" ;;
        */bash) PROFILE="~/.bashrc" ;;
        *) PROFILE="~/.profile" ;;
    esac
    say "    $(msg "installer.path_cannot_modify")"
    say "      $(dim "export PATH=\"$INSTALL_DIR:\$PATH\"")"
    say "    $(msg "installer.path_permanent")"
    say "      $(dim "echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> $PROFILE")"
fi

# --- setup -----------------------------------------------------------------

say ""
if [ "$NICO_READY" = "1" ]; then
    RUN_CMD="$BINARY_NAME"
else
    RUN_CMD="$INSTALLED_BIN"
fi

LANG_SUPPORTED=0
if [ "$EXPLICIT_LANG" = "1" ] || [ "$INSTALL_LANG" != "en" ]; then
    if "$INSTALLED_BIN" --lang "$INSTALL_LANG" --version >/dev/null 2>&1 </dev/null; then
        LANG_SUPPORTED=1
    fi
fi

persist_explicit_language() {
    if [ "$EXPLICIT_LANG" = "1" ]; then
        if [ "$LANG_SUPPORTED" = "1" ]; then
            "$INSTALLED_BIN" --lang "$INSTALL_LANG" config set language "$INSTALL_LANG" >/dev/null 2>&1 </dev/null || true
        else
            warn "$(msg "installer.warn_lang_unsupported_old" "version=$NEW_VERSION")"
        fi
    fi
}

persist_release_source() {
    [ -n "$SAVE_API$SAVE_DOWNLOAD" ] || return 0
    if [ "$SAVE_SOURCE" != "1" ]; then
        has_controlling_tty || return 0
        [ -z "$SAVE_API" ] || say "  $(msg "installer.release_api" "url=$SAVE_API")"
        [ -z "$SAVE_DOWNLOAD" ] || say "  $(msg "installer.release_download" "url=$SAVE_DOWNLOAD")"
        say "  $(msg "installer.release_trust")"
        printf '  %s ' "$(msg "installer.release_prompt")" >/dev/tty
        IFS= read -r _save_answer </dev/tty || return 0
        case "$_save_answer" in y | Y | yes | YES) ;; *) return 0 ;; esac
    fi
    set --
    if [ -n "$SAVE_API" ]; then set -- "$@" update.api_url "$SAVE_API"; fi
    if [ -n "$SAVE_DOWNLOAD" ]; then set -- "$@" update.download_url "$SAVE_DOWNLOAD"; fi
    if "$INSTALLED_BIN" --lang "$INSTALL_LANG" config set "$@" </dev/null; then
        return 0
    fi
    die "$(msg "installer.err_source_save" "path=$INSTALLED_BIN")"
}

persist_release_source

summary() {
    say "  $(msg "installer.summary_installed" "version=$NEW_VERSION")"
    say ""
    say "    $(msg "installer.summary_binary" "path=$INSTALLED_BIN")"
    say ""
    say "  $(msg "installer.summary_get_started")"
    say "    $(purple "$RUN_CMD setup")"
    say "    $RUN_CMD doctor"
    say "    $RUN_CMD update"
}

if [ "$DO_SETUP" = "0" ]; then
    persist_explicit_language
    summary
    exit 0
fi

if ! has_controlling_tty; then
    persist_explicit_language
    say "  $(dim "$(msg "installer.no_terminal")")"
    summary
    exit 0
fi

say "  $(msg "installer.lets_meet")"
say ""
# stdin is redirected to the terminal on purpose: when this script came from a
# pipe, the remaining bytes on stdin must never become setup's answers.
if [ "$EXPLICIT_LANG" = "1" ] || [ "$INSTALL_LANG" != "en" ]; then
    if [ "$LANG_SUPPORTED" = "1" ]; then
        if [ "$EXPLICIT_LANG" = "1" ]; then
            NICO_INSTALLER_LANG="$INSTALL_LANG" exec "$INSTALLED_BIN" --lang "$INSTALL_LANG" setup </dev/tty
        else
            exec "$INSTALLED_BIN" --lang "$INSTALL_LANG" setup </dev/tty
        fi
    else
        warn "$(msg "installer.warn_lang_unsupported_old" "version=$NEW_VERSION")"
    fi
fi
exec "$INSTALLED_BIN" setup </dev/tty

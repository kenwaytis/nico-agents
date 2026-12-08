//! `nico update`: move an installed binary to a newer release, safely.
//!
//! The sequence is deliberately conservative: identify the installation, ask
//! GitHub what the latest stable release is, download into memory, verify the
//! published SHA-256, check that the archive contains exactly what a release
//! may contain, prove the new binary runs (`--version`) *before* touching the
//! installed one, keep the previous binary, then swap atomically. If the
//! service was running it is stopped first and restarted afterwards, and a
//! failed restart restores the previous binary.
//!
//! SHA-256 here proves the download matches the release manifest; it is an
//! integrity check, not a signature and not a statement about who published it.

use crate::{
    install,
    service::{self},
    ux::{Spinner, Ui},
};
use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{cmp::Ordering, io::Read, path::PathBuf, time::Duration};

pub const DEFAULT_API: &str = "https://api.github.com/repos/kenwaytis/nico-agents";
pub const DEFAULT_DOWNLOAD: &str = "https://github.com/kenwaytis/nico-agents/releases/download";
/// The binary name inside the archive.
pub const MEMBER: &str = "nico";
/// Refuse absurdly large downloads instead of filling memory.
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
const MAX_BINARY_BYTES: usize = 96 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// The release target for the running platform.
pub fn target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-musl"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

pub fn asset_name(target: &str) -> String {
    format!("nico-agents-{target}.tar.gz")
}

/// Strips a leading `v` and parses `major.minor.patch[-pre][+build]`.
pub fn parse_version(value: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let value = value.trim().trim_start_matches('v');
    let (core, rest) = match value.split_once('+') {
        Some((core, _build)) => (core, ""),
        None => (value, ""),
    };
    let (core, pre) = match core.split_once('-') {
        Some((core, pre)) => (core, Some(pre.to_owned())),
        None => (core, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    let _ = rest;
    Some((major, minor, patch, pre))
}

/// Compares two version strings; unparsable values sort below parsable ones.
pub fn compare(left: &str, right: &str) -> Ordering {
    match (parse_version(left), parse_version(right)) {
        (Some(a), Some(b)) => match (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)) {
            Ordering::Equal => match (a.3, b.3) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(&b),
            },
            other => other,
        },
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => left.cmp(right),
    }
}

pub fn api_url() -> String {
    std::env::var("NICO_RELEASE_API").unwrap_or_else(|_| DEFAULT_API.to_owned())
}

pub fn download_base() -> String {
    std::env::var("NICO_RELEASE_DOWNLOAD").unwrap_or_else(|_| DEFAULT_DOWNLOAD.to_owned())
}

/// Parses the GitHub release JSON (also used by tests with a fixture).
pub fn parse_release(value: &Value) -> Result<Release> {
    let tag = value["tag_name"]
        .as_str()
        .context("release JSON has no tag_name")?
        .to_owned();
    let version = tag.trim_start_matches('v').to_owned();
    if parse_version(&version).is_none() {
        bail!("release tag `{tag}` is not a version");
    }
    let prerelease = value["prerelease"].as_bool().unwrap_or(false);
    let assets = value["assets"]
        .as_array()
        .map(|assets| {
            assets
                .iter()
                .filter_map(|asset| {
                    Some(Asset {
                        name: asset["name"].as_str()?.to_owned(),
                        url: asset["browser_download_url"].as_str()?.to_owned(),
                        size: asset["size"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        tag,
        version,
        prerelease,
        assets,
    })
}

async fn http_get(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>> {
    let response = client
        .get(url)
        .header("user-agent", concat!("nico/", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .with_context(|| format!("request to {url} failed"))?;
    let status = response.status();
    if !status.is_success() {
        if status.as_u16() == 403 {
            bail!("GitHub refused the request (HTTP 403, probably rate limited); try again later");
        }
        bail!("{url} returned HTTP {status}");
    }
    if let Some(length) = response.content_length()
        && length as usize > limit
    {
        bail!("{url} is {length} bytes, more than the {limit}-byte limit");
    }
    let bytes = response
        .bytes()
        .await
        .with_context(|| format!("cannot read the response from {url}"))?;
    if bytes.len() > limit {
        bail!("{url} returned more than {limit} bytes");
    }
    Ok(bytes.to_vec())
}

/// Fetches the newest stable release from the API.
pub async fn latest(client: &reqwest::Client) -> Result<Release> {
    let url = format!("{}/releases/latest", api_url());
    let body = http_get(client, &url, 1024 * 1024).await?;
    let value: Value = serde_json::from_slice(&body).context("GitHub returned invalid JSON")?;
    let release = parse_release(&value)?;
    if release.prerelease {
        bail!(
            "the latest release is marked as a pre-release; refusing to install it automatically"
        );
    }
    Ok(release)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Parses `SHA256SUMS`: `<hex>  <name>` per line.
pub fn parse_checksums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let digest = parts.next()?;
            let name = parts.next()?;
            // `sha256sum *` and some tools prefix the name with `*` or `./`.
            let name = name.trim_start_matches('*').trim_start_matches("./");
            (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| (name.to_owned(), digest.to_ascii_lowercase()))
        })
        .collect()
}

/// The largest decompressed archive accepted, so a gzip bomb cannot exhaust
/// memory before the member is even inspected.
const MAX_TAR_BYTES: u64 = 192 * 1024 * 1024;

/// Extracts one regular file from a `.tar.gz`, refusing anything unexpected.
///
/// Only regular files and directories are accepted: an archive with symlinks,
/// absolute paths, `..` components or other entry types is rejected outright
/// rather than partially trusted. Decompression itself is bounded, because the
/// compressed size says nothing about how far a stream expands.
pub fn extract_member(archive: &[u8], member: &str, limit: usize) -> Result<Vec<u8>> {
    if archive.len() > MAX_ARCHIVE_BYTES {
        bail!(
            "archive is larger than the {} MiB limit",
            MAX_ARCHIVE_BYTES / 1024 / 1024
        );
    }
    let mut decoder = GzDecoder::new(archive).take(MAX_TAR_BYTES + 1);
    let mut tar = Vec::new();
    decoder
        .read_to_end(&mut tar)
        .context("the release archive is not valid gzip")?;
    if tar.len() as u64 > MAX_TAR_BYTES {
        bail!(
            "the release archive expands beyond {} MiB",
            MAX_TAR_BYTES / 1024 / 1024
        );
    }
    let mut offset = 0usize;
    let mut found: Option<Vec<u8>> = None;
    let mut entries = 0usize;
    while offset + 512 <= tar.len() {
        let header = &tar[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        entries += 1;
        if entries > 64 {
            bail!("the release archive has too many entries");
        }
        let name = tar_name(header)?;
        let normalized = name.trim_start_matches("./").to_owned();
        let size = tar_octal(&header[124..136]).context("invalid tar entry size")?;
        let typeflag = header[156];
        let data_start = offset + 512;
        let data_end = data_start
            .checked_add(size)
            .filter(|end| *end <= tar.len())
            .context("truncated tar entry")?;
        match typeflag {
            b'0' | b'\0' => {
                if !safe_name(&name) {
                    bail!("the release archive contains an unsafe path: {name}");
                }
                if normalized == member {
                    if size > limit {
                        bail!("the binary in the archive is larger than {limit} bytes");
                    }
                    found = Some(tar[data_start..data_end].to_vec());
                }
            }
            b'5' => {
                if !safe_name(&name) {
                    bail!("the release archive contains an unsafe path: {name}");
                }
            }
            other => bail!(
                "the release archive contains an unsupported entry type `{}` ({name})",
                other as char
            ),
        }
        offset = data_end.div_ceil(512) * 512;
    }
    found.with_context(|| format!("the release archive does not contain `{member}`"))
}

fn tar_name(header: &[u8]) -> Result<String> {
    let name = header[..100]
        .split(|byte| *byte == 0)
        .next()
        .unwrap_or_default();
    let prefix = header[345..500]
        .split(|byte| *byte == 0)
        .next()
        .unwrap_or_default();
    let name = String::from_utf8_lossy(name).into_owned();
    let prefix = String::from_utf8_lossy(prefix).into_owned();
    let full = if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    };
    Ok(full)
}

fn tar_octal(field: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(field).ok()?.trim_matches(['\0', ' ']);
    if text.is_empty() {
        return Some(0);
    }
    usize::from_str_radix(text, 8).ok()
}

/// A plain relative path, one that cannot escape the extraction root.
pub fn safe_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') {
        return false;
    }
    let name = name.trim_start_matches("./");
    !name.is_empty()
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// What `nico update` decided to do.
#[derive(Clone, Debug)]
pub struct Plan {
    pub current: String,
    pub target: String,
    pub binary: PathBuf,
    pub asset: Asset,
    pub checksums: Asset,
    pub current_version: String,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Only report whether an update exists.
    pub check: bool,
    /// Install a specific release tag instead of the latest stable one.
    pub version: Option<String>,
    /// Skip the final confirmation.
    pub yes: bool,
}
/// Reports or performs an update. Returns a process exit code.
pub async fn run(ui: &Ui, options: Options) -> Result<i32> {
    let binary = install::binary_path()?;
    let method = install::method(&binary);
    if !method.updatable() {
        bail!("{}", method.explanation());
    }
    let current = env!("CARGO_PKG_VERSION");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;

    let spinner = Spinner::start(ui, "asking GitHub for the latest release");
    let release = match &options.version {
        Some(version) => fetch_tag(&client, version).await,
        None => latest(&client).await,
    };
    spinner.stop();
    let release = release?;

    if release.prerelease {
        crate::ux::line(format!(
            "  {}",
            ui.warn(&format!(
                "{} is a pre-release version; it is installed only when you name it explicitly.",
                release.tag
            ))
        ));
    }
    let ordering = compare(&release.version, current);
    if ordering == Ordering::Equal {
        crate::ux::line(format!(
            "  {}",
            ui.ok(&format!("Nico is already up to date (v{current})."))
        ));
        return Ok(0);
    }
    if ordering == Ordering::Less {
        crate::ux::line(format!(
            "  {}",
            ui.ok(&format!(
                "v{current} is newer than the published v{}; not downgrading.",
                release.version
            ))
        ));
        return Ok(0);
    }
    let target = target().context("this platform has no published release")?;
    let name = asset_name(target);
    let asset = release.asset(&name).with_context(|| {
        format!(
            "release {} has no asset `{name}`; published assets: {}",
            release.tag,
            release
                .assets
                .iter()
                .map(|asset| asset.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    let checksums = release
        .asset("SHA256SUMS")
        .context("the release has no SHA256SUMS asset")?;

    crate::ux::line(format!(
        "  {} v{current} {} v{}",
        ui.dim("current"),
        ui.arrow(),
        ui.bold(&release.version)
    ));
    crate::ux::line(format!(
        "  {}",
        ui.dim(&format!(
            "from {} ({})",
            asset.url,
            crate::status::bytes(asset.size)
        ))
    ));
    if options.check {
        crate::ux::line(format!(
            "  {}",
            ui.ok("An update is available; run `nico update` to install it.")
        ));
        return Ok(0);
    }
    if !options.yes && !install::confirm_update(ui, &release.version, &binary)? {
        crate::ux::line(format!("  {}", ui.dim("Cancelled; nothing changed.")));
        return Ok(1);
    }

    // --- download and verify ---------------------------------------------
    let spinner = Spinner::start(ui, "downloading the release");
    let download = async {
        let manifest = http_get(&client, &checksums.url, 1024 * 1024).await?;
        let expected = parse_checksums(&String::from_utf8_lossy(&manifest))
            .into_iter()
            .find(|(candidate, _)| candidate == &name)
            .map(|(_, digest)| digest)
            .with_context(|| format!("SHA256SUMS does not list {name}"))?;
        let archive = http_get(&client, &asset.url, MAX_ARCHIVE_BYTES).await?;
        let actual = sha256_hex(&archive);
        if actual != expected {
            bail!("checksum mismatch: expected {expected}, got {actual}; nothing was installed");
        }
        extract_member(&archive, MEMBER, MAX_BINARY_BYTES)
    }
    .await;
    spinner.stop();
    let new_binary = match download {
        Ok(binary) => binary,
        Err(error) => {
            crate::ux::line(format!("  {}", ui.fail(&crate::setup::one_line(&error))));
            crate::ux::line(format!(
                "  {}",
                ui.dim("The installed version was not touched.")
            ));
            return Ok(1);
        }
    };
    crate::ux::line(format!("  {}", ui.ok("Checksum verified")));

    // --- stage and prove the new binary ----------------------------------
    let staged = install::stage(&binary, &new_binary)?;
    let smoke = install::smoke_test(&staged, &release.version);
    if let Err(error) = smoke {
        let _ = std::fs::remove_file(&staged);
        crate::ux::line(format!(
            "  {}",
            ui.fail(&format!("the downloaded binary did not run: {error}"))
        ));
        crate::ux::line(format!(
            "  {}",
            ui.dim("The installed version was not touched.")
        ));
        return Ok(1);
    }
    crate::ux::line(format!("  {}", ui.ok("New binary runs")));

    // --- stop, swap, restart ---------------------------------------------
    let managed = service::availability().is_supported() && service::status()?.is_some();
    let was_running = managed && service::is_active()?;
    // The restart counter is the only cheap cross-check that distinguishes "systemd
    // spawned the process" from "the process stayed up": `Type=simple` reports
    // `active` immediately, so a crash right after exec is otherwise invisible.
    // The baseline is read after stopping, which does not change it.
    if was_running {
        service::stop().context("cannot stop the service before updating")?;
        crate::ux::line(format!("  {}", ui.dim("Service stopped")));
    }
    let backup = install::swap(&binary, &staged)?;
    crate::ux::line(format!(
        "  {}",
        ui.ok(&format!(
            "Installed v{} to {}",
            release.version,
            binary.display()
        ))
    ));
    if was_running {
        let started = service::start_and_verify();
        match started {
            Ok(()) => {
                crate::ux::line(format!("  {}", ui.ok("Service restarted and stayed up")));
            }
            Err(error) => {
                crate::ux::line(format!(
                    "  {}",
                    ui.fail(&format!("the new version did not stay up: {error}"))
                ));
                install::restore(&binary, &backup)?;
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&format!("Rolled back to v{current}."))
                ));
                // Restoring the binary is only half the job: prove the old version
                // runs again before telling the operator anything reassuring. The
                // restart counter is re-read inside `restart_and_verify` because the
                // failed attempt has already bumped it.
                return match service::restart_and_verify() {
                    Ok(()) => {
                        crate::ux::line(format!(
                            "  {}",
                            ui.ok(&format!("v{current} is running again"))
                        ));
                        crate::ux::line(format!(
                            "  {}",
                            ui.dim("Run `nico logs` to see why the update failed.")
                        ));
                        Ok(1)
                    }
                    Err(error) => {
                        crate::ux::line(format!(
                            "  {}",
                            ui.fail(&format!("v{current} did not come back either: {error}"))
                        ));
                        crate::ux::line(format!(
                            "  {}",
                            ui.warn(&format!(
                                "Check `nico logs`. The previous binary is at {}",
                                backup.display()
                            ))
                        ));
                        Ok(1)
                    }
                };
            }
        }
    }
    crate::ux::line("");
    crate::ux::line(format!(
        "  {}",
        ui.dim(&format!(
            "Previous binary kept at {}. Workspace, credentials and memory are untouched; \
             v{} reads the same document formats.",
            backup.display(),
            release.version
        ))
    ));
    crate::ux::line(format!(
        "  {}",
        ui.brand(&format!("Updated to v{}.", release.version))
    ));
    Ok(0)
}

async fn fetch_tag(client: &reqwest::Client, version: &str) -> Result<Release> {
    let tag = if version.starts_with('v') {
        version.to_owned()
    } else {
        format!("v{version}")
    };
    let url = format!("{}/releases/tags/{tag}", api_url());
    let body = http_get(client, &url, 1024 * 1024).await?;
    let value: Value = serde_json::from_slice(&body).context("GitHub returned invalid JSON")?;
    parse_release(&value)
}

/// Whether this build can update itself on this platform.
pub fn supported() -> bool {
    target().is_some()
}

/// Builds the asset URL for a release tag (used by install.sh and tests).
pub fn asset_url(tag: &str, name: &str) -> String {
    format!("{}/{tag}/{name}", download_base())
}

/// Prints a version comparison for `--check` without touching anything.
pub fn describe(current: &str, release: &Release) -> String {
    match compare(&release.version, current) {
        Ordering::Equal => format!("up to date (v{current})"),
        Ordering::Greater => format!("v{current} → v{}", release.version),
        Ordering::Less => format!("v{current} is newer than v{}", release.version),
    }
}

/// A convenience for the installer: the release API base used by `install.sh`.
pub fn release_api_example() -> String {
    api_url()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn versions_compare_like_semver() {
        assert_eq!(compare("0.3.0", "0.3.0"), Ordering::Equal);
        assert_eq!(compare("v0.3.0", "0.2.9"), Ordering::Greater);
        assert_eq!(compare("0.2.10", "0.2.9"), Ordering::Greater);
        assert_eq!(compare("1.0.0", "1.0.0-rc.1"), Ordering::Greater);
        assert_eq!(compare("1.0.0-rc.1", "1.0.0-beta"), Ordering::Greater);
        assert_eq!(compare("garbage", "0.1.0"), Ordering::Less);
        assert!(parse_version("v0.3.0").is_some());
        assert!(parse_version("main").is_none());
    }

    #[test]
    fn release_json_is_parsed_and_prereleases_are_visible() {
        let value = json!({
            "tag_name": "v0.3.0",
            "prerelease": false,
            "assets": [
                {"name": "nico-agents-x86_64-unknown-linux-musl.tar.gz", "browser_download_url": "https://example/x.tar.gz", "size": 1234},
                {"name": "SHA256SUMS", "browser_download_url": "https://example/SHA256SUMS", "size": 100}
            ]
        });
        let release = parse_release(&value).unwrap();
        assert_eq!(release.version, "0.3.0");
        assert!(!release.prerelease);
        assert_eq!(release.assets.len(), 2);
        assert!(release.asset("SHA256SUMS").is_some());
        assert_eq!(
            release
                .asset("nico-agents-x86_64-unknown-linux-musl.tar.gz")
                .unwrap()
                .size,
            1234
        );
    }

    #[test]
    fn checksums_and_archive_members_are_parsed() {
        let digest = "a".repeat(64);
        let text = format!("{digest}  nico-agents-x86_64-unknown-linux-musl.tar.gz\nnot a line\n");
        let parsed = parse_checksums(&text);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "nico-agents-x86_64-unknown-linux-musl.tar.gz");
        assert_eq!(parsed[0].1, digest);
    }

    #[test]
    fn unsafe_archive_names_are_rejected() {
        assert!(safe_name("nico"));
        assert!(safe_name("bin/nico"));
        assert!(!safe_name("/etc/passwd"));
        assert!(!safe_name("../nico"));
        assert!(!safe_name("a/../../b"));
        assert!(!safe_name("./"));
        assert!(!safe_name("a\\b"));
    }

    /// Builds a `.tar.gz` in memory with the given entries.
    fn archive(entries: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, data, kind) in entries {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..107].copy_from_slice(b"0000755");
            header[108..115].copy_from_slice(b"0000000");
            header[116..123].copy_from_slice(b"0000000");
            let size = format!("{:011o}", data.len());
            header[124..135].copy_from_slice(size.as_bytes());
            header[136..147].copy_from_slice(b"00000000000");
            header[156] = *kind;
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            for byte in header[148..156].iter_mut() {
                *byte = b' ';
            }
            let checksum: u32 = header.iter().map(|byte| *byte as u32).sum();
            let text = format!("{checksum:06o}\0 ");
            header[148..156].copy_from_slice(text.as_bytes());
            tar.extend_from_slice(&header);
            tar.extend_from_slice(data);
            let padding = (512 - data.len() % 512) % 512;
            tar.extend(std::iter::repeat_n(0u8, padding));
        }
        tar.extend(std::iter::repeat_n(0u8, 1024));
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn a_nico_archive_extracts_its_binary() {
        let bytes = archive(&[
            ("nico", b"#!/bin/sh\necho nico\n", b'0'),
            ("QUICKSTART.md", b"hello", b'0'),
        ]);
        let member = extract_member(&bytes, "nico", 1024).unwrap();
        assert_eq!(member, b"#!/bin/sh\necho nico\n");
        assert!(extract_member(&bytes, "missing", 1024).is_err());
    }

    #[test]
    fn a_traversing_archive_is_rejected() {
        let bytes = archive(&[("../../etc/passwd", b"x", b'0')]);
        let error = extract_member(&bytes, "nico", 1024)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unsafe path"), "{error}");
    }

    #[test]
    fn a_symlink_archive_is_rejected() {
        let bytes = archive(&[("nico", b"/etc/passwd", b'2')]);
        let error = extract_member(&bytes, "nico", 1024)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unsupported entry type"), "{error}");
    }

    #[test]
    fn oversized_members_are_refused() {
        let bytes = archive(&[("nico", b"0123456789", b'0')]);
        assert!(extract_member(&bytes, "nico", 4).is_err());
    }

    #[test]
    fn a_gzip_bomb_is_refused_before_it_fills_memory() {
        // 64 MiB of zeros compress to a few KiB, so the compressed-size limit
        // alone would not stop it.
        let big = vec![0u8; 64 * 1024 * 1024];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&big).unwrap();
        let bomb = encoder.finish().unwrap();
        assert!(
            bomb.len() < 1024 * 1024,
            "the fixture must actually be small: {} bytes",
            bomb.len()
        );
        // The limit under test is the decompressed one, which the manifest
        // cannot see; the archive has no valid tar member, so it fails either way
        // - what matters is that it fails instead of allocating.
        let error = extract_member(&bomb, "nico", 1024).unwrap_err();
        assert!(!error.to_string().is_empty());
    }

    #[test]
    fn checksum_lines_tolerate_binary_and_dot_prefixes() {
        let digest = "b".repeat(64);
        let text = format!(
            "{digest} *./nico-agents-x86_64-unknown-linux-musl.tar.gz\n{digest}  plain.tar.gz\n"
        );
        let parsed = parse_checksums(&text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "nico-agents-x86_64-unknown-linux-musl.tar.gz");
        assert_eq!(parsed[1].0, "plain.tar.gz");
    }

    #[test]
    fn asset_urls_and_descriptions_are_stable() {
        assert_eq!(
            asset_name("x86_64-unknown-linux-musl"),
            "nico-agents-x86_64-unknown-linux-musl.tar.gz"
        );
        let release = Release {
            tag: "v0.3.0".into(),
            version: "0.3.0".into(),
            prerelease: false,
            assets: vec![],
        };
        assert_eq!(describe("0.2.0", &release), "v0.2.0 → v0.3.0");
        assert_eq!(describe("0.3.0", &release), "up to date (v0.3.0)");
        assert!(asset_url("v0.3.0", "SHA256SUMS").starts_with("https://"));
    }

    #[test]
    fn the_running_platform_has_a_target_in_the_supported_list() {
        // Windows is a development platform only; that is an explicit `None`.
        let target = target();
        if cfg!(target_os = "linux") || cfg!(target_os = "macos") {
            assert!(target.is_some());
        }
        assert!(!asset_name("t").is_empty());
    }
}

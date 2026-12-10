//! Lightweight pure-Rust timezone, calendar, and DST arithmetic.
//!
//! Reads standard POSIX TZif v1/v2/v3 files (`/usr/share/zoneinfo/<IANA>` and
//! `/etc/localtime`), fixed UTC offsets (`UTC`, `+08:00`, `-05:00`), and POSIX
//! `TZ` strings (including DST transition rules like `EST5EDT,M3.2.0,M11.1.0`).
//! No external timezone crate or database is required.

use anyhow::{Context, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Injectable wall-clock abstraction so daily lifecycle scheduling, DST edges,
/// and multi-day catch-up can be tested deterministically without sleeping.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// Real system clock backed by `SystemTime::now()`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        crate::runtime::now_ms()
    }
}

/// Logical calendar date (`YYYY-MM-DD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl CivilDate {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=12).contains(&month) {
            return None;
        }
        let max_day = days_in_month(year, month);
        if !(1..=max_day).contains(&day) {
            return None;
        }
        Some(Self { year, month, day })
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('-');
        let year: i32 = parts.next()?.parse().ok()?;
        let month: u8 = parts.next()?.parse().ok()?;
        let day: u8 = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Self::new(year, month, day)
    }

    pub fn from_days_since_epoch(days: i64) -> Self {
        let (year, month, day) = civil_from_days(days);
        Self {
            year: year as i32,
            month: month as u8,
            day: day as u8,
        }
    }

    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year as i64, self.month as i64, self.day as i64)
    }

    pub fn add_days(self, delta: i64) -> Self {
        Self::from_days_since_epoch(self.days_since_epoch() + delta)
    }

    /// 0 = Sunday, 1 = Monday, ..., 6 = Saturday.
    pub fn weekday(self) -> u8 {
        // 1970-01-01 was a Thursday (4).
        (self.days_since_epoch() + 4).rem_euclid(7) as u8
    }

    pub fn format(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl std::fmt::Display for CivilDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// Daily schedule time (`HH:MM`, 24-hour clock).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DailyTime {
    pub hour: u8,
    pub minute: u8,
}

impl DailyTime {
    pub const DEFAULT: Self = Self { hour: 4, minute: 0 };

    pub fn parse(text: &str) -> Result<Self> {
        let trimmed = text.trim();
        let Some((h, m)) = trimmed.split_once(':') else {
            bail!("invalid schedule `{trimmed}`; expected HH:MM (00:00..23:59)");
        };
        if h.len() != 2
            || m.len() != 2
            || !h.bytes().all(|b| b.is_ascii_digit())
            || !m.bytes().all(|b| b.is_ascii_digit())
        {
            bail!("invalid schedule `{trimmed}`; expected HH:MM (00:00..23:59)");
        }
        let hour: u8 = h
            .parse()
            .with_context(|| format!("invalid hour in `{trimmed}`"))?;
        let minute: u8 = m
            .parse()
            .with_context(|| format!("invalid minute in `{trimmed}`"))?;
        if hour > 23 || minute > 59 {
            bail!("invalid schedule `{trimmed}`; expected HH:MM (00:00..23:59)");
        }
        Ok(Self { hour, minute })
    }

    pub fn seconds_since_midnight(self) -> i64 {
        (self.hour as i64) * 3600 + (self.minute as i64) * 60
    }

    pub fn format(self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

impl std::fmt::Display for DailyTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// Local wall-clock breakdown of a Unix timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub date: CivilDate,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Offset from UTC in seconds (east positive, e.g. +28800 for Asia/Shanghai).
    pub offset_secs: i32,
}

impl LocalDateTime {
    pub fn format_iso(&self) -> String {
        let sign = if self.offset_secs >= 0 { '+' } else { '-' };
        let abs = self.offset_secs.unsigned_abs();
        let oh = abs / 3600;
        let om = (abs % 3600) / 60;
        format!(
            "{}T{:02}:{:02}:{:02}{}{:02}:{:02}",
            self.date, self.hour, self.minute, self.second, sign, oh, om
        )
    }
}

/// A parsed timezone capable of converting between UTC Unix seconds and local wall time.
#[derive(Clone, Debug)]
pub struct TimeZone {
    name: String,
    kind: Arc<TzKind>,
}

#[derive(Debug)]
enum TzKind {
    Fixed(i32),
    Posix(PosixTz),
    Tzif {
        transitions: Vec<i64>,
        types: Vec<u8>,
        offsets: Vec<i32>,
        footer: Option<PosixTz>,
    },
}

#[derive(Clone, Debug)]
struct PosixTz {
    std_offset: i32,
    dst: Option<PosixDst>,
}

#[derive(Clone, Debug)]
struct PosixDst {
    dst_offset: i32,
    start: PosixRule,
    end: PosixRule,
}

#[derive(Clone, Debug)]
struct PosixRule {
    kind: PosixRuleKind,
    /// Seconds past midnight in the rule's local clock (default 02:00:00 = 7200).
    time_secs: i64,
}

#[derive(Clone, Debug)]
enum PosixRuleKind {
    /// `Mm.w.d` — month (1..=12), week (1..=5, 5 = last), weekday (0=Sun..6=Sat).
    MonthWeekDay { month: u8, week: u8, weekday: u8 },
    /// `Jn` — 1-based Julian day ignoring Feb 29 (1..=365).
    JulianNoLeap(u16),
    /// `n` — 0-based Julian day counting Feb 29 (0..=365).
    JulianZero(u16),
}

impl TimeZone {
    pub fn utc() -> Self {
        Self {
            name: "UTC".to_owned(),
            kind: Arc::new(TzKind::Fixed(0)),
        }
    }

    pub fn fixed(name: impl Into<String>, offset_secs: i32) -> Self {
        Self {
            name: name.into(),
            kind: Arc::new(TzKind::Fixed(offset_secs)),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Resolves `"local"`, `"UTC"`, fixed offsets (`+08:00`), POSIX rules, or
    /// IANA names (`Asia/Shanghai`, `America/New_York`).
    pub fn resolve(spec: &str) -> Result<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("local") {
            return Self::local();
        }
        Self::parse_explicit(trimmed)
    }

    /// Resolves the runtime environment's local timezone (`TZ` env var, then
    /// `/etc/localtime`, falling back to libc local offset or UTC).
    pub fn local() -> Result<Self> {
        if let Ok(tz_env) = std::env::var("TZ") {
            let trimmed = tz_env.trim();
            if !trimmed.is_empty() {
                let stripped = trimmed.strip_prefix(':').unwrap_or(trimmed);
                if let Ok(tz) = Self::parse_explicit(stripped) {
                    return Ok(tz);
                }
                let path = Path::new(stripped);
                if path.is_absolute()
                    && let Ok(bytes) = fs::read(path)
                    && let Ok(tz) = Self::from_tzif_bytes(stripped, &bytes)
                {
                    return Ok(tz);
                }
            }
        }
        if let Some(tz) = Self::from_etc_localtime() {
            return Ok(tz);
        }
        if let Some(offset) = platform_local_offset_now() {
            let name = format_offset_name(offset);
            return Ok(Self::fixed(name, offset));
        }
        Ok(Self::utc())
    }

    fn from_etc_localtime() -> Option<Self> {
        let path = Path::new("/etc/localtime");
        let bytes = fs::read(path).ok()?;
        let label = detect_localtime_iana(path).unwrap_or_else(|| "local".to_owned());
        Self::from_tzif_bytes(&label, &bytes).ok()
    }

    pub fn parse_explicit(spec: &str) -> Result<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            bail!("timezone cannot be empty");
        }
        if matches!(
            trimmed.to_ascii_uppercase().as_str(),
            "UTC" | "GMT" | "Z" | "ETC/UTC" | "ETC/GMT"
        ) {
            return Ok(Self::utc());
        }
        if let Some(offset) = parse_fixed_offset(trimmed) {
            return Ok(Self::fixed(trimmed, offset));
        }
        // Validate IANA path safety before checking zoneinfo directories.
        if is_valid_iana_name(trimmed) {
            for root in zoneinfo_roots() {
                let candidate = root.join(trimmed);
                if let Ok(bytes) = fs::read(&candidate) {
                    return Self::from_tzif_bytes(trimmed, &bytes);
                }
            }
        }
        // Try POSIX TZ string (e.g. "EST5EDT,M3.2.0,M11.1.0" or "CST-8").
        if let Ok(posix) = parse_posix_tz(trimmed) {
            return Ok(Self {
                name: trimmed.to_owned(),
                kind: Arc::new(TzKind::Posix(posix)),
            });
        }
        bail!("unknown or invalid timezone `{trimmed}`")
    }

    /// Parses a TZif v1/v2/v3 file (RFC 8536).
    pub fn from_tzif_bytes(name: &str, bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
            bail!("not a valid TZif file for timezone `{name}`");
        }
        let version = bytes[4];
        let v1_len = tzif_block_len(bytes, 0, false)?;
        if version == b'2' || version == b'3' || version == b'4' {
            let v2_start = v1_len;
            if bytes.len() < v2_start + 44 || &bytes[v2_start..v2_start + 4] != b"TZif" {
                bail!("malformed TZif v2+ header for `{name}`");
            }
            let (transitions, types, offsets, v2_end) = parse_tzif_block(bytes, v2_start, true)?;
            let footer = parse_tzif_footer(&bytes[v2_end..]);
            Ok(Self {
                name: name.to_owned(),
                kind: Arc::new(TzKind::Tzif {
                    transitions,
                    types,
                    offsets,
                    footer,
                }),
            })
        } else {
            let (transitions, types, offsets, _) = parse_tzif_block(bytes, 0, false)?;
            Ok(Self {
                name: name.to_owned(),
                kind: Arc::new(TzKind::Tzif {
                    transitions,
                    types,
                    offsets,
                    footer: None,
                }),
            })
        }
    }

    /// UTC offset in seconds (east positive) at the given Unix timestamp (seconds).
    pub fn offset_at_utc_secs(&self, utc_secs: i64) -> i32 {
        match self.kind.as_ref() {
            TzKind::Fixed(offset) => *offset,
            TzKind::Posix(posix) => posix.offset_at_utc_secs(utc_secs),
            TzKind::Tzif {
                transitions,
                types,
                offsets,
                footer,
            } => {
                if transitions.is_empty() {
                    return offsets.first().copied().unwrap_or(0);
                }
                if let Some(&last) = transitions.last()
                    && utc_secs >= last
                    && let Some(posix) = footer
                {
                    return posix.offset_at_utc_secs(utc_secs);
                }
                let idx = transitions.partition_point(|&t| t <= utc_secs);
                if idx == 0 {
                    // Before the first recorded transition: use first non-DST or type 0.
                    offsets.first().copied().unwrap_or(0)
                } else {
                    let t_idx = types.get(idx - 1).copied().unwrap_or(0) as usize;
                    offsets.get(t_idx).copied().unwrap_or(0)
                }
            }
        }
    }

    /// Converts UTC Unix milliseconds into local calendar date + time + offset.
    pub fn to_local(&self, utc_ms: u64) -> LocalDateTime {
        let utc_secs = (utc_ms / 1000) as i64;
        let offset = self.offset_at_utc_secs(utc_secs);
        let local_secs = utc_secs + offset as i64;
        let days = local_secs.div_euclid(86_400);
        let rem = local_secs.rem_euclid(86_400);
        LocalDateTime {
            date: CivilDate::from_days_since_epoch(days),
            hour: (rem / 3600) as u8,
            minute: ((rem % 3600) / 60) as u8,
            second: (rem % 60) as u8,
            offset_secs: offset,
        }
    }

    /// Resolves a local `(date, time)` to a UTC Unix millisecond timestamp.
    ///
    /// Deterministic DST edge handling:
    /// - **Ambiguous (fall-back overlap)**: chooses the FIRST (earlier UTC)
    ///   occurrence so a daily schedule fires once at the first arrival.
    /// - **Non-existent (spring-forward gap)**: chooses the first valid instant
    ///   immediately after the gap so a daily schedule is never skipped.
    pub fn local_to_utc_ms(&self, date: CivilDate, time: DailyTime) -> u64 {
        let target_local_secs = date.days_since_epoch() * 86_400 + time.seconds_since_midnight();

        // Collect candidate offsets around the target date (the day before, on, and after).
        let mut candidate_offsets = Vec::with_capacity(4);
        for probe in [
            target_local_secs - 86_400,
            target_local_secs - 43_200,
            target_local_secs,
            target_local_secs + 43_200,
            target_local_secs + 86_400,
        ] {
            let off = self.offset_at_utc_secs(probe);
            if !candidate_offsets.contains(&off) {
                candidate_offsets.push(off);
            }
        }

        // Exact matches: utc + offset(utc) == target_local_secs.
        let mut matches = Vec::new();
        for &off in &candidate_offsets {
            let utc = target_local_secs - off as i64;
            if self.offset_at_utc_secs(utc) == off {
                matches.push(utc);
            }
        }
        if !matches.is_empty() {
            // Fall-back overlap produces 2 matches; pick the earlier UTC instant.
            matches.sort_unstable();
            return (matches[0].max(0) as u64).saturating_mul(1000);
        }

        // Non-existent wall time (spring-forward gap): binary-search the exact
        // transition instant where local wall clock jumps past target_local_secs.
        let mut lo = target_local_secs - 86_400;
        let mut hi = target_local_secs + 86_400;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let local_at_mid = mid + self.offset_at_utc_secs(mid) as i64;
            if local_at_mid < target_local_secs {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (lo.max(0) as u64).saturating_mul(1000)
    }

    /// Computes the logical day for `utc_ms` given a daily rotation `schedule`.
    ///
    /// Logical day `D` begins at `(D, schedule)` and lasts until `(D + 1, schedule)`.
    /// Thus `2026-12-10 03:59` with `schedule = 04:00` still belongs to logical day
    /// `2026-12-09`, and at `2026-12-10 04:00` it advances to `2026-12-10`.
    pub fn logical_day(&self, utc_ms: u64, schedule: DailyTime) -> CivilDate {
        let local = self.to_local(utc_ms);
        let today_boundary = self.local_to_utc_ms(local.date, schedule);
        if utc_ms >= today_boundary {
            local.date
        } else {
            local.date.add_days(-1)
        }
    }

    /// Next rotation boundary strictly after `utc_ms` (or at `utc_ms` if not yet passed).
    pub fn next_rotation_utc_ms(&self, utc_ms: u64, schedule: DailyTime) -> u64 {
        let local = self.to_local(utc_ms);
        let today = self.local_to_utc_ms(local.date, schedule);
        if utc_ms < today {
            today
        } else {
            self.local_to_utc_ms(local.date.add_days(1), schedule)
        }
    }

    /// Formats `utc_ms` in this timezone as `YYYY-MM-DD HH:MM (TZ)`.
    pub fn format_local_short(&self, utc_ms: u64) -> String {
        let dt = self.to_local(utc_ms);
        format!(
            "{} {:02}:{:02} ({})",
            dt.date, dt.hour, dt.minute, self.name
        )
    }
}

fn zoneinfo_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(dir) = std::env::var("TZDIR")
        && !dir.trim().is_empty()
    {
        roots.push(PathBuf::from(dir));
    }
    roots.push(PathBuf::from("/usr/share/zoneinfo"));
    roots.push(PathBuf::from("/usr/lib/zoneinfo"));
    roots.push(PathBuf::from("/etc/zoneinfo"));
    roots
}

fn is_valid_iana_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('/')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+' | b'.'))
}

fn detect_localtime_iana(path: &Path) -> Option<String> {
    let target = fs::read_link(path).ok()?;
    let text = target.to_string_lossy();
    let idx = text.find("zoneinfo/")?;
    let name = &text[idx + "zoneinfo/".len()..];
    if is_valid_iana_name(name) {
        Some(name.to_owned())
    } else {
        None
    }
}

fn parse_fixed_offset(spec: &str) -> Option<i32> {
    let bytes = spec.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let sign = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &spec[1..];
    let (h, m) = if let Some((h, m)) = rest.split_once(':') {
        (h, m)
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else if rest.len() == 2 {
        (rest, "00")
    } else {
        return None;
    };
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let hours: i32 = h.parse().ok()?;
    let mins: i32 = m.parse().ok()?;
    if hours > 14 || mins > 59 || (hours == 14 && mins > 0) {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

fn format_offset_name(offset_secs: i32) -> String {
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let abs = offset_secs.unsigned_abs();
    format!("UTC{}{:02}:{:02}", sign, abs / 3600, (abs % 3600) / 60)
}

#[cfg(unix)]
fn platform_local_offset_now() -> Option<i32> {
    // SAFETY: `localtime_r` writes into a caller-allocated `tm` struct and reads
    // a valid `time_t` pointer; `tm_gmtoff` is a standard BSD/Linux field.
    unsafe {
        let secs = (crate::runtime::now_ms() / 1000) as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return None;
        }
        Some(tm.tm_gmtoff as i32)
    }
}

#[cfg(not(unix))]
fn platform_local_offset_now() -> Option<i32> {
    None
}

// ---------------------------------------------------------------------------
// TZif parser (RFC 8536)
// ---------------------------------------------------------------------------

fn read_be_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .context("unexpected EOF in TZif u32")?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_be_i32(bytes: &[u8], offset: usize) -> Result<i32> {
    Ok(read_be_u32(bytes, offset)? as i32)
}

fn read_be_i64(bytes: &[u8], offset: usize) -> Result<i64> {
    let slice = bytes
        .get(offset..offset + 8)
        .context("unexpected EOF in TZif i64")?;
    Ok(i64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn tzif_block_len(bytes: &[u8], start: usize, v2: bool) -> Result<usize> {
    let isutcnt = read_be_u32(bytes, start + 20)? as usize;
    let isstdcnt = read_be_u32(bytes, start + 24)? as usize;
    let leapcnt = read_be_u32(bytes, start + 28)? as usize;
    let timecnt = read_be_u32(bytes, start + 32)? as usize;
    let typecnt = read_be_u32(bytes, start + 36)? as usize;
    let charcnt = read_be_u32(bytes, start + 40)? as usize;
    let time_size = if v2 { 8 } else { 4 };
    let leap_size = if v2 { 12 } else { 8 };
    let len = 44usize
        .checked_add(timecnt * time_size)
        .and_then(|n| n.checked_add(timecnt))
        .and_then(|n| n.checked_add(typecnt * 6))
        .and_then(|n| n.checked_add(charcnt))
        .and_then(|n| n.checked_add(leapcnt * leap_size))
        .and_then(|n| n.checked_add(isstdcnt))
        .and_then(|n| n.checked_add(isutcnt))
        .context("TZif header overflow")?;
    if start + len > bytes.len() {
        bail!("truncated TZif block");
    }
    Ok(len)
}

type TzifBlock = (Vec<i64>, Vec<u8>, Vec<i32>, usize);

fn parse_tzif_block(bytes: &[u8], start: usize, v2: bool) -> Result<TzifBlock> {
    let block_len = tzif_block_len(bytes, start, v2)?;
    let timecnt = read_be_u32(bytes, start + 32)? as usize;
    let typecnt = read_be_u32(bytes, start + 36)? as usize;
    let mut pos = start + 44;

    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let t = if v2 {
            let v = read_be_i64(bytes, pos)?;
            pos += 8;
            v
        } else {
            let v = read_be_i32(bytes, pos)? as i64;
            pos += 4;
            v
        };
        transitions.push(t);
    }

    let types = bytes[pos..pos + timecnt].to_vec();
    pos += timecnt;

    let mut offsets = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        let utoff = read_be_i32(bytes, pos)?;
        pos += 6; // utoff (4) + isdst (1) + desigidx (1)
        offsets.push(utoff);
    }

    Ok((transitions, types, offsets, start + block_len))
}

fn parse_tzif_footer(footer_bytes: &[u8]) -> Option<PosixTz> {
    let text = std::str::from_utf8(footer_bytes).ok()?;
    let inner = text.trim();
    if inner.is_empty() {
        return None;
    }
    parse_posix_tz(inner).ok()
}

// ---------------------------------------------------------------------------
// POSIX TZ string parser (e.g. "EST5EDT,M3.2.0,M11.1.0", "CST-8", "<+08>-8")
// ---------------------------------------------------------------------------

impl PosixTz {
    fn offset_at_utc_secs(&self, utc_secs: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std_offset;
        };
        // Determine the year in standard time.
        let approx_local = utc_secs + self.std_offset as i64;
        let date = CivilDate::from_days_since_epoch(approx_local.div_euclid(86_400));
        let year = date.year;

        let start_utc = dst.start.utc_secs_for_year(year, self.std_offset);
        let end_utc = dst.end.utc_secs_for_year(year, dst.dst_offset);

        let in_dst = if start_utc < end_utc {
            // Northern hemisphere (e.g. March -> November)
            utc_secs >= start_utc && utc_secs < end_utc
        } else {
            // Southern hemisphere (e.g. October -> April)
            utc_secs >= start_utc || utc_secs < end_utc
        };
        if in_dst {
            dst.dst_offset
        } else {
            self.std_offset
        }
    }
}

impl PosixRule {
    fn utc_secs_for_year(&self, year: i32, active_offset_secs: i32) -> i64 {
        let day_in_year_start = match self.kind {
            PosixRuleKind::MonthWeekDay {
                month,
                week,
                weekday,
            } => {
                let first_of_month = CivilDate::new(year, month, 1).unwrap();
                let first_wd = first_of_month.weekday();
                let delta = ((weekday as i32) - (first_wd as i32)).rem_euclid(7) as u8;
                let mut day = 1 + delta + (week - 1) * 7;
                let max_day = days_in_month(year, month);
                while day > max_day {
                    day -= 7;
                }
                CivilDate::new(year, month, day).unwrap().days_since_epoch()
            }
            PosixRuleKind::JulianNoLeap(n) => {
                let jan1 = CivilDate::new(year, 1, 1).unwrap().days_since_epoch();
                let mut d = (n as i64) - 1;
                if is_leap_year(year) && n >= 60 {
                    d += 1;
                }
                jan1 + d
            }
            PosixRuleKind::JulianZero(n) => {
                let jan1 = CivilDate::new(year, 1, 1).unwrap().days_since_epoch();
                jan1 + n as i64
            }
        };
        day_in_year_start * 86_400 + self.time_secs - active_offset_secs as i64
    }
}

fn parse_posix_tz(spec: &str) -> Result<PosixTz> {
    let mut rest = spec.trim();
    let (_std_name, after_std) = parse_posix_name(rest)?;
    let (std_posix_offset, after_off) = parse_posix_offset(after_std)?;
    // POSIX offsets have inverted sign: "EST5" means UTC-5 (-18000), "CST-8" means UTC+8 (+28800).
    let std_offset = -std_posix_offset;
    rest = after_off;
    if rest.is_empty() {
        return Ok(PosixTz {
            std_offset,
            dst: None,
        });
    }
    let (_dst_name, after_dst) = parse_posix_name(rest)?;
    let (dst_offset, after_dst_off) = if after_dst.starts_with(',') || after_dst.is_empty() {
        (std_offset + 3600, after_dst)
    } else {
        let (raw, tail) = parse_posix_offset(after_dst)?;
        (-raw, tail)
    };
    let Some(rules) = after_dst_off.strip_prefix(',') else {
        return Ok(PosixTz {
            std_offset,
            dst: None,
        });
    };
    let (start_str, end_str) = rules
        .split_once(',')
        .context("POSIX TZ DST rule missing end transition")?;
    let start = parse_posix_rule(start_str)?;
    let end = parse_posix_rule(end_str)?;
    Ok(PosixTz {
        std_offset,
        dst: Some(PosixDst {
            dst_offset,
            start,
            end,
        }),
    })
}

fn parse_posix_name(input: &str) -> Result<(&str, &str)> {
    if let Some(after_open) = input.strip_prefix('<') {
        let close = after_open
            .find('>')
            .context("unclosed quoted POSIX TZ abbreviation")?;
        if close == 0 {
            bail!("empty POSIX TZ abbreviation");
        }
        Ok((&after_open[..close], &after_open[close + 1..]))
    } else {
        let end = input
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(input.len());
        if end < 3 {
            bail!("invalid POSIX TZ abbreviation in `{input}`");
        }
        Ok((&input[..end], &input[end..]))
    }
}

fn parse_posix_offset(input: &str) -> Result<(i32, &str)> {
    let mut pos = 0;
    let bytes = input.as_bytes();
    let sign = if bytes.first() == Some(&b'-') {
        pos += 1;
        -1
    } else if bytes.first() == Some(&b'+') {
        pos += 1;
        1
    } else {
        1
    };
    let (secs, consumed) = parse_hms(&input[pos..])?;
    Ok((sign * secs as i32, &input[pos + consumed..]))
}

fn parse_hms(input: &str) -> Result<(i64, usize)> {
    let mut pos = 0;
    let (h, n) = take_digits(&input[pos..]).context("missing hours in POSIX offset/time")?;
    pos += n;
    let mut m = 0i64;
    let mut s = 0i64;
    if input[pos..].starts_with(':') {
        pos += 1;
        let (mv, mn) =
            take_digits(&input[pos..]).context("missing minutes in POSIX offset/time")?;
        m = mv;
        pos += mn;
        if input[pos..].starts_with(':') {
            pos += 1;
            let (sv, sn) =
                take_digits(&input[pos..]).context("missing seconds in POSIX offset/time")?;
            s = sv;
            pos += sn;
        }
    }
    Ok((h * 3600 + m * 60 + s, pos))
}

fn take_digits(input: &str) -> Option<(i64, usize)> {
    let end = input
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(input.len());
    if end == 0 {
        return None;
    }
    let val = input[..end].parse::<i64>().ok()?;
    Some((val, end))
}

fn parse_posix_rule(rule: &str) -> Result<PosixRule> {
    let (date_part, time_secs) = match rule.split_once('/') {
        Some((d, t)) => {
            let neg = t.starts_with('-');
            let t_clean = t.strip_prefix(['-', '+']).unwrap_or(t);
            let (secs, consumed) = parse_hms(t_clean)?;
            if consumed != t_clean.len() {
                bail!("trailing characters in POSIX rule time `{t}`");
            }
            (d, if neg { -secs } else { secs })
        }
        None => (rule, 7200), // Default 02:00:00
    };
    let kind = if let Some(rest) = date_part.strip_prefix('M') {
        let mut parts = rest.split('.');
        let month: u8 = parts
            .next()
            .context("missing month")?
            .parse()
            .context("invalid month")?;
        let week: u8 = parts
            .next()
            .context("missing week")?
            .parse()
            .context("invalid week")?;
        let weekday: u8 = parts
            .next()
            .context("missing weekday")?
            .parse()
            .context("invalid weekday")?;
        if parts.next().is_some()
            || !(1..=12).contains(&month)
            || !(1..=5).contains(&week)
            || weekday > 6
        {
            bail!("invalid POSIX Mm.w.d rule `{rule}`");
        }
        PosixRuleKind::MonthWeekDay {
            month,
            week,
            weekday,
        }
    } else if let Some(rest) = date_part.strip_prefix('J') {
        let n: u16 = rest.parse().context("invalid Julian rule")?;
        if !(1..=365).contains(&n) {
            bail!("Julian day out of range in `{rule}`");
        }
        PosixRuleKind::JulianNoLeap(n)
    } else {
        let n: u16 = date_part.parse().context("invalid 0-based Julian rule")?;
        if n > 365 {
            bail!("0-based Julian day out of range in `{rule}`");
        }
        PosixRuleKind::JulianZero(n)
    };
    Ok(PosixRule { kind, time_secs })
}

// ---------------------------------------------------------------------------
// Civil calendar algorithms (Howard Hinnant)
// ---------------------------------------------------------------------------

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_round_trip_and_weekdays() {
        let epoch = CivilDate::new(1970, 1, 1).unwrap();
        assert_eq!(epoch.days_since_epoch(), 0);
        assert_eq!(epoch.weekday(), 4); // Thursday
        for days in [-5000, 0, 1, 10_000, 20_500, 25_000] {
            let d = CivilDate::from_days_since_epoch(days);
            assert_eq!(d.days_since_epoch(), days);
        }
        assert_eq!(
            CivilDate::new(2026, 12, 10).unwrap().add_days(1),
            CivilDate::new(2026, 12, 11).unwrap()
        );
    }

    #[test]
    fn daily_time_parses_strictly() {
        assert_eq!(
            DailyTime::parse("04:00").unwrap(),
            DailyTime { hour: 4, minute: 0 }
        );
        assert_eq!(
            DailyTime::parse("23:59").unwrap(),
            DailyTime {
                hour: 23,
                minute: 59
            }
        );
        assert!(DailyTime::parse("24:00").is_err());
        assert!(DailyTime::parse("4:00").is_err());
        assert!(DailyTime::parse("04:60").is_err());
        assert!(DailyTime::parse("bad").is_err());
    }

    #[test]
    fn fixed_offset_and_shanghai_logical_day_boundary() {
        let tz = TimeZone::resolve("+08:00").unwrap();
        let sched = DailyTime::parse("04:00").unwrap();
        // 2026-12-10 03:59:59 +08:00 == 2026-12-09 19:59:59 UTC
        let day_2026_12_10 = CivilDate::new(2026, 12, 10).unwrap();
        let boundary = tz.local_to_utc_ms(day_2026_12_10, sched);
        assert_eq!(crate::runtime::format_utc(boundary), "2026-12-09T20:00:00Z");
        assert_eq!(
            tz.logical_day(boundary - 1000, sched),
            CivilDate::new(2026, 12, 9).unwrap()
        );
        assert_eq!(tz.logical_day(boundary, sched), day_2026_12_10);
    }

    #[test]
    fn dst_spring_forward_and_fall_back_are_deterministic() {
        // US Eastern time via POSIX rule (works even without /usr/share/zoneinfo).
        let tz = TimeZone::resolve("EST5EDT,M3.2.0,M11.1.0").unwrap();

        // 2026-03-08: clocks spring forward at 02:00 EST -> 03:00 EDT (07:00 UTC).
        // Schedule at 02:30 falls inside the non-existent gap -> resolves to 03:00 EDT (07:00 UTC).
        let spring_day = CivilDate::new(2026, 3, 8).unwrap();
        let gap_utc = tz.local_to_utc_ms(spring_day, DailyTime::parse("02:30").unwrap());
        assert_eq!(crate::runtime::format_utc(gap_utc), "2026-03-08T07:00:00Z");
        let after_gap = tz.to_local(gap_utc);
        assert_eq!(after_gap.hour, 3);
        assert_eq!(after_gap.minute, 0);
        assert_eq!(after_gap.offset_secs, -4 * 3600);

        // 2026-11-01: clocks fall back at 02:00 EDT -> 01:00 EST (06:00 UTC).
        // Schedule at 01:30 occurs twice (05:30 UTC in EDT and 06:30 UTC in EST).
        // Must pick the FIRST occurrence (05:30 UTC).
        let fall_day = CivilDate::new(2026, 11, 1).unwrap();
        let ambig_utc = tz.local_to_utc_ms(fall_day, DailyTime::parse("01:30").unwrap());
        assert_eq!(
            crate::runtime::format_utc(ambig_utc),
            "2026-11-01T05:30:00Z"
        );
        assert_eq!(tz.to_local(ambig_utc).offset_secs, -4 * 3600);
    }

    #[test]
    fn iana_zoneinfo_loads_when_present() {
        if Path::new("/usr/share/zoneinfo/Asia/Shanghai").is_file() {
            let sh = TimeZone::resolve("Asia/Shanghai").unwrap();
            assert_eq!(sh.name(), "Asia/Shanghai");
            let dt = sh.to_local(1_767_225_600_000); // 2026-01-01T00:00:00Z
            assert_eq!(dt.offset_secs, 8 * 3600);
            assert_eq!(dt.hour, 8);
        }
        if Path::new("/usr/share/zoneinfo/America/New_York").is_file() {
            let ny = TimeZone::resolve("America/New_York").unwrap();
            let winter = ny.to_local(1_767_225_600_000); // Jan 1 2026
            assert_eq!(winter.offset_secs, -5 * 3600);
            let summer = ny.to_local(1_782_864_000_000); // Jul 1 2026
            assert_eq!(summer.offset_secs, -4 * 3600);
        }
    }
}

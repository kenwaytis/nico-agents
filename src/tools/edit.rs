//! `edit`: precise exact-text replacement on an existing UTF-8 file.
//!
//! Learns from Pi's `edit.ts` and `edit-diff.ts` with one intentional difference:
//! **no fuzzy or speculative matching**. Every `edits[].oldText` must match the
//! original file uniquely and exactly (after BOM stripping and LF normalization,
//! while preserving original line endings on untouched lines and restoring BOM).
//!
//! Concurrency & safety guarantees:
//! - All edits are matched against the same original snapshot.
//! - Missing, duplicate, empty, no-op, or overlapping edits fail atomically with
//!   zero changes written to disk.
//! - Rejects edits if the file changed since this run last read/wrote it, or if
//!   the file's on-disk revision changed between read and atomic rename.
//! - Preserves original file permissions and returns a concise windowed diff.

use super::{Store, ToolOutput, arg, text_arg, truncate::split_lines};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// Maximum file size editable in memory (4 MiB).
const MAX_EDIT_FILE_BYTES: u64 = 4 * 1024 * 1024;
const DIFF_CONTEXT_LINES: usize = 3;
const DIFF_WINDOW_MARGIN_LINES: usize = 24;
const MAX_DIFF_BYTES: usize = 16 * 1024;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
struct EditSpec {
    old_text: String,
    new_text: String,
}

#[derive(Clone, Debug)]
struct MatchedEdit {
    edit_index: usize,
    match_index: usize,
    match_length: usize,
    new_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileRevision {
    len: u64,
    modified_ns: Option<u128>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

fn file_revision_from_meta(meta: &fs::Metadata) -> FileRevision {
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileRevision {
            len: meta.len(),
            modified_ns,
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        FileRevision {
            len: meta.len(),
            modified_ns,
        }
    }
}

fn file_revision(path: &Path) -> Result<FileRevision> {
    Ok(file_revision_from_meta(&fs::metadata(path)?))
}

fn parse_edits(args: &Value) -> Result<Vec<EditSpec>> {
    let edits_val = arg(args, "edits")?;
    let Some(items) = edits_val.as_array() else {
        bail!("argument `edits` must be a non-empty array of {{oldText, newText}} objects");
    };
    if items.is_empty() {
        bail!("`edits` must contain at least one replacement");
    }
    let mut specs = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            bail!("edits[{index}] must be an object with `oldText` and `newText`");
        };
        let old_text = obj
            .get("oldText")
            .and_then(Value::as_str)
            .with_context(|| format!("edits[{index}].oldText must be a string"))?;
        let new_text = obj
            .get("newText")
            .and_then(Value::as_str)
            .with_context(|| format!("edits[{index}].newText must be a string"))?;
        specs.push(EditSpec {
            old_text: old_text.to_owned(),
            new_text: new_text.to_owned(),
        });
    }
    Ok(specs)
}

fn split_bom(content: &str) -> (&str, &str) {
    if let Some(rest) = content.strip_prefix('\u{feff}') {
        ("\u{feff}", rest)
    } else {
        ("", content)
    }
}

fn normalize_to_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Applies exact, unique, non-overlapping replacements to LF-normalized content.
fn apply_edits(
    normalized_content: &str,
    edits: &[EditSpec],
    display_path: &str,
) -> Result<(String, Vec<MatchedEdit>)> {
    let total = edits.len();
    let normalized_edits: Vec<(String, String)> = edits
        .iter()
        .map(|e| (normalize_to_lf(&e.old_text), normalize_to_lf(&e.new_text)))
        .collect();

    for (index, (old, _)) in normalized_edits.iter().enumerate() {
        if old.is_empty() {
            if total == 1 {
                bail!("`oldText` must not be empty in `{display_path}`");
            }
            bail!("`edits[{index}].oldText` must not be empty in `{display_path}`");
        }
    }

    let mut matched = Vec::with_capacity(total);
    for (index, (old, new)) in normalized_edits.iter().enumerate() {
        let mut iter = normalized_content.match_indices(old.as_str());
        let Some((first_pos, _)) = iter.next() else {
            if total == 1 {
                bail!(
                    "Could not find the exact text in `{display_path}`. `oldText` must match exactly including whitespace and newlines."
                );
            }
            bail!(
                "Could not find `edits[{index}]` in `{display_path}`. `oldText` must match exactly including whitespace and newlines."
            );
        };
        let extra_count = iter.count();
        if extra_count > 0 {
            let occurrences = extra_count + 1;
            if total == 1 {
                bail!(
                    "Found {occurrences} occurrences of `oldText` in `{display_path}`. Include more surrounding context to make it unique."
                );
            }
            bail!(
                "Found {occurrences} occurrences of `edits[{index}]` in `{display_path}`. Each `oldText` must be unique; include more surrounding context."
            );
        }
        matched.push(MatchedEdit {
            edit_index: index,
            match_index: first_pos,
            match_length: old.len(),
            new_text: new.clone(),
        });
    }

    matched.sort_by_key(|m| m.match_index);
    for pair in matched.windows(2) {
        let prev = &pair[0];
        let curr = &pair[1];
        if prev.match_index + prev.match_length > curr.match_index {
            bail!(
                "`edits[{}]` and `edits[{}]` overlap in `{display_path}`. Merge them into one edit or target disjoint regions.",
                prev.edit_index,
                curr.edit_index
            );
        }
    }

    let mut result = normalized_content.to_owned();
    for m in matched.iter().rev() {
        result.replace_range(m.match_index..m.match_index + m.match_length, &m.new_text);
    }

    if result == normalized_content {
        if total == 1 {
            bail!("No changes made to `{display_path}`: replacement produced identical content.");
        }
        bail!("No changes made to `{display_path}`: replacements produced identical content.");
    }

    Ok((result, matched))
}

/// Applies replacements matched in `normalize_to_lf(original)` back onto
/// `original`, preserving original line endings on all untouched lines and
/// matching the local line ending style inside inserted text (modelled after
/// Pi's `applyReplacementsToOriginal`).
fn apply_replacements_to_original(original: &str, replacements: &[MatchedEdit]) -> String {
    let crlf_positions: Vec<usize> = original.match_indices("\r\n").map(|(i, _)| i).collect();
    let mut crlf_idx = 0usize;
    let mut crlf_before = 0usize;
    let mut to_original = |norm_offset: usize| -> usize {
        while crlf_idx < crlf_positions.len()
            && crlf_positions[crlf_idx] - crlf_before < norm_offset
        {
            crlf_before += 1;
            crlf_idx += 1;
        }
        norm_offset + crlf_before
    };

    let mut out = String::with_capacity(original.len());
    let mut ends_with_cr = false;
    let mut push = |part: &str| {
        if part.is_empty() {
            return;
        }
        if ends_with_cr && part.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(part);
        ends_with_cr = part.ends_with('\r');
    };

    let mut pos = 0usize;
    for r in replacements {
        let start = to_original(r.match_index);
        push(&original[pos..start]);
        let ending = line_ending_at(original, start);
        if ending == "\n" {
            push(&r.new_text);
        } else {
            let adapted = r.new_text.replace('\n', ending);
            push(&adapted);
        }
        pos = to_original(r.match_index + r.match_length);
    }
    push(&original[pos..]);
    out
}

fn line_ending_at(content: &str, offset: usize) -> &'static str {
    let lf = content[offset..]
        .find('\n')
        .map(|rel| offset + rel)
        .or_else(|| content[..offset].rfind('\n'));
    match lf {
        None => {
            if content.contains('\r') {
                "\r"
            } else {
                "\n"
            }
        }
        Some(index) => {
            if index > 0 && content.as_bytes()[index - 1] == b'\r' {
                "\r\n"
            } else {
                "\n"
            }
        }
    }
}

pub fn execute(store: &Store, args: &Value) -> Result<ToolOutput> {
    let raw_path = text_arg(args, "path")?;
    let edits = parse_edits(args)?;
    let resolved = store.resolve_path(raw_path)?;
    store.check_writable_target(&resolved, raw_path)?;

    let meta = fs::metadata(&resolved).with_context(|| {
        format!("cannot edit `{raw_path}`: file does not exist or is not accessible")
    })?;
    if meta.is_dir() {
        bail!("`{raw_path}` is a directory, not a file");
    }
    if !meta.is_file() {
        bail!("`{raw_path}` is not a regular file");
    }
    if meta.len() > MAX_EDIT_FILE_BYTES {
        bail!(
            "`{raw_path}` is {} bytes; `edit` supports text files up to {MAX_EDIT_FILE_BYTES} bytes",
            meta.len()
        );
    }

    let original_permissions = meta.permissions();
    let rev_before = file_revision_from_meta(&meta);
    let raw_bytes = fs::read(&resolved).with_context(|| format!("cannot read `{raw_path}`"))?;
    let raw_content = String::from_utf8(raw_bytes).map_err(|_| {
        anyhow::anyhow!("`{raw_path}` is not valid UTF-8 text and cannot be edited with `edit`")
    })?;

    store.ensure_current(&resolved, &raw_content, raw_path)?;

    let (bom, content) = split_bom(&raw_content);
    let normalized = normalize_to_lf(content);
    let (new_normalized, replacements) = apply_edits(&normalized, &edits, raw_path)?;
    let diff = generate_edit_diff(&normalized, &new_normalized, &replacements);

    let final_body = if content == normalized {
        new_normalized
    } else {
        apply_replacements_to_original(content, &replacements)
    };
    let final_content = format!("{bom}{final_body}");

    // Re-check file revision immediately before writing so external concurrent
    // modifications are not silently overwritten.
    let rev_now = file_revision(&resolved)?;
    if rev_now != rev_before {
        bail!(
            "`{raw_path}` was modified concurrently while preparing the edit; read it again and retry"
        );
    }

    write_preserving_permissions(&resolved, final_content.as_bytes(), original_permissions)
        .with_context(|| format!("cannot write updated `{raw_path}`"))?;
    store.remember_file(&resolved, &final_content);

    let summary = format!(
        "Edited {raw_path} ({} replacement{}).\n\n{diff}",
        edits.len(),
        if edits.len() == 1 { "" } else { "s" }
    );
    Ok(ToolOutput::text(summary))
}

fn write_preserving_permissions(
    target: &Path,
    bytes: &[u8],
    permissions: fs::Permissions,
) -> Result<()> {
    // If target is a symlink, replace the symlink's canonical target rather than
    // clobbering the symlink itself.
    let actual_target = match fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(target)?,
        _ => target.to_path_buf(),
    };
    let parent = actual_target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = actual_target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let temp = parent.join(format!(
        ".nico.edit.{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));

    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.set_permissions(permissions)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &actual_target)?;
        #[cfg(unix)]
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

// --- Concise windowed line diff (zero external crates) ---------------------

#[derive(Clone, Copy, Debug)]
struct DiffWindow {
    old_start: usize,
    old_end: usize,
    old_line: usize,
    new_start: usize,
    new_end: usize,
    new_line: usize,
}

fn line_start_before(text: &str, offset: usize) -> usize {
    if offset == 0 {
        0
    } else {
        text.as_bytes()[..offset]
            .iter()
            .rposition(|&b| b == b'\n')
            .map(|i| i + 1)
            .unwrap_or(0)
    }
}

fn count_lfs(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count()
}

fn diff_windows(base: &str, replacements: &[MatchedEdit]) -> Vec<DiffWindow> {
    let bytes = base.as_bytes();
    let mut windows: Vec<DiffWindow> = Vec::new();
    let mut offset_delta: isize = 0;
    let mut line_delta: isize = 0;
    let mut cursor_offset = 0usize;
    let mut cursor_line = 0usize;

    for r in replacements {
        let match_end = r.match_index + r.match_length;
        let mut start = line_start_before(base, r.match_index);
        for _ in 0..DIFF_WINDOW_MARGIN_LINES {
            if start == 0 {
                break;
            }
            start = line_start_before(base, start - 1);
        }
        let mut end = match_end;
        for step in 0..=DIFF_WINDOW_MARGIN_LINES {
            if end >= bytes.len() {
                break;
            }
            let search_from = if step == 0 {
                match_end.saturating_sub(1).max(r.match_index)
            } else {
                end
            };
            end = bytes[search_from..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|rel| search_from + rel + 1)
                .unwrap_or(bytes.len());
        }

        let rep_offset_delta = r.new_text.len() as isize - r.match_length as isize;
        let rep_line_delta =
            count_lfs(&r.new_text) as isize - count_lfs(&base[r.match_index..match_end]) as isize;

        if let Some(prev) = windows.last_mut()
            && start <= prev.old_end
        {
            prev.old_end = prev.old_end.max(end);
            prev.new_end = (prev.old_end as isize + offset_delta + rep_offset_delta) as usize;
        } else {
            cursor_line += count_lfs(&base[cursor_offset..start]);
            cursor_offset = start;
            windows.push(DiffWindow {
                old_start: start,
                old_end: end,
                old_line: cursor_line,
                new_start: (start as isize + offset_delta) as usize,
                new_end: (end as isize + offset_delta + rep_offset_delta) as usize,
                new_line: (cursor_line as isize + line_delta) as usize,
            });
        }

        offset_delta += rep_offset_delta;
        line_delta += rep_line_delta;
    }
    windows
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op<'a> {
    Equal(&'a str),
    Remove(&'a str),
    Add(&'a str),
}

/// Computes a line diff over a bounded edit window using common prefix/suffix
/// trimming plus DP LCS (falling back to replace-all if the changed hunk alone
/// exceeds 512x512 lines).
fn diff_lines<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<Op<'a>> {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for &line in &old[..prefix] {
        ops.push(Op::Equal(line));
    }

    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];
    if old_mid.len() * new_mid.len() > 512 * 512 {
        for &line in old_mid {
            ops.push(Op::Remove(line));
        }
        for &line in new_mid {
            ops.push(Op::Add(line));
        }
    } else {
        let m = old_mid.len();
        let n = new_mid.len();
        let mut dp = vec![vec![0u32; n + 1]; m + 1];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i][j] = if old_mid[i] == new_mid[j] {
                    dp[i + 1][j + 1] + 1
                } else {
                    dp[i + 1][j].max(dp[i][j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                ops.push(Op::Equal(old_mid[i]));
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                ops.push(Op::Remove(old_mid[i]));
                i += 1;
            } else {
                ops.push(Op::Add(new_mid[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(Op::Remove(old_mid[i]));
            i += 1;
        }
        while j < n {
            ops.push(Op::Add(new_mid[j]));
            j += 1;
        }
    }

    for &line in &old[old.len() - suffix..] {
        ops.push(Op::Equal(line));
    }
    ops
}

fn generate_edit_diff(base: &str, new: &str, replacements: &[MatchedEdit]) -> String {
    let max_lines = count_lfs(base).max(count_lfs(new)) + 1;
    let width = max_lines.to_string().len();
    let skip_marker = format!(" {:width$} ...", "");
    let mut lines_out: Vec<String> = Vec::new();

    for window in diff_windows(base, replacements) {
        let old_slice = split_lines(&base[window.old_start..window.old_end]);
        let new_slice = split_lines(&new[window.new_start..window.new_end]);
        let ops = diff_lines(&old_slice, &new_slice);

        // Determine which op indices are within DIFF_CONTEXT_LINES of a change.
        let mut keep = vec![false; ops.len()];
        for (idx, op) in ops.iter().enumerate() {
            if !matches!(op, Op::Equal(_)) {
                let lo = idx.saturating_sub(DIFF_CONTEXT_LINES);
                let hi = (idx + DIFF_CONTEXT_LINES + 1).min(ops.len());
                for flag in &mut keep[lo..hi] {
                    *flag = true;
                }
            }
        }

        let mut old_ln = window.old_line + 1;
        let mut new_ln = window.new_line + 1;
        let mut emitted_skip = false;
        let mut window_out = Vec::new();
        for (idx, op) in ops.iter().enumerate() {
            if keep[idx] {
                emitted_skip = false;
                match op {
                    Op::Equal(l) => {
                        window_out.push(format!(" {old_ln:>width$} {l}"));
                        old_ln += 1;
                        new_ln += 1;
                    }
                    Op::Remove(l) => {
                        window_out.push(format!("-{old_ln:>width$} {l}"));
                        old_ln += 1;
                    }
                    Op::Add(l) => {
                        window_out.push(format!("+{new_ln:>width$} {l}"));
                        new_ln += 1;
                    }
                }
            } else {
                if !emitted_skip && (!window_out.is_empty() || window.old_line > 0) {
                    window_out.push(skip_marker.clone());
                    emitted_skip = true;
                }
                match op {
                    Op::Equal(_) => {
                        old_ln += 1;
                        new_ln += 1;
                    }
                    Op::Remove(_) => old_ln += 1,
                    Op::Add(_) => new_ln += 1,
                }
            }
        }

        if lines_out.last() == Some(&skip_marker) && window_out.first() == Some(&skip_marker) {
            window_out.remove(0);
        }
        lines_out.extend(window_out);
    }

    let mut diff = lines_out.join("\n");
    if diff.len() > MAX_DIFF_BYTES {
        let mut cut = MAX_DIFF_BYTES;
        while cut > 0 && !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        diff.truncate(cut);
        diff.push_str("\n[diff truncated]");
    }
    diff
}

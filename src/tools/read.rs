//! `read`: read UTF-8 text files (with 1-based line pagination) and common images.
//!
//! Modelled after Pi's `read.ts`:
//! - Accepts relative paths (resolved against workspace), absolute paths, `~/...`,
//!   and optional leading `@`.
//! - Streams text files in fixed-size chunks with bounded memory (never loading a
//!   whole file or an ultra-long single line into memory), truncating at 2000
//!   lines or 32 KiB (whichever is hit first) and reporting continuation `offset`
//!   hints.
//! - Rejects directories, FIFOs, sockets, device files, and binary files without
//!   blocking.
//! - Detects common image formats by magic bytes, validates dimensions and decode
//!   memory limits, resizes/normalizes them, and returns native multimodal
//!   attachments (or a clear recoverable error when the model is known text-only).

use super::{
    ImageAttachment, Store, ToolOutput,
    image::{IMAGE_SNIFF_BYTES, MAX_RAW_IMAGE_BYTES, detect_supported_mime_type, process_image},
    optional_index, text_arg,
    truncate::{DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, TruncatedBy, format_size},
};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

/// Files up to 2 MiB are hashed incrementally during `read` so subsequent `edit`
/// calls can detect concurrent external modifications.
const SEEN_DIGEST_MAX_BYTES: u64 = 2 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 8 * 1024;
/// Stop scanning past the returned window once a file exceeds this size so a
/// single `read` call on a multi-hundred-MB log never blocks the runtime.
const MAX_POST_WINDOW_SCAN_BYTES: u64 = 16 * 1024 * 1024;
/// Hard ceiling on bytes scanned to reach a deep `offset`.
const MAX_TOTAL_SCAN_BYTES: u64 = 64 * 1024 * 1024;

pub fn execute(store: &Store, args: &Value) -> Result<ToolOutput> {
    let raw_path = text_arg(args, "path")?;
    let offset = optional_index(args, "offset")?;
    let limit = optional_index(args, "limit")?;

    if offset == Some(0) {
        bail!("`offset` is 1-based; use 1 to start at the first line");
    }
    if limit == Some(0) {
        bail!("`limit` must be at least 1");
    }

    let resolved = store.resolve_path(raw_path)?;
    // Stat before open so FIFOs / named pipes / device nodes are rejected
    // immediately without blocking on `File::open`.
    let pre_meta = fs::metadata(&resolved).with_context(|| {
        format!("cannot read `{raw_path}`: file does not exist or is not accessible")
    })?;
    if pre_meta.is_dir() {
        bail!("`{raw_path}` is a directory; use `bash` (for example `ls`) to list directories");
    }
    if !pre_meta.is_file() {
        bail!("`{raw_path}` is not a regular file");
    }

    let mut file = File::open(&resolved).with_context(|| format!("cannot open `{raw_path}`"))?;
    let meta = file
        .metadata()
        .with_context(|| format!("cannot stat `{raw_path}`"))?;
    if !meta.is_file() {
        bail!("`{raw_path}` is not a regular file");
    }

    // Sniff the header to classify images vs binary vs UTF-8 text.
    let mut sniff = vec![0u8; IMAGE_SNIFF_BYTES];
    let mut sniff_len = 0usize;
    while sniff_len < IMAGE_SNIFF_BYTES {
        let n = file
            .read(&mut sniff[sniff_len..])
            .with_context(|| format!("cannot read `{raw_path}`"))?;
        if n == 0 {
            break;
        }
        sniff_len += n;
    }
    sniff.truncate(sniff_len);

    if let Some(mime) = detect_supported_mime_type(&sniff) {
        return read_image(store, file, sniff, raw_path, meta.len(), mime);
    }

    if looks_binary(&sniff) {
        bail!(
            "`{raw_path}` appears to be a binary or unsupported file format. Use `bash` with an appropriate CLI tool to inspect it."
        );
    }

    read_text(
        store,
        file,
        sniff,
        &resolved,
        raw_path,
        meta.len(),
        offset,
        limit,
    )
}

fn read_image(
    store: &Store,
    file: File,
    mut bytes: Vec<u8>,
    raw_path: &str,
    file_size: u64,
    mime: &str,
) -> Result<ToolOutput> {
    if file_size > MAX_RAW_IMAGE_BYTES {
        bail!(
            "image `{raw_path}` is {} (limit {}); resize it first with `bash`",
            format_size(usize::try_from(file_size).unwrap_or(usize::MAX)),
            format_size(MAX_RAW_IMAGE_BYTES as usize)
        );
    }
    if !store.supports_vision() {
        return Ok(ToolOutput::error(format!(
            "Cannot inspect image `{raw_path}` [{mime}]: the active provider/model ({}) does not support image inputs. Switch to a vision-capable model or use `bash` CLI tools to inspect metadata/text.",
            store.model_label()
        )));
    }
    // Enforce MAX_RAW_IMAGE_BYTES on actual bytes read in case the file grew.
    let remaining_cap = (MAX_RAW_IMAGE_BYTES + 1).saturating_sub(bytes.len() as u64);
    file.take(remaining_cap)
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read image `{raw_path}`"))?;
    if bytes.len() as u64 > MAX_RAW_IMAGE_BYTES {
        bail!(
            "image `{raw_path}` exceeds the {} limit; resize it first with `bash`",
            format_size(MAX_RAW_IMAGE_BYTES as usize)
        );
    }

    let processed = process_image(&bytes, mime)?;
    let mut note = format!("Read image file [{}]", processed.mime_type);
    if !processed.hints.is_empty() {
        note.push('\n');
        note.push_str(&processed.hints.join("\n"));
    }
    Ok(ToolOutput::with_image(
        note,
        ImageAttachment {
            mime_type: processed.mime_type,
            data: processed.data,
        },
    ))
}

fn looks_binary(prefix: &[u8]) -> bool {
    if prefix.is_empty() {
        return false;
    }
    if prefix.contains(&0) {
        return true;
    }
    // Common non-text file signatures.
    if prefix.starts_with(b"%PDF-")
        || prefix.starts_with(b"\x7fELF")
        || prefix.starts_with(b"PK\x03\x04")
        || prefix.starts_with(b"\x1f\x8b")
        || prefix.starts_with(b"OggS")
        || prefix.starts_with(b"fLaC")
        || prefix.starts_with(b"ID3")
    {
        return true;
    }
    // Validate UTF-8 allowing an incomplete multi-byte character right at the
    // end of the sniff buffer.
    match std::str::from_utf8(prefix) {
        Ok(_) => false,
        Err(error) => !(error.error_len().is_none() && prefix.len() - error.valid_up_to() < 4),
    }
}

struct TextStreamState {
    start_line: usize,
    end_line: Option<usize>,
    total_file_lines: usize,
    kept_lines: Vec<String>,
    kept_bytes: usize,
    cur_line: String,
    cur_line_bytes: usize,
    cur_line_dropping: bool,
    cur_line_has_data: bool,
    first_line_exceeds_limit: bool,
    first_line_bytes: usize,
    truncated_by: Option<TruncatedBy>,
    has_more_after_window: bool,
    window_done: bool,
}

impl TextStreamState {
    fn new(start_line: usize, end_line: Option<usize>) -> Self {
        Self {
            start_line,
            end_line,
            total_file_lines: 0,
            kept_lines: Vec::new(),
            kept_bytes: 0,
            cur_line: String::new(),
            cur_line_bytes: 0,
            cur_line_dropping: false,
            cur_line_has_data: false,
            first_line_exceeds_limit: false,
            first_line_bytes: 0,
            truncated_by: None,
            has_more_after_window: false,
            window_done: false,
        }
    }

    fn in_range(&self) -> bool {
        let idx = self.total_file_lines;
        idx >= self.start_line && self.end_line.is_none_or(|end| idx < end)
    }

    fn push_segment(&mut self, seg: &str) {
        if seg.is_empty() {
            return;
        }
        self.cur_line_has_data = true;
        let in_range = self.in_range();
        if self.window_done {
            if self.first_line_exceeds_limit && self.total_file_lines == self.start_line {
                self.first_line_bytes = self.first_line_bytes.saturating_add(seg.len());
            } else {
                self.has_more_after_window = true;
            }
            return;
        }
        if !in_range {
            if self
                .end_line
                .is_some_and(|end| self.total_file_lines >= end)
            {
                self.has_more_after_window = true;
                self.window_done = true;
            }
            return;
        }
        if self.kept_lines.len() >= DEFAULT_MAX_LINES {
            self.truncated_by = Some(TruncatedBy::Lines);
            self.has_more_after_window = true;
            self.window_done = true;
            return;
        }

        self.cur_line_bytes = self.cur_line_bytes.saturating_add(seg.len());
        let sep = usize::from(!self.kept_lines.is_empty());
        if self.cur_line_dropping
            || self
                .kept_bytes
                .saturating_add(sep)
                .saturating_add(self.cur_line_bytes)
                > DEFAULT_MAX_BYTES
        {
            self.cur_line.clear();
            self.cur_line_dropping = true;
            if self.kept_lines.is_empty() {
                self.first_line_exceeds_limit = true;
                self.first_line_bytes = self.cur_line_bytes;
                self.truncated_by = Some(TruncatedBy::Bytes);
            } else {
                self.truncated_by = Some(TruncatedBy::Bytes);
                self.has_more_after_window = true;
            }
            self.window_done = true;
            return;
        }
        self.cur_line.push_str(seg);
    }

    fn finish_line(&mut self, ended_with_newline: bool) {
        if !ended_with_newline && !self.cur_line_has_data {
            return;
        }
        let in_range = self.in_range();
        if !self.window_done {
            if in_range {
                if self.kept_lines.len() >= DEFAULT_MAX_LINES {
                    self.truncated_by = Some(TruncatedBy::Lines);
                    self.has_more_after_window = true;
                    self.window_done = true;
                } else {
                    let sep = usize::from(!self.kept_lines.is_empty());
                    if self
                        .kept_bytes
                        .saturating_add(sep)
                        .saturating_add(self.cur_line.len())
                        > DEFAULT_MAX_BYTES
                    {
                        self.truncated_by = Some(TruncatedBy::Bytes);
                        self.has_more_after_window = true;
                        self.window_done = true;
                    } else {
                        self.kept_bytes += sep + self.cur_line.len();
                        self.kept_lines.push(std::mem::take(&mut self.cur_line));
                    }
                }
            } else if self
                .end_line
                .is_some_and(|end| self.total_file_lines >= end)
            {
                self.has_more_after_window = true;
                self.window_done = true;
            }
        } else if self.total_file_lines > self.start_line {
            self.has_more_after_window = true;
        }

        self.cur_line.clear();
        self.cur_line_bytes = 0;
        self.cur_line_dropping = false;
        self.cur_line_has_data = false;
        self.total_file_lines += 1;
    }

    fn feed_text(&mut self, text: &str) {
        let mut start = 0usize;
        while let Some(rel) = text[start..].find('\n') {
            let nl = start + rel;
            self.push_segment(&text[start..nl]);
            self.finish_line(true);
            start = nl + 1;
        }
        if start < text.len() {
            self.push_segment(&text[start..]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_text(
    store: &Store,
    mut file: File,
    sniff: Vec<u8>,
    resolved: &Path,
    raw_path: &str,
    file_size: u64,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<ToolOutput> {
    let start_line = offset.map(|n| n - 1).unwrap_or(0);
    let start_display = start_line + 1;
    let end_line = limit.map(|l| start_line.saturating_add(l));

    let mut hasher = (file_size <= SEEN_DIGEST_MAX_BYTES).then(Sha256::new);
    let mut state = TextStreamState::new(start_line, end_line);
    let mut pending = Vec::<u8>::new();
    let mut total_bytes: u64 = 0;
    let mut post_window_bytes: u64 = 0;
    let mut scan_stopped_early = false;

    let mut chunk_buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut initial = Some(sniff);

    loop {
        let chunk: &[u8] = if let Some(ref first) = initial {
            first.as_slice()
        } else {
            let n = file
                .read(&mut chunk_buf)
                .with_context(|| format!("failed reading `{raw_path}`"))?;
            if n == 0 {
                break;
            }
            &chunk_buf[..n]
        };

        if !chunk.is_empty() {
            if chunk.contains(&0) {
                bail!(
                    "`{raw_path}` contains NUL bytes and appears to be a binary file. Use `bash` to inspect binary files."
                );
            }
            total_bytes = total_bytes.saturating_add(chunk.len() as u64);
            if total_bytes > SEEN_DIGEST_MAX_BYTES {
                hasher = None;
            }
            if let Some(h) = hasher.as_mut() {
                h.update(chunk);
            }

            let was_done = state.window_done;
            decode_chunk(&mut pending, chunk, raw_path, |text| state.feed_text(text))?;
            if was_done {
                post_window_bytes = post_window_bytes.saturating_add(chunk.len() as u64);
            }

            // Once our output window is full and we know more data exists (or
            // we are measuring an over-limit first line), cap extra scanning so
            // multi-hundred-MB files return promptly without blocking.
            if state.window_done {
                let can_stop = (state.has_more_after_window
                    && (file_size > MAX_POST_WINDOW_SCAN_BYTES
                        || post_window_bytes >= MAX_POST_WINDOW_SCAN_BYTES))
                    || (state.first_line_exceeds_limit
                        && post_window_bytes >= MAX_POST_WINDOW_SCAN_BYTES);
                if can_stop {
                    scan_stopped_early = true;
                    break;
                }
            } else if total_bytes >= MAX_TOTAL_SCAN_BYTES {
                bail!(
                    "`{raw_path}` is too large to scan to line {start_display} ({} scanned); use `bash` (`rg`, `sed`, `tail`) for offsets deep inside large files",
                    format_size(total_bytes as usize)
                );
            }
        }

        if initial.is_some() {
            initial = None;
        }
    }

    if !scan_stopped_early {
        if !pending.is_empty() {
            bail!(
                "`{raw_path}` is not valid UTF-8 text. Use `bash` with an appropriate CLI tool to inspect it."
            );
        }
        state.finish_line(false);

        if let Some(h) = hasher
            && total_bytes == file_size
        {
            store.remember_digest_for_path(resolved, format!("{:x}", h.finalize()));
        }
    }

    if total_bytes == 0 {
        if start_line > 0 {
            bail!("Offset {start_display} is beyond end of file (0 lines total)");
        }
        return Ok(ToolOutput::text("(empty file)"));
    }

    if !scan_stopped_early && start_line >= state.total_file_lines {
        bail!(
            "Offset {start_display} is beyond end of file ({} lines total)",
            state.total_file_lines
        );
    }

    let content = state.kept_lines.join("\n");
    let output_lines = state.kept_lines.len();
    let total_label = if scan_stopped_early {
        format!(
            "file is {}",
            format_size(usize::try_from(file_size.max(total_bytes)).unwrap_or(usize::MAX))
        )
    } else {
        format!("of {}", state.total_file_lines)
    };

    let output = if state.first_line_exceeds_limit {
        let size_note = if scan_stopped_early {
            format!(">{}", format_size(state.first_line_bytes))
        } else {
            format_size(state.first_line_bytes)
        };
        format!(
            "[Line {start_display} is {size_note}, exceeds {} limit. Use bash: sed -n '{start_display}p' '{}' | head -c {}]",
            format_size(DEFAULT_MAX_BYTES),
            raw_path.replace('\'', "'\\''"),
            DEFAULT_MAX_BYTES
        )
    } else if let Some(by) = state.truncated_by {
        let end_display = start_display + output_lines.saturating_sub(1);
        let next_offset = end_display + 1;
        let note = match (by, scan_stopped_early) {
            (TruncatedBy::Lines, false) => format!(
                "\n\n[Showing lines {start_display}-{end_display} of {}. Use offset={next_offset} to continue.]",
                state.total_file_lines
            ),
            (TruncatedBy::Lines, true) => format!(
                "\n\n[Showing lines {start_display}-{end_display} ({total_label}). Use offset={next_offset} to continue.]"
            ),
            (TruncatedBy::Bytes, false) => format!(
                "\n\n[Showing lines {start_display}-{end_display} of {} ({} limit). Use offset={next_offset} to continue.]",
                state.total_file_lines,
                format_size(DEFAULT_MAX_BYTES)
            ),
            (TruncatedBy::Bytes, true) => format!(
                "\n\n[Showing lines {start_display}-{end_display} ({total_label}, {} limit). Use offset={next_offset} to continue.]",
                format_size(DEFAULT_MAX_BYTES)
            ),
        };
        format!("{content}{note}")
    } else if state.has_more_after_window {
        let end_display = start_display + output_lines.saturating_sub(1);
        let next_offset = end_display + 1;
        if scan_stopped_early {
            format!(
                "{content}\n\n[Showing lines {start_display}-{end_display} ({total_label}). Use offset={next_offset} to continue.]"
            )
        } else {
            let remaining = state.total_file_lines.saturating_sub(end_display);
            format!(
                "{content}\n\n[{remaining} more lines in file. Use offset={next_offset} to continue.]"
            )
        }
    } else {
        content
    };

    Ok(ToolOutput::text(output))
}

fn decode_chunk(
    pending: &mut Vec<u8>,
    chunk: &[u8],
    raw_path: &str,
    mut on_text: impl FnMut(&str),
) -> Result<()> {
    let invalid = || {
        anyhow::anyhow!(
            "`{raw_path}` is not valid UTF-8 text. Use `bash` with an appropriate CLI tool to inspect it."
        )
    };
    if pending.is_empty() {
        match std::str::from_utf8(chunk) {
            Ok(text) => on_text(text),
            Err(error) => {
                if error.error_len().is_some() {
                    return Err(invalid());
                }
                let valid = error.valid_up_to();
                if valid > 0 {
                    on_text(std::str::from_utf8(&chunk[..valid]).map_err(|_| invalid())?);
                }
                pending.extend_from_slice(&chunk[valid..]);
            }
        }
        return Ok(());
    }

    pending.extend_from_slice(chunk);
    let combined = std::mem::take(pending);
    match std::str::from_utf8(&combined) {
        Ok(text) => on_text(text),
        Err(error) => {
            if error.error_len().is_some() {
                return Err(invalid());
            }
            let valid = error.valid_up_to();
            if valid > 0 {
                on_text(std::str::from_utf8(&combined[..valid]).map_err(|_| invalid())?);
            }
            pending.extend_from_slice(&combined[valid..]);
        }
    }
    Ok(())
}

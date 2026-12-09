//! Shared output truncation and line-splitting utilities for `bash`, `read`, and `edit`.
//!
//! Two independent bounds (lines and bytes), whichever is hit first wins.
//! `truncate_tail` is used for `bash` (end of command output where errors and
//! final results appear); `read` enforces the same head bounds directly while
//! streaming fixed-size chunks.

pub const DEFAULT_MAX_LINES: usize = 2000;
/// 32 KiB per tool output keeps a single result comfortably inside Nico's turn
/// budget on resource-constrained VPS hosts.
pub const DEFAULT_MAX_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TruncatedBy {
    Lines,
    Bytes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TruncationResult {
    pub content: String,
    pub truncated: bool,
    pub truncated_by: Option<TruncatedBy>,
    pub total_lines: usize,
    pub total_bytes: usize,
    pub output_lines: usize,
    pub output_bytes: usize,
    pub last_line_partial: bool,
    pub max_lines: usize,
    pub max_bytes: usize,
}

pub fn format_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes}B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1}KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub(crate) fn split_lines(content: &str) -> Vec<&str> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = content.split('\n').collect();
    if content.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn is_blank_line(line: &str) -> bool {
    line.trim().is_empty()
}

/// Truncates `text` to at most `max_bytes` from the end, respecting UTF-8 char
/// boundaries.
pub fn truncate_utf8_from_end(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Truncates `content` from the tail (keeps the last complete lines within
/// `max_lines` and `max_bytes`). If the final non-blank line alone exceeds
/// `max_bytes`, returns its UTF-8-safe tail with `last_line_partial = true`.
pub fn truncate_tail(content: &str, max_lines: usize, max_bytes: usize) -> TruncationResult {
    let total_bytes = content.len();
    let lines = split_lines(content);
    let total_lines = lines.len();

    if total_lines <= max_lines && total_bytes <= max_bytes {
        return TruncationResult {
            content: content.to_owned(),
            truncated: false,
            truncated_by: None,
            total_lines,
            total_bytes,
            output_lines: total_lines,
            output_bytes: total_bytes,
            last_line_partial: false,
            max_lines,
            max_bytes,
        };
    }

    let mut kept: Vec<&str> = Vec::new();
    let mut kept_bytes = 0usize;
    let mut truncated_by = TruncatedBy::Lines;
    let mut last_line_partial = false;

    for line in lines.iter().rev() {
        if kept.len() >= max_lines {
            break;
        }
        let sep = usize::from(!kept.is_empty());
        let line_bytes = line.len() + sep;
        if kept_bytes + line_bytes > max_bytes {
            truncated_by = TruncatedBy::Bytes;
            let remaining = max_bytes.saturating_sub(kept_bytes + sep);
            if (kept.is_empty() || (!is_blank_line(line) && kept.iter().all(|l| is_blank_line(l))))
                && remaining > 0
            {
                let partial = truncate_utf8_from_end(line, remaining);
                kept.push(partial);
                kept_bytes += partial.len() + sep;
                last_line_partial = true;
            }
            break;
        }
        kept.push(line);
        kept_bytes += line_bytes;
    }

    kept.reverse();
    if kept.len() >= max_lines && kept_bytes <= max_bytes {
        truncated_by = TruncatedBy::Lines;
    }

    let out = kept.join("\n");
    let output_bytes = out.len();
    TruncationResult {
        content: out,
        truncated: true,
        truncated_by: Some(truncated_by),
        total_lines,
        total_bytes,
        output_lines: kept.len(),
        output_bytes,
        last_line_partial,
        max_lines,
        max_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_end_and_handles_multibyte_partial_line() {
        let text = "a\nb\nc\nd\n";
        let by_lines = truncate_tail(text, 2, 1024);
        assert!(by_lines.truncated);
        assert_eq!(by_lines.content, "c\nd");

        let single = "你好世界测试字符串";
        let partial = truncate_tail(single, 10, 7);
        assert!(partial.truncated);
        assert!(partial.last_line_partial);
        assert!(partial.output_bytes <= 7);
        assert!(single.ends_with(&partial.content));
    }
}

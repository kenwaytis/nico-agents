//! Nico's character art.
//!
//! The art is original, authored as Braille dot paths in
//! `scripts/brand/gen_art.py` and compiled into the binary as static text
//! (`assets/brand/*.txt` plus an `.accent` file that marks the cells which are
//! painted in the brand colour: the eyes and the hair clip). Nothing here
//! draws at runtime, and no image processing crate is involved.
//!
//! Three forms exist: a full portrait for the welcome screen, a compact
//! portrait with one variant per mood, and a plain ASCII fallback for narrow
//! terminals, non-UTF-8 locales and `NICO_ART=ascii`.
//!
//! Which moods are reachable today: `Awake` (chat, idle status), `Thinking`
//! (`nico dream`), `Dreaming` (status while a run holds the lock), `Sleeping`
//! (configured but not running, and after `uninstall`), `Ready` (setup
//! complete). `Oops` exists for error screens but is never printed
//! automatically: error and security messages stay plain.

use crate::ux::{Accent, Ui};
use std::{env, sync::OnceLock};

/// The character's state. Moods only ever reflect something the runtime knows:
/// a finished setup, a running Dreaming session, an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Awake,
    Thinking,
    Dreaming,
    Sleeping,
    Ready,
    Oops,
}

impl Mood {
    fn compact(self) -> &'static str {
        match self {
            Self::Awake => include_str!("../assets/brand/nico-compact.txt"),
            Self::Thinking => include_str!("../assets/brand/nico-compact-thinking.txt"),
            Self::Dreaming => include_str!("../assets/brand/nico-compact-dreaming.txt"),
            Self::Sleeping => include_str!("../assets/brand/nico-compact-sleeping.txt"),
            Self::Ready => include_str!("../assets/brand/nico-compact-ready.txt"),
            Self::Oops => include_str!("../assets/brand/nico-compact-oops.txt"),
        }
    }

    fn compact_accent(self) -> &'static str {
        match self {
            Self::Awake => include_str!("../assets/brand/nico-compact.accent"),
            Self::Thinking => include_str!("../assets/brand/nico-compact-thinking.accent"),
            Self::Dreaming => include_str!("../assets/brand/nico-compact-dreaming.accent"),
            Self::Sleeping => include_str!("../assets/brand/nico-compact-sleeping.accent"),
            Self::Ready => include_str!("../assets/brand/nico-compact-ready.accent"),
            Self::Oops => include_str!("../assets/brand/nico-compact-oops.accent"),
        }
    }
}

const FULL: &str = include_str!("../assets/brand/nico-full.txt");
const FULL_ACCENT: &str = include_str!("../assets/brand/nico-full.accent");
const ASCII: &str = include_str!("../assets/brand/nico-ascii.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Full,
    Compact,
    Ascii,
    None,
}

/// Columns a form needs; the caller adds its own left margin.
fn width_of(size: Size) -> usize {
    match size {
        Size::Full => 33,
        Size::Compact => 20,
        Size::Ascii => 16,
        Size::None => 0,
    }
}

/// Chooses the largest form that fits the terminal, honouring `NICO_ART`.
pub fn choose(ui: &Ui, allow_full: bool) -> Size {
    match env::var("NICO_ART").ok().as_deref() {
        Some("full") => return Size::Full,
        Some("compact") => return Size::Compact,
        Some("ascii") => return Size::Ascii,
        Some("none") | Some("off") | Some("no") => return Size::None,
        _ => {}
    }
    if !ui.interactive {
        return Size::None;
    }
    let budget = ui.width.saturating_sub(2);
    if !ui.unicode {
        return if budget >= width_of(Size::Ascii) {
            Size::Ascii
        } else {
            Size::None
        };
    }
    if allow_full && budget >= width_of(Size::Full) {
        Size::Full
    } else if budget >= width_of(Size::Compact) {
        Size::Compact
    } else if budget >= width_of(Size::Ascii) {
        Size::Ascii
    } else {
        Size::None
    }
}

/// Accent spans of one art file: `row start_col end_col`, zero based, inclusive.
type Spans = &'static [(usize, usize, usize)];
type SpanCache = std::sync::Mutex<std::collections::HashMap<&'static str, Spans>>;

fn accents(text: &'static str) -> Spans {
    static CACHE: OnceLock<SpanCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Some(found) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(text) {
        return found;
    }
    let mut spans = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(row), Some(start), Some(end)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(row), Ok(start), Ok(end)) = (
            row.parse::<usize>(),
            start.parse::<usize>(),
            end.parse::<usize>(),
        ) {
            spans.push((row, start, end));
        }
    }
    let leaked: Spans = Box::leak(spans.into_boxed_slice());
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(text, leaked);
    leaked
}

/// Paints one line: body in the dim ink colour, accent cells in brand purple.
fn paint_line(ui: &Ui, line: &str, spans: &[(usize, usize)]) -> String {
    let mut out = String::with_capacity(line.len() + 16);
    let mut accent = false;
    for (index, ch) in line.chars().enumerate() {
        let in_accent = spans
            .iter()
            .any(|(start, end)| (*start..=*end).contains(&index));
        if in_accent != accent {
            accent = in_accent;
            out.push_str("\x1b[0m");
            if accent {
                out.push_str(&crate::ux::paint_open(ui.depth, Accent::Purple));
            } else {
                out.push_str(&crate::ux::paint_open(ui.depth, Accent::Dim));
            }
        }
        out.push(ch);
    }
    if ui.color() {
        out.push_str("\x1b[0m");
    }
    out
}

/// The art lines, indented and coloured for `ui`.
///
/// `None` means "print no art at all": a piped stdout, a terminal too narrow
/// for even the ASCII form, or `NICO_ART=none`.
pub fn render(ui: &Ui, mood: Mood, allow_full: bool) -> Option<Vec<String>> {
    let size = choose(ui, allow_full);
    if size == Size::None {
        return None;
    }
    let (text, accent_text) = match size {
        Size::Full => (FULL, FULL_ACCENT),
        Size::Compact => (mood.compact(), mood.compact_accent()),
        Size::Ascii => (ASCII, ""),
        Size::None => return None,
    };
    let spans = accents(accent_text);
    let margin = "  ";
    let mut lines = Vec::new();
    for (row, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row_spans: Vec<(usize, usize)> = spans
            .iter()
            .filter(|(span_row, _, _)| *span_row == row)
            .map(|(_, start, end)| (*start, *end))
            .collect();
        if size == Size::Ascii || !ui.color() {
            lines.push(format!("{margin}{line}"));
        } else {
            lines.push(format!("{margin}{}", paint_line(ui, line, &row_spans)));
        }
    }
    Some(lines)
}

/// Prints the art for `mood` through the shared output helper; returns whether
/// anything was printed (false when the terminal cannot show it).
pub fn print(ui: &Ui, mood: Mood, allow_full: bool) -> bool {
    match render(ui, mood, allow_full) {
        Some(lines) => {
            for line in lines {
                crate::ux::line(line);
            }
            true
        }
        None => false,
    }
}

/// The compact portrait used for status and one-line summaries, as plain text
/// (no escapes), sized to `width`.
pub fn compact_plain(mood: Mood) -> Vec<&'static str> {
    mood.compact()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ux::Depth;

    fn ui(width: usize, color: bool) -> Ui {
        Ui {
            depth: if color { Depth::TrueColor } else { Depth::None },
            width,
            unicode: true,
            interactive: true,
        }
    }

    fn piped(width: usize) -> Ui {
        Ui {
            depth: Depth::None,
            width,
            unicode: false,
            interactive: false,
        }
    }

    #[test]
    fn every_form_is_a_sane_size() {
        for mood in [
            Mood::Awake,
            Mood::Thinking,
            Mood::Dreaming,
            Mood::Sleeping,
            Mood::Ready,
            Mood::Oops,
        ] {
            let lines = compact_plain(mood);
            assert_eq!(lines.len(), 11, "{mood:?} must be 11 rows");
            for line in lines {
                assert!(
                    line.chars().count() <= 24,
                    "{mood:?} line too wide: {} cols",
                    line.chars().count()
                );
            }
        }
        let full: Vec<_> = FULL.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(full.len(), 19);
        assert!(full.iter().all(|line| line.chars().count() <= 40));
    }

    #[test]
    fn accent_spans_point_inside_the_art() {
        for (text, accent_text) in [
            (FULL, FULL_ACCENT),
            (Mood::Awake.compact(), Mood::Awake.compact_accent()),
            (Mood::Dreaming.compact(), Mood::Dreaming.compact_accent()),
        ] {
            let rows: Vec<_> = text.lines().collect();
            for &(row, start, end) in accents(accent_text) {
                assert!(row < rows.len(), "accent row {row} out of range");
                assert!(start <= end);
                assert!(
                    end < rows[row].chars().count(),
                    "accent span {row}:{start}-{end} outside {} cols",
                    rows[row].chars().count()
                );
            }
        }
    }

    #[test]
    fn the_same_form_is_chosen_for_a_wide_terminal() {
        assert_eq!(choose(&ui(100, true), true), Size::Full);
        assert_eq!(choose(&ui(36, true), true), Size::Full);
        assert_eq!(choose(&ui(30, true), true), Size::Compact);
        assert_eq!(choose(&ui(22, true), true), Size::Compact);
        assert_eq!(choose(&ui(17, true), true), Size::None);
        assert_eq!(choose(&ui(18, true), true), Size::Ascii);
        assert_eq!(choose(&ui(12, true), true), Size::None);
        assert_eq!(choose(&ui(100, true), false), Size::Compact);
        assert_eq!(choose(&piped(100), true), Size::None, "pipes get no art");
        let mut ascii = ui(80, true);
        ascii.unicode = false;
        assert_eq!(choose(&ascii, true), Size::Ascii);
        ascii.width = 17;
        assert_eq!(choose(&ascii, true), Size::None);
    }

    #[test]
    fn rendered_art_carries_colour_only_when_asked() {
        let plain = render(&ui(100, false), Mood::Awake, true).unwrap();
        assert_eq!(plain.len(), 19);
        assert!(plain.iter().all(|line| !line.contains('\x1b')));

        let colored = render(&ui(100, true), Mood::Awake, true).unwrap();
        assert!(
            colored
                .iter()
                .any(|line| line.contains("\x1b[38;2;196;181;253m"))
        );
        // The escape sequences do not change the visible width.
        let visible = colored[0]
            .chars()
            .filter(|c| *c != '\x1b')
            .collect::<String>();
        assert!(visible.contains('⠀'));
    }

    #[test]
    fn compact_art_matches_the_requested_mood() {
        assert_ne!(
            Mood::Dreaming.compact(),
            Mood::Awake.compact(),
            "closed eyes must differ from open eyes"
        );
        assert_eq!(ASCII.lines().count(), 5);
    }
}

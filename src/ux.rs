//! Terminal presentation: colour, symbols, layout and the spinner.
//!
//! Every ANSI escape sequence in Nico lives here. Callers ask for a style and
//! get either an escape sequence or the plain text, so `NO_COLOR`, a non-TTY
//! stdout and a dumb terminal all degrade to the same clean output, and log
//! lines never carry decoration.

use std::{
    env,
    io::{IsTerminal, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// Brand colours (Catppuccin-like: soft, low contrast, readable on light and
/// dark backgrounds).
pub const NICO_PURPLE: (u8, u8, u8) = (196, 181, 253);
pub const SOFT_PINK: (u8, u8, u8) = (245, 194, 231);
pub const SUCCESS: (u8, u8, u8) = (166, 227, 161);
pub const WARNING: (u8, u8, u8) = (249, 226, 175);
pub const ERROR: (u8, u8, u8) = (243, 139, 168);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    None,
    Ansi16,
    Ansi256,
    TrueColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Purple,
    Pink,
    Green,
    Yellow,
    Red,
    Dim,
    Bold,
}

impl Accent {
    fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Purple => NICO_PURPLE,
            Self::Pink => SOFT_PINK,
            Self::Green => SUCCESS,
            Self::Yellow => WARNING,
            Self::Red => ERROR,
            Self::Dim => (150, 150, 165),
            Self::Bold => (235, 232, 245),
        }
    }

    /// 256-colour approximation, used when the terminal advertises 256 colours only.
    fn ansi256(self) -> u8 {
        match self {
            Self::Purple => 183,
            Self::Pink => 218,
            Self::Green => 157,
            Self::Yellow => 229,
            Self::Red => 217,
            Self::Dim => 246,
            Self::Bold => 255,
        }
    }

    /// 16-colour fallback: the closest widely supported colour.
    fn ansi16(self) -> &'static str {
        match self {
            Self::Purple | Self::Pink => "95",
            Self::Green => "92",
            Self::Yellow => "93",
            Self::Red => "91",
            Self::Dim => "90",
            Self::Bold => "1",
        }
    }
}

/// What the terminal can display, ignoring the output destination.
fn capability() -> Depth {
    if env::var("TERM").is_ok_and(|t| t == "dumb") {
        return Depth::None;
    }
    if env::var("COLORTERM").is_ok_and(|v| v.contains("truecolor") || v.contains("24bit")) {
        return Depth::TrueColor;
    }
    match env::var("TERM") {
        Ok(term)
            if term.contains("256color")
                || term.contains("kitty")
                || term.contains("alacritty") =>
        {
            Depth::Ansi256
        }
        Ok(_) => Depth::Ansi16,
        Err(_) => Depth::Ansi16,
    }
}

/// Resolves the colour depth from `NICO_COLOR`/`NO_COLOR`, the terminal type and
/// whether stdout is a terminal.
pub fn detect_depth(stdout_tty: bool) -> Depth {
    match env::var("NICO_COLOR").ok().as_deref() {
        Some("always") | Some("1") | Some("true") => return capability(),
        Some("never") | Some("0") | Some("false") => return Depth::None,
        _ => {}
    }
    if !stdout_tty {
        return Depth::None;
    }
    if env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return Depth::None;
    }
    capability()
}

fn open(depth: Depth, accent: Accent) -> String {
    let (r, g, b) = accent.rgb();
    match (depth, accent) {
        (Depth::None, _) => String::new(),
        (Depth::TrueColor, Accent::Bold) => "\x1b[1m".to_owned(),
        (Depth::TrueColor, Accent::Dim) => "\x1b[2m\x1b[38;2;150;150;165m".to_owned(),
        (Depth::TrueColor, _) => format!("\x1b[38;2;{r};{g};{b}m"),
        (Depth::Ansi256, Accent::Bold) => "\x1b[1m".to_owned(),
        (Depth::Ansi256, Accent::Dim) => "\x1b[2m\x1b[38;5;246m".to_owned(),
        (Depth::Ansi256, _) => format!("\x1b[38;5;{}m", accent.ansi256()),
        (Depth::Ansi16, Accent::Bold) => "\x1b[1m".to_owned(),
        (Depth::Ansi16, _) => format!("\x1b[{}m", accent.ansi16()),
    }
}

/// The escape sequence that starts a painted span, for callers that build
/// coloured output a character at a time (the character art).
pub fn paint_open(depth: Depth, accent: Accent) -> String {
    open(depth, accent)
}

/// Paints `text` with `accent` at the given colour depth.
pub fn paint(depth: Depth, accent: Accent, text: &str) -> String {
    if depth == Depth::None {
        return text.to_owned();
    }
    format!("{}{text}\x1b[0m", open(depth, accent))
}

/// Width the operator's terminal reports, with a conservative fallback.
pub fn terminal_width() -> usize {
    for name in ["NICO_WIDTH", "COLUMNS"] {
        if let Ok(value) = env::var(name)
            && let Ok(width) = value.trim().parse::<usize>()
            && width >= 20
        {
            return width;
        }
    }
    tty_width().unwrap_or(80)
}

#[cfg(unix)]
fn tty_width() -> Option<usize> {
    // `tput` is part of ncurses and present on essentially every Unix; reading
    // the size this way avoids a terminal-control dependency for one number.
    let output = std::process::Command::new("tput")
        .arg("cols")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let width = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .ok()?;
    (width >= 20).then_some(width)
}

#[cfg(not(unix))]
fn tty_width() -> Option<usize> {
    None
}

/// Whether the locale is expected to render Unicode box and art glyphs.
#[cfg(unix)]
pub fn unicode_ok() -> bool {
    if env::var("NICO_ASCII").is_ok_and(|v| !v.is_empty() && v != "0") {
        return false;
    }
    match env::var("LC_ALL")
        .or_else(|_| env::var("LC_CTYPE"))
        .or_else(|_| env::var("LANG"))
    {
        Ok(value) => {
            let value = value.to_ascii_lowercase();
            value.contains("utf-8") || value.contains("utf8")
        }
        // No locale information at all: most terminals handle UTF-8 today.
        Err(_) => true,
    }
}

#[cfg(not(unix))]
pub fn unicode_ok() -> bool {
    true
}

/// Terminal columns taken by `text`: East Asian wide and fullwidth characters
/// count 2, combining marks and zero-width characters 0, the rest 1. Byte
/// length and `chars().count()` are both wrong for CJK text. ANSI sequences
/// must be stripped (or not yet applied) by the caller.
pub fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Pads `text` on the right with ASCII spaces to reach at least `column` display columns.
pub fn pad_right(text: &str, column: usize) -> String {
    let pad = column.saturating_sub(display_width(text));
    format!("{text}{}", " ".repeat(pad))
}

fn char_width(c: char) -> usize {
    let cp = c as u32;
    if c.is_control() {
        return 0;
    }
    match cp {
        0x0300..=0x036F | 0x200B..=0x200F | 0x2060 | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xFEFF => {
            0
        }
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF01..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The user-facing output channel: colour, width and decoration policy.
#[derive(Clone, Debug)]
pub struct Ui {
    pub depth: Depth,
    pub width: usize,
    pub unicode: bool,
    /// True when stdout is a terminal and decoration is appropriate.
    pub interactive: bool,
}

impl Ui {
    pub fn detect() -> Self {
        let stdout_tty = std::io::stdout().is_terminal();
        Self {
            depth: detect_depth(stdout_tty),
            width: terminal_width(),
            unicode: unicode_ok(),
            interactive: stdout_tty,
        }
    }

    /// A plain UI for machine-readable output and logs.
    pub fn plain() -> Self {
        Self {
            depth: Depth::None,
            width: 80,
            unicode: false,
            interactive: false,
        }
    }

    /// Applies a colour policy forced by the command line.
    pub fn with_depth(mut self, depth: Depth) -> Self {
        self.depth = depth;
        self
    }

    pub fn color(&self) -> bool {
        self.depth != Depth::None
    }

    pub fn accent(&self, accent: Accent, text: &str) -> String {
        paint(self.depth, accent, text)
    }

    /// The main brand colour, used for titles and the character art.
    pub fn brand(&self, text: &str) -> String {
        self.accent(Accent::Purple, text)
    }

    pub fn dim(&self, text: &str) -> String {
        self.accent(Accent::Dim, text)
    }

    pub fn bold(&self, text: &str) -> String {
        self.accent(Accent::Bold, text)
    }

    pub fn ok(&self, text: &str) -> String {
        format!(
            "{} {text}",
            self.accent(Accent::Green, self.symbol("check"))
        )
    }

    pub fn warn(&self, text: &str) -> String {
        format!(
            "{} {text}",
            self.accent(Accent::Yellow, self.symbol("warn"))
        )
    }

    pub fn fail(&self, text: &str) -> String {
        format!("{} {text}", self.accent(Accent::Red, self.symbol("cross")))
    }

    pub fn arrow(&self) -> String {
        self.accent(Accent::Pink, self.symbol("arrow"))
    }

    /// A status glyph that falls back to ASCII when Unicode is unavailable.
    pub fn symbol(&self, name: &str) -> &'static str {
        if self.unicode {
            match name {
                "check" => "✓",
                "cross" => "✗",
                "warn" => "!",
                "arrow" => "→",
                "bullet" => "·",
                "prompt" => "❯",
                "heart" => "♥",
                _ => "·",
            }
        } else {
            match name {
                "check" => "ok",
                "cross" => "x",
                "warn" => "!",
                "arrow" => "->",
                "bullet" => "-",
                "prompt" => ">",
                _ => "-",
            }
        }
    }

    /// A section title, in the brand colour and upper case.
    pub fn title(&self, text: &str) -> String {
        let upper = text.to_uppercase();
        self.bold(&self.brand(&upper))
    }

    /// One `label   value` row, aligned to `column`.
    pub fn row(&self, label: &str, value: &str, column: usize) -> String {
        let pad = column.saturating_sub(display_width(label));
        format!("  {}{}  {value}", self.dim(label), " ".repeat(pad))
    }

    /// A horizontal rule that never exceeds the terminal width.
    pub fn rule(&self) -> String {
        let width = self.width.clamp(8, 64);
        let ch = if self.unicode { "─" } else { "-" };
        self.dim(&ch.repeat(width))
    }
}

/// Writes one line to stdout, ignoring a closed pipe (`nico status | head`).
pub fn line(text: impl std::fmt::Display) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}");
}

/// Writes one line to stderr.
pub fn error(text: impl std::fmt::Display) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{text}");
}

/// A single-line progress indicator for long network operations.
///
/// It only animates when stdout is a terminal and colour is enabled; in every
/// other case it is a no-op, so logs and piped output never see a carriage
/// return or an animation.
pub struct Spinner {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    active: bool,
}

impl Spinner {
    pub fn start(ui: &Ui, message: &str) -> Self {
        let active = ui.interactive && ui.color();
        if !active {
            return Self {
                stop: Arc::new(AtomicBool::new(false)),
                handle: None,
                active: false,
            };
        }
        let frames: &[&str] = if ui.unicode {
            &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"]
        } else {
            &["|", "/", "-", "\\"]
        };
        let message = message.to_owned();
        let accent = open(ui.depth, Accent::Purple);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = thread::spawn(move || {
            let mut index = 0usize;
            while !flag.load(Ordering::Relaxed) {
                let mut err = std::io::stderr().lock();
                let _ = write!(
                    err,
                    "\r\x1b[K{accent}{}\x1b[0m {message}",
                    frames[index % frames.len()]
                );
                let _ = err.flush();
                index += 1;
                thread::sleep(Duration::from_millis(90));
            }
        });
        Self {
            stop,
            handle: Some(handle),
            active: true,
        }
    }

    /// Stops the animation and clears its line, so the caller can print the result.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "\r\x1b[K");
        let _ = err.flush();
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    /// The environment is process-global; tests that change it take this lock.
    fn env_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn clear() {
        for name in [
            "NICO_COLOR",
            "COLORTERM",
            "TERM",
            "NO_COLOR",
            "NICO_WIDTH",
            "COLUMNS",
        ] {
            unsafe { env::remove_var(name) };
        }
    }

    #[test]
    fn colour_depth_is_resolved_from_the_environment() {
        let _guard = env_lock();
        clear();
        unsafe { env::set_var("NICO_COLOR", "always") };
        unsafe { env::set_var("COLORTERM", "truecolor") };
        assert_eq!(detect_depth(false), Depth::TrueColor);
        unsafe { env::remove_var("COLORTERM") };
        unsafe { env::set_var("TERM", "xterm-256color") };
        assert_eq!(detect_depth(false), Depth::Ansi256);
        unsafe { env::set_var("TERM", "xterm") };
        assert_eq!(detect_depth(false), Depth::Ansi16);
        unsafe { env::set_var("NICO_COLOR", "never") };
        assert_eq!(detect_depth(true), Depth::None);
        unsafe { env::remove_var("NICO_COLOR") };
        assert_eq!(detect_depth(false), Depth::None, "a pipe never gets colour");
        unsafe { env::set_var("NO_COLOR", "1") };
        assert_eq!(detect_depth(true), Depth::None, "NO_COLOR wins");
        clear();
    }

    #[test]
    fn paint_is_a_no_op_without_colour() {
        assert_eq!(paint(Depth::None, Accent::Purple, "nico"), "nico");
        assert_eq!(
            paint(Depth::TrueColor, Accent::Purple, "nico"),
            "\x1b[38;2;196;181;253mnico\x1b[0m"
        );
        assert!(paint(Depth::Ansi256, Accent::Purple, "n").contains("38;5;183"));
        assert_eq!(
            paint(Depth::Ansi16, Accent::Purple, "n"),
            "\x1b[95mn\x1b[0m"
        );
    }

    #[test]
    fn plain_ui_has_no_escapes_and_ascii_symbols() {
        let ui = Ui::plain();
        assert_eq!(ui.brand("x"), "x");
        assert_eq!(ui.symbol("check"), "ok");
        assert!(ui.ok("done").starts_with("ok done"));
        assert!(!ui.interactive);
    }

    #[test]
    fn rows_align() {
        let ui = Ui::plain();
        assert_eq!(ui.row("Service", "Running", 12), "  Service       Running");
    }

    #[test]
    fn cjk_text_is_two_columns_per_character() {
        assert_eq!(display_width("Nico"), 4);
        assert_eq!(display_width("服务"), 4);
        assert_eq!(display_width("サービス"), 8);
        assert_eq!(display_width("繁體中文 ok"), 11);
        assert_eq!(display_width("，"), 2);
        assert_eq!(display_width("·"), 1);
    }

    #[test]
    fn rows_align_by_display_width() {
        let ui = Ui::plain();
        let wide = ui.row("服务", "x", 8);
        let narrow = ui.row("Service", "x", 8);
        assert_eq!(display_width(&wide), display_width(&narrow));
    }

    #[test]
    fn width_is_bounded_from_the_environment() {
        let _guard = env_lock();
        clear();
        unsafe { env::set_var("NICO_WIDTH", "132") };
        assert_eq!(terminal_width(), 132);
        unsafe { env::set_var("NICO_WIDTH", "3") };
        unsafe { env::set_var("COLUMNS", "100") };
        assert_eq!(terminal_width(), 100);
        clear();
    }
}

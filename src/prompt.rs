//! Interactive terminal input.
//!
//! Deliberately line-based: a numbered menu the operator answers by typing a
//! number, a word or Enter. It needs no raw mode, no alternate screen and no
//! platform-specific terminal handling, which keeps it usable over SSH, inside
//! `screen`/`tmux`, in a container and in a pipe-fed test. When there is no
//! terminal the prompt returns an error instead of waiting, so an unattended
//! run can never hang.

use crate::ux::{Accent, Ui};
use anyhow::{Context, Result, bail};
use std::io::{self, IsTerminal, Write};

/// One selectable line in a menu.
#[derive(Clone, Copy, Debug)]
pub struct Choice<'a> {
    pub label: &'a str,
    pub hint: Option<&'a str>,
}

impl<'a> Choice<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { label, hint: None }
    }
    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
    }
}

/// A terminal that may or may not be interactive.
#[derive(Clone, Debug)]
pub struct Terminal {
    ui: Ui,
    interactive: bool,
}

/// What a failed answer means: the operator typed something unusable, or the
/// input ended (a pipe, Ctrl-D, a broken SSH session).
enum ReadFailure {
    Invalid(String),
    Closed,
}

impl Terminal {
    pub fn detect(ui: Ui) -> Self {
        let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
        Self { ui, interactive }
    }

    /// A terminal that is explicitly not interactive (tests, `--no-input`).
    pub fn inert(ui: Ui) -> Self {
        Self {
            ui,
            interactive: false,
        }
    }

    pub fn is_interactive(&self) -> bool {
        self.interactive
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    /// Fails with a message that names the non-interactive alternative.
    pub fn require(&self, what: &str) -> Result<()> {
        if self.interactive {
            return Ok(());
        }
        bail!(
            "{what} needs an interactive terminal, and stdin/stdout are not a terminal.\n\
             Run it from a terminal, or use the non-interactive flags (`nico --help`)."
        )
    }

    /// A blank line, only when the output is decorated.
    pub fn blank(&self) {
        if self.ui.interactive {
            crate::ux::line("");
        }
    }

    /// Writes a line through the shared UI helpers.
    pub fn say(&self, text: impl std::fmt::Display) {
        crate::ux::line(text);
    }

    /// Asks the operator to choose one of `choices`.
    pub fn select(&self, question: &str, choices: &[Choice<'_>], default: usize) -> Result<usize> {
        self.require("this question")?;
        if choices.is_empty() {
            bail!("no choices to offer");
        }
        if default >= choices.len() {
            bail!("invalid default choice");
        }
        self.say("");
        self.say(format!(
            "{} {}",
            self.ui.accent(Accent::Pink, self.ui.symbol("prompt")),
            self.ui.bold(question)
        ));
        self.say("");
        for (index, choice) in choices.iter().enumerate() {
            let marker = if index == default {
                self.ui.dim("(default)")
            } else {
                String::new()
            };
            let hint = choice
                .hint
                .map(|hint| format!(" {}", self.ui.dim(&format!("— {hint}"))))
                .unwrap_or_default();
            self.say(format!(
                "  {}. {}{hint} {marker}",
                self.ui.brand(&(index + 1).to_string()),
                self.ui.bold(choice.label)
            ));
        }
        let labels: Vec<&str> = choices.iter().map(|choice| choice.label).collect();
        loop {
            let prompt = format!(
                "  {} {} ",
                self.ui.dim(&format!("1-{}", choices.len())),
                self.ui.dim(&format!("[{}]", default + 1))
            );
            let answer = match self.read(&prompt) {
                Ok(answer) => answer,
                Err(ReadFailure::Closed) => bail!("input ended before an answer was given"),
                Err(ReadFailure::Invalid(message)) => {
                    self.say(format!("  {}", self.ui.fail(&message)));
                    continue;
                }
            };
            match parse_choice(&answer, &labels, default) {
                Ok(index) => {
                    self.say(format!(
                        "  {} {}",
                        self.ui.accent(Accent::Green, self.ui.symbol("check")),
                        self.ui.bold(choices[index].label)
                    ));
                    return Ok(index);
                }
                Err(message) => self.say(format!("  {}", self.ui.fail(&message))),
            }
        }
    }

    /// A yes/no question. Enter accepts `default`.
    pub fn confirm(&self, question: &str, default: bool) -> Result<bool> {
        self.require("this question")?;
        self.say("");
        self.say(format!(
            "{} {}",
            self.ui.accent(Accent::Pink, self.ui.symbol("prompt")),
            self.ui.bold(question)
        ));
        let hint = if default {
            self.ui.dim("[Y/n]")
        } else {
            self.ui.dim("[y/N]")
        };
        loop {
            let answer = match self.read(&format!("  {hint} ")) {
                Ok(answer) => answer,
                Err(ReadFailure::Closed) => bail!("input ended before an answer was given"),
                Err(ReadFailure::Invalid(message)) => {
                    self.say(format!("  {}", self.ui.fail(&message)));
                    continue;
                }
            };
            match parse_confirm(&answer, default) {
                Ok(value) => return Ok(value),
                Err(message) => self.say(format!("  {}", self.ui.fail(&message))),
            }
        }
    }

    /// A text answer, with an optional default shown in the prompt.
    pub fn text(&self, question: &str, default: Option<&str>) -> Result<String> {
        self.require("this question")?;
        self.say("");
        self.say(format!(
            "{} {}",
            self.ui.accent(Accent::Pink, self.ui.symbol("prompt")),
            self.ui.bold(question)
        ));
        if let Some(default) = default {
            self.say(format!("  {}", self.ui.dim(default)));
        }
        let prompt = match default {
            Some(_) => "  > ".to_owned(),
            None => "  > ".to_owned(),
        };
        loop {
            let answer = match self.read(&prompt) {
                Ok(answer) => answer,
                Err(ReadFailure::Closed) => bail!("input ended before an answer was given"),
                Err(ReadFailure::Invalid(message)) => {
                    self.say(format!("  {}", self.ui.fail(&message)));
                    continue;
                }
            };
            let answer = answer.trim();
            if answer.is_empty() {
                if let Some(default) = default {
                    return Ok(default.to_owned());
                }
                self.say(format!("  {}", self.ui.fail("an answer is required")));
                continue;
            }
            return Ok(answer.to_owned());
        }
    }

    /// Reads a secret without echoing it.
    pub fn secret(&self, question: &str) -> Result<String> {
        self.require("this question")?;
        self.say("");
        self.say(format!(
            "{} {}",
            self.ui.accent(Accent::Pink, self.ui.symbol("prompt")),
            self.ui.bold(question)
        ));
        self.say(format!("  {}", self.ui.dim("input is hidden")));
        let mut stdout = io::stdout();
        let _ = stdout.flush();
        let value = rpassword::read_password().context("cannot read the hidden input")?;
        Ok(value.trim().to_owned())
    }

    /// Waits for one key press so a message can be read before the screen scrolls.
    pub fn pause(&self, message: &str) -> Result<()> {
        if self.interactive {
            let _ = self.read(&format!("  {} {message} ", self.ui.dim("↵")));
        }
        Ok(())
    }

    fn read(&self, prompt: &str) -> Result<String, ReadFailure> {
        let mut out = io::stdout();
        let _ = write!(out, "{prompt}");
        let _ = out.flush();
        let mut buffer = String::new();
        let read = io::stdin().read_line(&mut buffer);
        match read {
            Ok(0) => Err(ReadFailure::Closed),
            Ok(_) => Ok(buffer.trim_end_matches(['\r', '\n']).to_owned()),
            Err(error) => Err(ReadFailure::Invalid(format!("cannot read input: {error}"))),
        }
    }
}

/// Parses a menu answer: a number, a label prefix, or Enter for the default.
pub fn parse_choice(input: &str, labels: &[&str], default: usize) -> Result<usize, String> {
    let answer = input.trim();
    if answer.is_empty() {
        return Ok(default);
    }
    if let Ok(number) = answer.parse::<usize>() {
        if (1..=labels.len()).contains(&number) {
            return Ok(number - 1);
        }
        return Err(format!("choose a number between 1 and {}", labels.len()));
    }
    let lower = answer.to_lowercase();
    let matches: Vec<usize> = labels
        .iter()
        .enumerate()
        .filter(|(_, label)| label.to_lowercase().starts_with(&lower))
        .map(|(index, _)| index)
        .collect();
    match matches.as_slice() {
        [single] => Ok(*single),
        [] => Err(format!("`{answer}` does not match any choice")),
        _ => Err(format!(
            "`{answer}` matches more than one choice; enter a number"
        )),
    }
}

/// Parses a yes/no answer.
pub fn parse_confirm(input: &str, default: bool) -> Result<bool, String> {
    match input.trim().to_lowercase().as_str() {
        "" => Ok(default),
        "y" | "yes" | "1" | "true" | "on" => Ok(true),
        "n" | "no" | "0" | "false" | "off" => Ok(false),
        other => Err(format!("answer y or n, not `{other}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABELS: &[&str] = &["OpenAI subscription", "DeepSeek API key"];

    #[test]
    fn numbers_labels_and_enter_all_work() {
        assert_eq!(parse_choice("1", LABELS, 0).unwrap(), 0);
        assert_eq!(parse_choice("2", LABELS, 0).unwrap(), 1);
        assert_eq!(parse_choice("", LABELS, 1).unwrap(), 1);
        assert_eq!(parse_choice("  deepseek ", LABELS, 0).unwrap(), 1);
        assert_eq!(parse_choice("openai", LABELS, 1).unwrap(), 0);
    }

    #[test]
    fn invalid_answers_are_explained() {
        assert!(
            parse_choice("3", LABELS, 0)
                .unwrap_err()
                .contains("between 1 and 2")
        );
        assert!(
            parse_choice("x", LABELS, 0)
                .unwrap_err()
                .contains("does not match")
        );
        assert!(parse_confirm("maybe", true).is_err());
    }

    #[test]
    fn confirm_defaults_and_words() {
        assert!(parse_confirm("", true).unwrap());
        assert!(!parse_confirm("", false).unwrap());
        assert!(parse_confirm("yes", false).unwrap());
        assert!(!parse_confirm("N", true).unwrap());
    }

    #[test]
    fn a_non_interactive_terminal_refuses_instead_of_waiting() {
        let terminal = Terminal::inert(Ui::plain());
        assert!(!terminal.is_interactive());
        let error = terminal.select("pick", &[Choice::new("a")], 0).unwrap_err();
        assert!(error.to_string().contains("interactive terminal"));
        assert!(terminal.confirm("ok?", true).is_err());
        assert!(terminal.text("name?", None).is_err());
    }
}

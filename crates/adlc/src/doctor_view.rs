//! Doctor's view on a terminal (contract 7.1, "Check the setup: `adlc-next doctor`").
//!
//! Doctor writes its plain `<name>: <text>` lines. On a terminal, this writer reshapes each finished
//! line: a heading per section, a status mark, a bold name and wrapped text. Off a terminal the lines
//! stay as they are, because agents and scripts read them.
use crate::dashboard::render::Style;
use crate::dashboard::width;
use std::io::{self, Write};

/// The name column, in cells. A longer name puts its text on the next line.
const NAME: usize = 22;
/// Where wrapped text starts after a long name, or on a narrow terminal.
const NARROW_INDENT: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Integration,
    Tools,
    Repository,
    Models,
    Signing,
}

impl Section {
    fn of(name: &str) -> Option<Self> {
        let first = name.split(' ').next().unwrap_or(name);
        Some(match first {
            "plugin" | "plugin-binary" | "skill" | "legacy-skill" | "harness" | "serve-orphans"
            | "binary" | "integration" => Self::Integration,
            _ if first.starts_with("opencode") || first.starts_with("claude-code") => {
                Self::Integration
            }
            "curl" | "git" | "git-signing" | "gateway" | "gh-auth" | "completion" => Self::Tools,
            _ if first.starts_with("cargo") => Self::Tools,
            "repository" | "run-documents" | "formatter" | "publication" | "pack-tools"
            | "node" | "static-check" | "covers" | "proxy-answers" | "chat-approval"
            | "human-gates" | "human-gate" | "runs" | "worktrees" | "kept-builds" | "learn-ci"
            | "verify-ci" | "core" | "advisories" | "shallow" | "base" | "origin"
            | "run-branch" | "base-tests" | "broad-tests" | "non-code-scope" => Self::Repository,
            "model" => Self::Models,
            "signing" | "signing-email" => Self::Signing,
            _ => return None,
        })
    }

    fn title(self, emoji: bool) -> &'static str {
        match (self, emoji) {
            (Self::Integration, true) => "🔌 Integration",
            (Self::Tools, true) => "🧰 Tools",
            (Self::Repository, true) => "📁 Repository",
            (Self::Models, true) => "🤖 Models",
            (Self::Signing, true) => "🔏 Signing",
            (Self::Integration, false) => "Integration",
            (Self::Tools, false) => "Tools",
            (Self::Repository, false) => "Repository",
            (Self::Models, false) => "Models",
            (Self::Signing, false) => "Signing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Good,
    Note,
    Problem,
    /// Doctor itself stopped.
    Failed,
    Plain,
}

impl Mark {
    fn of(text: &str) -> Self {
        let text = text.trim_start().to_ascii_lowercase();
        let starts = |words: &[&str]| words.iter().any(|word| text.starts_with(word));
        if text.contains("fix:")
            || starts(&[
                "missing",
                "warning",
                "failed",
                "error",
                "not installed",
                "stale",
                "older",
                "cannot",
                "refused",
                "skipped",
            ])
        {
            Self::Problem
        } else if starts(&["note", "absent"]) {
            Self::Note
        } else if starts(&[
            "ok",
            "up to date",
            "installed",
            "pinned",
            "passed",
            "allowed",
        ]) || text == "none"
            || text.starts_with("none (")
            || text.starts_with("none made")
        {
            Self::Good
        } else {
            Self::Plain
        }
    }

    fn symbol(self, emoji: bool) -> &'static str {
        match (self, emoji) {
            (Self::Good, true) => "✅",
            (Self::Note, true) => "💡",
            (Self::Problem, true) => "⚠️",
            (Self::Failed, true) => "❌",
            (Self::Plain, true) => "▫️",
            (Self::Good, false) => "+",
            (Self::Note, false) => "i",
            (Self::Problem, false) => "!",
            (Self::Failed, false) => "x",
            (Self::Plain, false) => "-",
        }
    }

    fn colour(self) -> Option<&'static str> {
        match self {
            Self::Good => Some("32"),
            Self::Note => Some("36"),
            Self::Problem => Some("33"),
            Self::Failed => Some("31"),
            Self::Plain => None,
        }
    }
}

/// Reshapes doctor's lines for a terminal, one finished line at a time, so long checks still show
/// their progress.
pub struct View<W: Write> {
    inner: W,
    style: Style,
    cols: usize,
    pending: Vec<u8>,
    shown: Vec<Section>,
    current: Option<Section>,
}

impl<W: Write> View<W> {
    pub fn new(inner: W, style: Style, cols: usize) -> Self {
        Self {
            inner,
            style,
            cols,
            pending: Vec::new(),
            shown: Vec::new(),
            current: None,
        }
    }

    /// The view of one doctor line, with its newline.
    fn render(&mut self, line: &str) -> String {
        let style = self.style;
        let mut out = String::new();
        if line.trim() == "OK" {
            let mark = Mark::Good;
            let note = crate::owner_message::OwnerNote::new("ADLC doctor found nothing to fix.")
                .finish("doctor.summary");
            out.push('\n');
            out.push_str(&self.mark(mark));
            out.push(' ');
            out.push_str(&style.strong(&note.chat()));
            out.push('\n');
            return out;
        }
        let Some((name, text)) = split(line) else {
            for part in width::wrap(line, self.cols.saturating_sub(2).max(20), usize::MAX, '…') {
                out.push_str(&format!("  {part}\n"));
            }
            return out;
        };
        // A line of an unknown name, or of a section shown before, stays in the current section.
        let section = Section::of(name)
            .filter(|section| !self.shown.contains(section))
            .or(self.current)
            .unwrap_or(Section::Integration);
        if self.current != Some(section) {
            if !self.shown.is_empty() {
                out.push('\n');
            }
            out.push_str(&style.strong(section.title(style.emoji)));
            out.push('\n');
            self.shown.push(section);
            self.current = Some(section);
        }
        let shown_name = match section {
            Section::Models => name.strip_prefix("model ").unwrap_or(name),
            _ => name,
        };
        let mark = if name == "doctor" {
            Mark::Failed
        } else {
            Mark::of(text)
        };
        let wide = self.cols >= 70 && width::display_width(shown_name) <= NAME;
        let indent = if wide {
            2 + 2 + 1 + NAME + 2
        } else {
            NARROW_INDENT
        };
        let room = self.cols.saturating_sub(indent).max(20);
        out.push_str(&format!("  {} ", self.mark(mark)));
        let padding = if wide {
            NAME - width::display_width(shown_name) + 2
        } else {
            0
        };
        out.push_str(&style.strong(shown_name));
        let (said, fix) = match text.split_once(" Fix: ") {
            Some((said, fix)) => (said, Some(fix)),
            None => (text, None),
        };
        let mut paragraphs = vec![said.to_owned()];
        if let Some(fix) = fix {
            let arrow = if style.emoji { "→" } else { "->" };
            paragraphs.push(format!("{arrow} Fix: {fix}"));
        }
        // A long name keeps a short text on its line when the whole line fits.
        let fits = !wide
            && self.cols >= 70
            && fix.is_none()
            && 5 + width::display_width(shown_name) + 2 + width::display_width(said) <= self.cols;
        if fits {
            out.push_str(&format!("  {said}\n"));
            return out;
        }
        let mut first = wide;
        if !wide {
            out.push('\n');
        }
        for paragraph in paragraphs.iter().filter(|p| !p.trim().is_empty()) {
            for part in width::wrap(paragraph, room, usize::MAX, '…') {
                if first {
                    out.push_str(&" ".repeat(padding));
                    first = false;
                } else {
                    out.push_str(&" ".repeat(indent));
                }
                out.push_str(&part);
                out.push('\n');
            }
        }
        if first {
            out.push('\n');
        }
        out
    }

    fn mark(&self, mark: Mark) -> String {
        let symbol = mark.symbol(self.style.emoji);
        match mark.colour() {
            Some(code) => self.style.coloured(symbol, code),
            None => symbol.to_owned(),
        }
    }

    fn emit(&mut self, line: &[u8]) -> io::Result<()> {
        let text = String::from_utf8_lossy(line);
        let text = text.strip_suffix('\r').unwrap_or(&text).to_owned();
        let rendered = self.render(&text);
        self.inner.write_all(rendered.as_bytes())?;
        self.inner.flush()
    }
}

/// `<name>: <text>`, where the name is short and has no colon.
fn split(line: &str) -> Option<(&str, &str)> {
    let (name, text) = line.split_once(": ")?;
    let plain = !name.is_empty()
        && name.len() <= 60
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ' | '/' | '.'));
    plain.then_some((name, text))
}

impl<W: Write> Write for View<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buf);
        while let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            self.emit(&line[..line.len() - 1])?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> Drop for View<W> {
    fn drop(&mut self) {
        if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            let _ = self.emit(&line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Style = Style {
        color: false,
        bold: false,
        emoji: true,
        cursor_moves: false,
    };

    fn view(lines: &str, style: Style, cols: usize) -> String {
        let mut out = Vec::new();
        {
            let mut view = View::new(&mut out, style, cols);
            view.write_all(lines.as_bytes()).unwrap();
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn lines_fall_into_sections_with_a_mark_and_a_fix_on_its_own_line() {
        let text = view(
            "plugin: up to date (/c/plugins/adlc-next)\n\
             claude-code-hooks: not installed. Nothing is guarded there. Fix: run adlc-next setup claude-code\n\
             git: 2.56.1\n\
             gh-auth: ok (reads example/repo)\n\
             runs: ok (1 open)\n\
             learn-ci: absent (no workflow)\n\
             model planner: provider/frontier (frontier, effort: default)\n\
             signing: note: use a key that needs a touch\n\
             OK\n",
            PLAIN,
            100,
        );
        let expected = "\
🔌 Integration
  ✅ plugin                  up to date (/c/plugins/adlc-next)
  ⚠️ claude-code-hooks       not installed. Nothing is guarded there.
                             → Fix: run adlc-next setup claude-code

🧰 Tools
  ▫️ git                     2.56.1
  ✅ gh-auth                 ok (reads example/repo)

📁 Repository
  ✅ runs                    ok (1 open)
  💡 learn-ci                absent (no workflow)

🤖 Models
  ▫️ planner                 provider/frontier (frontier, effort: default)

🔏 Signing
  💡 signing                 note: use a key that needs a touch

✅ **ADLC doctor found nothing to fix.**
";
        assert_eq!(text, expected);
    }

    #[test]
    fn a_long_name_or_a_narrow_terminal_puts_the_text_below_and_wraps_it() {
        let text = view(
            "static-check demo-stack/security-lint: adlc-lint lint.json (pack default)\n",
            Style {
                emoji: false,
                ..PLAIN
            },
            40,
        );
        assert_eq!(
            text,
            "Repository\n  - static-check demo-stack/security-lint\n       adlc-lint lint.json (pack\n       default)\n"
        );
    }

    #[test]
    fn a_long_name_keeps_a_short_text_on_its_line_on_a_wide_terminal() {
        let text = view(
            "human-gate planApproval.unclear-request: person; decider person\n",
            Style {
                emoji: false,
                ..PLAIN
            },
            100,
        );
        assert_eq!(
            text,
            "Repository\n  - human-gate planApproval.unclear-request  person; decider person\n"
        );
    }

    #[test]
    fn a_line_seen_out_of_order_stays_in_the_current_section_and_a_last_line_without_newline_shows()
    {
        let text = view(
            "git: 2.56.1\nrun-documents: ok\ngit-signing: note: signs\nunknown",
            Style {
                emoji: false,
                ..PLAIN
            },
            100,
        );
        assert_eq!(
            text,
            "Tools\n  - git                     2.56.1\n\nRepository\n  + run-documents           ok\n  i git-signing             note: signs\n  unknown\n"
        );
    }

    #[test]
    fn bold_and_colour_follow_the_style() {
        let text = view(
            "gh-auth: missing: no token. Fix: gh auth login\n",
            Style {
                color: true,
                bold: true,
                emoji: false,
                cursor_moves: true,
            },
            100,
        );
        assert!(
            text.starts_with("\x1b[1mTools\x1b[0m\n  \x1b[33m!\x1b[0m \x1b[1mgh-auth\x1b[0m"),
            "{text:?}"
        );
    }
}

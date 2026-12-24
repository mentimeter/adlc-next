//! The five parts of an owner message after planning (contract §7.2, "The handover text").
//! ADLC writes the parts in one structure, fills a missing part best effort, and logs
//! whether the fit is full or partial.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// The longest structured part that ADLC keeps, in characters.
pub(crate) const PART_LIMIT: usize = 2000;

/// One choice of an owner message: its word and what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnerChoice {
    pub word: String,
    pub effect: String,
}

/// An owner message after planning, built from five parts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OwnerMessage {
    /// What stopped, in plain words. Step ids do not appear here.
    pub headline: String,
    /// One or two sentences that say why ADLC stopped.
    pub why: String,
    /// Reruns, rounds, base checks, and what they showed.
    pub tried: String,
    /// Each option word and what it does.
    pub choices: Vec<OwnerChoice>,
    /// Only with evidence.
    pub recommended: Option<String>,
    /// Raw refusal, test names and log paths.
    pub details: String,
}

fn adlc_words(text: &str) -> String {
    text.replace("The core", "ADLC").replace("the core", "ADLC")
}

fn cut(text: &str) -> String {
    let text = adlc_words(text);
    let text = text.trim();
    if text.chars().count() <= PART_LIMIT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(PART_LIMIT.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn first_sentence(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))
        .unwrap_or("")
        .trim_start_matches("- ")
        .trim();
    let line = line.strip_prefix("**").unwrap_or(line);
    line.split_once(". ")
        .map_or(line, |(first, _)| first)
        .trim_end_matches('.')
        .to_owned()
}

fn effect_for(word: &str, text: &str) -> String {
    let needle = format!("- `{word}`: ");
    text.lines()
        .find_map(|line| line.trim().strip_prefix(&needle))
        .map(str::trim)
        .filter(|effect| !effect.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| match word {
            "retry" => "ADLC gives the agent more tries at this step.".into(),
            "stop" => "ADLC ends the run.".into(),
            "fix" => "The agent fixes the failure within this run.".into(),
            "continue" => {
                "ADLC records `build` as failed and goes on through the safe steps.".into()
            }
            other => format!("Choose `{other}`."),
        })
}

impl OwnerMessage {
    /// Builds a best-effort message from the legacy text and the option words. A part that
    /// the text does not supply stays empty, so the default fill marks the fit partial.
    pub(crate) fn from_legacy(step: &str, text: &str, options: &[String]) -> Self {
        let _ = step;
        let why = first_sentence(text);
        let tried = text
            .lines()
            .map(str::trim)
            .find(|line| {
                line.contains(" tries")
                    || line.contains(" reminders")
                    || line.starts_with("Already tried")
                    || line.starts_with("The agent could not")
            })
            .map(|line| line.trim_start_matches("- ").to_owned())
            .unwrap_or_default();
        let details = text.trim().to_owned();
        let choices = options
            .iter()
            .map(|word| OwnerChoice {
                word: word.clone(),
                effect: effect_for(word, text),
            })
            .collect();
        Self {
            headline: String::new(),
            why,
            tried,
            choices,
            recommended: None,
            details,
        }
    }

    /// The names of the parts that are not empty.
    fn present(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if !self.headline.trim().is_empty() {
            names.push("headline");
        }
        if !self.why.trim().is_empty() {
            names.push("why");
        }
        if !self.tried.trim().is_empty() {
            names.push("tried");
        }
        if !self.choices.is_empty() {
            names.push("choices");
        }
        if !self.details.trim().is_empty() {
            names.push("details");
        }
        names
    }

    /// Fills each empty part with a short default from the facts that ADLC holds. Returns
    /// the names of the parts that it filled.
    pub(crate) fn fill_defaults(&mut self, step: &str) -> Vec<&'static str> {
        let mut filled = Vec::new();
        if self.headline.trim().is_empty() {
            self.headline = "ADLC stopped the step before it passed.".into();
            filled.push("headline");
        }
        if self.why.trim().is_empty() {
            self.why = format!("ADLC stopped step `{step}` before it passed.");
            filled.push("why");
        }
        if self.tried.trim().is_empty() {
            self.tried = "ADLC gave the agent its automatic tries at this step.".into();
            filled.push("tried");
        }
        if self.choices.is_empty() {
            for word in ["retry", "stop"] {
                self.choices.push(OwnerChoice {
                    word: word.into(),
                    effect: effect_for(word, ""),
                });
            }
            filled.push("choices");
        }
        if self.details.trim().is_empty() {
            self.details = "No further details.".into();
            filled.push("details");
        }
        filled
    }

    /// The names of the parts that the caller supplied.
    pub(crate) fn structure(&self) -> (String, Vec<&'static str>) {
        let present = self.present();
        let structure = if present.len() == 5 {
            "full"
        } else {
            "partial"
        };
        (structure.to_owned(), present)
    }

    /// The owner text after planning.
    pub(crate) fn render(&self, phase_label: &str) -> String {
        let mut out = format!(
            "**{phase_label} stopped: {}**\n\n**Why:** {}\n\n**Already tried:** {}\n\n**Your choice:**\n",
            cut(&self.headline),
            cut(&self.why),
            cut(&self.tried)
        );
        for choice in &self.choices {
            let mark = if self.recommended.as_deref() == Some(choice.word.as_str()) {
                " (recommended)"
            } else {
                ""
            };
            out.push_str(&format!(
                "- `{}`: {}{mark}\n",
                choice.word,
                cut(&choice.effect)
            ));
        }
        out.push_str(&format!(
            "\nDetails:\n{}\n",
            adlc_words(&self.details).trim()
        ));
        out
    }
}

thread_local! {
    static COMMON_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Marks the common directory for the current request, so the logger of an owner message can
/// find the run folder. The guard restores the previous value.
pub(crate) struct CommonDirGuard(Option<PathBuf>);

impl Drop for CommonDirGuard {
    fn drop(&mut self) {
        COMMON_DIR.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}

pub(crate) fn set_common_dir(common_dir: &Path) -> CommonDirGuard {
    let previous = COMMON_DIR.with(|slot| slot.borrow_mut().replace(common_dir.to_path_buf()));
    CommonDirGuard(previous)
}

/// Renders `message` for the owner at `step` and logs the `owner-message` event with its
/// structure. Returns the rendered text.
pub(crate) fn render_and_log(
    st: &crate::state::RunState,
    step: &str,
    mut message: OwnerMessage,
    options: &[String],
) -> String {
    if message.choices.is_empty() && !options.is_empty() {
        message.choices = options
            .iter()
            .map(|word| OwnerChoice {
                word: word.clone(),
                effect: effect_for(word, &message.details),
            })
            .collect();
    }
    let (structure, present) = message.structure();
    let defaults = message.fill_defaults(step);
    let phase = crate::engine::phase_field(Some(step));
    let label = phase.get("label").and_then(Value::as_str).unwrap_or("ADLC");
    let text = message.render(label);
    let common = COMMON_DIR.with(|slot| slot.borrow().clone());
    if let Some(common) = common {
        let dir = crate::state::run_dir(&common, &st.run);
        let _ = crate::state::append_log(
            &dir,
            &json!({
                "ts": crate::engine::now_millis(),
                "event": "owner-message",
                "step": step,
                "structure": structure,
                "parts": present,
                "defaults": defaults,
            }),
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_and_partial_messages_render_all_five_parts_and_log_the_structure() {
        let message = OwnerMessage {
            headline: "Build failed in one test.".into(),
            why: "The test command failed.".into(),
            tried: "ADLC ran the command 3 times.".into(),
            choices: vec![OwnerChoice {
                word: "retry".into(),
                effect: "Run the command again.".into(),
            }],
            recommended: Some("retry".into()),
            details: "raw output".into(),
        };
        assert_eq!(message.structure().0, "full");
        let text = message.render("P4 Build");
        for part in [
            "**P4 Build stopped:",
            "**Why:**",
            "**Already tried:**",
            "**Your choice:**",
            "Details:",
            "(recommended)",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let mut partial = OwnerMessage {
            headline: "Build failed.".into(),
            ..Default::default()
        };
        assert_eq!(partial.structure().0, "partial");
        let filled = partial.fill_defaults("build");
        assert!(
            filled.contains(&"why") && filled.contains(&"tried"),
            "{filled:?}"
        );
        let rendered = partial.render("P4 Build");
        for heading in [
            "**Why:**",
            "**Already tried:**",
            "**Your choice:**",
            "Details:",
        ] {
            assert!(rendered.contains(heading), "{heading}: {rendered}");
        }
        let long = OwnerMessage {
            headline: "x".repeat(PART_LIMIT + 50),
            why: "y".repeat(PART_LIMIT + 50),
            tried: "z".repeat(PART_LIMIT + 50),
            choices: vec![OwnerChoice {
                word: "retry".into(),
                effect: "e".repeat(PART_LIMIT + 50),
            }],
            recommended: None,
            details: "d".repeat(PART_LIMIT + 50),
        };
        let text = long.render("P4 Build");
        assert_eq!(text.matches('…').count(), 4, "{text}");
        assert!(text.contains(&"d".repeat(PART_LIMIT + 50)), "{text}");
    }
}

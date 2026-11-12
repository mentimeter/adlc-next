//! The steps of a run: instruction, what may be written, a check, and why.

use std::path::Path;

/// The most words an instruction may have (contract 6).
pub const MAX_INSTRUCTION_WORDS: usize = 300;

/// What a check may look at: the working tree and the run.
pub struct CheckCtx<'a> {
    pub top: &'a Path,
    pub run: &'a str,
}

/// The result of a check.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Pass,
    NotReady { message: String, next: String },
}

/// One step. The check is pure over the working tree.
pub struct Step {
    pub id: &'static str,
    /// May hold `{run}`, which is replaced by the run's id.
    pub instruction: &'static str,
    /// Globs; may hold `{run}`.
    pub may_write: &'static [&'static str],
    pub why: &'static str,
    pub check: fn(&CheckCtx) -> Outcome,
}

/// An ordered, validated list of steps.
pub struct StepTable {
    steps: Vec<Step>,
}

impl StepTable {
    /// Refuses an empty table, a repeated id, or an instruction over
    /// [`MAX_INSTRUCTION_WORDS`] words.
    pub fn new(_steps: Vec<Step>) -> Result<StepTable, String> {
        unimplemented!("steps")
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn index_of(&self, _id: &str) -> Option<usize> {
        unimplemented!("steps")
    }
}

/// The table the binary uses: three stubs. Later issues replace it.
pub fn builtin() -> StepTable {
    unimplemented!("steps")
}

/// Words, split on white space.
pub fn word_count(_text: &str) -> usize {
    unimplemented!("steps")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::temp_dir;

    fn always_pass(_: &CheckCtx) -> Outcome {
        Outcome::Pass
    }

    #[test]
    fn every_builtin_instruction_is_at_most_300_words() {
        let table = builtin();
        assert!(!table.steps().is_empty());
        for step in table.steps() {
            let words = word_count(step.instruction);
            assert!(
                words <= MAX_INSTRUCTION_WORDS,
                "step {} has {words} words",
                step.id
            );
        }
    }

    #[test]
    fn table_refuses_an_instruction_over_300_words() {
        let long: &'static str = Box::leak("word ".repeat(301).into_boxed_str());
        let step = Step {
            id: "long",
            instruction: long,
            may_write: &[],
            why: "test",
            check: always_pass,
        };
        let Err(message) = StepTable::new(vec![step]) else {
            panic!("a 301-word instruction must be refused");
        };
        assert!(message.contains("long"), "{message}");
        assert!(message.contains("300"), "{message}");

        let exact: &'static str = Box::leak("word ".repeat(300).into_boxed_str());
        let ok = Step {
            id: "exact",
            instruction: exact,
            may_write: &[],
            why: "test",
            check: always_pass,
        };
        assert!(StepTable::new(vec![ok]).is_ok());
    }

    #[test]
    fn stub_check_not_ready_then_pass() {
        let table = builtin();
        let top = temp_dir("stub-check");
        let run = "T-0000000000000000000000000A";
        let ctx = CheckCtx { top: &top, run };
        let first = &table.steps()[0];
        assert!(matches!(
            (first.check)(&ctx),
            Outcome::NotReady { ref next, .. } if !next.is_empty()
        ));
        let dir = top.join(".adlc").join("changes").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{}.md", first.id));
        std::fs::write(&file, "  \n").unwrap();
        assert!(
            matches!((first.check)(&ctx), Outcome::NotReady { .. }),
            "white space alone is not content"
        );
        std::fs::write(&file, "done\n").unwrap();
        assert_eq!((first.check)(&ctx), Outcome::Pass);
    }
}

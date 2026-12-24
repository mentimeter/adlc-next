//! Rules that the core adds to each finding request. The schema and the reviewer brief carry
//! the same severity rule, so every reviewer sees the examples.

/// The severity rubric that the findings schema and every reviewer brief describe.
pub const SEVERITY_RULE: &str = "Choose the lowest severity that fits. critical: an exploitable security hole, data loss or an outage on a common path, such as a request that deletes another user's rows. high: a wrong result, a crash or a security weakness that a normal caller reaches, such as a save that drops the last item. medium: a real user-visible defect with a concrete path to reproduce it, or a missing or ineffective test of changed behavior, such as a guard that fails only for an empty query. low: style, naming, docs, comments, refactors, process files and run data with no runtime effect, and improvements that fix no defect, such as a renamed local variable or a README update.";
/// The rule for findings that the packet's lint advice already reports.
pub const LINT_ADVICE_RULE: &str = "`lint.advice` lists issues that the lint already reports at the given path and line. Do not report an issue that a `lint.advice` entry already reports at the same path and line.";
/// The rule for a fix that a finding proposes in its text.
pub const FIX_RULE: &str = "A finding states a fix only when the cited code shows that the fix works. When a fix depends on event order, timing or call order, name the code that proves that order. If you did not check the fix, describe only the problem.";

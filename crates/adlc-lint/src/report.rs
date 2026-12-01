use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Advice,
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
    pub fix: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Ignore {
    pub path: String,
    pub line: usize,
    pub target: usize,
    pub scope: String,
    pub rules: Vec<String>,
    pub reason: String,
    pub used: bool,
    /// The globs of a `config` ignore from `lint.ignore`. Empty for a comment ignore.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ListedFinding {
    pub rule: String,
    pub path: String,
    pub line: usize,
}

/// Review listing: an own ignore or a finding from a `listed` common rule.
#[derive(Clone, Debug, Serialize)]
pub struct Listed {
    pub kind: String,
    pub path: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub ignores: Vec<Ignore>,
    pub listed: Vec<ListedFinding>,
    pub skipped: Vec<Skipped>,
    /// First input that was not fully checked before the deadline.
    pub cut: Option<String>,
}

impl Report {
    pub fn passes(&self) -> bool {
        self.cut.is_none() && self.findings.iter().all(|f| f.severity != Severity::Error)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "schema": "adlc.lint-report/1", "findings": self.findings,
            "ignores": self.ignores, "listed": self.listed, "skipped": self.skipped
        })
    }

    pub(crate) fn sort(&mut self) {
        self.findings.sort_by(|a, b| {
            (
                &a.path,
                a.line,
                a.column,
                &a.rule,
                a.severity == Severity::Advice,
                &a.message,
            )
                .cmp(&(
                    &b.path,
                    b.line,
                    b.column,
                    &b.rule,
                    b.severity == Severity::Advice,
                    &b.message,
                ))
        });
        self.findings.dedup_by(|a, b| {
            a.path == b.path
                && a.line == b.line
                && a.column == b.column
                && a.rule == b.rule
                && a.severity == b.severity
                && a.message == b.message
        });
        self.ignores
            .sort_by(|a, b| (&a.path, a.line, &a.rules).cmp(&(&b.path, b.line, &b.rules)));
        self.listed
            .sort_by(|a, b| (&a.path, a.line, &a.rule).cmp(&(&b.path, b.line, &b.rule)));
        self.listed
            .dedup_by(|a, b| a.path == b.path && a.line == b.line && a.rule == b.rule);
        self.skipped
            .sort_by(|a, b| (&a.path, &a.reason).cmp(&(&b.path, &b.reason)));
        self.skipped
            .dedup_by(|a, b| a.path == b.path && a.reason == b.reason);
    }
}

pub(crate) struct Hit {
    pub finding: Finding,
    pub end_line: usize,
    pub listed: bool,
}

impl Hit {
    pub fn changed(&self, input: &crate::Input) -> bool {
        input.changed.as_ref().is_none_or(|lines| {
            lines
                .range(self.finding.line..=self.end_line)
                .next()
                .is_some()
        })
    }
}

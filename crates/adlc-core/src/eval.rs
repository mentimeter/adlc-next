//! Process-owned eval configuration. No request or repository setting enables it.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn invalid(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "eval-config",
        message,
        "Fix ADLC_NEXT_EVAL to name a strict adlc.eval/1 config in a dedicated folder outside the repository, then restart the process.",
    )
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub schema: String,
    pub questions: Option<Questions>,
    pub plan_approval: Option<Approval>,
    pub handover: Option<Handover>,
    pub design_loop: Option<Design>,
    pub pull_request: Option<PullRequest>,
    pub not_run: Option<NotRun>,
    pub signing: Option<Signing>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "policy", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Questions {
    Stop {},
    Recommended {},
    Script {
        answers: Vec<ScriptAnswer>,
        otherwise: Option<Otherwise>,
    },
    OwnerModel {
        model: String,
        brief: String,
        otherwise: Option<Otherwise>,
    },
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ScriptAnswer {
    Id(IdAnswer),
    Contains(ContainsAnswer),
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IdAnswer {
    id: String,
    answer: String,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContainsAnswer {
    contains: String,
    answer: String,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Otherwise {
    Recommended,
    Stop,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "policy", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Approval {
    Approve {},
    Stop {},
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "policy", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Handover {
    Retry { retries: u8 },
    Stop {},
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "policy", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Design {
    Accept {},
    Stop {},
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "policy", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PullRequest {
    Hold {},
    Open {},
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "policy", rename_all = "kebab-case", deny_unknown_fields)]
pub enum NotRun {
    Continue {},
    Stop {},
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Signing {
    pub key: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct EvalMode {
    path: PathBuf,
    digest: String,
    pub config: Config,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub digest: String,
    pub policies: serde_json::Value,
    pub key: Option<PathBuf>,
}

impl EvalMode {
    /// Called once by the CLI, before choosing any verb (including serve).
    pub fn from_env(top: &Path) -> Result<Option<Self>, Refusal> {
        Self::from_value(top, std::env::var_os("ADLC_NEXT_EVAL").as_deref())
    }
    pub fn from_value(
        top: &Path,
        value: Option<&std::ffi::OsStr>,
    ) -> Result<Option<Self>, Refusal> {
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        Self::load(top, Path::new(value)).map(Some)
    }
    pub fn load(top: &Path, path: &Path) -> Result<Self, Refusal> {
        let repo = crate::git::discover(top)?;
        let path = checked_file(&repo, path)?;
        let bytes = std::fs::read(&path).map_err(|_| invalid("Cannot read the eval config."))?;
        let mut config: Config = serde_json::from_slice(&bytes)
            .map_err(|e| invalid(format!("Invalid eval config: {e}.")))?;
        if config.schema != "adlc.eval/1" {
            return Err(invalid("Use schema adlc.eval/1."));
        }
        if matches!(config.handover, Some(Handover::Retry { retries }) if retries > 10) {
            return Err(invalid("handover.retries must be 0 to 10."));
        }
        if !matches!(config.questions, None | Some(Questions::Stop {}))
            || !matches!(config.handover, None | Some(Handover::Stop {}))
            || !matches!(config.design_loop, None | Some(Design::Stop {}))
            || !matches!(config.pull_request, None | Some(PullRequest::Hold {}))
            || !matches!(config.not_run, None | Some(NotRun::Stop {}))
        {
            return Err(invalid(
                "This build supports only planApproval approve/stop, pullRequest hold, and stop at every other owner moment. Other policies need a later build.",
            ));
        }
        if let Some(key) = config.signing.as_mut().and_then(|s| s.key.as_mut()) {
            *key = checked_file(&repo, key)?;
            adlc_evidence::validate_eval_key(&repo.top, key)
                .map_err(|e| invalid(format!("{} {}", e.message, e.next)))?;
        }
        Ok(Self {
            path,
            digest: adlc_evidence::sha256(&bytes),
            config,
        })
    }
    pub fn record(&self) -> Record {
        Record {
            digest: self.digest.clone(),
            policies: serde_json::json!({
                "questions":"stop",
                "planApproval":if matches!(self.config.plan_approval, Some(Approval::Approve {})) { "approve" } else { "stop" },
                "handover":"stop","designLoop":"stop","pullRequest":"hold","notRun":"stop"
            }),
            key: self.config.signing.as_ref().and_then(|s| s.key.clone()),
        }
    }
    pub fn write_record(&self, dir: &Path) -> Result<(), Refusal> {
        std::fs::write(
            dir.join("eval.json"),
            serde_json::to_vec(&self.record()).expect("record"),
        )
        .map_err(|_| invalid("Cannot write eval.json; make the run folder writable."))
    }
    pub fn check(&self, repo: &Repo) -> Result<(), Refusal> {
        checked_file(repo, &self.path)?;
        let bytes =
            std::fs::read(&self.path).map_err(|_| invalid("Cannot read the eval config."))?;
        if adlc_evidence::sha256(&bytes) != self.digest {
            return Err(Refusal::new(
                "eval-config-changed",
                "The eval config changed after process start.",
                "Restore the original config and restart the eval process.",
            ));
        }
        if let Some(key) = &self.record().key {
            checked_file(repo, key)?;
        }
        Ok(())
    }
    pub fn folders(&self) -> Vec<PathBuf> {
        std::iter::once(self.path.parent().expect("absolute file").to_path_buf())
            .chain(
                self.record()
                    .key
                    .and_then(|k| k.parent().map(Path::to_path_buf)),
            )
            .collect()
    }
}

fn checked_file(repo: &Repo, path: &Path) -> Result<PathBuf, Refusal> {
    if !path.is_absolute()
        || !std::fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
    {
        return Err(invalid(
            "Eval config and key must be absolute paths to regular files, not symlinks.",
        ));
    }
    let canonical = path
        .canonicalize()
        .map_err(|_| invalid("Cannot resolve eval file."))?;
    // Refuse symlinks in parent components too.
    if path
        .ancestors()
        .any(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
    {
        return Err(invalid("Eval file paths must not traverse symlinks."));
    }
    let folder = canonical.parent().expect("file parent");
    let worktrees = crate::git::git(&repo.top, &["worktree", "list", "--porcelain", "-z"])?;
    for top in worktrees
        .split('\0')
        .filter_map(|field| field.strip_prefix("worktree "))
    {
        if let Ok(top) = Path::new(top).canonicalize()
            && (folder.starts_with(&top) || top.starts_with(folder))
        {
            return Err(invalid(
                "Eval files must be outside every repository worktree and their ancestors.",
            ));
        }
    }
    let git_dir =
        PathBuf::from(crate::git::git(&repo.top, &["rev-parse", "--absolute-git-dir"])?.trim_end());
    for protected in [&repo.top, &repo.common_dir, &git_dir] {
        let protected = protected
            .canonicalize()
            .map_err(|_| invalid("Cannot resolve repository folders."))?;
        if folder.starts_with(&protected) || protected.starts_with(folder) {
            return Err(invalid(
                "Eval files must be outside the repository, its git folder and their ancestors.",
            ));
        }
    }
    Ok(canonical)
}

pub fn check_process(mode: Option<&EvalMode>, repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if st.eval != mode.is_some() || st.eval != dir.join("eval.json").exists() {
        return Err(Refusal::new(
            "eval-mismatch",
            "The process and run disagree on eval mode.",
            "Resume this run with the same eval environment that started it; never mix real and eval runs.",
        ));
    }
    if let Some(mode) = mode {
        mode.check(repo)?;
        let saved: Record = std::fs::read(dir.join("eval.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| invalid("Restore the original eval.json."))?;
        if saved != mode.record() {
            return Err(Refusal::new(
                "eval-config-changed",
                "The run's eval record differs from the process config.",
                "Resume with the original eval config and record.",
            ));
        }
    }
    Ok(())
}

pub fn check_run(mode: Option<&EvalMode>, repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    check_process(mode, repo, st)?;
    let report = adlc_evidence::check_chain(&repo.top, &st.run, &adlc_evidence::Verify::Unsigned)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
    if !report.commits.is_empty() && report.eval != st.eval {
        return Err(Refusal::new(
            "eval-mismatch",
            "The statement chain and run disagree on eval mode.",
            "Restore the original run and certificate ref.",
        ));
    }
    Ok(())
}

impl crate::engine::Engine {
    pub(crate) fn settle_eval(
        &self,
        repo: &Repo,
        st: &mut RunState,
        mode: &EvalMode,
    ) -> Result<bool, Refusal> {
        if st.status != RunStatus::Open || st.questions.is_empty() {
            return Ok(false);
        }
        // Each supported policy removes at least one question and adds none.
        for _ in 0..st.questions.len() {
            let Some(q) = st.questions.first().cloned() else {
                break;
            };
            let moment = if q.id.starts_with("approval-") {
                "plan-approval"
            } else if q.id.starts_with("handover-") {
                "handover"
            } else if q.id.starts_with("not-run-") {
                "not-run"
            } else if q.id.starts_with('D') {
                "questions"
            } else if q.id.starts_with("design-loop") {
                "design-loop"
            } else if q.id == "pull-request-merged" {
                "pull-request-merged"
            } else {
                "unknown"
            };
            if moment == "plan-approval"
                && matches!(mode.config.plan_approval, Some(Approval::Approve {}))
            {
                crate::approve::approve_eval(repo, st, mode)?;
            } else {
                let reason = if matches!(moment, "unknown" | "pull-request-merged") {
                    "no-policy"
                } else {
                    "configured stop policy"
                };
                st.status = RunStatus::Stopped;
                st.stopped = Some(
                    serde_json::json!({"by":"eval","moment":moment,"policy":"stop","question":q.id,"reason":reason}),
                );
                st.questions.clear();
                state::append_log(&state::run_dir(&repo.common_dir, &st.run), &serde_json::json!({"ts":crate::engine::now_millis(),"event":"eval-stop","stopped":st.stopped}))
                .map_err(|_| invalid("Cannot write eval-stop; make the run log writable."))?;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (PathBuf, PathBuf) {
        let repo = crate::testutil::temp_repo("eval-loader")
            .canonicalize()
            .unwrap();
        let folder = repo.with_extension("eval");
        std::fs::create_dir_all(&folder).unwrap();
        (repo, folder.join("config.json"))
    }
    #[test]
    fn empty_variable_is_off() {
        assert!(
            EvalMode::from_value(Path::new("."), None)
                .unwrap()
                .is_none()
        );
        assert!(
            EvalMode::from_value(Path::new("."), Some(std::ffi::OsStr::new("")))
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn config_refuses_unknown_keys() {
        let (repo, path) = fixture();
        for value in [
            json!({"schema":"adlc.eval/1","eval":true}),
            json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve","extra":true}}),
            json!({"schema":"adlc.eval/1","questions":{"policy":"stop","answers":[]}}),
            json!({"schema":"adlc.eval/1","handover":{"policy":"stop","extra":1}}),
            json!({"schema":"adlc.eval/1","designLoop":{"policy":"stop","extra":1}}),
            json!({"schema":"adlc.eval/1","pullRequest":{"policy":"hold","extra":1}}),
            json!({"schema":"adlc.eval/1","notRun":{"policy":"stop","extra":1}}),
            json!({"schema":"adlc.eval/1","signing":{"extra":true}}),
            json!({"schema":"adlc.eval/1","questions":{"policy":"script","answers":[{"id":"D1","answer":"CSV","extra":true}]}}),
            json!({"schema":"adlc.eval/2"}),
        ] {
            std::fs::write(&path, value.to_string()).unwrap();
            assert!(EvalMode::load(&repo, &path).is_err(), "{value}");
        }
    }
    #[test]
    fn relative_or_symlinked_config_is_refused() {
        let (repo, path) = fixture();
        assert!(EvalMode::load(&repo, Path::new("config.json")).is_err());
        std::fs::write(&path, r#"{"schema":"adlc.eval/1"}"#).unwrap();
        assert!(EvalMode::load(&repo, path.parent().unwrap()).is_err());
        #[cfg(unix)]
        {
            let link = path.with_extension("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(EvalMode::load(&repo, &link).is_err());
        }
    }
    #[test]
    fn unsupported_policies_are_refused_at_load() {
        let (repo, path) = fixture();
        for (key, policy) in [
            ("questions", json!({"policy":"recommended"})),
            (
                "questions",
                json!({"policy":"script","answers":[{"contains":"format","answer":"CSV"}]}),
            ),
            (
                "questions",
                json!({"policy":"owner-model","model":"acme/medium","brief":"Synthetic task"}),
            ),
            ("handover", json!({"policy":"retry","retries":1})),
            ("designLoop", json!({"policy":"accept"})),
            ("pullRequest", json!({"policy":"open"})),
            ("notRun", json!({"policy":"continue"})),
        ] {
            let mut value = json!({"schema":"adlc.eval/1"});
            value[key] = policy;
            std::fs::write(&path, value.to_string()).unwrap();
            let error = EvalMode::load(&repo, &path).unwrap_err();
            assert!(error.message.contains("later build"), "{}", error.message);
        }
    }
}

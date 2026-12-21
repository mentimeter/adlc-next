//! The opt-in `visual-check` pack after `static-checks` (contract §11.2, "Visual-check pack").
//!
//! The pack's settings come from the run base's config. The core chooses the capture rung,
//! runs the pack's capture command, compares the PNG files and stores them on the evidence
//! ref. A stable difference gives a `needs-attention` statement: a finding for the reviewer
//! and the owner. A flaky shot only warns. With no rung, the core records `not-run` with its
//! reason and asks no one. A rung whose capture fails records `not-run` and then asks the
//! owner `not-run-visual-check`: `retry`, `continue` or `stop`. The gate accepts the
//! statement but never requires it.
use crate::refusal::Refusal;
use crate::steps::CheckCtx;
use adlc_evidence::visual::{self, ShotOutcome, VisualEvidence};
use adlc_packs::{visual_capture, visual_check};
use serde_json::{Value, json};
use std::path::Path;

/// The run-folder file with the outcome, for the pull request description.
pub const RECORD_FILE: &str = "visual-check.json";

fn refusal(error: adlc_packs::PackError) -> Refusal {
    Refusal::new(visual_check::STEP, error.message, error.next)
}

fn evidence(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

/// The owner question after a capture that failed (contract §11.2).
pub(crate) const QUESTION: &str = "not-run-visual-check";

/// The question that a failed capture asks, after its `not-run` statement.
pub(crate) fn question(reason: &str) -> crate::steps::Outcome {
    crate::steps::Outcome::Ask {
        questions: vec![crate::state::Question {
            id: QUESTION.into(),
            text: format!(
                "The visual check could not capture the change: {reason} Retry the capture after you fix the cause, continue without the visual check, or stop? Reviewers see no visual changes, and the gate status names the visual check as not run."
            ),
            options: vec!["retry".into(), "continue".into(), "stop".into()],
            recommended: None,
            reason: None,
            ..Default::default()
        }],
    }
}

/// Whether the chain's visual-check statements, oldest first, call for a capture now.
/// `not_run` is true for each `not-run` statement. The first capture runs when the chain
/// has none. A later one runs only when the latest is `not-run` and the owner's newest
/// answer to [`QUESTION`] is a `retry` that no capture has used yet: each failed capture
/// asks once, so an unused `retry` is the answer to the latest `not-run`.
fn captures_now(not_run: &[bool], answers: &[crate::state::Answer]) -> bool {
    let Some(&latest) = not_run.last() else {
        return true;
    };
    let answers: Vec<_> = answers.iter().filter(|a| a.question == QUESTION).collect();
    latest
        && answers.len() == not_run.iter().filter(|n| **n).count()
        && answers
            .last()
            .is_some_and(|a| a.text.trim().eq_ignore_ascii_case("retry"))
}

/// Record the pack's statement for the passing `static-checks` of the run in `ctx`. A run
/// whose base does not turn the pack on records nothing. A run records the statement once,
/// and again after each `retry`. Returns the reason when a capture failed, so the caller
/// asks [`QUESTION`].
pub(crate) fn record(ctx: &CheckCtx) -> Result<Option<String>, Refusal> {
    let base = adlc_packs::changes::base(ctx.state_dir).map_err(refusal)?;
    let Some((settings, storybook)) = visual_check::at_base(ctx.top, &base).map_err(refusal)?
    else {
        return Ok(None);
    };
    let repo = crate::git::discover(ctx.top)?;
    let mut not_run = Vec::new();
    for (_, bytes) in adlc_evidence::read_chain(&repo.top, ctx.run).map_err(evidence)? {
        let st: adlc_evidence::Statement = serde_json::from_slice(&bytes).map_err(|e| {
            Refusal::new(
                "evidence",
                format!("The certificate chain has an unreadable statement: {e}."),
                "Restore the certificate chain, then call done again.",
            )
        })?;
        if st.predicate.step == visual_check::STEP {
            not_run.push(matches!(
                st.predicate.result,
                adlc_evidence::StepResult::NotRun { .. }
            ));
        }
    }
    if !captures_now(&not_run, ctx.answers) {
        return Ok(None);
    }
    let changed =
        adlc_packs::changes::changed_files_in(ctx.top, ctx.state_dir, &base).map_err(refusal)?;
    let rung = visual_check::rung(ctx.top, &settings, storybook.as_ref(), &changed);
    let outcome =
        match visual_capture::capture(ctx.top, &base, &settings, &rung).map_err(refusal)? {
            visual_capture::Captured::NotRun(reason) => Err(reason),
            visual_capture::Captured::Shots(captures) => {
                match visual::compare(
                    &captures,
                    usize::from(settings.retakes),
                    settings.tolerance,
                    |name| settings.masks_for(name),
                ) {
                    Ok(shots) => Ok((captures, shots)),
                    Err(error) => Err(format!(
                        "The capture output is not usable: {}",
                        error.message
                    )),
                }
            }
        };
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let signer = crate::signing::for_run(&repo, &st, ctx.eval)?.signer;
    let signals = crate::signals::load(ctx.state_dir)?
        .map(|s| s.signals.ids())
        .unwrap_or_default();
    let head = adlc_evidence::subject(&repo.top, "HEAD", None).map_err(evidence)?;
    let (captures, shots) = match outcome {
        Ok(found) => found,
        Err(reason) => {
            // Each failed capture records its own statement, also after a `retry`.
            let statement = statement(
                ctx.run,
                head,
                adlc_evidence::StepResult::NotRun {
                    reason: reason.clone(),
                },
                signals,
                vec![],
            );
            adlc_evidence::append_local(&repo.top, ctx.run, statement, &signer)
                .map_err(evidence)?;
            let summary = json!({"rung": rung.name(), "result": "not-run", "reason": reason});
            write_record(ctx.state_dir, &summary)?;
            let _ = crate::state::append_log(
                ctx.state_dir,
                &json!({"event": visual_check::STEP, "rung": rung.name(), "result": "not-run", "reason": reason}),
            );
            // With no rung there is nothing to capture, so no one is asked.
            return Ok((!matches!(rung, visual_check::Rung::None { .. })).then_some(reason));
        }
    };
    let stored = visual::store_shots(&repo.top, ctx.run, &captures).map_err(evidence)?;
    // The record pins the link parts, so the review packet rebuilds links from evidence.
    let links = (!stored.entries.is_empty())
        .then(|| {
            let web = format!(
                "https://github.com/{}",
                crate::pull_request_step::origin_repository(ctx.top)?
            );
            let commit = visual::evidence_commit(&repo.top, ctx.run).ok()??;
            Some(visual::ImageLinks { web, commit })
        })
        .flatten();
    let record = VisualEvidence {
        schema: visual::VISUAL_SCHEMA.into(),
        rung: rung.name().into(),
        tree: head.git_tree.clone(),
        retakes: settings.retakes,
        tolerance: settings.tolerance,
        shots,
        links,
    };
    let entry = visual::store_record(&repo.top, ctx.run, &record).map_err(evidence)?;
    let findings = record.findings().count();
    let result = if findings > 0 {
        adlc_evidence::StepResult::NeedsAttention
    } else {
        adlc_evidence::StepResult::Pass
    };
    let statement = statement(ctx.run, head, result, signals, vec![entry]);
    adlc_evidence::append_local(&repo.top, ctx.run, statement, &signer).map_err(evidence)?;
    let summary = json!({
        "rung": rung.name(),
        "result": if findings > 0 { "needs-attention" } else { "pass" },
        "notice": stored.notice,
        "shots": record.shots.iter().filter(|shot| shot.outcome != ShotOutcome::Same).map(|shot| {
            let (base, head) = record.shot_links(shot);
            json!({
                "name": shot.name,
                "outcome": shot.outcome,
                "changedPixels": shot.changed_pixels,
                "base": base,
                "head": head,
            })
        }).collect::<Vec<_>>(),
    });
    write_record(ctx.state_dir, &summary)?;
    let _ = crate::state::append_log(
        ctx.state_dir,
        &json!({"event": visual_check::STEP, "rung": rung.name(), "result": summary["result"], "findings": findings, "flaky": record.flaky().count()}),
    );
    // A pull request that is already open shows the visual diff now, best effort (contract
    // §6, "`pull-request`: artifacts").
    crate::pull_request_step::artifacts::publish_visual_early(
        ctx.top,
        ctx.state_dir,
        ctx.run,
        ctx.eval.is_some(),
    );
    Ok(None)
}

/// A `visual-check` statement of the change at `head`.
fn statement(
    run: &str,
    head: adlc_evidence::Digest,
    result: adlc_evidence::StepResult,
    signals: Vec<String>,
    evidence: Vec<adlc_evidence::EvidenceRef>,
) -> adlc_evidence::Statement {
    adlc_evidence::Statement {
        _type: adlc_evidence::STATEMENT_TYPE.into(),
        predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
        subject: vec![adlc_evidence::Subject {
            name: "change".into(),
            digest: head,
        }],
        predicate: adlc_evidence::Predicate {
            eval: false,
            ticket: run.into(),
            step: visual_check::STEP.into(),
            result,
            signals,
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence,
            tool: adlc_evidence::Tool {
                version: env!("CARGO_PKG_VERSION").into(),
                policy: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    }
}

fn write_record(dir: &Path, summary: &Value) -> Result<(), Refusal> {
    std::fs::write(dir.join(RECORD_FILE), format!("{summary:#}\n")).map_err(|error| {
        Refusal::new(
            visual_check::STEP,
            format!("Cannot write {RECORD_FILE} in the run folder: {error}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The sentence that the pull request instruction adds for the run's visual check, or `None`
/// when the run has no visual-check outcome to report.
pub(crate) fn sentence(dir: &Path) -> Option<String> {
    let summary: Value =
        serde_json::from_slice(&std::fs::read(dir.join(RECORD_FILE)).ok()?).ok()?;
    if summary["result"] == "not-run" {
        return Some(format!(
            " In the check details, say that the visual check did not run, with this reason: {}",
            summary["reason"].as_str()?
        ));
    }
    let shots = summary["shots"].as_array()?;
    if shots.is_empty() {
        return None;
    }
    let lines: Vec<String> = shots
        .iter()
        .map(|shot| {
            let link = |side: &str| match shot[side].as_str() {
                Some(url) => format!("[{side}]({url})"),
                None => format!("{side}: no image"),
            };
            format!(
                "`{}` {} ({}, {})",
                shot["name"].as_str().unwrap_or("?"),
                shot["outcome"].as_str().unwrap_or("?"),
                link("base"),
                link("head")
            )
        })
        .collect();
    let mut text = format!(
        " In the description, add a folded `<details>` block named \"Visual changes\" that lists each shot with its outcome and image links: {}. A `flaky` shot is a warning only.",
        lines.join("; ")
    );
    if let Some(notice) = summary["notice"].as_str() {
        text.push_str(&format!(" Also say: {notice}"));
    }
    Some(text)
}

#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
mod tests {
    use super::*;
    use crate::testutil::{git, temp_repo};
    use adlc_evidence::{Statement, StepResult};

    /// A synthetic 4x3 PNG of one color.
    fn png(rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 4, 3);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgb.repeat(12)).unwrap();
        writer.finish().unwrap();
        out
    }

    fn write(top: &Path, files: &[(&str, Vec<u8>)]) {
        for (path, bytes) in files {
            let path = top.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    /// A capture command that checks its targets and copies the committed shots of its tree.
    /// So the base side gives the base's shots, and the head side the branch's shots.
    const CAPTURE: &str = r#"set -e
test -n "$ADLC_VISUAL_SIDE"
grep -qx "${EXPECT_TARGET:-/}" "$ADLC_VISUAL_TARGETS"
if [ -f fail ]; then exit 3; fi
for f in shots/*.png; do [ -f "$f" ] && cp "$f" "$ADLC_VISUAL_OUT/"; done
if [ -f "shots/retake-$ADLC_VISUAL_RETAKE/noise.png" ]; then cp "shots/retake-$ADLC_VISUAL_RETAKE/noise.png" "$ADLC_VISUAL_OUT/"; fi
"#;

    /// A started run. The base holds `config` and `base`; the branch then commits `head`.
    fn started(
        label: &str,
        config: Value,
        base: &[(&str, Vec<u8>)],
        head: &[(&str, Vec<u8>)],
    ) -> (crate::testutil::Scratch, String) {
        let repo = temp_repo(label);
        write(
            &repo,
            &[
                (".adlc/config.json", config.to_string().into_bytes()),
                ("capture.sh", CAPTURE.as_bytes().to_vec()),
                ("src/pages/Home.tsx", b"export {};\n".to_vec()),
            ],
        );
        write(&repo, base);
        git(&repo, &["add", "-A"]).unwrap();
        git(&repo, &["commit", "--quiet", "-m", "Synthetic base"]).unwrap();
        let engine = crate::engine::Engine::new(repo.to_path_buf(), crate::steps::stubs());
        let reply = crate::testutil::serve_once(
            &engine,
            &json!({"session":"visual","op":"start","request":"Synthetic page change"}),
        );
        let run = reply["run"].as_str().expect("a started run").to_string();
        write(
            &repo,
            &[("src/pages/Home.tsx", b"export const a = 1;\n".to_vec())],
        );
        write(&repo, head);
        git(&repo, &["add", "-A"]).unwrap();
        git(&repo, &["commit", "--quiet", "-m", "Synthetic change"]).unwrap();
        (repo, run)
    }

    fn run_dir(repo: &Path, run: &str) -> std::path::PathBuf {
        crate::state::run_dir(&crate::git::discover(repo).unwrap().common_dir, run)
    }

    fn record_for(repo: &Path, run: &str) -> Vec<Statement> {
        let dir = run_dir(repo, run);
        let ctx = CheckCtx {
            eval: None,
            top: repo,
            run,
            folder: run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        record(&ctx).unwrap();
        // A second pass of static-checks records nothing new.
        assert_eq!(record(&ctx).unwrap(), None);
        chain(repo, run)
    }

    fn chain(repo: &Path, run: &str) -> Vec<Statement> {
        adlc_evidence::read_chain(repo, run)
            .unwrap()
            .iter()
            .map(|(_, bytes)| serde_json::from_slice(bytes).unwrap())
            .collect()
    }

    /// The results of the chain's visual-check statements, oldest first.
    fn visual_results(repo: &Path, run: &str) -> Vec<&'static str> {
        chain(repo, run)
            .iter()
            .filter(|st| st.predicate.step == "visual-check")
            .map(|st| match st.predicate.result {
                StepResult::Pass => "pass",
                StepResult::NeedsAttention => "needs-attention",
                StepResult::NotRun { .. } => "not-run",
                _ => "other",
            })
            .collect()
    }

    fn answer(text: &str) -> crate::state::Answer {
        crate::state::Answer {
            question: QUESTION.into(),
            text: text.into(),
            reply: None,
            by: Default::default(),
            at: 0,
        }
    }

    fn packs(visual: Value) -> Value {
        let mut packs = adlc_packs::rule_packs::recommended().unwrap();
        packs.push("visual-check".into());
        json!({"signing": {"mode": "unsigned"}, "packs": {"use": packs, "visual-check": visual}})
    }

    fn preview() -> Value {
        packs(json!({"preview": {"command": "sh capture.sh"}, "retakes": 2}))
    }

    fn visual(statements: &[Statement]) -> &Statement {
        let visual: Vec<_> = statements
            .iter()
            .filter(|st| st.predicate.step == "visual-check")
            .collect();
        assert_eq!(visual.len(), 1, "one visual-check statement");
        visual[0]
    }

    fn not_run_reason(statements: &[Statement]) -> String {
        let StepResult::NotRun { reason } = &visual(statements).predicate.result else {
            panic!("{:?}", visual(statements).predicate.result);
        };
        reason.clone()
    }

    /// The evidence record of the visual-check statement, read back and checked by digest.
    fn evidence_record(repo: &Path, run: &str, st: &Statement) -> VisualEvidence {
        let entry = &st.predicate.evidence[0];
        assert_eq!(entry.name, "visual-check");
        let bytes = adlc_evidence::read_evidence(repo, run, entry)
            .unwrap()
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn no_capture_records_not_run_with_the_reason_and_asks_no_one() {
        let (repo, run) = started("visual-step-none", packs(json!({})), &[], &[]);
        let dir = run_dir(&repo, &run);
        let ctx = CheckCtx {
            eval: None,
            top: &repo,
            run: &run,
            folder: &run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        assert_eq!(record(&ctx).unwrap(), None);
        let reason = not_run_reason(&chain(&repo, &run));
        assert!(reason.contains("sets no capture command"), "{reason}");
        let sentence = sentence(&run_dir(&repo, &run)).unwrap();
        assert!(sentence.contains("did not run"), "{sentence}");
    }

    #[test]
    fn a_base_without_the_pack_records_nothing() {
        let (repo, run) = started(
            "visual-step-off",
            json!({"signing": {"mode": "unsigned"}}),
            &[],
            &[],
        );
        let statements = record_for(&repo, &run);
        assert!(
            statements
                .iter()
                .all(|st| st.predicate.step != "visual-check")
        );
        assert_eq!(sentence(&run_dir(&repo, &run)), None);
    }

    #[cfg(unix)]
    #[test]
    fn preview_rung_a_changed_shot_is_a_stable_finding() {
        let (repo, run) = started(
            "visual-step-changed",
            preview(),
            &[
                ("shots/home.png", png([0, 0, 0])),
                ("shots/footer.png", png([9, 9, 9])),
            ],
            &[("shots/home.png", png([200, 0, 0]))],
        );
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/project.git",
            ],
        )
        .unwrap();
        let statements = record_for(&repo, &run);
        let st = visual(&statements);
        assert_eq!(st.predicate.result, StepResult::NeedsAttention);
        let record = evidence_record(&repo, &run, st);
        assert_eq!(record.rung, "preview");
        let outcomes: Vec<_> = record
            .shots
            .iter()
            .map(|s| (s.name.as_str(), s.outcome))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("footer", ShotOutcome::Same),
                ("home", ShotOutcome::Changed)
            ]
        );
        // Every image is on the evidence ref and matches its digest.
        for digest in record
            .shots
            .iter()
            .flat_map(|s| s.base.iter().chain(&s.head))
        {
            let entry = adlc_evidence::EvidenceRef {
                name: "screenshot".into(),
                digest: digest.clone(),
            };
            assert!(
                adlc_evidence::read_evidence(&repo, &run, &entry)
                    .unwrap()
                    .is_some()
            );
        }
        // The images are never committed to the working branch.
        let tracked = adlc_conformance::test_env::git()
            .args(["ls-files", "--", "*.png"])
            .current_dir(&*repo)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&tracked.stdout).lines().count(),
            2,
            "only the fixture's own shots are tracked"
        );
        let sentence = sentence(&run_dir(&repo, &run)).unwrap();
        assert!(sentence.contains("`home` changed"), "{sentence}");
        // The links name the evidence commit and the content address of each image.
        // The record pins the evidence commit that holds the images.
        let commit = record.links.as_ref().unwrap().commit.clone();
        let home = record.shots.iter().find(|s| s.name == "home").unwrap();
        for digest in [&home.base[0], &home.head[0]] {
            let hex = digest.strip_prefix("sha256:").unwrap();
            let held = adlc_conformance::test_env::git()
                .args(["cat-file", "-e", &format!("{commit}:sha256/{hex}")])
                .current_dir(&*repo)
                .status()
                .unwrap();
            assert!(held.success(), "{commit} holds {hex}");
            let url =
                format!("https://github.com/example/project/blob/{commit}/sha256/{hex}?raw=true");
            assert!(sentence.contains(&url), "{sentence}");
        }
        // The visual diff artifact inlines both images of the changed shot, read back from
        // the evidence ref, and leaves out the shot that is the same.
        let page = crate::pull_request_step::visual_report::VisualPage::read(
            &repo,
            &run_dir(&repo, &run),
            &run,
        )
        .unwrap();
        assert_eq!(page.same, 1);
        let shots: Vec<_> = page
            .shots
            .iter()
            .map(|s| (s.name.as_str(), s.base.clone(), s.head.clone()))
            .collect();
        assert_eq!(
            shots,
            [("home", Some(png([0, 0, 0])), Some(png([200, 0, 0])))]
        );
        let instruction = crate::pull_request_step::instruction(
            &run_dir(&repo, &run),
            "Open the pull request.".into(),
            false,
            &[],
            &[],
            false,
        );
        assert!(instruction.contains("Visual changes"), "{instruction}");
        assert!(!sentence.contains("footer"), "{sentence}");
    }

    #[cfg(unix)]
    #[test]
    fn preview_rung_a_flaky_shot_only_warns() {
        let noise = [
            ("shots/home.png", png([0, 0, 0])),
            ("shots/retake-1/noise.png", png([1, 1, 1])),
            ("shots/retake-2/noise.png", png([2, 2, 2])),
        ];
        let (repo, run) = started("visual-step-flaky", preview(), &noise, &[]);
        let statements = record_for(&repo, &run);
        let st = visual(&statements);
        assert_eq!(st.predicate.result, StepResult::Pass);
        let record = evidence_record(&repo, &run, st);
        assert_eq!(
            record.flaky().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["noise"]
        );
        let sentence = sentence(&run_dir(&repo, &run)).unwrap();
        assert!(sentence.contains("`noise` flaky"), "{sentence}");
        assert!(sentence.contains("warning only"), "{sentence}");
    }

    #[cfg(unix)]
    #[test]
    fn stories_rung_passes_the_story_files_as_targets() {
        let mut use_ = adlc_packs::rule_packs::recommended().unwrap();
        use_.extend(["storybook".into(), "visual-check".into()]);
        let config = json!({"signing": {"mode": "unsigned"}, "packs": {"use": use_,
            "storybook": {"build": "true"},
            "visual-check": {"stories": "env EXPECT_TARGET=src/components/Button.stories.tsx sh capture.sh", "retakes": 2}}});
        let (repo, run) = started(
            "visual-step-stories",
            config,
            &[
                ("src/components/Button.tsx", b"export {};\n".to_vec()),
                (
                    "src/components/Button.stories.tsx",
                    b"export {};\n".to_vec(),
                ),
                ("shots/button.png", png([0, 0, 0])),
            ],
            &[
                (
                    "src/components/Button.tsx",
                    b"export const b = 1;\n".to_vec(),
                ),
                ("shots/button.png", png([0, 90, 0])),
            ],
        );
        let statements = record_for(&repo, &run);
        let st = visual(&statements);
        assert_eq!(st.predicate.result, StepResult::NeedsAttention);
        assert_eq!(evidence_record(&repo, &run, st).rung, "stories");
    }

    /// A failed capture records `not-run` and asks. Each row: the owner's answers so far,
    /// whether `record` asks, and the chain's visual-check results after it.
    #[cfg(unix)]
    #[test]
    fn a_failing_capture_asks_the_owner_and_retry_captures_again() {
        let (repo, run) = started(
            "visual-step-fail",
            preview(),
            &[("shots/home.png", png([0, 0, 0]))],
            &[("fail", b"x".to_vec())],
        );
        let dir = run_dir(&repo, &run);
        type Row = (
            &'static str,
            &'static [&'static str],
            bool,
            &'static [&'static str],
        );
        let rows: &[Row] = &[
            ("first capture fails and asks", &[], true, &["not-run"]),
            ("unanswered asks no second time", &[], false, &["not-run"]),
            (
                "retry that fails asks again",
                &["retry"],
                true,
                &["not-run", "not-run"],
            ),
            (
                "a used retry captures no more",
                &["retry"],
                false,
                &["not-run", "not-run"],
            ),
            (
                "continue captures no more",
                &["retry", "continue"],
                false,
                &["not-run", "not-run"],
            ),
        ];
        for (name, answers, asks, results) in rows {
            let answers: Vec<_> = answers.iter().map(|text| answer(text)).collect();
            let ctx = CheckCtx {
                eval: None,
                top: &repo,
                run: &run,
                folder: &run,
                state_dir: &dir,
                answers: &answers,
                on_done: true,
            };
            let reason = record(&ctx).unwrap();
            assert_eq!(reason.is_some(), *asks, "{name}");
            if let Some(reason) = reason {
                assert!(
                    reason.contains("exited with code 3 on the head side"),
                    "{name}: {reason}"
                );
            }
            assert_eq!(visual_results(&repo, &run), *results, "{name}");
        }
        // The owner fixes the cause and answers retry: the capture runs and replaces the
        // not-run statement.
        git(&repo, &["rm", "--quiet", "fail"]).unwrap();
        git(&repo, &["commit", "--quiet", "-m", "Synthetic fix"]).unwrap();
        let answers = [answer("retry"), answer("retry")];
        let ctx = CheckCtx {
            eval: None,
            top: &repo,
            run: &run,
            folder: &run,
            state_dir: &dir,
            answers: &answers,
            on_done: true,
        };
        assert_eq!(record(&ctx).unwrap(), None);
        assert_eq!(visual_results(&repo, &run), ["not-run", "not-run", "pass"]);
        assert_eq!(
            record(&ctx).unwrap(),
            None,
            "a capture that worked runs once"
        );
        assert_eq!(visual_results(&repo, &run).len(), 3);
        let crate::steps::Outcome::Ask { questions } = question("The command failed.") else {
            panic!("the question is an owner question");
        };
        assert_eq!(questions[0].id, "not-run-visual-check");
        assert_eq!(questions[0].options, ["retry", "continue", "stop"]);
    }
}

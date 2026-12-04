//! The opt-in `visual-check` pack after `static-checks` (contract §11.2, "Visual-check pack").
//!
//! The pack's settings come from the run base's config. The core chooses the capture rung,
//! runs the pack's capture command, compares the PNG files and stores them on the evidence
//! ref. A stable difference gives a `needs-attention` statement: a finding for the reviewer
//! and the owner. A flaky shot only warns. A rung that cannot capture records `not-run` with
//! its reason. The step never asks a person and never blocks the run; the gate accepts the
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

/// Record the pack's statement for the passing `static-checks` of the run in `ctx`. A run
/// whose base does not turn the pack on records nothing. A run records the statement once.
pub(crate) fn record(ctx: &CheckCtx) -> Result<(), Refusal> {
    let base = adlc_packs::changes::base(ctx.state_dir).map_err(refusal)?;
    let Some((settings, storybook)) = visual_check::at_base(ctx.top, &base).map_err(refusal)?
    else {
        return Ok(());
    };
    let repo = crate::git::discover(ctx.top)?;
    for (_, bytes) in adlc_evidence::read_chain(&repo.top, ctx.run).map_err(evidence)? {
        let st: adlc_evidence::Statement = serde_json::from_slice(&bytes).map_err(|e| {
            Refusal::new(
                "evidence",
                format!("The certificate chain has an unreadable statement: {e}."),
                "Restore the certificate chain, then call done again.",
            )
        })?;
        if st.predicate.step == visual_check::STEP {
            return Ok(());
        }
    }
    let changed = adlc_packs::changes::changed_files(ctx.top, &base).map_err(refusal)?;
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
    let (captures, shots) = match outcome {
        Ok(found) => found,
        Err(reason) => {
            adlc_evidence::not_run(&adlc_evidence::NotRun {
                repo: &repo.top,
                ticket: ctx.run,
                step: visual_check::STEP,
                reason: &reason,
                signals: &signals,
                signer: &signer,
            })
            .map_err(evidence)?;
            let summary = json!({"rung": rung.name(), "result": "not-run", "reason": reason});
            write_record(ctx.state_dir, &summary)?;
            let _ = crate::state::append_log(
                ctx.state_dir,
                &json!({"event": visual_check::STEP, "rung": rung.name(), "result": "not-run", "reason": reason}),
            );
            return Ok(());
        }
    };
    let head = adlc_evidence::subject(&repo.top, "HEAD", None).map_err(evidence)?;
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
    let statement = adlc_evidence::Statement {
        _type: adlc_evidence::STATEMENT_TYPE.into(),
        predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
        subject: vec![adlc_evidence::Subject {
            name: "change".into(),
            digest: head,
        }],
        predicate: adlc_evidence::Predicate {
            eval: false,
            ticket: ctx.run.into(),
            step: visual_check::STEP.into(),
            result,
            signals,
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![entry],
            tool: adlc_evidence::Tool {
                version: env!("CARGO_PKG_VERSION").into(),
                policy: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    };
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
    Ok(())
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
mod tests {
    use super::*;
    use crate::testutil::temp_repo;
    use adlc_evidence::{Statement, StepResult};

    fn git(dir: &Path, args: &[&str]) {
        let status = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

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
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "--quiet", "-m", "Synthetic base"]);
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
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "--quiet", "-m", "Synthetic change"]);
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
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        record(&ctx).unwrap();
        // A second pass of static-checks records nothing new.
        record(&ctx).unwrap();
        adlc_evidence::read_chain(repo, run)
            .unwrap()
            .iter()
            .map(|(_, bytes)| serde_json::from_slice(bytes).unwrap())
            .collect()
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
    fn no_capture_records_not_run_with_the_reason() {
        let (repo, run) = started("visual-step-none", packs(json!({})), &[], &[]);
        let reason = not_run_reason(&record_for(&repo, &run));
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
        );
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
        let instruction = crate::pull_request_step::instruction(
            &run_dir(&repo, &run),
            "Open the pull request.".into(),
            false,
        );
        assert!(instruction.contains("Visual changes"), "{instruction}");
        assert!(!sentence.contains("footer"), "{sentence}");
    }

    #[cfg(unix)]
    #[test]
    fn preview_rung_an_unchanged_shot_gives_no_finding() {
        let (repo, run) = started(
            "visual-step-same",
            preview(),
            &[("shots/home.png", png([0, 0, 0]))],
            &[],
        );
        let statements = record_for(&repo, &run);
        let st = visual(&statements);
        assert_eq!(st.predicate.result, StepResult::Pass);
        assert_eq!(evidence_record(&repo, &run, st).findings().count(), 0);
        assert_eq!(sentence(&run_dir(&repo, &run)), None);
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

    #[cfg(unix)]
    #[test]
    fn a_failing_capture_records_not_run_and_asks_no_one() {
        let (repo, run) = started(
            "visual-step-fail",
            preview(),
            &[("shots/home.png", png([0, 0, 0]))],
            &[("fail", b"x".to_vec())],
        );
        let reason = not_run_reason(&record_for(&repo, &run));
        assert!(
            reason.contains("exited with code 3 on the head side"),
            "{reason}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn capture_output_with_a_bad_file_records_not_run() {
        let (repo, run) = started(
            "visual-step-bad-file",
            preview(),
            &[("shots/Home Page.png", png([0, 0, 0]))],
            &[],
        );
        let reason = not_run_reason(&record_for(&repo, &run));
        assert!(reason.contains("not usable"), "{reason}");
    }
}

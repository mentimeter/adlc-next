use super::{Ty, check_fields, opt, req};
use serde_json::Value;

pub(super) fn entry(v: &Value) -> Result<(), String> {
    check_fields(
        &v["facts"],
        &[
            req("detached", Ty::Bool),
            req("openRun", Ty::Bool),
            req("dirty", Ty::Bool),
            opt("unbornHead", Ty::Bool),
            req("originHead", Ty::Bool),
            opt("defaultBranch", Ty::NonEmptyStr),
            req("mergeBaseCount", Ty::Count),
            req("commitsAhead", Ty::Count),
            req("patchId", Ty::Bool),
            opt("setupOnly", Ty::Bool),
            opt("stoppedRun", Ty::NonEmptyStr),
            req("otherTicket", Ty::Bool),
        ],
        "facts",
    )?;
    super::check_type(
        &v["expect"],
        Ty::OneOf(&[
            "ok",
            "detached-head",
            "run-open",
            "uncommitted-changes",
            "retroactive-no-base",
            "retroactive-on-default-branch",
            "retroactive-many-bases",
            "no-retroactive",
            "retroactive-stopped-run",
            "retroactive-has-ticket",
        ]),
    )
}

pub(super) fn owner(v: &Value) -> Result<(), String> {
    let host = &v["host"];
    check_fields(
        host,
        &[
            req("status", Ty::OneOf(&["ok", "not-found", "error"])),
            req("token", Ty::Bool),
            req("githubOrigin", Ty::Bool),
            req("repository", Ty::NonEmptyStr),
            req("pullRequests", Ty::List),
            req("reviews", Ty::List),
            req("reviewPages", Ty::List),
            opt("samePatch", Ty::List),
        ],
        "host",
    )?;
    for pr in host["pullRequests"].as_array().unwrap() {
        check_fields(
            pr,
            &[
                req("number", Ty::Count),
                req("state", Ty::OneOf(&["open", "closed"])),
                req("author", Ty::NonEmptyStr),
                req("draft", Ty::Bool),
                req("headRepo", Ty::NonEmptyStr),
                req("headBranch", Ty::NonEmptyStr),
            ],
            "pullRequests[]",
        )?;
    }
    for review in host["reviews"].as_array().unwrap() {
        check_fields(
            review,
            &[
                req("id", Ty::Count),
                req("login", Ty::Str),
                req(
                    "state",
                    Ty::OneOf(&[
                        "APPROVED",
                        "CHANGES_REQUESTED",
                        "DISMISSED",
                        "COMMENTED",
                        "PENDING",
                    ]),
                ),
                req("commit", Ty::NonEmptyStr),
                req("userType", Ty::OneOf(&["User", "Bot"])),
                req("submittedOrder", Ty::Count),
            ],
            "reviews[]",
        )?;
    }
    let pages = host["reviewPages"].as_array().unwrap();
    if pages.len() > 3 || pages.iter().any(|n| n.as_u64().is_none_or(|n| n > 100)) {
        return Err("reviewPages holds at most three page lengths, each at most 100".into());
    }
    check_fields(
        &v["expect"],
        &[
            req("kind", Ty::OneOf(&["pr-approvers", "runner"])),
            req("approvers", Ty::StrList),
            req("staleApprovers", Ty::StrList),
            req("changesRequested", Ty::StrList),
            opt("author", Ty::NonEmptyStrOrNull),
            opt("pushes", Ty::NonEmptyStrOrNull),
            opt(
                "reason",
                Ty::OneOf(&[
                    "no-token",
                    "no-github-origin",
                    "host-error",
                    "head-not-pushed",
                    "no-open-pull-request",
                    "several-pull-requests",
                    "too-many-reviews",
                    "no-approval-of-head",
                ]),
            ),
        ],
        "expect",
    )?;
    let runner = v["expect"]["kind"] == "runner";
    if runner != v["expect"].get("reason").is_some()
        || runner != v["expect"]["approvers"].as_array().unwrap().is_empty()
    {
        return Err("only runner has a reason and no approvers".into());
    }
    Ok(())
}

pub(super) fn intent(v: &Value) -> Result<(), String> {
    for commit in v["commits"].as_array().unwrap() {
        check_fields(
            commit,
            &[
                req("message", Ty::Str),
                req("authorType", Ty::OneOf(&["User", "Bot"])),
                req("author", Ty::NonEmptyStr),
                req("merge", Ty::Bool),
            ],
            "commits[]",
        )?;
    }
    check_fields(
        &v["expect"],
        &[
            req("source", Ty::OneOf(&["pull-request", "commits", "none"])),
            req("words", Ty::StrList),
        ],
        "expect",
    )?;
    let words = v["expect"]["words"].as_array().unwrap();
    let mut unique = std::collections::BTreeSet::new();
    for word in words {
        let word = word.as_str().unwrap();
        if word.chars().count() < 3 || word != word.to_lowercase() || !unique.insert(word) {
            return Err("words must be distinct lowercase words of at least three letters".into());
        }
    }
    if (v["expect"]["source"] == "none") == (words.len() >= 5) {
        return Err("intent sources need five distinct cleaned words; none has fewer".into());
    }
    Ok(())
}

pub(super) fn config_only(v: &Value) -> Result<(), String> {
    for file in v["files"].as_array().unwrap() {
        check_fields(
            file,
            &[
                req("path", Ty::NonEmptyStr),
                req("status", Ty::OneOf(&["A", "M", "D", "R", "T"])),
                opt("from", Ty::NonEmptyStr),
                opt("binary", Ty::Bool),
                opt("mode", Ty::Bool),
                opt("symlink", Ty::Bool),
                opt("generated", Ty::Bool),
            ],
            "files[]",
        )?;
        if (file["status"] == "R") != file.get("from").is_some() {
            return Err("only a rename needs from".into());
        }
    }
    Ok(())
}

pub(super) fn proof(v: &Value) -> Result<(), String> {
    let mut runs = vec![&v["runA"], &v["runB"]];
    if let Some(c) = v.get("runC") {
        check_fields(
            c,
            &[req("base", Ty::Obj), req("withTests", Ty::Obj)],
            "runC",
        )?;
        runs.extend([&c["base"], &c["withTests"]]);
    }
    for run in runs {
        check_fields(
            run,
            &[
                req(
                    "exit",
                    if run["exit"].is_null() {
                        Ty::Null
                    } else {
                        Ty::Count
                    },
                ),
                req("timeout", Ty::Bool),
                req("reportedTestFailure", Ty::Bool),
                opt("noTestRan", Ty::Bool),
                opt("failedTests", Ty::StrList),
                opt("log", Ty::Obj),
            ],
            "run",
        )?;
    }
    check_fields(
        &v["expect"],
        &[
            req(
                "result",
                Ty::OneOf(&[
                    "proof",
                    "base-proof-passes-on-base",
                    "base-proof-passes-at-head",
                    "base-proof-red-at-head",
                    "base-proof-repair-missing",
                    "base-proof-repair-red-at-head",
                    "base-proof-base-red",
                    "base-proof-command-failed",
                    "base-proof-no-test-ran",
                    "base-proof-no-test-report",
                    "base-proof-timeout",
                    "base-proof-signal",
                    "base-proof-no-tests",
                ]),
            ),
            opt(
                "kind",
                Ty::OneOf(&[
                    "test-report",
                    "no-test-report",
                    "no-tests-required",
                    "config-only-no-test",
                    "new-failure-on-red-base",
                    "preserved-behaviour",
                ]),
            ),
        ],
        "expect",
    )?;
    if (v["expect"]["result"] == "proof") != v["expect"].get("kind").is_some() {
        return Err("only proof has a kind".into());
    }
    Ok(())
}

pub(super) fn quality_repairs(v: &Value) -> Result<(), String> {
    match v["step"].as_str() {
        Some("plan") => {
            check_fields(
                &v["expect"],
                &[
                    req("result", Ty::OneOf(&["pass", "retro-repair-tests-missing"])),
                    opt("repairTests", Ty::StrList),
                ],
                "expect",
            )?;
            if v["expect"].get("repairTests").is_some() && v["expect"]["result"] != "pass" {
                return Err("only a passing plan names repairTests".into());
            }
            Ok(())
        }
        Some("base-proof") => {
            check_fields(
                &v["expect"],
                &[
                    req(
                        "result",
                        Ty::OneOf(&[
                            "base-proof-proceed",
                            "base-proof-repair-missing",
                            "base-proof-repair-red-at-head",
                        ]),
                    ),
                    opt("missing", Ty::StrList),
                    opt("headRun", Ty::Bool),
                ],
                "expect",
            )?;
            if (v["expect"]["result"] == "base-proof-repair-missing")
                != v["expect"].get("missing").is_some()
            {
                return Err("only base-proof-repair-missing names the missing paths".into());
            }
            if (v["expect"]["result"] == "base-proof-repair-missing")
                && v["expect"].get("headRun").is_some()
            {
                return Err("base-proof-repair-missing runs no head test".into());
            }
            Ok(())
        }
        Some("practice") => {
            check_fields(
                &v["practice"],
                &[
                    req("id", Ty::NonEmptyStr),
                    opt("hasPlan", Ty::Bool),
                    opt("planHeading", Ty::NonEmptyStr),
                    opt("planActions", Ty::StrList),
                    opt("hasMeasure", Ty::Bool),
                    opt("mode", Ty::OneOf(&["enforce", "report"])),
                    opt("at", Ty::OneOf(&["after-review", "static-checks"])),
                    opt("gate", Ty::OneOf(&["advisory", "require"])),
                    opt("filesPaths", Ty::StrList),
                    opt("filesRegistries", Ty::StrList),
                    opt("proofFiles", Ty::StrList),
                    opt("targets", Ty::StrList),
                    opt("targetsAdded", Ty::Bool),
                    opt("hasReview", Ty::Bool),
                ],
                "practice",
            )?;
            check_fields(
                &v["expect"],
                &[
                    req("enforced", Ty::Bool),
                    opt("hintContains", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if v["expect"]["enforced"] == false && v["expect"].get("hintContains").is_some() {
                return Err("only an enforced practice has a hint".into());
            }
            Ok(())
        }
        _ => Err("step must be plan, base-proof or practice".into()),
    }
}

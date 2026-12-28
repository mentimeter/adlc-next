//! Deterministic vector boundary. All judgments use the scripted provider.
use crate::*;
use adlc_models::{ModelReply, ProviderError, ScriptedProvider, Usage};
use serde_json::{Value, json};
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}
/// The diff that a vector's `files`, `baseLinks`, `baseRuleImports` and `basePaths` describe.
fn diff_of(v: &Value) -> Diff {
    Diff {
        files: v["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| FileChange {
                path: f["path"].as_str().unwrap_or("").into(),
                status: match f["status"].as_str() {
                    Some("A") => Status::Added,
                    Some("D") => Status::Deleted,
                    Some("R") => Status::Renamed {
                        from: f["from"].as_str().unwrap_or("").into(),
                    },
                    Some("T") => Status::ModeOnly,
                    _ => Status::Modified,
                },
                old: f["old"].as_str().map(String::from),
                new: f["new"].as_str().map(String::from),
                binary: f["binary"] == true,
                mode_changed: f["mode"] == true,
                symlink_changed: false,
                old_link: ["old", "both"].contains(&f["link"].as_str().unwrap_or("")),
                new_link: ["new", "both"].contains(&f["link"].as_str().unwrap_or("")),
                generated: f["generated"] == true,
                same_bytes: false,
            })
            .collect(),
        base_links: v["baseLinks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| {
                (
                    l["path"].as_str().unwrap_or("").into(),
                    l["target"].as_str().unwrap_or("").into(),
                )
            })
            .collect(),
        base_rule_imports: v["baseRuleImports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_str().map(String::from))
            .collect(),
        base_paths: v["basePaths"].as_array().and_then(|paths| {
            paths
                .iter()
                .map(|path| path.as_str().map(String::from))
                .collect()
        }),
        generated_rename_sources: v["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| file["status"] == "R" && file["generatedFrom"] == true)
            .filter_map(|file| file["from"].as_str().map(String::from))
            .collect(),
    }
}
/// The provider error that a vector's `judge.error` kind names.
fn judge_error(kind: &str) -> ProviderError {
    match kind {
        "http" => ProviderError::Http {
            status: 500,
            body: "synthetic server error".into(),
        },
        "bad-reply" => ProviderError::BadReply {
            message: "synthetic reply that is not JSON".into(),
            usage: None,
            next: "Run the step again.",
        },
        _ => ProviderError::NoKey,
    }
}
/// The rules of `baseConfig` in `v`, with the cap of `policyConfig`, the organisation policy
/// that the base config names (contract §12, "Organisation cap"). A policy with invalid signal
/// rules gives the closed cap, as in ADLC.
fn base_rules(v: &Value) -> Result<RepoRules, ConfigError> {
    let base = RepoRules::from_config_json(v.get("baseConfig").map(Value::to_string).as_deref())?;
    Ok(match v.get("policyConfig") {
        None => base,
        Some(policy) => base.capped(
            RepoRules::from_config_json(Some(&policy.to_string()))
                .map(|org| org.cap)
                .unwrap_or_else(|_| LevelCap::closed()),
        ),
    })
}
pub fn rules_reply(v: &Value) -> Value {
    if v["baseConfigUnreadable"] == true {
        return json!({"id":v["id"],"signals":[],"judgeAsked":[],"error":"base-config-unreadable"});
    }
    let config = |key| RepoRules::from_config_json(v.get(key).map(Value::to_string).as_deref());
    let mut repo =
        match base_rules(v).and_then(|base| config("config").map(|current| base.union(current))) {
            Ok(r) => r,
            Err(_) => {
                return json!({"id":v["id"],"signals":[],"judgeAsked":[],"error":"config-invalid"});
            }
        };
    // The proof file globs that the packs of each read give (contract §5, "Paths that change no
    // behavior"). A config never holds them.
    repo.verification = v["proofGlobs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(strings)
        .collect();
    let diff = diff_of(v);
    let request = v["request"].as_str().unwrap_or("");
    let mut outcome = match v["phase"].as_str() {
        Some("request") => request_rules(request, &repo),
        Some("plan") => RuleOutcome {
            raised: plan_rules(
                &strings(&v["questions"]),
                &strings(&v["plannerSignals"])
                    .iter()
                    .filter_map(|id| {
                        SignalId::parse(id).map(|id| Signal {
                            id,
                            from: Source::Request,
                            reason: "planner".into(),
                        })
                    })
                    .collect::<Vec<_>>(),
            ),
            undecided: vec![],
        },
        Some("spec") => RuleOutcome {
            raised: spec_path_signals(v["spec"].as_str().unwrap_or(""), &repo),
            undecided: vec![],
        },
        Some("scope") => RuleOutcome {
            raised: scope_path_signals(&strings(&v["scope"]), &strings(&v["tracked"]), &repo)
                .into_iter()
                .map(|(_, signal)| signal)
                .collect(),
            undecided: vec![],
        },
        // The scans of one run: the diff from the run base to the head, and the spec and scope
        // scans. A `recorded` list is the diff from the run base to the recorded head of a
        // retroactive run (contract §5, "Instruction documents").
        Some("scan") => {
            let instruction_paths = v
                .get("recorded")
                .map(|recorded| {
                    retroactive_instruction_paths(&diff_of(&json!({ "files": recorded })), &repo)
                })
                .unwrap_or_default();
            let mut outcome = diff_rules(&diff, &repo);
            if let Some(spec) = v["spec"].as_str() {
                outcome
                    .raised
                    .extend(spec_path_signals_except(spec, &repo, &instruction_paths));
            }
            outcome.raised.extend(
                scope_path_signals_except(
                    &strings(&v["scope"]),
                    &strings(&v["tracked"]),
                    &repo,
                    &instruction_paths,
                )
                .into_iter()
                .map(|(_, signal)| signal),
            );
            outcome
        }
        Some("wide") => {
            let tests = strings(&v["tests"]);
            let paths = strings(&v["manifests"]);
            let manifests = manifest_dirs(paths.iter().map(String::as_str));
            let unreadable = v["manifestsUnreadable"] == true;
            RuleOutcome {
                raised: wide_signals(
                    &diff,
                    &repo,
                    &|path| tests.iter().any(|t| t == path),
                    (!unreadable).then_some(&manifests),
                ),
                undecided: vec![],
            }
        }
        _ => diff_rules(&diff, &repo),
    };
    let result = if let Some(kind) = v["judge"]["error"].as_str() {
        Err(judge_error(kind))
    } else if v.get("judge").is_none() {
        Err(ProviderError::NoKey)
    } else {
        Ok(ModelReply {
            answer: v["judge"].clone(),
            usage: Usage {
                tokens_in: 0,
                tokens_out: 0,
                cost_usd: None,
            },
            model: "synthetic/model".into(),
            id: None,
        })
    };
    let provider = ScriptedProvider::new(vec![result]);
    let config = match adlc_models::ModelsConfig::from_config_json(
        v.get("config").map(Value::to_string).as_deref(),
    ) {
        Ok(config) => config,
        Err(_) => {
            return json!({"id":v["id"],"signals":[],"judgeAsked":[],"error":"config-invalid"});
        }
    };
    let mut outside_facts = None;
    if v["judgeRoute"] == "none" {
        let scope = match v["scopeUnreadable"].as_str() {
            Some(cause) => ScopeFacts::Unreadable(cause.into()),
            None => ScopeFacts::Read(
                v["scopeFiles"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(path, text)| (path.clone(), text.as_str().unwrap_or("").into()))
                    .collect(),
            ),
        };
        outside_facts = without_judge(request, &mut outcome, &scope);
    }
    let mut signals = SignalSet::default();
    signals.merge(outcome.raised);
    let from = if v["phase"] == "request" {
        Source::Request
    } else {
        Source::Diff
    };
    if v["judgeRoute"] == "none" {
        signals.merge(judge::decide(
            &outcome.undecided,
            from,
            Err(ProviderError::NoKey),
        ));
        signals.merge_chain(strings(&v["chainSignals"]));
        let mut reply = json!({"id":v["id"],"signals":signals,"judgeAsked":outcome.undecided.iter().map(|u|u.id.as_str()).collect::<Vec<_>>(),"judgeModel":null,"judgeCalls":0});
        if let Some(facts) = outside_facts {
            reply["outsideFacts"] = json!(facts);
        }
        return reply;
    }
    if v["judgeRoute"] == "harness" {
        signals.merge(judge::checked(
            &outcome.undecided,
            from,
            v["harnessReply"].as_str(),
        ));
        signals.merge_chain(strings(&v["chainSignals"]));
        let (packet, _) = judge::packet(&outcome.undecided, request, &diff);
        let data: Value = serde_json::from_str(packet.split_once('\n').unwrap().1).unwrap();
        let questions: serde_json::Map<String, Value> = data["undecided"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["signal"].as_str().unwrap().to_string(),
                    item["question"].clone(),
                )
            })
            .collect();
        return json!({"id":v["id"],"signals":signals,"judgeAsked":outcome.undecided.iter().map(|u|u.id.as_str()).collect::<Vec<_>>(),"judgeQuestions":questions,"judgeModel":null,"judgeCalls":0});
    }
    let judged = judge::ask(
        &provider,
        &config,
        None,
        &outcome.undecided,
        from,
        request,
        &diff,
    );
    let model = judged
        .model
        .as_ref()
        .map(|model| model.as_str().to_string());
    signals.merge(judged);
    signals.merge_chain(strings(&v["chainSignals"]));
    json!({"id":v["id"],"signals":signals,"judgeAsked":outcome.undecided.iter().map(|u|u.id.as_str()).collect::<Vec<_>>(),"judgeModel":model,"judgeCalls":provider.requests().len()})
}
/// The gated signals on a chain that the latest plan approval does not record: the run
/// raised them after it (contract §5, "Signals after approval"). With a `schedule` and its
/// `open` step, the reply also holds the run's new `steps` when these signals arrive.
pub fn approval_reply(v: &Value) -> Value {
    let present = strings(&v["signals"]);
    let missing = steps::not_approved(
        present.iter().filter_map(|id| SignalId::parse(id)),
        &strings(&v["approved"]),
    );
    let mut reply = json!({
        "id": v["id"],
        "notApproved": missing.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
    });
    if v["schedule"].is_array() {
        let mut set = SignalSet::default();
        set.merge(present.iter().filter_map(|id| {
            SignalId::parse(id).map(|id| Signal {
                id,
                from: Source::Diff,
                reason: "vector".into(),
            })
        }));
        let available = strings(&v["available"]);
        let refs: Vec<_> = available.iter().map(String::as_str).collect();
        let derived = steps::derive(&set, &refs);
        let open = usize::try_from(v["open"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
        let held = strings(&v["schedule"]);
        // A late practice with a `plan` section replaces the rescheduling by the signals
        // (contract §5, "A late practice").
        let amended = (v["latePractices"].as_u64().unwrap_or(0) > 0)
            .then(|| {
                steps::after_late_practice(&held, open, |id| available.iter().any(|a| a == id))
            })
            .flatten();
        reply["steps"] = json!(amended.unwrap_or_else(|| steps::reschedule_with_build(
            &held,
            open,
            &derived.steps,
            false,
        )));
    }
    reply
}
/// The effective human gate table of a repository and an organisation section.
pub fn gates_reply(v: &Value) -> Value {
    let section = |key: &str| {
        v.get(key)
            .map(|section| gates::HumanGates::from_config(&json!({ gates::KEY: section })))
            .transpose()
            .map(Option::flatten)
    };
    let (Ok(repository), Ok(organisation)) = (section("repository"), section("organisation"))
    else {
        return json!({"id": v["id"], "error": "config-invalid"});
    };
    let table = gates::effective(repository.as_ref(), organisation.as_ref());
    let values: serde_json::Map<String, Value> = table
        .gates
        .iter()
        .map(|row| (row.gate.clone(), json!(row.value)))
        .collect();
    json!({
        "id": v["id"],
        "configured": table.configured,
        "level": table.level,
        "values": values,
        "remoteApprovalRequired": table.remote_approval_required,
        "ownerCountersignRequired": table.owner_countersign_required,
        "promptApprovalAllowed": table.prompt_approval_allowed,
        "proxyAnswersAllowed": table.proxy_answers_allowed,
        "chatApprovalAllowed": table.chat_approval_allowed,
        "leaderAnswersAllowed": table.leader_answers_allowed,
        "githubApproval": gates::github_approval(
            table.configured.then_some(&table),
            &strings(&v["changed"]),
        ),
    })
}
/// Which human gate a grant opens (contract §12, "Run grants"). Without `grant`, the run
/// holds no grant. The signature is not part of these vectors.
pub fn grants_reply(v: &Value) -> Value {
    let Ok(repository) = v
        .get("repository")
        .map(|section| gates::HumanGates::from_config(&json!({ gates::KEY: section })))
        .transpose()
        .map(Option::flatten)
    else {
        return json!({"id": v["id"], "error": "config-invalid"});
    };
    // The organisation policy's own section, and the path that the repository config
    // names for that file.
    let Ok(organisation) = v
        .get("organisation")
        .map(|section| gates::HumanGates::from_config(&json!({ gates::KEY: section })))
        .transpose()
        .map(Option::flatten)
    else {
        return json!({"id": v["id"], "error": "config-invalid"});
    };
    let grant = match v.get("grant") {
        None => None,
        Some(grant) => match crate::grants::Grant::parse(grant.to_string().as_bytes()) {
            Ok(grant) => Some(grant),
            Err(_) => return json!({"id": v["id"], "error": "grant-invalid"}),
        },
    };
    let mut table = gates::effective(repository.as_ref(), organisation.as_ref());
    table.policy_files = v["policyFile"]
        .as_str()
        .map(String::from)
        .into_iter()
        .collect();
    // A binding vector checks the request, the expiry and the repository of the grant.
    if let (Some(binding), Some(grant)) = (v.get("binding"), &grant) {
        let bound = grant.binds(&crate::grants::Binding {
            repository: binding["repository"].as_str(),
            request: binding["request"].as_str().unwrap_or_default(),
            at: binding["at"].as_str().unwrap_or_default(),
            terminal: binding["terminal"] == true,
        });
        return match bound {
            Ok(()) => json!({"id": v["id"], "bound": true}),
            Err((why, _)) => json!({"id": v["id"], "error": why.as_str()}),
        };
    }
    // A key vector checks the base keys before any signature is read.
    if v.get("signature").is_some() {
        return match adlc_evidence::verify_grant_signature(
            std::path::Path::new("."),
            &table.grant_key_values,
            v["grant"].to_string().as_bytes(),
            v["signature"].as_str().unwrap_or_default().as_bytes(),
        ) {
            Ok(()) => json!({"id": v["id"], "bound": true}),
            Err(_) => json!({"id": v["id"], "error": "grant-key"}),
        };
    }
    // A not-run vector names the gate of a waiver of that step.
    if let Some(not_run) = v.get("notRun") {
        return json!({"id": v["id"], "waiverGate": gates::waiver_gate(
            not_run["step"].as_str().unwrap_or_default(),
            not_run["reason"].as_str().unwrap_or_default(),
        )});
    }
    let changed = strings(&v["changed"]);
    let gate = v["gate"].as_str().unwrap_or_default();
    // A question vector is a decision after the plan: a waiver or a review decision, with
    // the run's signals.
    let decided = match v["question"].as_str() {
        Some(question) => {
            let Some(signals) = strings(&v["signals"])
                .iter()
                .map(|id| crate::SignalId::parse(id))
                .collect::<Option<Vec<_>>>()
            else {
                return json!({"id": v["id"], "error": "config-invalid"});
            };
            table.settles_decision(
                gate,
                question,
                v["answer"].as_str().unwrap_or_default(),
                &changed,
                &signals,
                grant.as_ref(),
            )
        }
        None => table.settles(gate, &changed, grant.as_ref()),
    };
    let settles = match decided {
        Some(gates::Settles::Rules) => "rules",
        Some(gates::Settles::Grant) => "grant",
        None => "person",
    };
    json!({"id": v["id"], "settles": settles, "approver": gates::approver(decided)})
}
/// Replies to a `signing/remote-decision.jsonl` vector: whether the decision holds for the
/// expected run. A vector with `signature` checks it against no listed key.
pub fn remote_decision_reply(v: &Value) -> Value {
    use crate::remote::{Action, Decision, Expected, Refused, id};
    let bytes = v["decision"].to_string();
    let refused = |why: Refused| json!({"id": v["id"], "error": why.as_str()});
    let Ok(decision) = Decision::parse(bytes.as_bytes()) else {
        return refused(Refused::Invalid);
    };
    let seen = strings(&v["seen"]);
    if seen.contains(&id(bytes.as_bytes())) {
        return refused(Refused::Used);
    }
    let e = &v["expected"];
    let items = e.get("items").map(strings);
    let options = e.get("options").map(strings);
    let signals = e.get("signals").map(strings);
    let expected = Expected {
        repository: e["repository"].as_str(),
        run: e["run"].as_str().unwrap_or_default(),
        action: Action::parse(e["action"].as_str().unwrap_or_default()).unwrap_or(Action::Stop),
        question: e["question"].as_str(),
        plan: e["plan"].as_str(),
        checks: e["checks"].as_str(),
        signals: signals.as_deref(),
        commit: e["commit"].as_str(),
        round: e["round"].as_u64(),
        items: items.as_deref(),
        generation: e["generation"].as_str(),
        answers: e["answers"].as_u64(),
        options: options.as_deref(),
        at: e["at"].as_str().unwrap_or_default(),
    };
    // An update-core decision binds only with the target of the machine that installs.
    let target = e["target"].as_str();
    let checked = match (v.get("signature"), target) {
        (Some(signature), _) => crate::remote::check_with_target(
            std::path::Path::new("."),
            &[],
            bytes.as_bytes(),
            signature.as_str().unwrap_or_default().as_bytes(),
            &expected,
            target,
        )
        .map(|_| ()),
        (None, Some(target)) => decision.binds_update(&expected, target),
        (None, None) => decision.binds(&expected),
    };
    match checked {
        Ok(()) => json!({"id": v["id"], "bound": true}),
        Err((why, _)) => refused(why),
    }
}
pub fn steps_reply(v: &Value) -> Value {
    let mut set = SignalSet::default();
    set.merge(strings(&v["signals"]).iter().filter_map(|id| {
        SignalId::parse(id).map(|id| Signal {
            id,
            from: Source::Request,
            reason: "vector".into(),
        })
    }));
    let available = strings(&v["available"]);
    let refs: Vec<_> = available.iter().map(String::as_str).collect();
    let mut diff_counts = None;
    let mut floor = None;
    let mut ceiling = None;
    let mut limits = None;
    let bounded = if let Some(facts) = v.get("diffFacts") {
        // Run the same deterministic diff rules as the signal vectors. In particular, the
        // base paths let the ownership rule prove whether CODEOWNERS affects only new paths.
        let classified = rules_reply(facts);
        set.merge(
            classified["signals"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|value| serde_json::from_value::<Signal>(value.clone()).ok()),
        );
        let diff = Diff {
            files: facts["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|file| FileChange {
                    path: file["path"].as_str().unwrap_or("").into(),
                    status: match file["status"].as_str() {
                        Some("A") => Status::Added,
                        Some("D") => Status::Deleted,
                        _ => Status::Modified,
                    },
                    old: file["old"].as_str().map(str::to_owned),
                    new: file["new"].as_str().map(str::to_owned),
                    binary: false,
                    mode_changed: false,
                    symlink_changed: false,
                    old_link: false,
                    new_link: false,
                    generated: false,
                    same_bytes: false,
                })
                .collect(),
            ..Default::default()
        };
        let tests = strings(&facts["tests"]);
        let manifests = strings(&facts["manifests"]);
        let manifests = manifest_dirs(manifests.iter().map(String::as_str));
        let config =
            |key| RepoRules::from_config_json(facts.get(key).map(Value::to_string).as_deref());
        // A floor counts only from the config of the run base (contract §5, "Level floors").
        floor = base_rules(facts)
            .ok()
            .and_then(|base| base.level_floor(diff.files.iter().map(|file| file.path.as_str())));
        // So does a ceiling (contract §5, "Level ceilings").
        ceiling = base_rules(facts)
            .ok()
            .and_then(|base| base.level_ceiling(diff.files.iter().map(|file| file.path.as_str())));
        match base_rules(facts).and_then(|base| {
            config("config").map(|current| base.union(current.without_level_floors()))
        }) {
            Ok(rules) => {
                let is_test = |path: &str| tests.iter().any(|test| test == path);
                let counts = wide_counts(&diff, &rules, &is_test, Some(&manifests));
                diff_counts = Some(
                    json!({"lines":counts.lines,"files":counts.files,"modules":counts.modules}),
                );
                let bounded = steps::bounded_diff(&diff, &rules, &is_test, Some(&manifests));
                limits = Some((rules, counts));
                bounded
            }
            Err(_) => false,
        }
    } else {
        v["bounded"] == true
    };
    // A ceiling keeps a `light` candidate light when no gated signal fired and no floor is
    // above `light` (contract §5, "Level ceilings").
    let ceiling = ceiling.filter(|_| {
        !bounded
            && v["previousSize"]
                .as_str()
                .is_none_or(|size| size == "light")
            && steps::ceiling_signals(&set)
            && floor
                .as_ref()
                .is_none_or(|floor| steps::size_rank(&floor.level) <= steps::size_rank("light"))
    });
    let mut derived = match (&ceiling, v["previousSize"].as_str()) {
        (Some(_), _) => steps::derive_ceiling(&set, &refs),
        (None, Some(previous)) => steps::derive_at_least(&set, &refs, bounded, previous),
        (None, None) => steps::derive_bounded(&set, &refs, bounded),
    };
    let mut rule = steps::raise_to_floor(&mut derived, &set, &refs, floor.as_ref());
    if v["afterBuild"] == true
        && v["previousSize"].as_str().is_some_and(|previous| {
            steps::size_rank(&derived.size)
                .zip(steps::size_rank(previous))
                .is_some_and(|(current, planned)| current > planned)
        })
    {
        steps::skip_after_build_raise(&mut derived);
    }
    if rule.is_none() && derived.size == "light" {
        rule = ceiling;
    }
    // A limit above its built-in value that kept the level names its rule (contract §5,
    // "Level limits").
    if rule.is_none()
        && let Some((rules, counts)) = &limits
    {
        rule = rules
            .loosened_limit(counts, derived.size == "light")
            .map(|glob| crate::LevelRule {
                glob,
                level: derived.size.clone(),
                kind: crate::RuleKind::Limit,
            });
    }
    let mut reply = json!(derived);
    if v.get("diffFacts").is_some() {
        reply["levelRule"] = json!(rule.map(|rule| rule.label()));
    }
    if let Some(counts) = diff_counts {
        reply["diffCounts"] = counts;
    }
    reply["id"] = v["id"].clone();
    if let Some(round) = v.get("round") {
        let mut round_signals = SignalSet::default();
        round_signals.merge(strings(&round["signals"]).iter().filter_map(|id| {
            SignalId::parse(id).map(|id| Signal {
                id,
                from: Source::Diff,
                reason: "vector".into(),
            })
        }));
        let mut carried = SignalSet::default();
        carried.merge(strings(&round["carriedSignals"]).iter().filter_map(|id| {
            SignalId::parse(id).map(|id| Signal {
                id,
                from: Source::Diff,
                reason: "vector".into(),
            })
        }));
        let mut pr_signals = SignalSet::default();
        pr_signals.merge(strings(&round["prSignals"]).iter().filter_map(|id| {
            SignalId::parse(id).map(|id| Signal {
                id,
                from: Source::Request,
                reason: "vector".into(),
            })
        }));
        if pr_signals.ids().is_empty() {
            pr_signals = set.clone();
        }
        let work = steps::round_work(
            &strings(&round["held"]),
            &round_signals,
            &carried,
            &strings(&round["carriedReviewers"]),
            &pr_signals,
            round["bounded"] == true,
            &refs,
            &strings(&round["priorReviewers"]),
            round["priorRealSecondOpinion"] == true,
            &strings(&round["fixReviewers"]),
        );
        reply["roundWork"] = json!(work);
    }
    reply
}
/// A planner retraction against the run's signals (contract §5, "Retracting a judgment signal").
pub fn retract_reply(v: &Value) -> Value {
    let mut signals = SignalSet::default();
    let given: Vec<Value> = serde_json::from_value(v["signals"].clone()).unwrap_or_default();
    for entry in given {
        if let Ok(signal) = serde_json::from_value::<Signal>(entry.clone()) {
            signals.merge([signal]);
        } else if let Ok(signal) = serde_json::from_value::<PracticeSignal>(entry) {
            signals.merge_practice([signal]);
        }
    }
    let raised: Vec<Signal> = strings(&v["raised"])
        .iter()
        .filter_map(|id| SignalId::parse(id))
        .map(|id| Signal {
            id,
            from: Source::Request,
            reason: "raised by a rule".into(),
        })
        .collect();
    let earlier: Vec<retract::Retraction> =
        serde_json::from_value(v["earlier"].clone()).unwrap_or_default();
    let at_plan = v["step"].as_str().is_none_or(|step| step == "plan");
    match retract::retract(
        &mut signals,
        &v["retractions"],
        &raised,
        &strings(&v["chainSignals"]),
        &earlier,
        at_plan,
    ) {
        Ok(applied) => json!({
            "id": v["id"],
            "signals": signals,
            "retracted": applied.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        }),
        Err(_) => json!({
            "id": v["id"],
            "signals": signals,
            "retracted": [],
            "error": "retraction-refused",
        }),
    }
}
pub fn reply(v: &Value) -> Value {
    if v["kind"] == "retract" {
        retract_reply(v)
    } else if v["kind"] == "why" {
        let id =
            SignalId::parse(v["signal"].as_str().unwrap_or("")).unwrap_or(SignalId::BehaviorChange);
        let not_run: Vec<steps::NotRun> =
            serde_json::from_value(v["notRun"].clone()).unwrap_or_default();
        let available = strings(&v["available"]);
        let available: Vec<_> = available.iter().map(String::as_str).collect();
        let mut explanation = json!(steps::explain(
            id,
            v["present"] == true,
            &strings(&v["steps"]),
            &not_run,
            &available
        ));
        explanation["id"] = v["id"].clone();
        explanation
    } else if v.get("phase").is_some() {
        rules_reply(v)
    } else {
        steps_reply(v)
    }
}

/// The practice rules of a vector, as ADLC builds them from a pack.
fn practice_rules(v: &Value) -> Vec<practice::Rule> {
    v["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|rule| practice::Rule {
            id: rule["id"].as_str().unwrap_or("").into(),
            scope: strings(&rule["scope"]),
            paths: strings(&rule["paths"]),
            exclude: strings(&rule["exclude"]),
            changed_lines: strings(&rule["changedLines"]),
            signals: strings(&rule["signals"]),
            measure: rule["measure"].as_bool().unwrap_or(false),
            static_only: rule["staticOnly"].as_bool().unwrap_or(false),
            plan: rule["plan"].as_bool().unwrap_or(false),
            review: rule["review"].as_bool().unwrap_or(false),
            criterion: rule["criterion"].as_str().map(String::from),
        })
        .collect()
}

/// A practice vector: which practice signals the rules raise at one point, which practices go
/// to the judge, and what a harness reply does (contract §5, "Practice signals").
pub fn practices_reply(v: &Value) -> Value {
    let rules = practice_rules(v);
    let diff = diff_of(v);
    let (outcome, from) = match v["phase"].as_str() {
        Some("request") => (
            practice::at_request(&rules, v["request"].as_str().unwrap_or("")),
            Source::Request,
        ),
        Some("spec") => (
            practice::Outcome {
                raised: practice::at_paths(
                    &rules,
                    &spec_scan_paths(v["spec"].as_str().unwrap_or("")),
                    "The spec names",
                ),
                undecided: vec![],
            },
            Source::Request,
        ),
        Some("scope") => (
            practice::Outcome {
                raised: practice::at_paths(
                    &rules,
                    &scope_paths(&strings(&v["scope"]), &strings(&v["tracked"]), 200),
                    "The plan scope names",
                ),
                undecided: vec![],
            },
            Source::Request,
        ),
        Some("signals") => {
            let present: Vec<(String, Source)> = strings(&v["present"])
                .into_iter()
                .map(|id| (id, Source::Diff))
                .collect();
            (
                practice::Outcome {
                    raised: practice::from_signals(&rules, &present),
                    undecided: vec![],
                },
                Source::Diff,
            )
        }
        _ => (practice::at_diff(&rules, &diff), Source::Diff),
    };
    let asked: Vec<&str> = outcome.undecided.iter().map(|q| q.id.as_str()).collect();
    let mut signals = SignalSet::default();
    signals.merge_practice(outcome.raised);
    let mut left_out = Vec::new();
    if v["judgeRoute"] == "harness" {
        let checked =
            judge::checked_with(&[], &outcome.undecided, from, v["harnessReply"].as_str());
        signals.merge_practice(checked.practices.raised);
        left_out = checked.practices.left_out;
    } else if !outcome.undecided.is_empty() {
        signals.merge_practice(judge::add_all_practices(
            &outcome.undecided,
            from,
            judge::NOT_CONFIGURED,
        ));
    }
    let criteria: serde_json::Map<String, Value> = if outcome.undecided.is_empty() {
        Default::default()
    } else {
        let (packet, _) = judge::packet_with(&[], &outcome.undecided, "", &diff);
        let data: Value =
            serde_json::from_str(packet.split_once('\n').unwrap().1).unwrap_or(Value::Null);
        data["undecided"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                (
                    item["signal"].as_str().unwrap_or("").to_owned(),
                    item["criterion"].clone(),
                )
            })
            .collect()
    };
    let signals: Vec<Value> = signals
        .practices()
        .map(|s| json!({"id": s.id, "from": s.from, "reason": s.reason}))
        .collect();
    json!({
        "id": v["id"],
        "signals": signals,
        "judgeAsked": asked,
        "leftOut": left_out.iter().map(|j| json!({"id": j.id, "reason": j.reason})).collect::<Vec<_>>(),
        "judgeCriteria": criteria,
    })
}

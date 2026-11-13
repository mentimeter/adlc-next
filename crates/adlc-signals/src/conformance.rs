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
pub fn rules_reply(v: &Value) -> Value {
    if v["baseConfigUnreadable"] == true {
        return json!({"id":v["id"],"signals":[],"judgeAsked":[],"error":"base-config-unreadable"});
    }
    let config = |key| RepoRules::from_config_json(v.get(key).map(Value::to_string).as_deref());
    let repo = match config("baseConfig")
        .and_then(|base| config("config").map(|current| base.union(current)))
    {
        Ok(r) => r,
        Err(_) => {
            return json!({"id":v["id"],"signals":[],"judgeAsked":[],"error":"config-invalid"});
        }
    };
    let diff = Diff {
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
            })
            .collect(),
    };
    let request = v["request"].as_str().unwrap_or("");
    let outcome = match v["phase"].as_str() {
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
        _ => diff_rules(&diff, &repo),
    };
    let result = if v["judge"]["error"].is_string() || v.get("judge").is_none() {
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
    let resolution = adlc_models::resolve(
        &adlc_models::ModelsConfig::builtin(),
        &adlc_models::Role::Judge,
    );
    let mut signals = SignalSet::default();
    signals.merge(outcome.raised);
    signals.merge(judge::ask(
        &provider,
        &resolution,
        None,
        &outcome.undecided,
        if v["phase"] == "request" {
            Source::Request
        } else {
            Source::Diff
        },
        request,
        &diff,
    ));
    signals.merge_chain(strings(&v["chainSignals"]));
    json!({"id":v["id"],"signals":signals,"judgeAsked":outcome.undecided.iter().map(|u|u.id.as_str()).collect::<Vec<_>>()})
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
    let mut reply = json!(steps::derive(&set, &refs));
    reply["id"] = v["id"].clone();
    reply
}
pub fn reply(v: &Value) -> Value {
    if v["kind"] == "why" {
        let id =
            SignalId::parse(v["signal"].as_str().unwrap_or("")).unwrap_or(SignalId::BehaviorChange);
        let not_run: Vec<steps::NotRun> =
            serde_json::from_value(v["notRun"].clone()).unwrap_or_default();
        let available = strings(&v["available"]);
        let available: Vec<_> = available.iter().map(String::as_str).collect();
        json!({"id":v["id"],"steps":steps::explain(id,v["present"]==true,&strings(&v["steps"]),&not_run,&available)})
    } else if v.get("phase").is_some() {
        rules_reply(v)
    } else {
        steps_reply(v)
    }
}

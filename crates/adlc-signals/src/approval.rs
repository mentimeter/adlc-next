use adlc_models::SystemOneAsk;
use serde_json::{Value, json};

pub const APPROVE_AT: f64 = 0.90;

pub fn ask(data: &Value) -> SystemOneAsk {
    let questions = [("approve".into(), json!({
        "type": "noul",
        "instructions": "Does the person's answer clearly approve the shown plan, asking for no plan change, adding no condition or question, and not hedging?",
        "criteria": {"true": "a clear, unconditional approval of the shown plan", "false": "anything else"}
    }))].into_iter().collect();
    SystemOneAsk {
        state: data.to_string(),
        questions,
        map: map_system_one,
    }
}

fn map_system_one(value: &Value) -> Option<Value> {
    let questions = value.get("questions")?.as_object()?;
    let answers = value.get("answers")?.as_object()?;
    if questions.len() != 1 || !questions.contains_key("approve") || answers.len() != 1 {
        return None;
    }
    let answer = answers.get("approve")?;
    if answer.get("type")?.as_str()? != "noul" {
        return None;
    }
    let probability = answer.get("noul")?.as_f64()?;
    if !(0.0..=1.0).contains(&probability) {
        return None;
    }
    Some(json!({"approve": probability >= APPROVE_AT, "note": null}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture() -> adlc_models::SystemOneAsk {
        ask(&json!({"prompt":"A plan was shown.", "answer":"Yes, proceed."}))
    }

    fn mapped(answers: Value) -> Option<Value> {
        let ask = fixture();
        (ask.map)(&json!({"answers":answers,"questions":ask.questions}))
    }

    #[test]
    fn approval_threshold_edges() {
        for (p, approve) in [(0.0, false), (0.89, false), (0.90, true), (1.0, true)] {
            assert_eq!(
                mapped(json!({"approve":{"type":"noul","noul":p}})),
                Some(json!({"approve":approve,"note":null})),
                "p={p}"
            );
        }
    }

    #[test]
    fn approval_state_and_question() {
        let ask = fixture();
        let state: Value = serde_json::from_str(&ask.state).unwrap();
        assert_eq!(state["answer"], "Yes, proceed.");
        assert_eq!(ask.questions.len(), 1);
        assert_eq!(
            ask.questions["approve"],
            json!({"type":"noul","instructions":"Does the person's answer clearly approve the shown plan, asking for no plan change, adding no condition or question, and not hedging?","criteria":{"true":"a clear, unconditional approval of the shown plan","false":"anything else"}})
        );
    }

    #[test]
    fn approval_rejects_invalid_answers() {
        for answers in [
            json!({}),
            json!({"approve":{"type":"noul","noul":0.95},"extra":{"type":"noul","noul":0.95}}),
            json!({"other":{"type":"noul","noul":0.95}}),
            json!({"approve":{"type":"score","noul":0.95}}),
            json!({"approve":{"type":"noul","noul":"0.95"}}),
            json!({"approve":{"type":"noul"}}),
            json!({"approve":{"type":"noul","noul":Value::from(f64::NAN)}}),
            json!({"approve":{"type":"noul","noul":-0.01}}),
            json!({"approve":{"type":"noul","noul":1.01}}),
            json!({"approve":null}),
            json!([]),
        ] {
            assert_eq!(mapped(answers.clone()), None, "{answers}");
        }
    }

    #[test]
    fn approval_rejects_invalid_envelopes_and_question_keys() {
        let ask = fixture();
        for value in [
            json!({}),
            json!({"answers":{},"questions":null}),
            json!({"answers":{"approve":{"type":"noul","noul":1}},"questions":{}}),
            json!({"answers":{"approve":{"type":"noul","noul":1},"extra":{"type":"noul","noul":1}},"questions":{"approve":{},"extra":{}}}),
            json!({"answers":{"other":{"type":"noul","noul":1}},"questions":{"other":{}}}),
        ] {
            assert_eq!((ask.map)(&value), None, "{value}");
        }
    }
}

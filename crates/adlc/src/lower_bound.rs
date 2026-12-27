//! The one form of a value that is a lower bound: the value, then `+`, such as `$2.41+`.
//!
//! A value is a lower bound when a part of it is unknown, for example the spend of a
//! dispatch that has reported no usage yet. Every surface that shows such a value uses
//! these functions, so the mark is the same in `status`, the dashboard, `stats` and the
//! run stats block.

/// The mark after a value that leaves out an unknown part.
pub const MARK: &str = "+";

/// Amounts at or above this are not plausible and would widen a column.
pub const MAX_USD: f64 = 1e9;

/// `text`, then [`MARK`] when `complete` is false.
pub fn mark(text: impl Into<String>, complete: bool) -> String {
    let mut text = text.into();
    if !complete {
        text.push_str(MARK);
    }
    text
}

/// US dollars with a comma between thousands and with cents, such as `$1,200.43`, then
/// [`MARK`] when `complete` is false. `None` for a negative, non-finite or implausibly
/// large amount.
pub fn usd(value: f64, complete: bool) -> Option<String> {
    if !(0.0..MAX_USD).contains(&value) {
        return None;
    }
    let cents = (value * 100.0).round() as u64;
    let dollars = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, digit) in dollars.chars().enumerate() {
        if i > 0 && (dollars.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    Some(mark(format!("${grouped}.{:02}", cents % 100), complete))
}

/// The text of a `{value, complete}` cost, such as `usage.costUsd` of `status`. `None`
/// without a usable value.
pub fn usd_of(cost: &serde_json::Value) -> Option<String> {
    usd(cost["value"].as_f64()?, cost["complete"] == true)
}

/// `usage` of `status` with `costText`: the text of its `costUsd`, or null without a known
/// value. A dispatch with `no-usage-reported` makes the cost incomplete, so the text then
/// ends in [`MARK`]. A null `usage` stays null.
pub fn with_cost_text(mut usage: serde_json::Value) -> serde_json::Value {
    if let Some(object) = usage.as_object_mut() {
        let text = object.get("costUsd").and_then(usd_of);
        object.insert("costText".into(), serde_json::json!(text));
    }
    usage
}

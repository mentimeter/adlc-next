mod support;

use serde_json::{Value, json};
use support::model::{Call, Model};

fn approval_packet(model: &mut Model) -> Value {
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows", "capabilities":{"approvalPrompt":true}}),
    ));
    let run = started["run"].as_str().unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    model.replay(vec![
        Call::write(format!(".adlc/changes/{run}/ticket.json"), ticket.to_string()),
        Call::write(
            format!(".adlc/changes/{run}/spec.md"),
            include_str!("../../adlc-ticket/tests/fixtures/specs/good.md"),
        ),
    ]);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
    let packet = model.one(Call::send("done"));
    assert_eq!(packet["step"], "plan-approval");
    packet
}

#[test]
fn off_keeps_the_approval_packet() {
    let mut model = Model::builtin("plan-review-off").with_personal_settings();
    assert!(!model.repo.join(".git/personal/settings.json").exists());
    let packet = approval_packet(&mut model);
    let actual = serde_json::to_string_pretty(&packet).unwrap();
    let actual = actual
        .replace(packet["run"].as_str().unwrap(), "<run>")
        .replace(model.repo.to_str().unwrap(), "<repo>");
    let golden = r####"{
  "approvalPrompt": {
    "args": {
      "questions": [
        {
          "header": "Plan approval",
          "options": [
            {
              "description": "Sign the plan with your git signing key and go on to the build.",
              "label": "Approve"
            },
            {
              "description": "Say what to change. The planner edits the plan, then you approve again.",
              "label": "Change"
            }
          ],
          "question": "### Export rows\n\n#### Intent\nKeep exported rows readable.\n\n#### Done when\n1. Rows are exported.\n2. Empty input works.\n\n#### Behavior choices\n- Rows export as plain text.\n\n#### Out of scope\n- Remote storage.\n\nThe Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it.\n\nApprove this plan? [See the full spec](<repo>/.adlc/changes/<run>/spec.md)."
        }
      ]
    },
    "tool": "question"
  },
  "dispatch": null,
  "id": "r-3",
  "instruction": "Show the core's approval request. If the packet has approvalPrompt, call its tool with its args exactly, so the owner can approve in this chat. Never answer that prompt yourself. If the owner stops that prompt or types approve, nothing is signed: tell them, then call the question tool again with the packet's approvalPrompt args exactly, or ask them to run `adlc-next approve` in their terminal. If there is no approvalPrompt, or if the owner prefers, ask the owner to run `adlc-next approve` in their terminal. Never submit approve with answer. If the owner chooses change, ask what to change using the core's follow-up question and submit the answer word for word. Only then dispatch the planner as given in the packet, then call done for a new approval request. Commit .adlc/changes/<run>/ with `git add -- .adlc/changes/<run>` then `git commit -m \"Plan files\" -- .adlc/changes/<run>`. After the owner approves, call done. If it reports uncommitted-changes, repeat both commands and done; the core updates run fields first.",
  "mayWrite": [
    ".adlc/changes/<run>/**"
  ],
  "ok": true,
  "position": [
    3,
    7
  ],
  "questions": [
    {
      "id": "approval-74500476a1ef",
      "options": [
        "approve",
        "change"
      ],
      "text": "Approve this plan, or choose change.\n\n## Intent\nKeep exported rows readable.\n\n## Done when\nRows are exported.\nEmpty input works.\n\n## Behavior choices\n- Rows export as plain text.\n\n## Out of scope\nRemote storage.\n\nThe Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it."
    }
  ],
  "run": "<run>",
  "step": "plan-approval",
  "waitingFor": "owner"
}"####;
    assert_eq!(actual, golden);
}

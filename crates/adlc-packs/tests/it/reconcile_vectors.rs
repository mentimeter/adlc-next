use adlc_packs::{
    external::Files,
    reconcile::{self, Changed, Inventory, Item, Kind, Record},
};
use serde_json::Value;

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn inventory(items: &Value) -> Inventory {
    let mut inventory = Inventory {
        items: items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| Item {
                id: item[0].as_str().unwrap().to_owned(),
                path: item[1].as_str().unwrap().to_owned(),
                digest: format!("sha256:{}", item[2].as_str().unwrap().repeat(64)),
            })
            .collect(),
    };
    inventory.items.sort_by(|a, b| a.id.cmp(&b.id));
    inventory
}

fn check(vector: &Value) -> Result<(), String> {
    let expect = &vector["expect"];
    if let Some(text) = vector["inventoryText"].as_str() {
        return match (Inventory::parse(text.as_bytes()), expect["error"].as_str()) {
            (Ok(got), None) if Some(got.items.len() as u64) == expect["items"].as_u64() => Ok(()),
            (Ok(got), None) => Err(format!("{} items", got.items.len())),
            (Err(got), Some(part)) if got.contains(part) => Ok(()),
            (got, _) => Err(format!("{got:?}")),
        };
    }
    let files = Files {
        paths: strings(&vector["files"]["paths"]),
        registries: strings(&vector["files"]["registries"]),
        inventory: None,
    };
    let records: Vec<Record> = vector["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| Record {
            id: record["id"].as_str().unwrap().to_owned(),
            action: record["action"].as_str().unwrap().to_owned(),
            target: record["target"].as_str().unwrap().to_owned(),
            path: record["path"].as_str().map(str::to_owned),
        })
        .collect();
    let changed: Vec<Changed> = strings(&vector["changed"])
        .iter()
        .map(|text| Changed {
            path: text[2..].to_owned(),
            kind: match &text[..1] {
                "A" => Kind::Added,
                "D" => Kind::Deleted,
                _ => Kind::Modified,
            },
        })
        .collect();
    let both = vector
        .get("inventory")
        .map(|value| (inventory(&value["base"]), inventory(&value["head"])));
    let got = reconcile::reconcile(
        &files,
        &records,
        &changed,
        both.as_ref().map(|(base, head)| (base, head)),
    );
    let wanted = strings(&expect["problems"]);
    if got.len() == wanted.len()
        && got
            .iter()
            .zip(&wanted)
            .all(|(got, part)| got.contains(part))
    {
        Ok(())
    } else {
        Err(format!("{got:#?}"))
    }
}

#[test]
fn file_reconcile_vectors_pass() {
    let text = include_str!("../../../../conformance/vectors/packs/file-reconcile.jsonl");
    let mut failures = vec![];
    for line in text.lines() {
        let vector: Value = serde_json::from_str(line).unwrap();
        if let Err(error) = check(&vector) {
            failures.push(format!("{}: {error}", vector["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn write(top: &std::path::Path, path: &str, text: &str) {
    let path = top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn an_inventory_command_runs_on_both_sides_and_names_itself_when_it_fails() {
    let digest = "a".repeat(64);
    let valid = format!(
        r#"printf '{{"schema":"adlc.inventory/1","items":[{{"id":"scenario:%s","path":"evals/a.txt","digest":"sha256:{digest}"}}]}}' "$ADLC_INVENTORY_SIDE" > "$ADLC_INVENTORY_OUT"
"#
    );
    // (name, script, a part of the error, or none when the command works)
    let rows: [(&str, String, Option<&str>); 6] = [
        ("works", valid.clone(), None),
        (
            "fails",
            "exit 7\n".into(),
            Some(
                "The inventory command `sh tools/inventory.sh` exited with code 7 on the base side",
            ),
        ),
        (
            "writes no file",
            "true\n".into(),
            Some("wrote no valid inventory on the base side: The command wrote no file"),
        ),
        (
            "writes text that is not an inventory",
            "echo '{}' > \"$ADLC_INVENTORY_OUT\"\n".into(),
            Some("wrote no valid inventory on the base side: The file must have `\"schema\""),
        ),
        (
            "fails on the head side only",
            format!("[ \"$ADLC_INVENTORY_SIDE\" = head ] && exit 9\n{valid}"),
            Some("exited with code 9 on the head side"),
        ),
        (
            "changes a tracked file on the head side",
            format!("[ \"$ADLC_INVENTORY_SIDE\" = head ] && echo x >> evals/a.txt\n{valid}"),
            Some("changed a tracked file on the head side"),
        ),
    ];
    for (name, script, part) in rows {
        let top = crate::support::scratch("reconcile-inventory");
        write(&top, "tools/inventory.sh", &script);
        write(&top, "evals/a.txt", "one\n");
        crate::support::commit(&top);
        let base = crate::support::git(&top, &["rev-parse", "HEAD"]);
        write(&top, "evals/a.txt", "two\n");
        crate::support::commit(&top);
        let ran = reconcile::run_inventory(&top, &base, "sh tools/inventory.sh");
        match (ran, part) {
            (Ok((base, head)), None) => {
                assert_eq!(base.items[0].id, "scenario:base", "{name}");
                assert_eq!(head.items[0].id, "scenario:head", "{name}");
            }
            (Err(error), Some(part)) => {
                assert!(error.message.contains(part), "{name}: {}", error.message);
            }
            (got, _) => panic!("{name}: {got:?}"),
        }
    }
}

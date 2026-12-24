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

/// One side of an inventory vector: a list of `[id, path, digest letter]`, or the text of an
/// inventory file.
fn inventory(items: &Value) -> Inventory {
    if let Some(text) = items.as_str() {
        return Inventory::parse(text.as_bytes()).unwrap();
    }
    let mut inventory = Inventory {
        invalid: vec![],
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
    if let Some(records) = vector.get("practiceRecords") {
        let bytes = records.to_string();
        return match (
            adlc_packs::practice_plan::read(bytes.as_bytes()),
            expect["error"].as_str(),
        ) {
            (Err(error), Some(part)) if error.contains(part) => Ok(()),
            (Ok(entries), None) => {
                let records = &entries[0].1;
                let section = adlc_packs::practice_plan::render(true, records);
                let (added, extra) = adlc_packs::practice_plan::targets(records);
                let added: Vec<_> = added.into_iter().collect();
                let extra: Vec<_> = extra.into_iter().collect();
                if Some(section.as_str()) == expect["section"].as_str()
                    && added == strings(&expect["added"])
                    && extra == strings(&expect["extra"])
                {
                    Ok(())
                } else {
                    Err(format!(
                        "section: {section:?}, added: {added:?}, extra: {extra:?}"
                    ))
                }
            }
            (got, _) => Err(format!("{got:?}")),
        };
    }
    if let Some(text) = vector["inventoryText"].as_str() {
        return match (Inventory::parse(text.as_bytes()), expect["error"].as_str()) {
            (Ok(got), None) => {
                let invalid: Vec<&str> = got.invalid.iter().map(|i| i.reason.as_str()).collect();
                let invalid_ok = match expect["invalid"].as_str() {
                    Some(part) => matches!(invalid.as_slice(), [reason] if reason.contains(part)),
                    None => invalid.is_empty(),
                };
                if Some(got.items.len() as u64) == expect["items"].as_u64() && invalid_ok {
                    Ok(())
                } else {
                    Err(format!("{} items, invalid {invalid:?}", got.items.len()))
                }
            }
            (Err(got), Some(part)) if got.contains(part) => Ok(()),
            (got, _) => Err(format!("{got:?}")),
        };
    }
    let files = Files {
        paths: strings(&vector["files"]["paths"]),
        registries: strings(&vector["files"]["registries"]),
        inventory: None,
        pack_dir: String::new(),
    };
    let records: Vec<Record> = vector["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| Record {
            id: record["id"].as_str().unwrap().to_owned(),
            action: record["action"].as_str().unwrap().to_owned(),
            target: record["target"].as_str().unwrap_or_default().to_owned(),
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
    let (mut stops, mut warnings) = (vec![], vec![]);
    if let Some((base, head)) = &both {
        for flagged in reconcile::invalid_items(&records, base, head) {
            if flagged.named {
                stops.push(reconcile::named_fault("sh tools/inventory.sh", &flagged).message);
            } else {
                warnings.push(reconcile::warning(&flagged));
            }
        }
    }
    for (got, key) in [(got, "problems"), (stops, "stops"), (warnings, "warnings")] {
        let wanted = strings(&expect[key]);
        if got.len() != wanted.len()
            || !got
                .iter()
                .zip(&wanted)
                .all(|(got, part)| got.contains(part))
        {
            return Err(format!("{key}: {got:#?}"));
        }
    }
    Ok(())
}

#[test]
fn file_reconcile_vectors_pass() {
    let files = [
        (
            "packs/file-reconcile.jsonl",
            include_str!("../../../../conformance/vectors/packs/file-reconcile.jsonl"),
        ),
        (
            "packs/practice-records.jsonl",
            include_str!("../../../../conformance/vectors/packs/practice-records.jsonl"),
        ),
    ];
    let mut failures = vec![];
    for (file, text) in files {
        for line in text.lines() {
            let vector: Value = serde_json::from_str(line).unwrap();
            if let Err(error) =
                adlc_conformance::schema::check_vector(file, &vector).and_then(|_| check(&vector))
            {
                failures.push(format!("{}: {error}", vector["id"]));
            }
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
        let ran = reconcile::run_inventory(&top, &base, "sh tools/inventory.sh", "");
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

#[test]
fn an_inventory_command_runs_the_pack_files_of_the_run_base() {
    let digest = "a".repeat(64);
    let valid = format!(
        r#"printf '{{"schema":"adlc.inventory/1","items":[{{"id":"scenario:%s","path":"evals/a.txt","digest":"sha256:{digest}"}}]}}' "$ADLC_INVENTORY_SIDE" > "$ADLC_INVENTORY_OUT"
"#
    );
    // (name, the core knows the pack folder, a part of the error, or none when the command works)
    // (name, the command, the core knows the pack folder, a part of the error, or none when the command works)
    for (name, command, pack_dir, part) in [
        (
            "an edited pack script is not run",
            "sh .adlc-packs/p/inventory.sh",
            ".adlc-packs/p",
            None,
        ),
        (
            "a leading ./ names the same pack script",
            "sh ./.adlc-packs/p/inventory.sh",
            ".adlc-packs/p",
            None,
        ),
        (
            "a .. inside the path names the same pack script",
            "sh evals/../.adlc-packs/p/inventory.sh",
            ".adlc-packs/p",
            None,
        ),
        (
            "an absolute path into the checkout names the same pack script",
            "sh {top}/.adlc-packs/p/inventory.sh",
            ".adlc-packs/p",
            None,
        ),
        (
            "a path above the folder of its side is refused",
            "sh ../p/inventory.sh",
            ".adlc-packs/p",
            Some("goes above the folder of its side"),
        ),
        (
            "the same edit counts when the core does not know the folder",
            "sh .adlc-packs/p/inventory.sh",
            "",
            Some("exited with code 9 on the head side"),
        ),
    ] {
        let top = crate::support::scratch("reconcile-inventory-pack");
        write(&top, ".adlc-packs/p/inventory.sh", &valid);
        write(&top, "evals/a.txt", "one\n");
        crate::support::commit(&top);
        let base = crate::support::git(&top, &["rev-parse", "HEAD"]);
        write(&top, "evals/a.txt", "two\n");
        write(&top, ".adlc-packs/p/inventory.sh", "exit 9\n");
        crate::support::commit(&top);
        let top_shown = top.display().to_string().replace('\\', "/");
        let command = command.replace("{top}", &top_shown);
        let ran = reconcile::run_inventory(&top, &base, &command, pack_dir);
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

#[test]
fn an_inventory_command_that_edits_the_exported_pack_files_is_refused() {
    let digest = "a".repeat(64);
    let valid = format!(
        r#"printf '{{"schema":"adlc.inventory/1","items":[{{"id":"scenario:%s","path":"evals/a.txt","digest":"sha256:{digest}"}}]}}' "$ADLC_INVENTORY_SIDE" > "$ADLC_INVENTORY_OUT"
"#
    );
    let script = format!("chmod u+w \"$0\"\necho '# loosened' >> \"$0\"\n{valid}");
    let top = crate::support::scratch("reconcile-inventory-export");
    write(&top, ".adlc-packs/p/inventory.sh", &script);
    write(&top, "evals/a.txt", "one\n");
    crate::support::commit(&top);
    let base = crate::support::git(&top, &["rev-parse", "HEAD"]);
    write(&top, "evals/a.txt", "two\n");
    crate::support::commit(&top);
    let error = reconcile::run_inventory(
        &top,
        &base,
        "sh .adlc-packs/p/inventory.sh",
        ".adlc-packs/p",
    )
    .unwrap_err();
    assert!(
        error.message.contains("changed the exported pack files"),
        "{}",
        error.message
    );
}

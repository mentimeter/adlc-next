use super::*;

/// The mutants to run and the style-only skips of `source` in the built-in pack that sets
/// `mutation.styleOnly`.
fn generated(file: &str, source: &str) -> Generated {
    let packs = crate::manifest::builtin().unwrap();
    let mut style = packs.iter().filter(|pack| pack.mutation.style_only);
    let pack = style
        .next()
        .expect("a built-in pack skips style-only mutants");
    assert!(style.next().is_none(), "one built-in pack skips them");
    let mut engine = crate::mutation::builtin(&pack.id).unwrap();
    let input = Input {
        file: file.into(),
        bytes: source.as_bytes().to_vec(),
        lines: None,
    };
    generate(pack, &mut engine, vec![input]).unwrap()
}

#[test]
fn mutants_that_only_pick_class_names_are_skipped_and_named() {
    // (name, file, source, mutants to run, style-only skips)
    let rows: &[(&str, &str, &str, bool, usize)] = &[
        (
            "guarded class string",
            "a.tsx",
            "const c = clsx('a', cond && 'b');",
            false,
            1,
        ),
        (
            "guards of a list of classes",
            "a.tsx",
            "const li = <li className={clsx(\n  'flex',\n  index !== 0 && 'border-t',\n  index !== 0 && 'pt-1',\n)} />;",
            false,
            6,
        ),
        (
            "guarded call",
            "a.tsx",
            "const c = clsx('a', cond && fn());",
            true,
            0,
        ),
        (
            "choice with a call",
            "a.ts",
            "const c = index > 0 ? 'a' : compute();",
            true,
            0,
        ),
        (
            "class attribute choice with a call",
            "a.tsx",
            "const li = <li className={index > 0 ? 'a' : compute()} />;",
            true,
            0,
        ),
        (
            "class attribute choice of strings",
            "a.tsx",
            "const li = <li className={index > 0 ? 'a' : 'b'} />;",
            false,
            4,
        ),
        (
            "class attribute string",
            "a.tsx",
            "const li = <li className=\"a b\" />;",
            false,
            0,
        ),
        (
            "class call of strings",
            "a.tsx",
            "const li = <li className={cn('a', 'b')} />;",
            false,
            0,
        ),
        (
            "guard with a call",
            "a.tsx",
            "const c = clsx('a', on(index > 0) && 'b');",
            true,
            0,
        ),
        (
            "guard with an increment",
            "a.tsx",
            "const c = clsx('a', i++ > 0 && 'b');",
            true,
            0,
        ),
        (
            "other call",
            "a.tsx",
            "const c = merge('a', index > 0 && 'b');",
            true,
            0,
        ),
        (
            "returned class call",
            "a.tsx",
            "function c() { return clsx('a', 'b'); }",
            true,
            0,
        ),
    ];
    for (name, file, source, run, skips) in rows {
        let out = generated(file, source);
        assert_eq!(!out.mutants.is_empty(), *run, "{name}: {:?}", out.mutants);
        let result = json!({"mutants":out.mutants,"skipped":out.skipped});
        let skipped = &crate::mutation::report(&result, 0)["skipped"];
        let counted = skipped[REASON].as_u64().unwrap_or(0) as usize;
        assert_eq!(counted, *skips, "{name}: {skipped}");
    }
}

#[test]
fn a_class_only_survivor_names_the_explanation_route() {
    let top = adlc_conformance::fixture::Scratch::temp("style-only-survivor");
    let state = top.path.join(".adlc/runs/r1");
    std::fs::create_dir_all(top.path.join("src")).unwrap();
    std::fs::create_dir_all(state.join("mutation")).unwrap();
    std::fs::write(
        top.path.join("src/item.tsx"),
        "export const li = <li className={clsx(\n  'flex',\n  index !== 0 && 'border-t',\n)} />;\nexport const next = index !== 0;\n",
    )
    .unwrap();
    let survivor = |id: &str, line: usize, column: usize| json!({"id":id,"file":"src/item.tsx","line":line,"column":column,"original":"!==","replacement":"===","outcome":"survived"});
    // (name, survivor, names the explanation route)
    let rows = [
        ("class-only line", survivor("class", 3, 9), true),
        ("logic line", survivor("logic", 5, 27), false),
        ("moved line", survivor("moved", 2, 9), false),
    ];
    let mutants: Vec<Value> = rows.iter().map(|(_, m, _)| m.clone()).collect();
    std::fs::write(
        state.join("mutation/result.json"),
        json!({"mutants":mutants}).to_string(),
    )
    .unwrap();
    let (text, _) = crate::mutation::survivors(&top.path, "r1", "f1", &state).unwrap();
    for (name, mutant, explain) in rows {
        let id = mutant["id"].as_str().unwrap();
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("{id} ")))
            .unwrap_or_else(|| panic!("{name}: {text}"));
        assert_eq!(
            line.contains(".adlc/changes/f1/mutation.json"),
            explain,
            "{name}: {line}"
        );
    }
}

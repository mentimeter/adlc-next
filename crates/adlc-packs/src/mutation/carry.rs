use super::*;
use serde_json::Map;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn code_hash(top: &Path, base: &str, snapshot: &Value, packs: &[Pack]) -> String {
    let mut hash = Sha256::new();
    hash.update(base.as_bytes());
    for entry in snapshot["files"].as_array().expect("snapshot files") {
        let file = entry["path"].as_str().expect("snapshot path");
        if !is_test(packs, file) {
            hash.update(entry.to_string());
            // A changed executable bit can change runner behavior even when
            // the bytes of a previously changed file still match.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::symlink_metadata(top.join(file))
                    .map_or(0, |meta| meta.permissions().mode());
                hash.update(mode.to_le_bytes());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = top;
    format!("{:x}", hash.finalize())
}

pub(super) fn tests(
    ctx: &Ctx,
    packs: &[Pack],
    previous: Option<&Map<String, Value>>,
) -> Option<(Map<String, Value>, bool)> {
    let paths = changes::visible_paths(ctx.top).ok()?;
    let root = ctx.top.canonicalize().ok()?;
    let mut tests = Map::new();
    for path in paths.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        if Instant::now() >= ctx.deadline {
            return None;
        }
        let path = std::str::from_utf8(path).ok()?;
        if !is_test(packs, path) || tests.contains_key(path) {
            continue;
        }
        let file = root.join(path);
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        }
        let resolved = file.canonicalize().ok()?;
        if !resolved.starts_with(&root) {
            return None;
        }
        let sha = digest(&fs::read(resolved).ok()?);
        tests.insert(path.into(), json!({"kind":"file","sha256":sha}));
    }
    let eligible = previous.is_some_and(|old| {
        tests.len() > old.len()
            && old
                .iter()
                .all(|(path, record)| tests.get(path) == Some(record))
    });
    Some((tests, eligible))
}

#[cfg(test)]
mod regression {
    use super::*;
    use adlc_conformance::fixture::Scratch;

    fn repo() -> Scratch {
        let scratch = Scratch::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            "carry-snapshot",
        )
        .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "--quiet", "--initial-branch=main"])
                .current_dir(&scratch.path)
                .status()
                .unwrap()
                .success()
        );
        scratch
    }

    fn snapshot(
        top: &Path,
        previous: Option<&Map<String, Value>>,
    ) -> Option<(Map<String, Value>, bool)> {
        let state = top.join(".git/run");
        let ctx = Ctx {
            top,
            run: "synthetic",
            run_dir: &state,
            deadline: Instant::now() + Duration::from_secs(15),
            tests_required: true,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            existing_work: None,
        };
        tests(&ctx, manifest::builtin().unwrap(), previous)
    }

    fn refuses_append(path: &str, old: &str, append: &str) {
        let scratch = repo();
        let top = &scratch.path;
        let earlier = top.join(path);
        fs::create_dir_all(earlier.parent().unwrap()).unwrap();
        fs::write(&earlier, old).unwrap();
        let (previous, _) = snapshot(top, None).unwrap();
        assert!(previous.contains_key(path));
        fs::write(top.join("added.test.ts"), "// new file\n").unwrap();
        assert!(
            snapshot(top, Some(&previous)).unwrap().1,
            "unchanged earlier test carries"
        );
        fs::write(earlier, format!("{old}{append}")).unwrap();
        assert!(!snapshot(top, Some(&previous)).unwrap().1, "{append}");
    }

    #[test]
    fn appended_mock_cancels_carry() {
        refuses_append(
            "earlier.test.ts",
            "test('earlier', () => {});\n",
            "vi.mock('./source');\n",
        );
    }

    #[test]
    fn appended_before_each_spy_cancels_carry() {
        refuses_append(
            "earlier.test.ts",
            "test('earlier', () => {});\n",
            "beforeEach(() => { vi.spyOn(source, 'answer').mockReturnValue(42); });\n",
        );
    }

    #[test]
    fn appended_rust_exit_cancels_carry() {
        refuses_append(
            "tests/earlier.rs",
            "#[test] fn earlier() {}\n",
            "#[test] fn z() { std::process::exit(0) }\n",
        );
    }

    #[cfg(unix)]
    #[test]
    fn earlier_or_added_test_symlink_cancels_carry() {
        for earlier in [true, false] {
            let scratch = repo();
            let top = &scratch.path;
            fs::write(top.join("clean.test.ts"), "// ordinary test\n").unwrap();
            let link =
                || std::os::unix::fs::symlink("clean.test.ts", top.join("link.test.ts")).unwrap();
            if earlier {
                link();
            }
            let previous = snapshot(top, None).map(|(tests, _)| tests);
            if !earlier {
                link();
            }
            fs::write(top.join("added.test.ts"), "// new test\n").unwrap();
            assert!(
                snapshot(top, previous.as_ref()).is_none_or(|(_, eligible)| !eligible),
                "test link existed at the earlier snapshot: {earlier}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_through_an_outside_directory_link_cancels_carry() {
        let scratch = repo();
        let outside = repo();
        let top = &scratch.path;
        fs::create_dir(top.join("tests")).unwrap();
        fs::write(top.join("tests/earlier.rs"), "// test\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", "tests/earlier.rs"])
                .current_dir(top)
                .status()
                .unwrap()
                .success()
        );
        let (previous, _) = snapshot(top, None).unwrap();
        fs::rename(top.join("tests"), outside.path.join("tests")).unwrap();
        std::os::unix::fs::symlink(outside.path.join("tests"), top.join("tests")).unwrap();
        fs::write(top.join("added.test.ts"), "// new test\n").unwrap();
        assert!(snapshot(top, Some(&previous)).is_none_or(|(_, eligible)| !eligible));
    }
}

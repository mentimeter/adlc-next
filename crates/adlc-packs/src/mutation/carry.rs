use super::*;
use serde_json::Map;
use std::collections::BTreeSet;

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
    snapshot: &Value,
    previous: Option<&Map<String, Value>>,
) -> Result<(Map<String, Value>, bool), String> {
    let listed = changes::visible_paths(ctx.top).map_err(|e| e.message)?;
    let listed =
        std::str::from_utf8(&listed).map_err(|_| "A Git-visible path is not UTF-8.".to_owned())?;
    let mut paths: BTreeSet<_> = listed.split('\0').filter(|path| !path.is_empty()).collect();
    paths.extend(
        snapshot["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| !file["sha256"].is_null())
            .filter_map(|file| file["path"].as_str()),
    );
    let root = ctx.top.canonicalize().map_err(|e| e.to_string())?;
    let mut tests = Map::new();
    for &path in &paths {
        if Instant::now() >= ctx.deadline {
            return Err("The deadline expired while checking the test snapshot.".into());
        }
        if !is_test(packs, path) {
            continue;
        }
        let file = root.join(path);
        let unreadable = |e| format!("Cannot read test path `{path}`: {e}.");
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(format!("Test path `{path}` is not a regular file.")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(e)),
        }
        let resolved = file.canonicalize().map_err(unreadable)?;
        if !resolved.starts_with(&root) {
            return Err(format!(
                "Test path `{path}` resolves outside the repository."
            ));
        }
        let sha = digest(&fs::read(resolved).map_err(unreadable)?);
        tests.insert(path.into(), json!({"kind":"file","sha256":sha}));
    }
    let eligible = previous.is_some_and(|old| {
        tests.len() > old.len()
            && old
                .iter()
                .all(|(path, record)| tests.get(path) == Some(record))
            && safe_additions(
                packs,
                &paths,
                tests
                    .keys()
                    .map(String::as_str)
                    .filter(|path| !old.contains_key(*path)),
            )
    });
    Ok((tests, eligible))
}

fn safe_additions<'a>(
    packs: &[Pack],
    paths: &BTreeSet<&str>,
    added: impl Iterator<Item = &'a str>,
) -> bool {
    // Default macOS and Windows file systems ignore case when a runner resolves a path.
    let stem = |path: &str| {
        Path::new(&path.to_ascii_lowercase())
            .with_extension("")
            .to_string_lossy()
            .into_owned()
    };
    let mut stems = BTreeMap::new();
    for path in added {
        if path
            .rsplit_once('/')
            .is_some_and(|(dir, _)| dir.split('/').any(|component| component == "__mocks__"))
        {
            return false;
        }
        let file = Path::new(path);
        if test_pack(packs, path).is_some_and(|pack| pack.id == "typescript")
            && !(file.extension().is_some_and(|ext| !ext.is_empty())
                && file
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem.ends_with(".test") || stem.ends_with(".spec")))
        {
            return false;
        }
        if stems.insert(stem(path), path).is_some() {
            return false;
        }
    }
    // Include non-test and unchanged tracked paths: module resolution can
    // choose the added test where a runner used to load one of those files.
    paths
        .iter()
        .all(|path| stems.get(&stem(path)).is_none_or(|added| added == path))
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
        tests(&ctx, manifest::builtin().unwrap(), &Value::Null, previous).ok()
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

    fn can_carry_added_test(earlier: &str, added: &str) -> bool {
        let scratch = repo();
        let top = &scratch.path;
        let write = |path: &str| {
            let file = top.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "// synthetic fixture\n").unwrap();
        };
        write(earlier);
        assert!(
            std::process::Command::new("git")
                .args(["add", "--", earlier])
                .current_dir(top)
                .status()
                .unwrap()
                .success()
        );
        let (previous, _) = snapshot(top, None).unwrap();
        write(added);
        snapshot(top, Some(&previous)).unwrap().1
    }

    #[test]
    fn added_typescript_helper_without_test_or_spec_name_cancels_carry() {
        assert!(!can_carry_added_test(
            "__tests__/helpers.ts",
            "__tests__/another-helper.js",
        ));
    }

    #[test]
    fn added_test_under_a_nested_mock_folder_cancels_carry() {
        assert!(!can_carry_added_test(
            "earlier.test.ts",
            "src/__mocks__/nested/new.spec.ts",
        ));
    }

    #[test]
    fn added_test_with_the_stem_of_a_tracked_file_cancels_carry() {
        assert!(!can_carry_added_test("src/x.test.ts", "src/x.test.js"));
        assert!(!can_carry_added_test("src/x.test.css", "src/x.test.js"));
    }

    #[test]
    fn added_test_whose_stem_differs_only_in_case_cancels_carry() {
        assert!(!can_carry_added_test("src/x.test.ts", "src/X.test.js"));
    }

    #[test]
    fn added_typescript_test_with_a_distinct_stem_can_carry() {
        assert!(can_carry_added_test("src/x.test.ts", "src/y.spec.js"));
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

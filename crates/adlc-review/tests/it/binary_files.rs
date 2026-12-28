//! A file that git would call binary stays visible to reviewers and can be cited
//! (contract §6, "Review: files that git calls binary").
use crate::support;
use adlc_review::{findings, packet::Packet};
use serde_json::json;
use support::{RUN, Repo, git};

fn packet(repo: &Repo) -> Packet {
    Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap()
}

/// Commit the working tree and make that commit the run base.
fn rebase(repo: &mut Repo) {
    git(&repo.top, &["add", "."]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Older base"],
    );
    repo.base = git(&repo.top, &["rev-parse", "HEAD"]);
}

fn cites(packet: &Packet, path: &str, line: u32) -> bool {
    let reply =
        json!({"findings":[{"severity":"high","path":path,"line":line,"text":"Synthetic claim"}]});
    findings::parse_reply(&reply, packet, "correctness").is_ok()
}

#[test]
fn an_attribute_cannot_hide_a_source_diff() {
    for (file, line) in [
        (".gitattributes", "*.rs -diff\n"),
        (".gitattributes", "*.rs binary\n"),
        (".git/info/attributes", "*.rs -diff\n"),
        (".git/info/attributes", "*.rs binary\n"),
    ] {
        let repo = Repo::default();
        std::fs::create_dir_all(repo.top.join(file).parent().unwrap()).unwrap();
        std::fs::write(repo.top.join(file), line).unwrap();
        repo.write("src/a.rs", "changed\n");
        let packet = packet(&repo);
        let source = packet.files.iter().find(|f| f.path == "src/a.rs").unwrap();
        assert!(
            source.diff.contains("\n+changed\n"),
            "{file}: {}",
            source.diff
        );
        assert!(!source.diff.contains("Binary files"), "{file}");
        assert_eq!(source.changed_lines, [1].into(), "{file}");
        assert!(cites(&packet, "src/a.rs", 1), "{file}");
        let whole = adlc_review::snapshot::unified_diff(&repo.top, &repo.base, &packet.to).unwrap();
        assert!(whole.contains("\n+changed\n"), "{file}: {whole}");
    }
}

#[test]
fn a_diff_driver_of_the_clone_does_not_change_the_packet() {
    let plain = Repo::default();
    plain.write("src/a.rs", "changed\n");
    let expected = packet(&plain).files[0].diff.clone();
    let repo = Repo::default();
    std::fs::write(repo.top.join(".git/info/attributes"), "*.rs diff=planted\n").unwrap();
    git(&repo.top, &["config", "diff.planted.binary", "true"]);
    git(&repo.top, &["config", "diff.planted.xfuncname", "^(.*)$"]);
    repo.write("src/a.rs", "changed\n");
    assert_eq!(packet(&repo).files[0].diff, expected);
}

#[test]
fn a_nul_byte_or_other_binary_bytes_in_added_code_refuse_the_packet() {
    for (path, bytes) in [
        ("src/a.rs", &b"fn run() {} // \0\n"[..]),
        ("src/a.rs", &b"fn run() {} // caf\xe9\n"[..]),
        ("src/view.tsx", &b"export const a = 1; // \0\n"[..]),
        ("tools/build.py", &b"print('x')  # \0\n"[..]),
    ] {
        let repo = Repo::default();
        std::fs::create_dir_all(repo.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.top.join(path), bytes).unwrap();
        let error = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap_err();
        assert!(
            error.starts_with(&format!("Review cannot show {path}:")),
            "{error}"
        );
        assert!(
            error.ends_with(&format!(
                "Write {path} as UTF-8 text without NUL bytes, then call done."
            )),
            "{error}"
        );
    }
}

#[test]
fn binary_bytes_outside_the_added_lines_keep_the_code_diff_readable() {
    let mut repo = Repo::default();
    std::fs::write(
        repo.top.join("src/a.rs"),
        b"fn keep() {}\n// old \0 note\n// caf\xe9\nfn last() {}\n",
    )
    .unwrap();
    rebase(&mut repo);
    // The change removes the line that is not UTF-8 and edits a text line. The NUL line stays.
    std::fs::write(
        repo.top.join("src/a.rs"),
        b"fn keep() {}\n// old \0 note\nfn changed() {}\n",
    )
    .unwrap();
    let packet = packet(&repo);
    let file = &packet.files[0];
    assert!(file.diff.contains("\n-// caf\u{fffd}\n"), "{}", file.diff);
    assert!(file.diff.contains("\n+fn changed() {}\n"), "{}", file.diff);
    assert_eq!(file.changed_lines, [3].into());
}

#[test]
fn a_binary_file_that_is_not_code_gets_a_stub_that_a_finding_can_cite() {
    let repo = Repo::default();
    std::fs::create_dir_all(repo.top.join("src/__tests__")).unwrap();
    std::fs::write(
        repo.top.join("src/__tests__/shot.png"),
        [0x89, 0x50, 0x4e, 0x47, 0x00, 0xff, 0x0a, 0x80],
    )
    .unwrap();
    let packet = packet(&repo);
    let file = &packet.files[0];
    assert_eq!(file.path, "src/__tests__/shot.png");
    assert!(file.diff.contains("is a binary file"), "{}", file.diff);
    assert!(!file.diff.contains('\u{fffd}'));
    assert_eq!(file.changed_lines, [1].into());
    assert!(cites(&packet, "src/__tests__/shot.png", 1));
    assert!(!cites(&packet, "src/__tests__/shot.png", 2));
}

#[cfg(unix)]
#[test]
fn a_mode_only_change_and_an_empty_file_have_an_anchor_line() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::default();
    std::fs::set_permissions(
        repo.top.join("src/a.rs"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    repo.write("src/empty.rs", "");
    let packet = packet(&repo);
    let mode = packet.files.iter().find(|f| f.path == "src/a.rs").unwrap();
    assert!(mode.diff.contains("new mode 100755"), "{}", mode.diff);
    assert_eq!(mode.changed_lines, [1].into());
    assert!(cites(&packet, "src/a.rs", 1));
    let empty = packet
        .files
        .iter()
        .find(|f| f.path == "src/empty.rs")
        .unwrap();
    assert_eq!(empty.changed_lines, [1].into());
    assert!(cites(&packet, "src/empty.rs", 1));
}

/// Text files that are not code: a shell script, a make file and a container build file.
const TEXT_FILES: [(&str, &str); 3] = [
    ("scripts/deploy.sh", "echo step"),
    ("Makefile", "\t@echo step"),
    ("Dockerfile", "RUN echo step"),
];

#[test]
fn one_byte_that_is_not_utf8_in_a_text_file_keeps_every_other_line_visible() {
    for (path, line) in TEXT_FILES {
        let repo = Repo::default();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(format!("{line} one\n").as_bytes());
        bytes.extend_from_slice(b"# caf\xe9\n");
        bytes.extend_from_slice(format!("{line} two\n").as_bytes());
        bytes.extend_from_slice(format!("{line} three\n").as_bytes());
        std::fs::create_dir_all(repo.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.top.join(path), &bytes).unwrap();
        let packet = packet(&repo);
        let file = packet.files.iter().find(|f| f.path == path).unwrap();
        assert!(
            !file.diff.contains("is a binary file"),
            "{path}: {}",
            file.diff
        );
        for shown in [
            format!("\n+{line} one\n"),
            "\n+# caf\u{fffd}\n".to_string(),
            format!("\n+{line} two\n"),
            format!("\n+{line} three\n"),
        ] {
            assert!(file.diff.contains(&shown), "{path}: {}", file.diff);
        }
        assert_eq!(file.changed_lines, [1, 2, 3, 4].into(), "{path}");
        assert!(cites(&packet, path, 4), "{path}");
    }
}

#[test]
fn a_nul_byte_after_the_first_bytes_of_a_text_file_shows_as_a_marked_diff() {
    for (path, line) in TEXT_FILES {
        let repo = Repo::default();
        let mut bytes = Vec::new();
        // More than the first 8000 bytes of readable lines, then a NUL byte.
        for n in 0..400 {
            bytes.extend_from_slice(format!("{line} {n:04} padding text\n").as_bytes());
        }
        assert!(bytes.len() > adlc_signals::UNREADABLE_PREFIX_BYTES);
        bytes.extend_from_slice(b"# before \0 after\n");
        bytes.extend_from_slice(format!("{line} last\n").as_bytes());
        std::fs::create_dir_all(repo.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.top.join(path), &bytes).unwrap();
        let packet = packet(&repo);
        let file = packet.files.iter().find(|f| f.path == path).unwrap();
        assert!(!file.diff.contains("is a binary file"), "{path}");
        assert!(
            file.diff
                .contains(&format!("\n+{line} 0000 padding text\n"))
        );
        assert!(
            file.diff.contains("\n+# before \u{fffd} after\n"),
            "{path}: the NUL byte is marked"
        );
        assert!(!file.diff.contains('\0'), "{path}");
        assert!(file.diff.contains(&format!("\n+{line} last\n")), "{path}");
        assert_eq!(file.changed_lines.len(), 402, "{path}");
    }
}

#[test]
fn a_text_file_that_is_mostly_unreadable_still_gets_a_stub() {
    for (path, line) in TEXT_FILES {
        // A NUL byte in the first bytes.
        let repo = Repo::default();
        let mut bytes = format!("{line}\n").into_bytes();
        bytes.extend_from_slice(b"\0\x01\x02\n");
        bytes.extend_from_slice(format!("{line} hidden\n").as_bytes());
        std::fs::create_dir_all(repo.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.top.join(path), &bytes).unwrap();
        let built = packet(&repo);
        let file = built.files.iter().find(|f| f.path == path).unwrap();
        assert!(
            file.diff.contains("is a binary file"),
            "{path}: {}",
            file.diff
        );
        assert_eq!(file.changed_lines, [1].into(), "{path}");

        // Most changed lines hold bytes that are not UTF-8.
        let repo = Repo::default();
        let mut bytes = format!("{line}\n").into_bytes();
        bytes.extend_from_slice(b"\xe9\xe8\n\xff\xfe\n");
        std::fs::create_dir_all(repo.top.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.top.join(path), &bytes).unwrap();
        let built = packet(&repo);
        let file = built.files.iter().find(|f| f.path == path).unwrap();
        assert!(
            file.diff.contains("is a binary file"),
            "{path}: {}",
            file.diff
        );
    }
}

/// One line of synthetic data that is about 560 bytes long.
fn data_line(n: usize) -> String {
    format!(
        "{{\"id\":{n},\"name\":\"event {n}\",\"note\":\"{}\"}}\n",
        "x".repeat(520)
    )
}

#[test]
fn an_oversized_diff_shows_a_stub_only_for_a_data_file() {
    // Each row: name, path, line kind, lines, whether the packet stubs the file, whether it
    // renders. 300 data lines or 3000 code lines are over the cap for one file; 1000 data lines
    // are over the packet limit.
    let rows = [
        (
            "a JSON lines fixture",
            "tests/fixtures/events.jsonl",
            "data",
            1000,
            true,
            true,
        ),
        (
            "a YAML data file",
            "content/items.yaml",
            "data",
            300,
            true,
            true,
        ),
        ("a lockfile", "Cargo.lock", "data", 300, true, true),
        (
            "a minified bundle",
            "web/dist/app.js",
            "minified",
            300,
            true,
            true,
        ),
        (
            "hand-written JavaScript",
            "web/src/app.js",
            "code",
            3000,
            false,
            true,
        ),
        (
            "a small data file",
            "content/small.json",
            "data",
            10,
            false,
            true,
        ),
        (
            "a protected workflow",
            ".github/workflows/data.yml",
            "data",
            300,
            false,
            true,
        ),
        (
            "pack-owned source code",
            "src/big.rs",
            "data",
            1000,
            false,
            false,
        ),
        (
            "a Markdown document",
            "docs/guide.md",
            "data",
            1000,
            false,
            false,
        ),
    ];
    let line = |kind: &str, n: usize| match kind {
        "minified" => format!("var a{n}={};\n", "b".repeat(600)),
        "code" => format!("export const value{n} = compute({n}, \"synthetic\");\n"),
        _ => data_line(n),
    };
    for (name, path, kind, count, stub, renders) in rows {
        let repo = Repo::default();
        repo.write("src/a.rs", "changed\n");
        repo.write(path, &(0..count).map(|n| line(kind, n)).collect::<String>());
        let packet = packet(&repo);
        let file = packet.files.iter().find(|f| f.path == path).unwrap();
        assert_eq!(
            file.diff.contains("is a data file"),
            stub,
            "{name}: {}",
            &file.diff[..200.min(file.diff.len())]
        );
        let source = packet.files.iter().find(|f| f.path == "src/a.rs").unwrap();
        assert!(source.diff.contains("\n+changed\n"), "{name}");
        let rendered = packet.render();
        assert_eq!(rendered.is_ok(), renders, "{name}");
        if stub {
            assert!(file.diff.starts_with(path), "{name}: {}", file.diff);
            assert!(
                file.diff.contains(&format!("adds {count} lines")),
                "{name}: {}",
                file.diff
            );
            assert_eq!(file.changed_lines, [1].into(), "{name}");
            assert!(cites(&packet, path, 1), "{name}");
            let manifest = packet.manifest().unwrap();
            assert_eq!(manifest["stubbed"][0]["path"], path, "{name}");
            assert!(
                manifest["stubbed"][0]["bytes"].as_u64().unwrap()
                    > adlc_review::packet::MAX_FILE_DIFF_BYTES as u64,
                "{name}"
            );
        } else if renders {
            assert!(
                packet.manifest().unwrap().get("stubbed").is_none(),
                "{name}"
            );
        } else {
            let error = rendered.unwrap_err();
            assert!(error.contains(&format!("{path} (")), "{name}: {error}");
        }
    }
}

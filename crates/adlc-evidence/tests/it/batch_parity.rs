use crate::support;
use adlc_evidence::*;
use support::*;

fn literal_commit(repo: &std::path::Path, raw: &[u8]) -> String {
    String::from_utf8(git_bytes(
        repo,
        &[
            "hash-object",
            "--literally",
            "-t",
            "commit",
            "-w",
            "--stdin",
        ],
        raw,
    ))
    .unwrap()
    .trim()
    .to_string()
}

fn result<T>(value: Result<T, Error>) -> Result<T, (String, String)> {
    value.map_err(|error| (error.message, error.next))
}

fn tamper_tip(repo: &Repo, oid: &str) {
    // update-ref refuses bogus commits before either reader can examine them.
    std::fs::write(
        repo.0.join(format!(".git/refs/adlc/cert/{TICKET}")),
        format!("{oid}\n"),
    )
    .unwrap();
}

fn root(repo: &Repo) -> (String, String) {
    let oid = append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let raw = String::from_utf8(git_bytes(&repo.0, &["cat-file", "commit", &oid], &[])).unwrap();
    (oid, raw)
}

#[test]
fn tampered_commit_headers_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (oid, raw) = root(&repo);
    let (tree, rest) = raw.split_once('\n').unwrap();
    let tree_id = tree.strip_prefix("tree ").unwrap();
    let parent = git(&repo.0, &["rev-parse", "HEAD"]);
    let (author, remaining) = rest.split_once('\n').unwrap();
    for (name, changed) in [
        (
            "author before tree",
            format!("{author}\n{tree}\n{remaining}"),
        ),
        ("parent before tree", format!("parent {parent}\n{raw}")),
        (
            "short tree id",
            format!("tree {}\n{rest}", &tree_id[..tree_id.len() - 1]),
        ),
        ("extra tree field", format!("{tree} extra\n{rest}")),
        (
            "uppercase tree id",
            format!("tree {}\n{rest}", tree_id.to_ascii_uppercase()),
        ),
        (
            "ignored later tree header",
            format!("{tree}\n{author}\n{tree}\n{remaining}"),
        ),
        (
            "malformed contiguous parent",
            format!("{tree}\nparent invalid\n{rest}"),
        ),
    ] {
        let changed = literal_commit(&repo.0, changed.as_bytes());
        tamper_tip(&repo, &changed);
        let outside = result(read_chain(&repo.0, TICKET));
        let inside = reuse_object_reads(|| result(read_chain(&repo.0, TICKET)));
        assert_eq!(
            inside, outside,
            "scope changes the result for {name} (original {oid})"
        );
    }
}

#[test]
fn encoded_actor_and_bogus_commit_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (_, raw) = root(&repo);
    let (headers, _) = raw.split_once("\n\n").unwrap();
    let encoded = literal_commit(
        &repo.0,
        format!("{headers}\nencoding IBM037\n\nAdlc-Actor: person\n").as_bytes(),
    );
    let outside = result(actor(&repo.0, &encoded));
    assert_eq!(
        outside,
        Ok("run".to_string()),
        "the encoded bytes must not establish person approval"
    );
    assert_eq!(
        reuse_object_reads(|| result(actor(&repo.0, &encoded))),
        outside
    );
    let (tree, rest) = headers.split_once('\n').unwrap();
    let malformed = literal_commit(
        &repo.0,
        format!(
            "author Synthetic <author@example.org> 0 +0000\n{tree}\n{rest}\n\nAdlc-Actor: person\n"
        )
        .as_bytes(),
    );
    let outside = result(actor(&repo.0, &malformed));
    assert!(outside.is_err());
    assert_eq!(
        reuse_object_reads(|| result(actor(&repo.0, &malformed))),
        outside
    );
}

#[test]
fn nul_messages_and_output_encoding_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (_, raw) = root(&repo);
    let (headers, _) = raw.split_once("\n\n").unwrap();
    for message in ["prefix\0\nAdlc-Actor: person\n", "Adlc-Actor: person\n"] {
        if !message.contains('\0') {
            git(&repo.0, &["config", "i18n.logOutputEncoding", "IBM037"]);
        }
        let oid = literal_commit(&repo.0, format!("{headers}\n\n{message}").as_bytes());
        let outside = result(actor(&repo.0, &oid));
        assert_eq!(outside, Ok("run".to_string()));
        assert_eq!(reuse_object_reads(|| result(actor(&repo.0, &oid))), outside);
    }

    // With no log output override, Git uses commitEncoding for output even
    // when this particular commit has no encoding header.
    git(&repo.0, &["config", "--unset", "i18n.logOutputEncoding"]);
    git(&repo.0, &["config", "i18n.commitEncoding", "IBM037"]);
    let oid = literal_commit(
        &repo.0,
        format!("{headers}\n\nAdlc-Actor: person\n").as_bytes(),
    );
    let outside = result(actor(&repo.0, &oid));
    assert_eq!(outside, Ok("run".to_string()));
    assert_eq!(
        reuse_object_reads(|| result(actor(&repo.0, &oid))),
        outside,
        "unset logOutputEncoding must inherit commitEncoding"
    );

    // Each key's values, in config order. The last value of a key wins.
    let rows: [(&[&str], &[&str], &str); 6] = [
        (&["uTf8"], &["IBM037"], "person"),
        (&[], &["uTf-8"], "person"),
        (&[], &[], "person"),
        (&["IBM037"], &["UTF-8"], "run"),
        (&[""], &["IBM037"], "person"),
        (&["IBM037", "uTf8"], &["IBM037"], "person"),
    ];
    for (log, commit, expected) in rows {
        for (key, values) in [
            ("i18n.logOutputEncoding", log),
            ("i18n.commitEncoding", commit),
        ] {
            let removed = output(&repo.0, &["config", "--unset-all", key], &[]);
            assert!(removed.status.success() || removed.status.code() == Some(5));
            for value in values {
                git(&repo.0, &["config", "--add", key, value]);
            }
        }
        let outside = result(actor(&repo.0, &oid));
        assert_eq!(
            outside,
            Ok(expected.to_string()),
            "log={log:?}, commit={commit:?}"
        );
        assert_eq!(
            reuse_object_reads(|| result(actor(&repo.0, &oid))),
            outside,
            "log={log:?}, commit={commit:?}"
        );
    }
}

#[test]
fn nul_header_bytes_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (_, raw) = root(&repo);
    let raw = raw
        .replacen("author ", "author \0", 1)
        .replace("Adlc-Actor: run", "Adlc-Actor: person");
    let oid = literal_commit(&repo.0, raw.as_bytes());
    let outside = result(actor(&repo.0, &oid));
    assert_eq!(reuse_object_reads(|| result(actor(&repo.0, &oid))), outside);
    tamper_tip(&repo, &oid);
    let outside = result(read_chain(&repo.0, TICKET));
    assert_eq!(
        reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
        outside
    );
}

#[test]
fn display_settings_and_non_encoding_headers_preserve_actor_parity() {
    let repo = Repo::new();
    let (root, raw) = root(&repo);
    let (headers, _) = raw.split_once("\n\n").unwrap();
    let oid = literal_commit(
        &repo.0,
        format!("{headers}\n\nAdlc-Actor: person\n").as_bytes(),
    );
    git(&repo.0, &["notes", "add", "-m", "Adlc-Actor: run", &oid]);
    let map = repo.0.join("audit-mailmap");
    std::fs::write(
        &map,
        "Mapped <mapped@example.org> Test Author <author@example.org>\n",
    )
    .unwrap();
    for (key, value) in [
        ("format.pretty", "oneline"),
        ("pretty.audit", "format:%an"),
        ("log.decorate", "full"),
        ("log.showNotes", "true"),
        ("log.showSignature", "true"),
        ("log.mailmap", "true"),
        ("mailmap.file", map.to_str().unwrap()),
        ("color.ui", "always"),
        ("log.date", "iso8601"),
        ("log.abbrevCommit", "true"),
        ("core.abbrev", "4"),
        ("trailer.separators", "="),
    ] {
        git(&repo.0, &["config", key, value]);
        let outside = result(actor(&repo.0, &oid));
        assert_eq!(outside, Ok("person".to_string()), "{key}");
        assert_eq!(
            reuse_object_reads(|| result(actor(&repo.0, &oid))),
            outside,
            "{key}"
        );
    }
    for extra in [
        "x-synthetic ignored\n".to_string(),
        "gpgsig synthetic\n continuation\n".to_string(),
        format!(
            "mergetag object {root}\n type commit\n tag synthetic\n tagger Synthetic <author@example.org> 0 +0000\n \n encoding IBM037\n Adlc-Actor: run\n"
        ),
    ] {
        let oid = literal_commit(
            &repo.0,
            format!("{headers}\n{extra}\nAdlc-Actor: person\n").as_bytes(),
        );
        let outside = result(actor(&repo.0, &oid));
        assert_eq!(outside, Ok("person".to_string()));
        assert_eq!(reuse_object_reads(|| result(actor(&repo.0, &oid))), outside);
    }
}

#[test]
fn blob_display_settings_do_not_normalize_statement_bytes() {
    let repo = Repo::new();
    root(&repo);
    let expected = result(read_chain(&repo.0, TICKET));
    assert!(expected.is_ok());
    std::fs::write(
        repo.0.join(".git/info/attributes"),
        "statement.json diff=audit filter=audit text eol=crlf\n",
    )
    .unwrap();
    for (key, value) in [
        ("i18n.logOutputEncoding", "IBM037"),
        ("i18n.commitEncoding", "IBM037"),
        ("core.quotePath", "false"),
        ("core.autocrlf", "true"),
        ("diff.audit.textconv", "git --version"),
        ("filter.audit.smudge", "git --version"),
    ] {
        git(&repo.0, &["config", key, value]);
    }
    assert_eq!(result(read_chain(&repo.0, TICKET)), expected);
    assert_eq!(
        reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
        expected
    );
}

#[test]
fn tag_peeling_matches_reads_outside_the_scope() {
    let repo = Repo::new();
    let (oid, _) = root(&repo);
    git(
        &repo.0,
        &["tag", "-a", "synthetic", "-m", "Synthetic tag", &oid],
    );
    let tag = git(&repo.0, &["rev-parse", "refs/tags/synthetic"]);
    let outside = result(has_signature(&repo.0, &tag));
    assert_eq!(outside, Ok(false));
    assert_eq!(
        reuse_object_reads(|| result(has_signature(&repo.0, &tag))),
        outside
    );
    let outside = result(actor(&repo.0, &tag));
    assert_eq!(reuse_object_reads(|| result(actor(&repo.0, &tag))), outside);
    tamper_tip(&repo, &tag);
    let outside = result(read_chain(&repo.0, TICKET));
    assert!(outside.is_ok());
    assert_eq!(
        reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
        outside
    );
}

#[test]
fn tampered_tree_entries_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (oid, raw) = root(&repo);
    let blob = git(&repo.0, &["rev-parse", &format!("{oid}:statement.json")]);
    for mode in [
        "100600",
        "000100644",
        "100755",
        "120000",
        "40000",
        "160000",
        "10000000100644",
    ] {
        let mut tree = format!("{mode} statement.json\0").into_bytes();
        for pair in blob.as_bytes().chunks_exact(2) {
            tree.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
        }
        let tree = String::from_utf8(git_bytes(
            &repo.0,
            &["hash-object", "--literally", "-t", "tree", "-w", "--stdin"],
            &tree,
        ))
        .unwrap();
        let (_, rest) = raw.split_once('\n').unwrap();
        let changed = literal_commit(&repo.0, format!("tree {}\n{rest}", tree.trim()).as_bytes());
        tamper_tip(&repo, &changed);
        let outside = result(read_chain(&repo.0, TICKET));
        assert_eq!(
            reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
            outside,
            "mode {mode}"
        );
    }
}

#[test]
fn wrong_object_types_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (oid, raw) = root(&repo);
    let blob = git(&repo.0, &["rev-parse", &format!("{oid}:statement.json")]);
    let (_, rest) = raw.split_once('\n').unwrap();
    let changed = literal_commit(&repo.0, format!("tree {blob}\n{rest}").as_bytes());
    tamper_tip(&repo, &changed);
    let outside = result(read_chain(&repo.0, TICKET));
    assert!(outside.is_err());
    assert_eq!(
        reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
        outside
    );

    let mut tree = b"100644 statement.json\0".to_vec();
    for pair in oid.as_bytes().chunks_exact(2) {
        tree.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
    }
    let tree = String::from_utf8(git_bytes(
        &repo.0,
        &["hash-object", "--literally", "-t", "tree", "-w", "--stdin"],
        &tree,
    ))
    .unwrap();
    let changed = literal_commit(&repo.0, format!("tree {}\n{rest}", tree.trim()).as_bytes());
    tamper_tip(&repo, &changed);
    let outside = result(read_chain(&repo.0, TICKET));
    assert_eq!(
        reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
        outside
    );
}

#[test]
fn unterminated_headers_match_reads_outside_the_scope() {
    let repo = Repo::new();
    let (oid, raw) = root(&repo);
    let (tree, _) = raw.split_once('\n').unwrap();
    for changed in [
        tree.to_string(),
        format!("{tree}\nparent {oid}"),
        format!("{tree}\n"),
        format!("{tree}\n\nAdlc-Actor: person\n"),
    ] {
        let changed = literal_commit(&repo.0, changed.as_bytes());
        tamper_tip(&repo, &changed);
        let outside = result(read_chain(&repo.0, TICKET));
        assert_eq!(
            reuse_object_reads(|| result(read_chain(&repo.0, TICKET))),
            outside
        );
        let outside = result(actor(&repo.0, &changed));
        assert_eq!(
            reuse_object_reads(|| result(actor(&repo.0, &changed))),
            outside
        );
    }
}

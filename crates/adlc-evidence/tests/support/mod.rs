#![allow(dead_code)]
use adlc_evidence::*;
use std::path::Path;
use std::process::Command;
mod repo;
pub use repo::*;

pub const TICKET: &str = "T-00000000000000000000000001";
pub fn statement(repo: &Path, step: &str) -> Statement {
    Statement {
        _type: STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(repo, "HEAD", None).unwrap(),
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
            eval: false,
            ticket: TICKET.into(),
            step: step.into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: "0.0.0".into(),
                policy: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    }
}
pub fn chain(repo: &Path, signer: &Signer) -> Vec<(String, Vec<u8>)> {
    for step in ["build", "review", "certificate"] {
        append(repo, TICKET, statement(repo, step), signer).unwrap();
    }
    read_chain(repo, TICKET).unwrap()
}
pub fn bytes(st: &Statement) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(st).unwrap();
    bytes.push(b'\n');
    bytes
}
/// Rewrites one byte, then rebuilds all descendants with their original bytes.
pub fn rewrite(
    repo: &Path,
    entries: &[(String, Vec<u8>)],
    index: usize,
    whitespace: bool,
) -> Vec<String> {
    let mut parent = index.checked_sub(1).map(|i| entries[i].0.clone());
    let mut changed = Vec::new();
    for (i, (original_commit, original)) in entries.iter().enumerate().skip(index) {
        let mut data = original.clone();
        if i == index {
            if whitespace {
                data.insert(0, b' ');
            } else {
                let key = b"\"time\":\"2026";
                let mut matches = data
                    .windows(key.len())
                    .enumerate()
                    .filter(|(_, w)| *w == key);
                let n = matches
                    .next()
                    .expect("statement must contain the time field")
                    .0
                    + key.len()
                    - 4;
                assert!(matches.next().is_none(), "time field must be unique");
                data[n + 3] = b'7';
                assert_eq!(data.iter().zip(original).filter(|(a, b)| a != b).count(), 1);
            }
        }
        let blob =
            String::from_utf8(git_bytes(repo, &["hash-object", "-w", "--stdin"], &data)).unwrap();
        let tree = String::from_utf8(git_bytes(
            repo,
            &["mktree"],
            format!("100644 blob {}\tstatement.json\n", blob.trim()).as_bytes(),
        ))
        .unwrap();
        // Preserve the original signature: a signed tip must fail because the
        // signed tree changed, not merely because the signature was removed.
        let raw = String::from_utf8(git_bytes(
            repo,
            &["cat-file", "commit", original_commit],
            &[],
        ))
        .unwrap();
        let (headers, message) = raw.split_once("\n\n").unwrap();
        let mut rebuilt = String::new();
        for line in headers.lines() {
            if line.starts_with("tree ") {
                rebuilt.push_str(&format!("tree {}\n", tree.trim()));
            } else if line.starts_with("parent ") {
                rebuilt.push_str(&format!("parent {}\n", parent.as_deref().unwrap()));
            } else {
                rebuilt.push_str(line);
                rebuilt.push('\n');
            }
        }
        rebuilt.push('\n');
        rebuilt.push_str(message);
        let commit = String::from_utf8(git_bytes(
            repo,
            &["hash-object", "-w", "-t", "commit", "--stdin"],
            rebuilt.as_bytes(),
        ))
        .unwrap()
        .trim()
        .to_string();
        parent = Some(commit.clone());
        changed.push(commit);
    }
    git(
        repo,
        &[
            "update-ref",
            &format!("refs/adlc/cert/{TICKET}"),
            parent.as_deref().unwrap(),
            &entries.last().unwrap().0,
        ],
    );
    changed
}
pub fn key(repo: &Path) -> Option<(Signer, Verify<'static>)> {
    let path = repo.join("test signing key");
    let result = Command::new("ssh-keygen")
        .args(["-t", "ed25519", "-N", "", "-q", "-f"])
        .arg(&path)
        .output();
    let out = match result {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("Skipping key mode: ssh-keygen is not on PATH (CI is unset).");
            return None;
        }
        Err(e) => panic!("Install ssh-keygen to run key-mode tests: {e}"),
    };
    assert!(
        out.status.success(),
        "ssh-keygen failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let public = std::fs::read_to_string(path.with_extension("pub")).unwrap();
    let allowed = repo.join("allowed signers");
    std::fs::write(&allowed, format!("author@example.org {public}")).unwrap();
    git(repo, &["config", "gpg.format", "ssh"]);
    git(
        repo,
        &[
            "config",
            "user.signingkey",
            &path.to_string_lossy().replace('\\', "/"),
        ],
    );
    Some((Signer::Git, Verify::AllowedSigners(allowed)))
}

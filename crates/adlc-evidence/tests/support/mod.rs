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
    for (i, (_, original)) in entries.iter().enumerate().skip(index) {
        let mut data = original.clone();
        if i == index {
            if whitespace {
                data.insert(0, b' ');
            } else {
                let n = data.windows(4).position(|w| w == b"pass").unwrap();
                data[n..n + 4].copy_from_slice(b"fail");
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
        let mut args = vec![
            "commit-tree",
            tree.trim(),
            "--no-gpg-sign",
            "-m",
            "rewrite\n\nAdlc-Signer: unsigned",
        ];
        if let Some(ref p) = parent {
            args.extend(["-p", p]);
        }
        let commit = git(repo, &args);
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
pub fn key(repo: &Path) -> Option<(Signer, Verify)> {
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
    std::fs::write(&allowed, format!("author@example.test {public}")).unwrap();
    Some((
        Signer::LocalKey { key: path },
        Verify::AllowedSigners(allowed),
    ))
}

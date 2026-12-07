#![cfg(unix)]
use crate::support;
use adlc_evidence::*;
use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};
use support::*;

fn script(path: &Path, text: &str) {
    write_executable(path, &format!("#!/bin/sh\n{text}\n"), 0o755);
}

fn child(name: &str) -> Option<std::path::PathBuf> {
    (std::env::var("ADLC_PLANTED_TEST").as_deref() == Ok(name))
        .then(|| std::env::var_os("ADLC_PLANTED_REPO").unwrap().into())
}

fn reexec(name: &str, repo: &Path, cwd: &Path, path: &std::ffi::OsStr) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("planted::{name}"), "--nocapture"])
        .current_dir(cwd)
        .env("ADLC_PLANTED_TEST", name)
        .env("ADLC_PLANTED_REPO", repo)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&out);
}

#[test]
fn nested_head_and_objects_do_not_move_repository_top() {
    let name = "nested_head_and_objects_do_not_move_repository_top";
    if let Some(top) = child(name) {
        let sub = top.join("sub");
        git_read_command(&sub)
            .unwrap()
            .arg("--version")
            .output()
            .unwrap();
        assert!(!top.join("planted-used").exists());
        return;
    }
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join("sub/objects")).unwrap();
    std::fs::write(repo.0.join("sub/objects/keep"), "synthetic\n").unwrap();
    std::fs::create_dir(repo.0.join("bin")).unwrap();
    std::fs::write(repo.0.join("sub/HEAD"), "synthetic\n").unwrap();
    script(
        &repo.0.join("bin/git"),
        &format!(": > '{}'", repo.0.join("planted-used").display()),
    );
    git(&repo.0, &["add", "sub", "bin"]);
    git(
        &repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Synthetic nested layout",
        ],
    );
    let path = std::env::join_paths(
        std::iter::once(repo.0.join("bin"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    reexec(name, &repo.0, &repo.0.join("sub"), &path);
}

#[test]
fn verify_ignores_clone_gpg_ssh_program() {
    if isolated("planted::verify_ignores_clone_gpg_ssh_program") {
        return;
    }
    let repo = Repo::new();
    let Some((signer, verify)) = key(&repo.0) else {
        return;
    };
    append(&repo.0, TICKET, statement(&repo.0, "build"), &signer).unwrap();
    let program = repo.0.join("planted-verifier");
    let marker = repo.0.join("planted-used");
    script(&program, &format!(": > '{}'\nexit 1", marker.display()));
    git(
        &repo.0,
        &["config", "gpg.ssh.program", program.to_str().unwrap()],
    );
    // A clone-controlled revocation file must not affect allowed-signers verification.
    let revoked = repo.0.join("revoked signers");
    std::fs::write(
        &revoked,
        std::fs::read(repo.0.join("test signing key.pub")).unwrap(),
    )
    .unwrap();
    git(
        &repo.0,
        &[
            "config",
            "gpg.ssh.revocationFile",
            revoked.to_str().unwrap(),
        ],
    );
    let result = check_chain(&repo.0, TICKET, &verify);
    assert!(!marker.exists(), "clone SSH verifier ran");
    result.unwrap();
}

#[test]
fn only_signature_verification_receives_temporary_directories() {
    let name = "only_signature_verification_receives_temporary_directories";
    if let Some(top) = child(name) {
        check_chain(
            &top,
            TICKET,
            &Verify::AllowedSigners(top.join("allowed signers")),
        )
        .unwrap();
        assert!(top.join("verify-temp-used").exists());
        return;
    }
    // The core signs with git here, so the user's git config must not reach it.
    if isolated(&format!("planted::{name}")) {
        return;
    }
    let repo = Repo::new();
    let Some((signer, _)) = key(&repo.0) else {
        return;
    };
    append(&repo.0, TICKET, statement(&repo.0, "build"), &signer).unwrap();
    let tools = Repo::empty();
    let command = git_read_command(&repo.0).unwrap();
    let quote = |path: &Path| format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"));
    // scratch: allow: only compared with the child's TMPDIR; nothing is created.
    let temp = quote(&std::env::temp_dir());
    script(
        &tools.0.join("git"),
        &format!(
            "case \" $* \" in\n *\" verify-commit \"*)\n [ \"$TMPDIR\" = {temp} ] && [ \"$TEMP\" = {temp} ] && [ \"$TMP\" = {temp} ] || exit 86\n : > {}\n ;;\n *)\n [ -z \"${{TMPDIR+x}}${{TEMP+x}}${{TMP+x}}\" ] || exit 87\n ;;\nesac\nexec {} \"$@\"",
            quote(&repo.0.join("verify-temp-used")),
            quote(Path::new(command.get_program())),
        ),
    );
    let path = std::env::join_paths(
        std::iter::once(tools.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

#[test]
fn verify_never_runs_clone_gpg_program_for_pgp_header() {
    let repo = Repo::new();
    let commit = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let raw = git(&repo.0, &["cat-file", "commit", &commit]);
    let (headers, message) = raw.split_once("\n\n").unwrap();
    let armor = format!("-----{} PGP {}-----", "BEGIN", "SIGNATURE");
    let rebuilt = format!("{headers}\ngpgsig {armor}\n synthetic\n\n{message}\n");
    let oid = String::from_utf8(git_bytes(
        &repo.0,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        rebuilt.as_bytes(),
    ))
    .unwrap();
    git(
        &repo.0,
        &[
            "update-ref",
            &format!("refs/adlc/cert/{TICKET}"),
            oid.trim(),
        ],
    );
    let program = repo.0.join("planted-verifier");
    let marker = repo.0.join("planted-used");
    script(&program, &format!(": > '{}'\nexit 1", marker.display()));
    git(
        &repo.0,
        &["config", "gpg.program", program.to_str().unwrap()],
    );
    let error = check_chain(
        &repo.0,
        TICKET,
        &Verify::AllowedSigners(repo.0.join("allowed")),
    )
    .unwrap_err();
    assert!(!marker.exists(), "clone PGP verifier ran");
    assert!(
        error
            .to_string()
            .contains("exactly one SSH signature header"),
        "{error}"
    );
}

#[test]
fn curl_resolution_skips_world_writable_folder() {
    let name = "curl_resolution_skips_world_writable_folder";
    if let Some(top) = child(name) {
        let host = GitHub::new(
            "https://example.test".into(),
            "example/project".into(),
            Secret::new(["synthetic", "authorization"].join("-")),
        )
        .unwrap();
        assert_eq!(host.api_call("GET", "/fixture", None).unwrap()["ok"], true);
        assert!(!top.join("planted-used").exists());
        return;
    }
    let repo = Repo::new();
    let planted = Repo::empty();
    let trusted = Repo::empty();
    script(
        &planted.0.join("curl"),
        &format!(
            ": > '{}'\nprintf '{{\"ok\":true}}\\n200'",
            repo.0.join("planted-used").display()
        ),
    );
    script(
        &trusted.0.join("curl"),
        "while IFS= read -r line; do :; done\nprintf '{\"ok\":true}\\n200'",
    );
    std::fs::set_permissions(&planted.0, std::fs::Permissions::from_mode(0o777)).unwrap();
    let path = std::env::join_paths([&planted.0, &trusted.0]).unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

fn parent_case(name: &str, mode: u32, allowed: bool) {
    if let Some(top) = child(name) {
        git_read_command(&top)
            .unwrap()
            .arg("--version")
            .output()
            .unwrap();
        assert_eq!(top.join("planted-used").exists(), allowed);
        return;
    }
    let repo = Repo::new();
    let tools = Repo::empty();
    let bin = tools.0.join("bin");
    std::fs::create_dir(&bin).unwrap();
    script(
        &bin.join("git"),
        &format!(": > '{}'", repo.0.join("planted-used").display()),
    );
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(mode)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    reexec(name, &repo.0, &repo.0, &path);
}

#[test]
fn skips_git_under_renamable_parent() {
    parent_case("skips_git_under_renamable_parent", 0o777, false);
}

#[test]
fn allows_git_under_sticky_parent() {
    parent_case("allows_git_under_sticky_parent", 0o1777, true);
}

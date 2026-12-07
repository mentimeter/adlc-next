use crate::support;
use adlc_evidence::GitReader;
use support::*;

#[test]
fn read_command_blanks_every_clone_filter() {
    for source in [
        "local", "process", "name", "include", "worktree", "required",
    ] {
        let repo = Repo::new();
        let driver = if source == "name" { "a.b=c" } else { "planted" };
        let attribute = format!("base.txt filter={driver}\n");
        if source == "process" {
            repo.commit(".gitattributes", &attribute);
        } else {
            std::fs::write(repo.0.join(".git/info/attributes"), attribute).unwrap();
        }
        let key = format!(
            "filter.{driver}.{}",
            if source == "process" {
                "process"
            } else {
                "clean"
            }
        );
        let program = ": > planted-filter-ran";
        match source {
            "include" => {
                let config = repo.0.join(".git/filters");
                git(
                    &repo.0,
                    &["config", "--file", config.to_str().unwrap(), &key, program],
                );
                git(&repo.0, &["config", "include.path", "filters"]);
            }
            "worktree" => {
                git(&repo.0, &["config", "extensions.worktreeConfig", "true"]);
                git(&repo.0, &["config", "--worktree", &key, program]);
            }
            _ => {
                git(&repo.0, &["config", &key, program]);
            }
        }
        if source == "required" {
            git(&repo.0, &["config", "filter.planted.required", "true"]);
        }
        std::fs::OpenOptions::new()
            .write(true)
            .open(repo.0.join("base.txt"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        let reader = GitReader::open(&repo.0).unwrap();
        for args in [
            vec!["status", "--porcelain"],
            vec!["hash-object", "--", "base.txt"],
        ] {
            let output = reader.command().args(&args).output().unwrap();
            assert!(
                !repo.0.join("planted-filter-ran").exists(),
                "{source}: {args:?} ran filter"
            );
            assert!(
                output.status.success(),
                "{source}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

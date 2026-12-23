//! `adlc-next measure verdict`: the exit code and the first line, one process per call
//! (contract §7.1).
use serde_json::json;
use std::path::Path;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn result(passed: u64, failed: u64) -> String {
    json!({"schema": "adlc.measurement/1", "observations": [
        {"target": "scenario:a", "labels": {"surface": "alpha"},
         "passed": passed, "failed": failed, "skipped": 0, "errored": 0}
    ]})
    .to_string()
}

#[test]
fn verdict_exit_codes_follow_the_outcome() {
    let scratch = adlc_conformance::fixture::Scratch::temp("measure-verb");
    let dir: &Path = &scratch;
    write(
        &dir.join("pack.json"),
        &json!({"practices": [{"id": "behaviour", "measure": {
            "groupBy": ["surface"],
            "thresholds": {"existing": {"maxDropPoints": 5}}}}]})
        .to_string(),
    );
    for (name, base, head) in [("same", (20, 0), (20, 0)), ("dropped", (20, 0), (16, 4))] {
        write(&dir.join(name).join("1/base.json"), &result(base.0, base.1));
        write(&dir.join(name).join("1/head.json"), &result(head.0, head.1));
    }
    write(&dir.join("half/1/head.json"), &result(20, 0));
    let pack = dir.join("pack.json");
    let rows: &[(&str, &str, &[&str], i32, &str)] = &[
        ("pass", "same", &[], 0, "pass"),
        ("fail", "dropped", &[], 1, "fail"),
        (
            "set flips the verdict",
            "dropped",
            &["--set", "existing.maxDropPoints=25"],
            0,
            "pass",
        ),
        ("missing base file", "half", &[], 3, "inconclusive"),
        ("bad --set key", "same", &["--set", "nope=1"], 1, ""),
    ];
    for (name, results, extra, code, first) in rows {
        let out = adlc_conformance::core::clean_command(env!("CARGO_BIN_EXE_adlc-next"))
            .args(["measure", "verdict", "--pack"])
            .arg(&pack)
            .arg("--results")
            .arg(dir.join(results))
            .args(*extra)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(*code), "{name}: {stdout}");
        assert_eq!(stdout.lines().next().unwrap_or(""), *first, "{name}");
    }
    let out = adlc_conformance::core::clean_command(env!("CARGO_BIN_EXE_adlc-next"))
        .args(["measure", "verdict"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "missing flags");
    let out = adlc_conformance::core::clean_command(env!("CARGO_BIN_EXE_adlc-next"))
        .args(["measure", "verdict", "--bogus"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "an unknown flag is a usage error"
    );
}

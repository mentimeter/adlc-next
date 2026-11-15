mod support;
use std::path::Path;
use std::process::Output;
use support::{BIN, scratch_repo};

fn doctor(root: &Path, xdg: bool, path: &Path) -> Output {
    let mut c = support::command();
    c.arg("doctor")
        .env("HOME", root)
        .env_remove("USERPROFILE")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env("PATH", path)
        .env_remove("ADLC_NEXT_BIN");
    if xdg {
        c.env("XDG_CONFIG_HOME", root.join("config"));
    } else {
        c.env_remove("XDG_CONFIG_HOME");
    }
    c.output().unwrap()
}
fn binary_dir() -> &'static Path {
    Path::new(BIN).parent().unwrap()
}

#[cfg(unix)]
#[test]
fn doctor_reports_stalled_gh_auth_as_missing_without_failing() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let root = scratch_repo("doctor-stalled-gh");
    let tmp = root.join("gh.tmp");
    let gh = root.join("gh");
    let mut file = std::fs::File::create(&tmp).unwrap();
    // Use exec and an absolute path so killing gh leaves no sleeping child.
    file.write_all(b"#!/bin/sh\nexec /bin/sleep 60\n").unwrap();
    file.sync_all().unwrap();
    drop(file);
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::rename(tmp, gh).unwrap();
    let path = std::env::join_paths([root.as_path(), binary_dir()]).unwrap();
    let start = Instant::now();
    let output = doctor(&root, true, Path::new(&path));
    assert!(start.elapsed() < Duration::from_secs(30));
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("gh-auth: missing:"), "{text}");
    assert!(text.contains("did not answer within 5 seconds"), "{text}");
    assert!(text.contains("Fix: gh auth login"), "{text}");
}

#[test]
fn doctor_names_the_signing_key_limit() {
    let root = scratch_repo("doctor-signing-limit");
    let output = doctor(&root, true, binary_dir());
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let note = text.lines().find(|line| line.starts_with("signing: note:"));
    assert!(note.is_some(), "{text}");
    let note = note.unwrap();
    for word in ["approve", "touch", "passphrase"] {
        assert!(note.contains(word), "{note}");
    }
}

#[cfg(unix)]
fn doctor_with_curl(label: &str, script: Option<&str>) -> Output {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch_repo(label);
    let curl = root.join("curl");
    if let Some(script) = script {
        std::fs::write(&curl, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("PATH", binary_dir())
        .env("ADLC_CURL", curl)
        .env_remove("OPENCODE_CONFIG_DIR")
        .env(
            "AI_GATEWAY_API_KEY",
            ["synthetic", "doctor", "key"].join("-"),
        )
        .env_remove("ADLC_NEXT_BIN")
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn doctor_warns_about_missing_curl_without_failing() {
    let output = doctor_with_curl("doctor-missing-curl", None);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("warning") && text.contains("curl") && text.contains("ADLC_CURL"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_warns_about_old_curl_without_failing() {
    let output = doctor_with_curl("doctor-old-curl", Some("echo 'curl 7.53.1 test'"));
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("warning") && text.contains("7.53.1") && text.contains("7.54.0"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_checks_minimum_curl_without_forwarding_the_gateway_key() {
    let output = doctor_with_curl(
        "doctor-curl-no-key",
        Some("test -z \"${AI_GATEWAY_API_KEY}\" || exit 1\necho 'curl 7.54.0 test'"),
    );
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("curl: 7.54.0"), "{text}");
    assert!(!text.contains("warning"), "{text}");
}

#[cfg(unix)]
#[test]
fn doctor_reports_curl_version() {
    let output = doctor_with_curl("doctor-curl-version", Some("echo 'curl 8.7.1 test'"));
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("curl: 8.7.1"), "{text}");
}
#[test]
fn doctor_installs_then_reports_ok() {
    let root = scratch_repo("doctor-install");
    let r = doctor(&root, true, binary_dir());
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let plugin = root.join("config/opencode/plugins/adlc-next");
    assert_eq!(
        std::fs::read_to_string(plugin.join("index.ts")).unwrap(),
        adlc_core::doctor::OPENCODE_PLUGIN
    );
    let package: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(plugin.join("package.json")).unwrap())
            .unwrap();
    assert_eq!(package["exports"]["."], "./index.ts");
    let r = doctor(&root, true, binary_dir());
    assert!(r.status.success());
    assert_eq!(
        String::from_utf8_lossy(&r.stdout).lines().last(),
        Some("OK")
    );
}

#[test]
fn doctor_warns_when_opencode_reads_an_override_folder() {
    let root = scratch_repo("doctor-override");
    let reads = root.join("override");
    let installs = root.join("config").join("opencode");
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env_remove("USERPROFILE")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("OPENCODE_CONFIG_DIR", &reads)
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let warning = text
        .lines()
        .find(|line| line.starts_with("opencode: warning:"))
        .expect("config mismatch warning");
    for needle in [
        reads.to_str().unwrap(),
        installs.to_str().unwrap(),
        "OPENCODE_CONFIG_DIR",
        "OpenCode reads",
        "where doctor installs the plugin",
        "Unset",
    ] {
        assert!(warning.contains(needle), "{warning}");
    }
    assert!(installs.join("plugins/adlc-next/index.ts").is_file());
    assert!(!reads.exists());
}

#[test]
fn doctor_does_not_warn_when_override_matches_install_folder() {
    let root = scratch_repo("doctor-same-folder");
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env_remove("USERPROFILE")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("OPENCODE_CONFIG_DIR", root.join("config/opencode"))
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("opencode: warning:"));
}

#[test]
fn doctor_warns_when_opencode_reads_relative_xdg() {
    let root = scratch_repo("doctor-relative-xdg");
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env_remove("USERPROFILE")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env("XDG_CONFIG_HOME", "relative-config")
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let warning = text
        .lines()
        .find(|line| line.starts_with("opencode: warning:"))
        .expect("relative XDG warning");
    for needle in [
        Path::new("relative-config")
            .join("opencode")
            .to_str()
            .unwrap(),
        root.join(".config/opencode").to_str().unwrap(),
        "XDG_CONFIG_HOME",
    ] {
        assert!(warning.contains(needle), "{warning}");
    }
    assert!(
        root.join(".config/opencode/plugins/adlc-next/index.ts")
            .is_file()
    );
}
#[test]
fn doctor_updates_a_stale_plugin() {
    let root = scratch_repo("doctor-update");
    let plugin = root.join("config/opencode/plugins/adlc-next");
    std::fs::create_dir_all(&plugin).unwrap();
    for name in ["index.ts", "package.json"] {
        std::fs::write(plugin.join(name), "stale").unwrap();
    }
    let r = doctor(&root, true, binary_dir());
    assert!(r.status.success());
    assert!(String::from_utf8_lossy(&r.stdout).contains("updated"));
    assert_eq!(
        std::fs::read_to_string(plugin.join("index.ts")).unwrap(),
        adlc_core::doctor::OPENCODE_PLUGIN
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(plugin.join("package.json")).unwrap()
        )
        .is_ok()
    );
}
#[test]
fn doctor_reports_binary_not_on_path() {
    let root = scratch_repo("doctor-no-path");
    let r = doctor(&root, true, &root);
    assert!(!r.status.success());
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(
        text.contains("PATH") && text.contains("adlc-next"),
        "{text}"
    );
}
#[test]
fn doctor_falls_back_to_home_config() {
    let root = scratch_repo("doctor-home");
    let r = doctor(&root, false, binary_dir());
    assert!(r.status.success());
    assert!(
        root.join(".config/opencode/plugins/adlc-next/index.ts")
            .is_file()
    );
}

#[cfg(windows)]
#[test]
fn doctor_falls_back_to_userprofile_when_home_is_unset() {
    let root = scratch_repo("doctor-userprofile");
    let r = support::command()
        .arg("doctor")
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("ADLC_NEXT_BIN")
        .env("USERPROFILE", &root)
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stdout));
    assert!(
        root.join(".config/opencode/plugins/adlc-next/index.ts")
            .is_file()
    );
}

#[test]
fn doctor_explains_how_to_fix_an_unsafe_config_folder() {
    let root = scratch_repo("doctor-unsafe-home");
    let r = support::command()
        .arg("doctor")
        .env("HOME", root.join("nested/../home"))
        .env_remove("USERPROFILE")
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(!r.status.success());
    let message = String::from_utf8_lossy(&r.stdout);
    assert!(
        message.contains("absolute") && message.contains("..") && message.contains("Set"),
        "{message}"
    );
    assert!(!root.join("nested").exists());
}

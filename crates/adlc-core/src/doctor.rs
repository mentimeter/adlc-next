//! Install the user-level adapter.
pub const OPENCODE_PLUGIN: &str = include_str!("../../../adapters/opencode/index.ts");

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
#[derive(Debug, PartialEq)]
pub enum BinaryCheck {
    Found(PathBuf),
    Missing,
    Different(PathBuf),
}
pub fn opencode_config_dir(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    env("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(s).join("opencode"))
        .or_else(|| {
            env("HOME")
                .filter(|s| !s.is_empty())
                .map(|s| PathBuf::from(s).join(".config/opencode"))
        })
}
pub fn check_binary(path: Option<OsString>, running: &Path) -> BinaryCheck {
    if let Some(path) = path {
        for dir in std::env::split_paths(&path) {
            let binary = dir.join(format!("adlc-next{}", std::env::consts::EXE_SUFFIX));
            if !executable(&binary) {
                continue;
            }
            return if binary.canonicalize().ok() == running.canonicalize().ok() {
                BinaryCheck::Found(binary)
            } else {
                BinaryCheck::Different(binary)
            };
        }
    }
    BinaryCheck::Missing
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

const PACKAGE: &str = include_str!("../../../adapters/opencode/package.json");

#[derive(Debug, PartialEq)]
pub enum PluginState {
    Installed,
    Updated,
    UpToDate,
}

pub fn plugin_path(config_dir: &Path) -> PathBuf {
    config_dir.join("plugins/adlc-next")
}

pub fn install_plugin(config_dir: &Path) -> io::Result<PluginState> {
    let dir = plugin_path(config_dir);
    let existed = dir.join("index.ts").exists() || dir.join("package.json").exists();
    std::fs::create_dir_all(&dir)?;
    let mut changed = false;
    for (name, content) in [("index.ts", OPENCODE_PLUGIN), ("package.json", PACKAGE)] {
        let target = dir.join(name);
        if std::fs::read(&target).is_ok_and(|bytes| bytes == content.as_bytes()) {
            continue;
        }
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &target)?;
        changed = true;
    }
    Ok(if !changed {
        PluginState::UpToDate
    } else if existed {
        PluginState::Updated
    } else {
        PluginState::Installed
    })
}

pub fn run(out: &mut impl Write) -> i32 {
    match checks(out) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(
                out,
                "doctor: {error}. Fix this check, then run adlc-next doctor again."
            );
            1
        }
    }
}

fn checks(out: &mut impl Write) -> io::Result<()> {
    let config = opencode_config_dir(|name| std::env::var_os(name)).ok_or_else(|| {
        io::Error::other("Set HOME or XDG_CONFIG_HOME to choose the OpenCode config folder")
    })?;
    let state = install_plugin(&config).map_err(|e| {
        io::Error::other(format!(
            "Cannot install the plugin in {}: {e}. Check that the folder is writable",
            config.display()
        ))
    })?;
    let label = match state {
        PluginState::Installed => "installed",
        PluginState::Updated => "updated",
        PluginState::UpToDate => "up to date",
    };
    writeln!(out, "plugin: {label} ({})", plugin_path(&config).display())?;
    let running = std::env::current_exe()?;
    match check_binary(std::env::var_os("PATH"), &running) {
        BinaryCheck::Found(path) => writeln!(out, "binary: {}", path.display())?,
        BinaryCheck::Missing => {
            return Err(io::Error::other(
                "adlc-next is not on PATH. Install it or add its folder to PATH",
            ));
        }
        BinaryCheck::Different(path) => {
            return Err(io::Error::other(format!(
                "PATH selects {}, not {}. Put the running binary's folder first on PATH",
                path.display(),
                running.display()
            )));
        }
    }
    if state == PluginState::UpToDate {
        writeln!(out, "OK")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_folder_uses_xdg_then_home() {
        assert_eq!(
            opencode_config_dir(|key| match key {
                "XDG_CONFIG_HOME" => Some("/synthetic/config".into()),
                "HOME" => Some("/synthetic/home".into()),
                _ => None,
            }),
            Some(PathBuf::from("/synthetic/config/opencode"))
        );
        assert_eq!(
            opencode_config_dir(|key| (key == "HOME").then(|| "/synthetic/home".into())),
            Some(PathBuf::from("/synthetic/home/.config/opencode"))
        );
        assert_eq!(opencode_config_dir(|_| None), None);
    }
    #[test]
    fn binary_check_requires_the_running_binary_on_path() {
        let running = std::env::current_exe().unwrap();
        let dir = crate::testutil::temp_dir("doctor-binary");
        let binary = dir.join("adlc-next");
        std::fs::copy(&running, &binary).unwrap();
        assert_eq!(
            check_binary(Some(dir.clone().into_os_string()), &binary),
            BinaryCheck::Found(binary.clone())
        );
        assert_eq!(
            check_binary(Some(dir.into_os_string()), &running),
            BinaryCheck::Different(binary)
        );
        assert_eq!(check_binary(None, &running), BinaryCheck::Missing);
    }
}

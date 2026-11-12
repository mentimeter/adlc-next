//! Install the user-level adapter.
pub const OPENCODE_PLUGIN: &str = include_str!("../../../adapters/opencode/index.ts");

use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[derive(Debug, PartialEq)]
pub enum BinaryCheck {
    Found(PathBuf),
    Missing,
    Different(PathBuf),
}
pub fn opencode_config_dir(_env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    None
}
pub fn check_binary(_path: Option<OsString>, _running: &Path) -> BinaryCheck {
    BinaryCheck::Missing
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

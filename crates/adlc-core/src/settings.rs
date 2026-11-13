//! Personal workflow settings. An empty override deliberately selects defaults.
use crate::refusal::Refusal;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone)]
pub struct Settings {
    pub pull_request_hold: bool,
}
impl Settings {
    pub fn load() -> Result<Self, Refusal> {
        Self::from_paths(
            std::env::var_os("ADLC_NEXT_SETTINGS"),
            std::env::var_os(if cfg!(unix) { "HOME" } else { "USERPROFILE" }),
        )
    }
    pub fn from_paths(
        override_path: Option<OsString>,
        home: Option<OsString>,
    ) -> Result<Self, Refusal> {
        let path = match override_path {
            Some(path) if path.is_empty() => return Ok(Self::default()),
            Some(path) => PathBuf::from(path),
            None => match home {
                Some(home) => PathBuf::from(home).join(".config/adlc/settings.json"),
                None => return Ok(Self::default()),
            },
        };
        Self::read(&path)
    }
    pub fn read(path: &Path) -> Result<Self, Refusal> {
        let invalid = || {
            Refusal::new(
                "settings-invalid",
                format!("Cannot read personal settings at {}.", path.display()),
                format!(
                    "Fix {} as a JSON object with pullRequest.hold set to a boolean, then retry.",
                    path.display()
                ),
            )
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(_) => return Err(invalid()),
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| invalid())?;
        if !value.is_object() {
            return Err(invalid());
        }
        let hold = match value.get("pullRequest") {
            None => false,
            Some(section) if section.is_object() => match section.get("hold") {
                None => false,
                Some(hold) => hold.as_bool().ok_or_else(invalid)?,
            },
            Some(_) => return Err(invalid()),
        };
        Ok(Self {
            pull_request_hold: hold,
        })
    }
}

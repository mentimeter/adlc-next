//! GNUPGHOME is read by MSYS gpg on Windows, not by the native path parser.
use std::{ffi::OsString, path::Path};

pub fn home(path: &Path) -> OsString {
    if cfg!(windows) {
        msys_path(&path.to_string_lossy()).into()
    } else {
        path.as_os_str().to_owned()
    }
}

/// Also accepts an already-converted path, so forwarding it is idempotent.
pub fn msys_path(path: &str) -> String {
    let slashes = path.replace('\\', "/");
    let path = slashes.strip_prefix("//?/").unwrap_or(&slashes);
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":/" {
        format!(
            "/{}/{}",
            char::from(bytes[0]).to_ascii_lowercase(),
            &path[3..]
        )
    } else {
        path.into()
    }
}

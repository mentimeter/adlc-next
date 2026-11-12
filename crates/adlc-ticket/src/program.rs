use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
pub struct Lookup<'a> {
    pub top: &'a Path,
    pub path: Option<OsString>,
    pub pathext: Option<OsString>,
}
impl<'a> Lookup<'a> {
    pub fn from_env(_: &'a Path) -> Self {
        todo!()
    }
    pub fn find(&self, _: &str) -> Result<PathBuf, String> {
        todo!()
    }
}

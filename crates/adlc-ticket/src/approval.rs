use crate::{spec::Spec, ticket::Decision};
use std::{io, path::Path};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    pub done_when: String,
    pub out_of_scope: String,
    pub decisions: Vec<(String, String)>,
}
#[derive(Debug)]
pub enum State {
    Approved,
    Ask { id: String, text: String },
    ChangeAsked,
}
pub fn covered(_: &Spec, _: &[Decision]) -> Covered {
    todo!()
}
impl Covered {
    pub fn hash(&self) -> String {
        todo!()
    }
}
pub fn diff(_: &Covered, _: &Covered) -> String {
    todo!()
}
pub fn decide(_: &Path, _: &Covered, _: &[(&str, &str)]) -> io::Result<State> {
    todo!()
}
pub fn holds(_: &Path, _: &Covered, _: &[(&str, &str)]) -> bool {
    todo!()
}

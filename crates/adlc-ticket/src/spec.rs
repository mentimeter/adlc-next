use crate::{Problem, program};
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Intent,
    DoneWhen,
    OutOfScope,
    Behavior,
    Appendix,
}
#[derive(Debug)]
pub struct DoneLine {
    pub number: usize,
    pub line: usize,
    pub text: String,
}
#[derive(Debug)]
pub struct Check {
    pub number: usize,
    pub line: usize,
    pub command: String,
}
#[derive(Debug)]
pub struct Spec;
pub fn parse(_: &str) -> Result<Spec, Vec<Problem>> {
    todo!()
}
impl Spec {
    pub fn section(&self, _: Section) -> Option<&str> {
        todo!()
    }
    pub fn done_when(&self) -> Vec<DoneLine> {
        todo!()
    }
    pub fn checks(&self) -> Vec<Check> {
        todo!()
    }
    pub fn check(&self, _: &program::Lookup) -> Vec<Problem> {
        todo!()
    }
}

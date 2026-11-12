#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Warn,
    Fail,
    Off,
    Refused,
}
pub struct Report {
    pub verdict: Verdict,
    pub text: String,
}
impl Report {
    pub fn exit_code(&self) -> i32 {
        if matches!(self.verdict, Verdict::Fail | Verdict::Refused) {
            1
        } else {
            0
        }
    }
}

use serde_json::Value;
#[derive(Debug)]
pub struct Schema;
#[derive(Debug)]
pub struct Violation {
    pub pointer: String,
    pub message: String,
}
impl Schema {
    pub fn parse(_: &str) -> Result<Self, String> {
        todo!()
    }
    pub fn validate(&self, _: &Value) -> Vec<Violation> {
        todo!()
    }
}
pub fn ticket() -> &'static Schema {
    todo!()
}

//! Repository signing settings. Missing config uses normal git signing.
use crate::refusal::Refusal;
pub use adlc_evidence::Settings;
use adlc_evidence::Signer;
use std::path::Path;

pub fn load(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, false)
}
pub(crate) fn load_for_approval(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, true)
}
fn load_config(top: &Path, allow_unparsable: bool) -> Result<Settings, Refusal> {
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
        Err(_) => {
            return Err(Refusal::new(
                "signing-config",
                "Cannot read signing settings.",
                "Restore .adlc/config.json and retry.",
            ));
        }
    };
    if allow_unparsable && let Err(error) = serde_json::from_str::<serde_json::Value>(&text) {
        eprintln!(
            "adlc-next: warning: .adlc/config.json cannot be parsed ({error}); treating signing as git mode. Fix .adlc/config.json before verification."
        );
        return Ok(Settings {
            signer: Signer::Git,
            domain: None,
        });
    }
    adlc_evidence::signing_settings(&text)
        .map_err(|e| Refusal::new("signing-config", e.message, e.next))
}
pub(crate) fn evidence_error(e: adlc_evidence::Error) -> Refusal {
    Refusal::new("signing", e.message, e.next)
}

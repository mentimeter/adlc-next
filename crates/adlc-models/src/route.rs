//! Packet-only roles may call a provider; repository roles always use the harness.

use crate::{ApiKey, Resolution, Role};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Provider,
    Harness { reason: String },
}

pub fn route(role: &Role, key: Option<&ApiKey>) -> Route {
    if role.reads_repo() {
        Route::Harness {
            reason: "This role reads or changes the repository; dispatch it through the harness."
                .into(),
        }
    } else if key.is_none() {
        Route::Harness {
            reason: format!(
                "{} is not set. Use the harness, or set it to call the AI Gateway.",
                ApiKey::ENV
            ),
        }
    } else {
        Route::Provider
    }
}

pub struct Dispatch {
    pub resolution: Resolution,
    pub brief: String,
    pub route: Route,
}

impl Dispatch {
    pub fn to_json(&self) -> Value {
        let (route, reason) = match &self.route {
            Route::Provider => ("provider", None),
            Route::Harness { reason } => ("harness", Some(reason.as_str())),
        };
        let notes: Vec<&str> = self
            .resolution
            .note
            .as_deref()
            .into_iter()
            .chain(reason)
            .collect();
        json!({"role":self.resolution.role.as_str(),"model":self.resolution.model.as_str(),"effort":self.resolution.effort,"brief":self.brief,"route":route,"note":if notes.is_empty() { None } else { Some(notes.join(" ")) }})
    }
}

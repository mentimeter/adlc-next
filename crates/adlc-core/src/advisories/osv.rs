//! The OSV.dev client. It sends only ecosystem, package name and version.
//!
//! System curl owns TLS and the proxy settings, as for the other network calls of
//! the core. curl's personal config file is not read.
use super::lockfiles::Package;
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

/// The public OSV API.
pub const OSV_API: &str = "https://api.osv.dev";

/// The most queries in one batch request (an OSV limit).
const BATCH: usize = 1000;

/// How bad an advisory is, for the decision to block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Low,
    Moderate,
    High,
    Critical,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Low => "low",
            Level::Moderate => "moderate",
            Level::High => "high",
            Level::Critical => "critical",
        }
    }
    /// Critical and high advisories block a run.
    pub fn blocks(self) -> bool {
        self >= Level::High
    }
}

/// One advisory that affects one package version.
#[derive(Debug, Clone, PartialEq)]
pub struct Advisory {
    pub id: String,
    pub aliases: Vec<String>,
    pub package: Package,
    pub level: Level,
    /// Why the level is what it is.
    pub basis: String,
    pub summary: String,
}

/// Reads advisories from an OSV API.
pub struct Client {
    pub api: String,
    pub curl: std::ffi::OsString,
}

impl Client {
    /// The client for the public API. `ADLC_CURL` names another curl.
    pub fn public() -> Self {
        Client {
            api: OSV_API.into(),
            curl: std::env::var_os(adlc_models::GatewayProvider::CURL_ENV)
                .unwrap_or_else(|| "curl".into()),
        }
    }

    /// The advisories that affect each package. An error is a reason that the
    /// check did not run.
    pub fn advisories(&self, packages: &[Package]) -> Result<Vec<Advisory>, String> {
        let mut found: Vec<(String, &Package)> = vec![];
        for chunk in packages.chunks(BATCH) {
            let queries: Vec<Value> = chunk
                .iter()
                .map(|p| {
                    json!({"package":{"ecosystem":p.ecosystem.osv(),"name":p.name},"version":p.version})
                })
                .collect();
            let reply = self.request("/v1/querybatch", Some(&json!({ "queries": queries })))?;
            let results = reply["results"]
                .as_array()
                .filter(|results| results.len() == chunk.len())
                .ok_or("the advisory database gave a reply of the wrong shape")?;
            for (package, result) in chunk.iter().zip(results) {
                if result.get("next_page_token").is_some_and(|t| !t.is_null()) {
                    return Err(format!(
                        "the advisory database has more than one page of advisories for {}",
                        package.name
                    ));
                }
                for vuln in result["vulns"].as_array().into_iter().flatten() {
                    let id = vuln["id"]
                        .as_str()
                        .filter(|id| safe_id(id))
                        .ok_or("the advisory database gave an advisory id that is not valid")?;
                    found.push((id.into(), package));
                }
            }
        }
        let mut details: std::collections::BTreeMap<String, Value> = Default::default();
        let mut out = vec![];
        for (id, package) in found {
            if !details.contains_key(&id) {
                let detail = self.request(&format!("/v1/vulns/{id}"), None)?;
                details.insert(id.clone(), detail);
            }
            let detail = &details[&id];
            if detail.get("withdrawn").is_some_and(|w| !w.is_null()) {
                continue;
            }
            let (level, basis) = level(detail);
            out.push(Advisory {
                aliases: detail["aliases"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|alias| safe_id(alias))
                    .map(String::from)
                    .collect(),
                summary: one_line(detail["summary"].as_str().unwrap_or_default()),
                id,
                package: package.clone(),
                level,
                basis,
            });
        }
        Ok(out)
    }

    fn request(&self, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = format!("{}{path}", self.api);
        let host = host(&self.api).ok_or("the advisory database address is not valid")?;
        let loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
        let proto = if loopback && self.api.starts_with("http://") {
            "=http"
        } else {
            "=https"
        };
        let mut command = Command::new(&self.curl);
        command
            .args([
                "-q",
                "--silent",
                "--show-error",
                "--fail",
                "--globoff",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
                "--max-filesize",
                "16777216",
                "--proto",
                proto,
                "--header",
                "Accept: application/json",
            ])
            .env_remove("SSLKEYLOGFILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if loopback {
            // A local stand-in never goes through the proxy.
            command.args(["--noproxy", "*"]);
        }
        if body.is_some() {
            command.args([
                "--header",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ]);
        }
        command.args(["--url", &url]);
        let mut child = command
            .spawn()
            .map_err(|_| "curl could not start; install curl or set ADLC_CURL".to_string())?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let written = match body {
            Some(body) => stdin.write_all(body.to_string().as_bytes()),
            None => Ok(()),
        };
        drop(stdin);
        let output = child
            .wait_with_output()
            .map_err(|_| "curl's result could not be read".to_string())?;
        if !output.status.success() || written.is_err() {
            // curl's exit code names the network problem without echoing data.
            let code = output.status.code().unwrap_or(-1);
            return Err(format!(
                "the advisory database at {host} could not be reached (curl exit code {code})"
            ));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|_| format!("the advisory database at {host} gave a reply that is not JSON"))
    }
}

/// The host of an `http` or `https` address.
fn host(api: &str) -> Option<&str> {
    let rest = api
        .strip_prefix("https://")
        .or_else(|| api.strip_prefix("http://"))?;
    let host = rest.split('/').next()?;
    let host = if host.starts_with('[') {
        &host[..=host.find(']')?]
    } else {
        host.split(':').next()?
    };
    (!host.is_empty() && !host.contains('@')).then_some(host)
}

/// An advisory id that is safe in a URL path and in a message.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn one_line(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    text.trim().into()
}

/// The level of an advisory and its basis. An advisory whose level cannot be
/// found counts as high, so it blocks until a person accepts it.
pub fn level(detail: &Value) -> (Level, String) {
    let informational = detail["affected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["database_specific"]["informational"].as_str())
        .next();
    if let Some(kind) = informational {
        return (Level::Low, format!("informational ({kind})"));
    }
    if let Some(named) = detail["database_specific"]["severity"].as_str() {
        let level = match named.to_ascii_uppercase().as_str() {
            "CRITICAL" => Some(Level::Critical),
            "HIGH" => Some(Level::High),
            "MODERATE" | "MEDIUM" => Some(Level::Moderate),
            "LOW" => Some(Level::Low),
            _ => None,
        };
        if let Some(level) = level {
            return (level, format!("database severity {}", level.as_str()));
        }
    }
    let scores = detail["severity"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["type"] == "CVSS_V3")
        .filter_map(|s| s["score"].as_str())
        .filter_map(cvss3);
    if let Some(score) = scores.fold(None, |best: Option<f64>, s| {
        Some(best.map_or(s, |b| b.max(s)))
    }) {
        let level = if score >= 9.0 {
            Level::Critical
        } else if score >= 7.0 {
            Level::High
        } else if score >= 4.0 {
            Level::Moderate
        } else {
            Level::Low
        };
        return (level, format!("CVSS 3 base score {score:.1}"));
    }
    (
        Level::High,
        "no severity in the advisory; counted as high".into(),
    )
}

/// The CVSS 3.0 or 3.1 base score of a vector, such as
/// `CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H`.
pub fn cvss3(vector: &str) -> Option<f64> {
    let mut parts = vector.split('/');
    if !matches!(parts.next()?, "CVSS:3.0" | "CVSS:3.1") {
        return None;
    }
    let mut metric = std::collections::BTreeMap::new();
    for part in parts {
        let (key, value) = part.split_once(':')?;
        metric.insert(key, value);
    }
    let get = |key: &str| metric.get(key).copied();
    let changed = match get("S")? {
        "U" => false,
        "C" => true,
        _ => return None,
    };
    let av = match get("AV")? {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        "P" => 0.2,
        _ => return None,
    };
    let ac = match get("AC")? {
        "L" => 0.77,
        "H" => 0.44,
        _ => return None,
    };
    let pr = match (get("PR")?, changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.5,
        _ => return None,
    };
    let ui = match get("UI")? {
        "N" => 0.85,
        "R" => 0.62,
        _ => return None,
    };
    let cia = |key: &str| match get(key)? {
        "H" => Some(0.56),
        "L" => Some(0.22),
        "N" => Some(0.0),
        _ => None,
    };
    let iss = 1.0 - (1.0 - cia("C")?) * (1.0 - cia("I")?) * (1.0 - cia("A")?);
    let impact = if changed {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02_f64).powi(15)
    } else {
        6.42 * iss
    };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let exploitability = 8.22 * av * ac * pr * ui;
    let total = if changed {
        1.08 * (impact + exploitability)
    } else {
        impact + exploitability
    };
    Some(round_up(total.min(10.0)))
}

/// CVSS 3.1 Roundup: the smallest one-decimal number not below the input.
fn round_up(value: f64) -> f64 {
    let scaled = (value * 100_000.0).round() as i64;
    if scaled % 10_000 == 0 {
        scaled as f64 / 100_000.0
    } else {
        ((scaled / 10_000) + 1) as f64 / 10.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cvss3_matches_known_scores() {
        for (vector, score) in [
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", 9.8),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H", 10.0),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N", 6.1),
            ("CVSS:3.0/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:N/A:H", 5.9),
            ("CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:H/I:H/A:H", 7.8),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N", 0.0),
        ] {
            assert_eq!(cvss3(vector), Some(score), "{vector}");
        }
        assert_eq!(cvss3("CVSS:4.0/AV:N"), None);
        assert_eq!(cvss3("CVSS:3.1/AV:N"), None);
    }

    #[test]
    fn level_prefers_the_named_severity_then_cvss() {
        let named = json!({"database_specific":{"severity":"MODERATE"},"severity":[{"type":"CVSS_V3","score":"CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}]});
        assert_eq!(level(&named).0, Level::Moderate);
        let scored = json!({"severity":[{"type":"CVSS_V3","score":"CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}]});
        assert_eq!(level(&scored).0, Level::Critical);
        let informational =
            json!({"affected":[{"database_specific":{"informational":"unmaintained"}}]});
        assert_eq!(level(&informational).0, Level::Low);
        let (unknown, basis) = level(&json!({"id":"SYNTH-1"}));
        assert_eq!(unknown, Level::High);
        assert!(basis.contains("counted as high"));
    }

    #[test]
    fn host_and_ids_are_strict() {
        assert_eq!(host("https://api.osv.dev"), Some("api.osv.dev"));
        assert_eq!(host("http://127.0.0.1:4000"), Some("127.0.0.1"));
        assert_eq!(host("https://user@example.com"), None);
        assert_eq!(host("ftp://example.com"), None);
        assert!(safe_id("GHSA-aaaa-bbbb-cccc"));
        assert!(!safe_id("../x"));
        assert!(!safe_id("a/b"));
    }
}

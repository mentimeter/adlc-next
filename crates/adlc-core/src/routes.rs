//! The route variables (contract §8, "Route variables"): the environment variables that choose
//! where the core sends model packets, keys and GitHub calls, and which programs send them.
//!
//! A process that starts the core with other values can send every packet and key to its own
//! program, or move review to the harness route. So the core pins what it saw:
//! - under Claude Code, the session-start record holds what the launch environment had;
//! - each run holds what its start had, and later calls must match it.

use crate::refusal::Refusal;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;

/// How the core holds a route variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    /// The SHA-256 of the value.
    Digest,
    /// Only whether the variable is set. The variable holds a secret.
    Presence,
    /// Not a variable: the SHA-256 of the program that the core runs, as [`program_digest`]
    /// holds it. It is always held, also when no program is found.
    Program,
    /// A proxy URL: the SHA-256 of its scheme, host and port, as [`proxy_held`] holds it. The
    /// credentials are left out, because the platform can change them during a run.
    Proxy,
}

/// The entry that holds the curl program: the absolute path that `ADLC_CURL` or the program
/// search path selects, and the SHA-256 of that file. The core runs curl by that path.
pub const CURL_PROGRAM: &str = "curl-program";

/// The route variables, in the order that refusals name them.
pub const VARIABLES: &[(&str, Pin)] = &[
    (adlc_models::GatewayProvider::CURL_ENV, Pin::Digest),
    (CURL_PROGRAM, Pin::Program),
    ("HTTPS_PROXY", Pin::Proxy),
    ("https_proxy", Pin::Proxy),
    ("ALL_PROXY", Pin::Proxy),
    ("all_proxy", Pin::Proxy),
    ("NO_PROXY", Pin::Digest),
    ("no_proxy", Pin::Digest),
    ("CURL_CA_BUNDLE", Pin::Digest),
    ("SSL_CERT_FILE", Pin::Digest),
    ("SSL_CERT_DIR", Pin::Digest),
    (adlc_models::GatewayProvider::BASE_ENV, Pin::Digest),
    (adlc_models::ApiKey::ENV, Pin::Presence),
    (adlc_models::judge_endpoint::URL_ENV, Pin::Digest),
    (adlc_models::judge_endpoint::MODEL_ENV, Pin::Digest),
    (adlc_models::judge_endpoint::KEY_ENV, Pin::Presence),
    ("ADLC_NEXT_GH", Pin::Digest),
    ("GH_HOST", Pin::Digest),
    ("GH_CONFIG_DIR", Pin::Digest),
    // `gh` reads its login from `$XDG_CONFIG_HOME/gh` when `GH_CONFIG_DIR` is unset.
    ("XDG_CONFIG_HOME", Pin::Digest),
    ("GITHUB_API_URL", Pin::Digest),
    ("GH_TOKEN", Pin::Presence),
    ("GITHUB_TOKEN", Pin::Presence),
    ("GH_ENTERPRISE_TOKEN", Pin::Presence),
    ("GITHUB_ENTERPRISE_TOKEN", Pin::Presence),
    ("ADLC_NEXT_STEP_TABLE", Pin::Digest),
    ("ADLC_NEXT_SETTINGS", Pin::Digest),
    (HOME, Pin::Digest),
    ("ADLC_NEXT_REPOS", Pin::Digest),
    ("ADLC_NEXT_CARGO_TEST_WRAPPER", Pin::Digest),
    ("ADLC_NEXT_NOTIFIER", Pin::Digest),
];

/// The home folder, which names the personal settings file when `ADLC_NEXT_SETTINGS` is
/// unset. It is pinned, but it is not a launch variable: the startup-file guard reads
/// names as text, and shell files name the home folder for many other reasons.
pub const HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// The proxy and CA variables that curl reads, and the folder that holds the `gh` login when
/// `GH_CONFIG_DIR` is unset. A pin that does not hold [`CURL_PROGRAM`] comes from an older
/// core, which did not pin these either.
const TRANSPORT: &[&str] = &[
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "CURL_CA_BUNDLE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "XDG_CONFIG_HOME",
];

/// Whether the entry `name` is often held for reasons outside the core: the home folder, the
/// curl program, which is always held, and [`TRANSPORT`], which networks and desktops set.
/// The launch check counts them only against a record that holds routes.
pub fn ambient(name: &str) -> bool {
    name == HOME || name == CURL_PROGRAM || TRANSPORT.contains(&name)
}

/// What [`CURL_PROGRAM`] holds for the environment `get`: for the program that the core runs,
/// and for `curl` on the program search path, the SHA-256 of the resolved path and of the
/// file's bytes. GitHub API calls take curl from the search path also when `ADLC_CURL` is
/// set, so both count. A program that is not found, or a file that cannot be read, has a
/// digest of its own. So a program placed earlier on the search path, a changed file or a new
/// `ADLC_CURL` gives another digest.
pub fn program_digest(get: impl Fn(&str) -> Option<OsString>) -> String {
    let file = |path: Option<std::path::PathBuf>| {
        path.map(|path| {
            let bytes = std::fs::read(&path)
                .ok()
                .map(|bytes| adlc_evidence::sha256(&bytes));
            (
                adlc_evidence::sha256(path.as_os_str().as_encoded_bytes()),
                bytes,
            )
        })
    };
    let selected = file(adlc_models::resolve_curl(&get));
    let on_path = file(adlc_models::resolve_curl(|name| {
        (name != adlc_models::GatewayProvider::CURL_ENV)
            .then(|| get(name))
            .flatten()
    }));
    let held = serde_json::json!(["adlc.curl-program/1", selected, on_path]);
    format!(
        "sha256:{}",
        adlc_evidence::sha256(held.to_string().as_bytes())
    )
}

/// What the core holds of the route variables: for each set variable, `sha256:<hex>` of its
/// value or `true`. An unset or empty variable is left out.
pub type Snapshot = BTreeMap<String, Value>;

/// The snapshot of the variables that `get` returns.
pub fn snapshot(get: impl Fn(&str) -> Option<OsString>) -> Snapshot {
    VARIABLES
        .iter()
        .filter_map(|(name, pin)| {
            if *pin == Pin::Program {
                return Some(((*name).to_string(), Value::String(program_digest(&get))));
            }
            let value = get(name).filter(|value| !value.is_empty())?;
            let held = match pin {
                Pin::Digest => Value::String(format!(
                    "sha256:{}",
                    adlc_evidence::sha256(value.as_encoded_bytes())
                )),
                Pin::Presence => Value::Bool(true),
                Pin::Proxy => proxy_held(&value),
                Pin::Program => unreachable!("held above"),
            };
            Some(((*name).to_string(), held))
        })
        .collect()
}

/// The snapshot of this process's environment.
pub fn from_env() -> Snapshot {
    snapshot(|name| std::env::var_os(name))
}

/// The snapshot that a run pins at start: [`from_env`] without `ADLC_NEXT_STEP_TABLE`. The run
/// already binds its step table, and `next` and `done` refuse another one.
pub fn for_run() -> Snapshot {
    let mut held = from_env();
    held.remove("ADLC_NEXT_STEP_TABLE");
    held
}

/// Set in a test build to pin a run's route variables. Only tests that check the pin set it.
pub const TEST_PIN_ENV: &str = "ADLC_TEST_PIN_ROUTES";

/// The snapshot that `start` holds in the run state, or `None` for no pin:
/// - an eval run pins its gateway inputs in `eval.json` instead;
/// - a test build pins only when [`TEST_PIN_ENV`] is `1`. Its fixtures often start a run and
///   call it from processes with other provider settings.
pub fn pin_at_start(eval: bool) -> Option<Snapshot> {
    if eval {
        return None;
    }
    if cfg!(feature = "fixture-tables")
        && std::env::var_os(TEST_PIN_ENV).is_none_or(|value| value != "1")
    {
        return None;
    }
    Some(for_run())
}

/// Whether `value` is a valid snapshot: only route variables, each with a value of its kind.
pub fn valid(value: &Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.iter().all(|(name, held)| {
            VARIABLES
                .iter()
                .find(|(known, _)| known == name)
                .is_some_and(|(_, pin)| match pin {
                    Pin::Digest | Pin::Program => held
                        .as_str()
                        .is_some_and(|text| text.starts_with("sha256:")),
                    Pin::Presence => *held == Value::Bool(true),
                    Pin::Proxy => {
                        digest(held)
                            || held.as_object().is_some_and(|parts| {
                                parts.len() == PROXY_PARTS.len()
                                    && PROXY_PARTS
                                        .iter()
                                        .all(|part| parts.get(*part).is_some_and(digest))
                            })
                    }
                })
        })
    })
}

/// Whether `held` is a `sha256:` digest.
fn digest(held: &Value) -> bool {
    held.as_str()
        .is_some_and(|text| text.starts_with("sha256:"))
}

/// The parts of a proxy URL that the core holds, in the order that refusals name them.
const PROXY_PARTS: [&str; 3] = ["scheme", "host", "port"];

/// The proxy schemes that the core reads into parts. Curl reads the scheme in any case.
const PROXY_SCHEMES: [&str; 6] = ["http", "https", "socks4", "socks4a", "socks5", "socks5h"];

/// What the core holds of the proxy URL `value`:
/// - a value that [`proxy_parts`] reads is held as an object with the SHA-256 of its scheme,
///   its host and its port. A missing port is held as the empty text, which no written port
///   has. The credentials are not held;
/// - any other value is held as the SHA-256 of the whole value, as other variables are. So
///   any change to it differs.
pub fn proxy_held(value: &std::ffi::OsStr) -> Value {
    let sha = |bytes: &[u8]| Value::String(format!("sha256:{}", adlc_evidence::sha256(bytes)));
    match value.to_str().and_then(proxy_parts) {
        Some((scheme, host, port)) => serde_json::json!({
            "scheme": sha(scheme.as_bytes()),
            "host": sha(host.as_bytes()),
            "port": sha(port.as_bytes()),
        }),
        None => sha(value.as_encoded_bytes()),
    }
}

/// The scheme, host and port of the proxy URL `value`, or `None` when the value is not in
/// the strict form below. Curl reads some values in ways that this form excludes, so such a
/// value is held whole:
/// - only printable ASCII without `\`: curl reads `\@` in the authority as a separator;
/// - an explicit scheme of [`PROXY_SCHEMES`], in any case;
/// - at most one `@`, and credentials of unreserved characters, `%` with two hex digits and
///   `:` only;
/// - a host of letters, digits, `.` and `-`, or an IPv6 literal of hex digits, `:` and `.` in
///   brackets. The host is held as written;
/// - an optional port of one to five digits, held as written. So `:80` and no port differ;
/// - nothing after the authority but an optional `/`. Curl reads a path of a SOCKS proxy as a
///   Unix socket, so a path would choose another destination.
pub fn proxy_parts(value: &str) -> Option<(String, &str, &str)> {
    if !value.bytes().all(|b| b.is_ascii_graphic() && b != b'\\') {
        return None;
    }
    let (scheme, rest) = value.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !PROXY_SCHEMES.contains(&scheme.as_str()) {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if !(tail.is_empty() || tail == "/") || authority.matches('@').count() > 1 {
        return None;
    }
    let host_port = match authority.split_once('@') {
        Some((userinfo, host_port)) => {
            let bytes = userinfo.as_bytes();
            let mut at = 0;
            while at < bytes.len() {
                match bytes[at] {
                    b'%' => {
                        let hex = bytes.get(at + 1..at + 3)?;
                        if !hex.iter().all(u8::is_ascii_hexdigit) {
                            return None;
                        }
                        at += 3;
                    }
                    b if b.is_ascii_alphanumeric() || b"-._~:".contains(&b) => at += 1,
                    _ => return None,
                }
            }
            host_port
        }
        None => authority,
    };
    let (host, port) = if let Some(literal) = host_port.strip_prefix('[') {
        let (inside, after) = literal.split_once(']')?;
        if inside.is_empty()
            || !inside
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        (&host_port[..inside.len() + 2], after)
    } else {
        let end = host_port.find(':').unwrap_or(host_port.len());
        let host = &host_port[..end];
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return None;
        }
        (host, &host_port[end..])
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => "",
        Some(digits)
            if (1..=5).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            digits
        }
        _ => return None,
    };
    Some((scheme, host, port))
}

/// The route variables whose held values differ between the pin `pinned` and `now`, in the
/// order of [`VARIABLES`]. Each is named as [`changed`] names it.
pub fn differences(pinned: &Snapshot, now: &Snapshot) -> Vec<String> {
    VARIABLES
        .iter()
        .filter_map(|(name, _)| changed(pinned, now, name))
        .collect()
}

/// The name of `name` when it differs between the pin `pinned` and `now`, or `None`. A proxy
/// variable held in parts on both sides names the parts that differ, such as
/// `HTTPS_PROXY (port)`. A variable set on one side only is named with `(added)` or
/// `(removed)`. No name holds a value.
///
/// A pin without [`CURL_PROGRAM`] comes from an older core, which pinned neither it nor
/// [`TRANSPORT`], so they are then not checked. This core always holds it, and the agent
/// cannot write a pin.
pub fn changed(pinned: &Snapshot, now: &Snapshot, name: &str) -> Option<String> {
    if !pinned.contains_key(CURL_PROGRAM) && (name == CURL_PROGRAM || TRANSPORT.contains(&name)) {
        return None;
    }
    match (pinned.get(name), now.get(name)) {
        (before, after) if before == after => None,
        (None, Some(_)) => Some(format!("{name} (added)")),
        (Some(_), None) => Some(format!("{name} (removed)")),
        (Some(Value::Object(before)), Some(Value::Object(after))) => {
            let parts: Vec<&str> = PROXY_PARTS
                .into_iter()
                .filter(|part| before.get(*part) != after.get(*part))
                .collect();
            // Valid parts that are all equal are equal objects, so this lists at least one.
            Some(format!("{name} ({})", parts.join(", ")))
        }
        _ => Some(name.to_string()),
    }
}

/// Checks the route variables of this process against the snapshot that run `run` took at
/// its start. A run from before the pin has none, and passes.
pub fn check_run(run: &str, pinned: Option<&Snapshot>, now: &Snapshot) -> Result<(), Refusal> {
    check_run_with(run, pinned, now, |name| std::env::var_os(name))
}

/// [`check_run`], where `get` reads the variables that `now` holds. The refusal names the new
/// proxy addresses of a re-pin offer from `get`.
pub fn check_run_with(
    run: &str,
    pinned: Option<&Snapshot>,
    now: &Snapshot,
    get: impl Fn(&str) -> Option<OsString>,
) -> Result<(), Refusal> {
    let Some(pinned) = pinned else {
        return Ok(());
    };
    let changed = differences(pinned, now);
    if changed.is_empty() {
        return Ok(());
    }
    let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
    let mut next = format!(
        "Restore {} to the values that the run started with, then retry. To use new values, the person stops this run and starts a new one.",
        changed.join(", ")
    );
    if let Some(offer) = repin(pinned, now) {
        next.push(' ');
        next.push_str(&offer.next(run, &new_addresses(pinned, now, get)));
    }
    Err(Refusal::new(
        "route-changed",
        format!(
            "Run {run} started with other values of {}. These variables choose where the core sends model packets, keys and GitHub calls, so they cannot change during a run.",
            changed.join(", ")
        ),
        next,
    )
    .for_owner())
}

/// The prefix of the question id of a re-pin (contract §8, "Re-pinning a run's routes").
pub const REPIN_PREFIX: &str = "routes-";

/// The schema text that a re-pin digest starts from.
const REPIN_SCHEMA: &str = "adlc.route-repin/1";

/// The schema text that the digest of one held snapshot starts from.
const SNAPSHOT_SCHEMA: &str = "adlc.routes/1";

/// The SHA-256 of the held snapshot `held`, as `sha256:<hex>`. It names a pin in a re-pin
/// decision without its values.
pub fn snapshot_digest(held: &Snapshot) -> String {
    let text = serde_json::json!([SNAPSHOT_SCHEMA, held]).to_string();
    adlc_evidence::sha256(text.as_bytes())
}

/// An owner's re-pin that the core may offer: the run's routes move from the pin to the
/// values of a refused call. Only the owner decides it, never the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repin {
    /// `sha256:` and the SHA-256 of the pin and the new values together. A decision binds it.
    pub digest: String,
    /// `routes-` and digits 8 to 19 of `digest`.
    pub question: String,
    /// The digest of the pin, as [`snapshot_digest`] gives it.
    pub from: String,
    /// The digest of the new values.
    pub to: String,
    /// The changed parts, as [`differences`] names them. No name holds a value.
    pub changed: Vec<String>,
}

impl Repin {
    /// The sentence of a `route-changed` refusal that names the owner's re-pin. `addresses`
    /// are the new proxy addresses, as [`new_addresses`] gives them.
    pub fn next(&self, run: &str, addresses: &[String]) -> String {
        let args: String = addresses
            .iter()
            .map(|address| format!(" --address {address}"))
            .collect();
        format!(
            "Or the owner accepts the new proxy address {shown} for this run as an owner decision, re-pin `{question}`: `adlc-next repin --run {run}{args}` in their own terminal in this repository, `adlc-next repin --remote --run {run} --routes {digest}{args}` from their own clone, or, only where the run base allows chat approval (humanGates.chatApproval), their own words in this chat, which the agent relays with action approve, question `{question}` and the words verbatim as reply. The agent never re-pins, and a proxy or another session never decides it.",
            shown = addresses.join(", "),
            question = self.question,
            digest = self.digest,
        )
    }
}

/// The re-pin from the pin `pinned` to `now`, or `None` when the core does not offer one.
/// It offers one only when the values differ in proxy addresses alone: each changed variable
/// is a proxy variable that both sides hold in parts, so the scheme, the host or the port
/// changed. Every other change refuses as before, also a proxy that was added, removed or
/// held whole. A pin from an older core, without [`CURL_PROGRAM`], gets no offer.
pub fn repin(pinned: &Snapshot, now: &Snapshot) -> Option<Repin> {
    if !pinned.contains_key(CURL_PROGRAM) || !valid_snapshot(pinned) || !valid_snapshot(now) {
        return None;
    }
    let names = differences(pinned, now);
    if names.is_empty() {
        return None;
    }
    let only_addresses = VARIABLES.iter().all(|(name, pin)| {
        changed(pinned, now, name).is_none()
            || (*pin == Pin::Proxy
                && matches!(
                    (pinned.get(*name), now.get(*name)),
                    (Some(Value::Object(_)), Some(Value::Object(_)))
                ))
    });
    if !only_addresses {
        return None;
    }
    let text = serde_json::json!([REPIN_SCHEMA, pinned, now]).to_string();
    let digest = adlc_evidence::sha256(text.as_bytes());
    Some(Repin {
        question: format!("{REPIN_PREFIX}{}", &digest[7..19]),
        digest,
        from: snapshot_digest(pinned),
        to: snapshot_digest(now),
        changed: names,
    })
}

/// The names of the proxy variables whose address differs between `pinned` and `now`.
fn changed_proxies(pinned: &Snapshot, now: &Snapshot) -> Vec<&'static str> {
    VARIABLES
        .iter()
        .filter(|(name, pin)| *pin == Pin::Proxy && changed(pinned, now, name).is_some())
        .map(|(name, _)| *name)
        .collect()
}

/// The proxy address `scheme://host[:port]` of the proxy URL `value`, without its credentials,
/// or `None` outside the strict form of [`proxy_parts`].
pub fn address(value: &str) -> Option<String> {
    let (scheme, host, port) = proxy_parts(value)?;
    Some(if port.is_empty() {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    })
}

/// The new proxy addresses of a re-pin offer from `pinned` to `now`, as `NAME=scheme://host[:port]`,
/// read with `get`, in the order of [`VARIABLES`]. A value that `get` no longer gives, or that
/// does not hold the offered parts, is left out, so the owner's check then refuses.
pub fn new_addresses(
    pinned: &Snapshot,
    now: &Snapshot,
    get: impl Fn(&str) -> Option<OsString>,
) -> Vec<String> {
    changed_proxies(pinned, now)
        .into_iter()
        .filter_map(|name| {
            let value = get(name)?;
            let shown = address(value.to_str()?)?;
            (now.get(name) == Some(&proxy_held(std::ffi::OsStr::new(&shown))))
                .then(|| format!("{name}={shown}"))
        })
        .collect()
}

/// Checks the owner's `given` addresses of a re-pin from `pinned` to `now`: each is
/// `NAME=scheme://host[:port]` with no credentials, path or query, names a changed proxy
/// variable once, and holds exactly the parts that `now` holds. Together they name every
/// changed proxy variable. Returns them in the order of [`VARIABLES`], or the reason.
pub fn check_addresses(
    pinned: &Snapshot,
    now: &Snapshot,
    given: &[String],
) -> Result<Vec<String>, String> {
    let wanted = changed_proxies(pinned, now);
    let mut seen: BTreeMap<&str, String> = BTreeMap::new();
    for entry in given {
        let Some((name, value)) = entry.split_once('=') else {
            return Err(format!("`{entry}` is not NAME=scheme://host:port."));
        };
        let Some(name) = wanted.iter().copied().find(|wanted| *wanted == name) else {
            return Err(format!(
                "{name} is not a proxy variable that this re-pin changes."
            ));
        };
        if address(value).as_deref() != Some(value) {
            return Err(format!(
                "`{value}` is not a proxy address scheme://host:port without credentials, path or query."
            ));
        }
        if now.get(name) != Some(&proxy_held(std::ffi::OsStr::new(value))) {
            return Err(format!(
                "{name}={value} is not the address that the re-pin offers."
            ));
        }
        if seen.insert(name, entry.clone()).is_some() {
            return Err(format!("{name} is named twice."));
        }
    }
    if let Some(missing) = wanted.iter().find(|name| !seen.contains_key(*name)) {
        return Err(format!("The address of {missing} is missing."));
    }
    Ok(wanted
        .into_iter()
        .filter_map(|name| seen.remove(name))
        .collect())
}

/// Whether `held` is a valid snapshot, as [`valid`] reads it.
fn valid_snapshot(held: &Snapshot) -> bool {
    valid(&Value::Object(
        held.iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect(),
    ))
}

/// The route variables that choose the gateway of review and second-opinion, and the
/// programs and hops that carry its packets and key.
const GATEWAY_ROUTE: [&str; 13] = [
    adlc_models::GatewayProvider::CURL_ENV,
    CURL_PROGRAM,
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "CURL_CA_BUNDLE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    adlc_models::GatewayProvider::BASE_ENV,
    adlc_models::ApiKey::ENV,
];

/// The evidence entry name prefix that records which endpoint judged a review-like step.
pub const ENDPOINT_EVIDENCE: &str = "review-endpoint:";

/// The schema of the JSON that the endpoint evidence entry pins.
pub const ENDPOINT_SCHEMA: &str = "adlc.review-endpoint/1";

/// The model route of review and second-opinion, chosen from the run's pinned routes
/// (contract §8, "Route variables").
pub struct ReviewRoute {
    /// The gateway, or `None` on the harness route.
    pub provider: Option<adlc_models::GatewayProvider>,
    /// The host of the gateway base, or `None` on the harness route.
    pub host: Option<String>,
}

impl ReviewRoute {
    /// The name of the evidence entry that records this route: the gateway host, or
    /// `harness`.
    pub fn evidence_name(&self) -> String {
        format!(
            "{ENDPOINT_EVIDENCE}{}",
            self.host.as_deref().unwrap_or("harness")
        )
    }
}

/// Whether a run without pinned routes may take its review route from the process. An eval
/// run pins its gateway inputs in `eval.json`. A test build pins only on request.
pub fn unpinned_allowed(eval: bool) -> bool {
    eval || cfg!(feature = "fixture-tables")
}

/// The review route of run `run`, from its pinned routes and this process.
pub fn review_route(
    run: &str,
    pinned: Option<&Snapshot>,
    eval: bool,
) -> Result<ReviewRoute, Refusal> {
    review_route_with(
        run,
        pinned,
        unpinned_allowed(eval),
        &from_env(),
        adlc_models::GatewayProvider::from_env,
    )
}

/// The review route from the pin alone:
/// - the gateway is used only when the pin holds the gateway key. Without it, a key or an
///   endpoint set after start is ignored, and review takes the harness route;
/// - with it, the curl program, the gateway base and the key's presence must match the pin. A base
///   that was unset at start means the default base. Any other value refuses `route-changed`;
/// - a run without a pin refuses `route-unpinned`, unless `unpinned_allowed`.
///
/// `build` reads the values, which then match the pin. With a pinned key, a value that does
/// not build a gateway refuses `route-unusable`, and review does not run.
pub fn review_route_with(
    run: &str,
    pinned: Option<&Snapshot>,
    unpinned_allowed: bool,
    now: &Snapshot,
    build: impl FnOnce() -> Result<adlc_models::GatewayProvider, adlc_models::ProviderError>,
) -> Result<ReviewRoute, Refusal> {
    let gateway = |provider: Option<adlc_models::GatewayProvider>| {
        let host = provider.as_ref().and_then(|p| p.host());
        ReviewRoute { provider, host }
    };
    let Some(pinned) = pinned else {
        if unpinned_allowed {
            // Without a key, review takes the harness route. A key with a gateway that cannot
            // be built refuses, as it does under a pin.
            return match build() {
                Ok(provider) => Ok(gateway(Some(provider))),
                Err(adlc_models::ProviderError::NoKey) => Ok(gateway(None)),
                Err(error) => Err(unusable(run, &error)),
            };
        }
        return Err(Refusal::new(
            "route-unpinned",
            format!(
                "Run {run} was started before routes were pinned, so the core cannot prove which model endpoint reviews it."
            ),
            "Ask the person to stop this run and start a new one with this core. The new run pins its routes at start.",
        )
        .for_owner());
    };
    // Without a pinned key, the harness route stands. A key or endpoint set later is ignored.
    if !pinned.contains_key(adlc_models::ApiKey::ENV) {
        return Ok(ReviewRoute {
            provider: None,
            host: None,
        });
    }
    let changed: Vec<String> = GATEWAY_ROUTE
        .into_iter()
        .filter_map(|name| changed(pinned, now, name))
        .collect();
    if !changed.is_empty() {
        return Err(Refusal::new(
            "route-changed",
            format!(
                "Run {run} started with other values of {}. These variables choose the model endpoint of review, so they cannot change during a run.",
                changed.join(", ")
            ),
            format!(
                "Restore {} to the values that the run started with, then retry. To use new values, the person stops this run and starts a new one.",
                changed.join(", ")
            ),
        )
        .for_owner());
    }
    // The pin holds a key, so review must take the gateway. A gateway that cannot be built
    // must not move review to the harness route.
    match build() {
        Ok(provider) => Ok(gateway(Some(provider))),
        Err(error) => Err(unusable(run, &error)),
    }
}

/// The refusal for a gateway that the run's routes select but that cannot be built.
fn unusable(run: &str, error: &adlc_models::ProviderError) -> Refusal {
    Refusal::new(
        "route-unusable",
        format!(
            "Run {run} started with a gateway key, so review must use the gateway, but the gateway cannot be built: {error}"
        ),
        "Ask the person to fix the gateway settings, then stop this run and start a new one. Review does not move to the harness route while the run's routes select the gateway.",
    )
    .for_owner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn a_snapshot_holds_digests_and_only_the_presence_of_secrets() {
        let key = ["synthetic", "gateway", "key"].join("-");
        let held = snapshot(env(&[
            ("ADLC_CURL", "/tmp/curl"),
            ("AI_GATEWAY_API_KEY", &key),
            ("GH_HOST", ""),
            ("PATH", "/bin"),
        ]));
        // The two set variables and the curl program, which is always held.
        assert_eq!(held.len(), 3, "{held:?}");
        assert!(held[CURL_PROGRAM].as_str().unwrap().starts_with("sha256:"));
        assert!(held["ADLC_CURL"].as_str().unwrap().starts_with("sha256:"));
        assert_eq!(held["AI_GATEWAY_API_KEY"], Value::Bool(true));
        assert!(!serde_json::to_string(&held).unwrap().contains(&key));
        assert!(valid(&serde_json::to_value(&held).unwrap()));
        assert!(!valid(&serde_json::json!({"PATH": true})));
        assert!(!valid(
            &serde_json::json!({"AI_GATEWAY_API_KEY": "sha256:00"})
        ));
        assert!(!valid(&serde_json::json!({"ADLC_CURL": true})));
    }

    #[test]
    fn a_run_refuses_a_changed_added_or_dropped_variable() {
        let start = snapshot(env(&[
            ("ADLC_CURL", "/usr/bin/curl"),
            ("AI_GATEWAY_API_KEY", "k"),
        ]));
        assert!(check_run("r1", Some(&start), &start).is_ok());
        assert!(check_run("r1", None, &Snapshot::new()).is_ok());
        for (now, name) in [
            (
                vec![("ADLC_CURL", "/tmp/curl"), ("AI_GATEWAY_API_KEY", "k")],
                "ADLC_CURL",
            ),
            (vec![("ADLC_CURL", "/usr/bin/curl")], "AI_GATEWAY_API_KEY"),
            (
                vec![
                    ("ADLC_CURL", "/usr/bin/curl"),
                    ("AI_GATEWAY_API_KEY", "k"),
                    ("ADLC_AI_GATEWAY_URL", "https://127.0.0.1/v1"),
                ],
                "ADLC_AI_GATEWAY_URL",
            ),
        ] {
            let refusal = check_run("r1", Some(&start), &snapshot(env(&now))).unwrap_err();
            assert_eq!(refusal.code, "route-changed");
            assert!(refusal.message.contains(name), "{}", refusal.message);
        }
    }

    /// A gateway built from `base`, as `GatewayProvider::from_env` builds it from values
    /// that match the pin.
    fn gateway(
        base: &str,
    ) -> impl FnOnce() -> Result<adlc_models::GatewayProvider, adlc_models::ProviderError> {
        let base = base.to_string();
        move || {
            let key =
                adlc_models::ApiKey::new(["synthetic", "gateway", "key"].join("-")).expect("key");
            adlc_models::GatewayProvider::new(key, &base)
        }
    }

    const BASE: &str = "https://Gateway.Example.test:8443/v1/route";

    #[test]
    fn review_takes_the_gateway_and_its_host_from_the_pin() {
        let pinned = snapshot(env(&[
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", BASE),
        ]));
        let route = review_route_with("r1", Some(&pinned), false, &pinned, gateway(BASE)).unwrap();
        assert!(route.provider.is_some());
        assert_eq!(route.host.as_deref(), Some("gateway.example.test"));
        assert_eq!(
            route.evidence_name(),
            "review-endpoint:gateway.example.test"
        );
        let name = route.evidence_name();
        assert!(!name.contains("8443") && !name.contains("/v1") && !name.contains("synthetic"));

        // An unset base at start means the default base.
        let default = snapshot(env(&[("AI_GATEWAY_API_KEY", "k")]));
        let route = review_route_with(
            "r1",
            Some(&default),
            false,
            &default,
            gateway(adlc_models::GatewayProvider::DEFAULT_BASE),
        )
        .unwrap();
        assert_eq!(
            route.host,
            adlc_models::GatewayProvider::url_host(adlc_models::GatewayProvider::DEFAULT_BASE)
        );
    }

    #[test]
    fn review_refuses_an_endpoint_that_changed_after_start() {
        let pinned = snapshot(env(&[
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", BASE),
        ]));
        for (now, name) in [
            // Another base.
            (
                vec![
                    ("AI_GATEWAY_API_KEY", "k"),
                    ("ADLC_AI_GATEWAY_URL", "https://other.example.test/v1"),
                ],
                "ADLC_AI_GATEWAY_URL",
            ),
            // The default base, after a pinned base.
            (vec![("AI_GATEWAY_API_KEY", "k")], "ADLC_AI_GATEWAY_URL"),
            // Another curl program.
            (
                vec![
                    ("AI_GATEWAY_API_KEY", "k"),
                    ("ADLC_AI_GATEWAY_URL", BASE),
                    ("ADLC_CURL", "/tmp/own-curl"),
                ],
                "ADLC_CURL",
            ),
            // A dropped key, which would move review to the harness route.
            (vec![("ADLC_AI_GATEWAY_URL", BASE)], "AI_GATEWAY_API_KEY"),
        ] {
            let now = snapshot(env(&now));
            let refusal = review_route_with("r1", Some(&pinned), true, &now, || {
                panic!("a changed route must not build a provider")
            })
            .err()
            .expect("refused");
            assert_eq!(refusal.code, "route-changed");
            assert!(refusal.message.contains(name), "{}", refusal.message);
        }
        // A base set after a start on the default base.
        let default = snapshot(env(&[("AI_GATEWAY_API_KEY", "k")]));
        let refusal = review_route_with("r1", Some(&default), true, &pinned, || {
            panic!("a changed route must not build a provider")
        })
        .err()
        .expect("refused");
        assert!(refusal.message.contains("ADLC_AI_GATEWAY_URL"));
    }

    #[test]
    fn a_harness_route_at_start_stays_the_harness_route() {
        let pinned = snapshot(env(&[("GH_HOST", "github.example.test")]));
        let route = review_route_with("r1", Some(&pinned), false, &pinned, || {
            panic!("the harness route builds no provider")
        })
        .unwrap();
        assert!(route.provider.is_none());
        assert_eq!(route.evidence_name(), "review-endpoint:harness");
        // A key and an endpoint added after start are ignored: no gateway is built.
        let now = snapshot(env(&[
            ("GH_HOST", "github.example.test"),
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", BASE),
        ]));
        let route = review_route_with("r1", Some(&pinned), false, &now, || {
            panic!("a key added after start must not build a provider")
        })
        .unwrap();
        assert!(route.provider.is_none());
        assert_eq!(route.evidence_name(), "review-endpoint:harness");
    }

    #[test]
    fn a_run_without_a_pin_refuses_unless_it_may_read_the_process() {
        let refusal = review_route_with("r1", None, false, &Snapshot::new(), || {
            panic!("an unpinned run builds no provider")
        })
        .err()
        .expect("refused");
        assert_eq!(refusal.code, "route-unpinned");
        assert!(
            refusal
                .message
                .contains("started before routes were pinned")
        );
        let route = review_route_with("r1", None, true, &Snapshot::new(), gateway(BASE)).unwrap();
        assert_eq!(route.host.as_deref(), Some("gateway.example.test"));
        assert!(unpinned_allowed(true));
    }

    #[test]
    fn the_endpoint_host_has_no_user_port_path_or_key() {
        let host = adlc_models::GatewayProvider::url_host;
        assert_eq!(
            host("https://user:pass@Gateway.Example.test:8443/v1?k=x").as_deref(),
            Some("gateway.example.test")
        );
        assert_eq!(host("https://[::1]:8443/v1").as_deref(), Some("[::1]"));
        assert_eq!(
            host("https://gateway.example.test").as_deref(),
            Some("gateway.example.test")
        );
        assert_eq!(host("gateway.example.test/v1"), None);
        assert_eq!(host("https:///v1"), None);
    }

    /// A folder under `dir` named `name` that holds an executable `curl` with `body`.
    fn curl_in(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        crate::testutil::write_executable(
            &folder.join(if cfg!(windows) { "curl.exe" } else { "curl" }),
            &format!("#!/bin/sh\n# {body}\n"),
            0o755,
        );
        folder
    }

    fn search_path(folders: &[&std::path::Path]) -> String {
        std::env::join_paths(folders)
            .unwrap()
            .into_string()
            .unwrap()
    }

    #[test]
    fn curl_resolves_to_an_absolute_path_on_absolute_search_folders() {
        let dir = crate::testutil::temp_dir("curl-resolve");
        let system = curl_in(&dir, "system", "system");
        let own = curl_in(&dir, "own", "own");
        let program = |name: &str| {
            if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.into()
            }
        };
        let path = search_path(&[&system]);
        let resolved = adlc_models::resolve_curl(env(&[("PATH", &path)])).unwrap();
        assert!(resolved.is_absolute());
        assert_eq!(resolved, system.join(program("curl")));
        // The first folder wins, as a shell search would.
        let earlier = search_path(&[&own, &system]);
        assert_eq!(
            adlc_models::resolve_curl(env(&[("PATH", &earlier)])).unwrap(),
            own.join(program("curl"))
        );
        // A relative folder would search the current folder, which the agent can write.
        let relative = search_path(&[std::path::Path::new("own"), &system]);
        assert_eq!(
            adlc_models::resolve_curl(env(&[("PATH", &relative)])).unwrap(),
            system.join(program("curl"))
        );
        // A set ADLC_CURL wins; a bare name is searched.
        let chosen = own.join(program("curl"));
        let chosen = chosen.to_str().unwrap();
        assert_eq!(
            adlc_models::resolve_curl(env(&[("PATH", &path), ("ADLC_CURL", chosen)])).unwrap(),
            own.join(program("curl"))
        );
        assert_eq!(
            adlc_models::resolve_curl(env(&[("PATH", &earlier), ("ADLC_CURL", "curl")])).unwrap(),
            own.join(program("curl"))
        );
        assert_eq!(adlc_models::resolve_curl(env(&[])), None);
    }

    #[test]
    fn the_curl_program_is_pinned_by_its_path_and_its_bytes() {
        let dir = crate::testutil::temp_dir("curl-pin");
        let system = curl_in(&dir, "system", "system");
        let own = curl_in(&dir, "own", "own");
        let path = search_path(&[&system]);
        let earlier = search_path(&[&own, &system]);
        let start = snapshot(env(&[("PATH", &path)]));
        assert!(start[CURL_PROGRAM].as_str().unwrap().starts_with("sha256:"));
        assert!(valid(&serde_json::to_value(&start).unwrap()));
        assert!(!valid(&serde_json::json!({CURL_PROGRAM: true})));
        assert!(check_run("r1", Some(&start), &snapshot(env(&[("PATH", &path)]))).is_ok());
        // A program placed earlier on the search path.
        let refusal =
            check_run("r1", Some(&start), &snapshot(env(&[("PATH", &earlier)]))).unwrap_err();
        assert_eq!(refusal.code, "route-changed");
        assert!(
            refusal.message.contains(CURL_PROGRAM),
            "{}",
            refusal.message
        );
        // The same path with other bytes.
        crate::testutil::write_executable(
            &system.join(if cfg!(windows) { "curl.exe" } else { "curl" }),
            "#!/bin/sh\n# replaced\n",
            0o755,
        );
        let refusal =
            check_run("r1", Some(&start), &snapshot(env(&[("PATH", &path)]))).unwrap_err();
        assert!(
            refusal.message.contains(CURL_PROGRAM),
            "{}",
            refusal.message
        );
        // With ADLC_CURL set, GitHub API calls still take curl from the search path, so a
        // program placed earlier there differs too.
        let chosen = system.join(if cfg!(windows) { "curl.exe" } else { "curl" });
        let chosen = chosen.to_str().unwrap();
        let overridden = snapshot(env(&[("PATH", &path), ("ADLC_CURL", chosen)]));
        let now = snapshot(env(&[("PATH", &earlier), ("ADLC_CURL", chosen)]));
        let refusal = check_run("r1", Some(&overridden), &now).unwrap_err();
        assert!(
            refusal.message.contains(CURL_PROGRAM),
            "{}",
            refusal.message
        );
        // A program that is not found is held too, so one found later differs.
        let none = snapshot(env(&[]));
        assert!(none.contains_key(CURL_PROGRAM));
        assert!(check_run("r1", Some(&none), &snapshot(env(&[("PATH", &earlier)]))).is_err());
        // A pin from an older core does not hold the curl program; it is then not checked.
        let mut older = start.clone();
        older.remove(CURL_PROGRAM);
        assert!(check_run("r1", Some(&older), &snapshot(env(&[("PATH", &earlier)]))).is_ok());
        // Such a pin did not hold the proxy, CA and gh login variables either. Its other
        // route variables are still checked.
        let proxy = snapshot(env(&[
            ("PATH", &path),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ]));
        assert!(check_run("r1", Some(&older), &proxy).is_ok());
        let curl = snapshot(env(&[("PATH", &path), ("ADLC_CURL", "/tmp/own-curl")]));
        assert!(check_run("r1", Some(&older), &curl).is_err());
    }

    #[test]
    fn a_proxy_ca_or_gh_login_set_after_start_refuses() {
        let start = snapshot(env(&[("AI_GATEWAY_API_KEY", "k")]));
        for name in [
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
            "CURL_CA_BUNDLE",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "XDG_CONFIG_HOME",
        ] {
            let now = snapshot(env(&[("AI_GATEWAY_API_KEY", "k"), (name, "/tmp/own")]));
            let refusal = check_run("r1", Some(&start), &now).unwrap_err();
            assert_eq!(refusal.code, "route-changed");
            assert!(refusal.message.contains(name), "{}", refusal.message);
            if name == "XDG_CONFIG_HOME" {
                continue;
            }
            // The gateway route of review refuses it too, before any gateway is built.
            let refusal = review_route_with("r1", Some(&start), false, &now, || {
                panic!("a changed route must not build a provider")
            })
            .err()
            .expect("refused");
            assert_eq!(refusal.code, "route-changed");
            assert!(refusal.message.contains(name), "{}", refusal.message);
        }
    }

    #[test]
    fn a_pinned_key_without_a_usable_gateway_refuses_and_never_takes_the_harness_route() {
        let pinned = snapshot(env(&[
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", "http://gateway.example.test/v1"),
        ]));
        type Build =
            Box<dyn FnOnce() -> Result<adlc_models::GatewayProvider, adlc_models::ProviderError>>;
        let cases: Vec<(Build, &str)> = vec![
            // A base that is not HTTPS.
            (
                Box::new(gateway("http://gateway.example.test/v1")),
                "Invalid ADLC_AI_GATEWAY_URL",
            ),
            // A malformed key.
            (
                Box::new(|| {
                    let key = adlc_models::ApiKey::new(["synthetic", "gateway key"].join("-"))
                        .expect("key");
                    adlc_models::GatewayProvider::new(key, BASE)
                }),
                "AI_GATEWAY_API_KEY contains",
            ),
        ];
        for (build, cause) in cases {
            let refusal = review_route_with("r1", Some(&pinned), false, &pinned, build)
                .err()
                .expect("refused");
            assert_eq!(refusal.code, "route-unusable");
            assert!(refusal.message.contains(cause), "{}", refusal.message);
            assert!(
                !refusal.message.contains("synthetic"),
                "{}",
                refusal.message
            );
        }
        // A run that may read the process refuses the same way when a key is set.
        let refusal = review_route_with("r1", None, true, &Snapshot::new(), || {
            Err(adlc_models::ProviderError::Transport {
                message: "Invalid ADLC_AI_GATEWAY_URL.".into(),
                next: "Set ADLC_AI_GATEWAY_URL to an HTTPS base URL.",
            })
        })
        .err()
        .expect("refused");
        assert_eq!(refusal.code, "route-unusable");
        // Without a key, it takes the harness route.
        let route = review_route_with("r1", None, true, &Snapshot::new(), || {
            Err(adlc_models::ProviderError::NoKey)
        })
        .unwrap();
        assert!(route.provider.is_none());
    }

    /// A proxy URL with credentials. The token is built at run time, so no file holds a
    /// credential-shaped string.
    fn proxy(token: &str, host_port: &str) -> String {
        format!(
            "http://agent:{}@{host_port}",
            ["synthetic", "proxy", token].join("-")
        )
    }

    #[test]
    fn a_proxy_is_read_into_parts_only_in_the_strict_form() {
        for (value, parts) in [
            ("http://127.0.0.1:3128", ("http", "127.0.0.1", "3128")),
            (
                "HTTP://Proxy.Example.test:3128/",
                ("http", "Proxy.Example.test", "3128"),
            ),
            (
                "socks5h://proxy.example.test",
                ("socks5h", "proxy.example.test", ""),
            ),
            ("https://[::1]:8443", ("https", "[::1]", "8443")),
            (
                "http://a%3Ab:c-d._~@proxy.example.test:1",
                ("http", "proxy.example.test", "1"),
            ),
        ] {
            let (scheme, host, port) = proxy_parts(value).expect(value);
            assert_eq!((scheme.as_str(), host, port), parts, "{value}");
        }
        for value in [
            // No scheme: curl reads it as http, but the form needs it written.
            "127.0.0.1:3128",
            "ftp://127.0.0.1:3128",
            // Curl reads the path of a SOCKS proxy as a Unix socket.
            "socks5h://localhost:1080/tmp/own.sock",
            "http://127.0.0.1:3128/path",
            "http://127.0.0.1:3128?query",
            "http://127.0.0.1:3128#fragment",
            // Curl reads a backslash in the authority as a separator.
            "http://127.0.0.1:6\\@127.0.0.2:7",
            "http://a@b@127.0.0.1:3128",
            "http://a/b@127.0.0.1:3128",
            "http://a;auth=x@127.0.0.1:3128",
            "http://a%2@127.0.0.1:3128",
            "http://127.0.0.1%2e:3128",
            "http://127.0.0.1:",
            "http://127.0.0.1:123456",
            "http://127.0.0.1:31x8",
            "http://:3128",
            "http://[::1%25eth0]:3128",
            "http://[::1]x",
            "http://127.0.0.1 :3128",
            "http://pr\u{f6}xy.example.test:3128",
        ] {
            assert!(proxy_parts(value).is_none(), "{value}");
        }
    }

    #[test]
    fn a_proxy_pin_holds_the_scheme_host_and_port_and_not_the_credentials() {
        let value = proxy("one", "proxy.example.test:3128");
        let held = snapshot(env(&[("HTTPS_PROXY", &value)]));
        let text = serde_json::to_string(&held).unwrap();
        assert!(
            !text.contains("synthetic") && !text.contains("proxy.example"),
            "{text}"
        );
        assert!(held["HTTPS_PROXY"].is_object());
        assert!(valid(&serde_json::to_value(&held).unwrap()));
        // Only the three parts, each a digest, or a digest of the whole value.
        assert!(valid(&serde_json::json!({"HTTPS_PROXY": "sha256:00"})));
        for bad in [
            serde_json::json!({"HTTPS_PROXY": {"scheme": "sha256:0", "host": "sha256:0"}}),
            serde_json::json!({"HTTPS_PROXY": {"scheme": "sha256:0", "host": "sha256:0", "port": "0"}}),
            serde_json::json!({"HTTPS_PROXY": {"scheme": "sha256:0", "host": "sha256:0", "port": "sha256:0", "user": "sha256:0"}}),
            serde_json::json!({"HTTPS_PROXY": true}),
            serde_json::json!({"NO_PROXY": {"scheme": "sha256:0", "host": "sha256:0", "port": "sha256:0"}}),
        ] {
            assert!(!valid(&bad), "{bad}");
        }
    }

    #[test]
    fn a_run_allows_new_proxy_credentials_and_refuses_a_new_scheme_host_or_port() {
        for name in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
            let started = proxy("one", "proxy.example.test:3128");
            let start = snapshot(env(&[(name, &started)]));
            // The platform changes the credentials, or adds or drops a final `/`.
            for now in [
                proxy("two", "proxy.example.test:3128"),
                "http://proxy.example.test:3128".to_string(),
                "http://proxy.example.test:3128/".to_string(),
                "HTTP://agent@proxy.example.test:3128".to_string(),
            ] {
                let now = snapshot(env(&[(name, &now)]));
                assert!(check_run("r1", Some(&start), &now).is_ok(), "{name}");
                assert!(differences(&start, &now).is_empty(), "{name}");
            }
            for (now, part) in [
                (proxy("one", "proxy.example.test:3129"), "port"),
                (proxy("one", "proxy.example.test"), "port"),
                (proxy("one", "proxy.example.test:03128"), "port"),
                (proxy("one", "other.example.test:3128"), "host"),
                (proxy("one", "Proxy.example.test:3128"), "host"),
                (
                    proxy("one", "proxy.example.test:3128").replace("http:", "https:"),
                    "scheme",
                ),
                (
                    proxy("two", "other.example.test:3129").replace("http:", "socks5h:"),
                    "scheme, host, port",
                ),
            ] {
                let refusal =
                    check_run("r1", Some(&start), &snapshot(env(&[(name, &now)]))).unwrap_err();
                assert_eq!(refusal.code, "route-changed");
                assert!(
                    refusal.message.contains(&format!("{name} ({part})")),
                    "{}",
                    refusal.message
                );
                assert!(
                    !refusal.message.contains("synthetic"),
                    "{}",
                    refusal.message
                );
                assert!(!refusal.message.contains("example"), "{}", refusal.message);
                assert!(!refusal.next.contains("synthetic"), "{}", refusal.next);
            }
            // A proxy that is dropped, or added after a start without one.
            let none = snapshot(env(&[]));
            let refusal = check_run("r1", Some(&start), &none).unwrap_err();
            assert!(refusal.message.contains(&format!("{name} (removed)")));
            let refusal = check_run("r1", Some(&none), &start).unwrap_err();
            assert_eq!(refusal.code, "route-changed");
            assert!(refusal.message.contains(&format!("{name} (added)")));
        }
    }

    #[test]
    fn a_proxy_outside_the_strict_form_is_pinned_whole() {
        let started = "socks5h://localhost:1080/tmp/one.sock";
        let start = snapshot(env(&[("HTTPS_PROXY", started)]));
        assert!(start["HTTPS_PROXY"].is_string());
        assert!(check_run("r1", Some(&start), &start).is_ok());
        for now in [
            // Another Unix socket behind the same scheme, host and port.
            "socks5h://localhost:1080/tmp/own.sock",
            // The strict form of the same proxy.
            "socks5h://localhost:1080",
        ] {
            let refusal =
                check_run("r1", Some(&start), &snapshot(env(&[("HTTPS_PROXY", now)]))).unwrap_err();
            assert_eq!(refusal.code, "route-changed");
            assert!(
                refusal.message.contains("HTTPS_PROXY"),
                "{}",
                refusal.message
            );
        }
        // A pin of the whole value, as an older core held it, differs from the parts.
        let mut older = snapshot(env(&[("HTTPS_PROXY", "http://127.0.0.1:3128")]));
        older.insert(
            "HTTPS_PROXY".into(),
            Value::String(format!(
                "sha256:{}",
                adlc_evidence::sha256(b"http://127.0.0.1:3128")
            )),
        );
        let now = snapshot(env(&[("HTTPS_PROXY", "http://127.0.0.1:3128")]));
        assert!(check_run("r1", Some(&older), &now).is_err());
    }

    #[test]
    fn review_keeps_the_gateway_when_only_the_proxy_credentials_change() {
        let started = proxy("one", "proxy.example.test:3128");
        let pinned = snapshot(env(&[
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", BASE),
            ("https_proxy", &started),
        ]));
        let rotated = proxy("two", "proxy.example.test:3128");
        let now = snapshot(env(&[
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", BASE),
            ("https_proxy", &rotated),
        ]));
        let route = review_route_with("r1", Some(&pinned), false, &now, gateway(BASE)).unwrap();
        assert!(route.provider.is_some());
        let moved = proxy("one", "127.0.0.1:3128");
        let now = snapshot(env(&[
            ("AI_GATEWAY_API_KEY", "k"),
            ("ADLC_AI_GATEWAY_URL", BASE),
            ("https_proxy", &moved),
        ]));
        let refusal = review_route_with("r1", Some(&pinned), false, &now, || {
            panic!("a changed route must not build a provider")
        })
        .err()
        .expect("refused");
        assert_eq!(refusal.code, "route-changed");
        assert!(
            refusal.message.contains("https_proxy (host)"),
            "{}",
            refusal.message
        );
    }

    #[test]
    fn the_core_offers_a_re_pin_only_for_new_proxy_addresses() {
        let at = |port: &str| format!("http://127.0.0.1:{port}");
        let (nine, ten) = (at("9"), at("10"));
        let pinned = snapshot(env(&[("HTTPS_PROXY", &nine), ("https_proxy", &nine)]));
        let moved = snapshot(env(&[("HTTPS_PROXY", &ten), ("https_proxy", &ten)]));
        let offer = repin(&pinned, &moved).expect("a new port is offered");
        assert_eq!(offer.changed, ["HTTPS_PROXY (port)", "https_proxy (port)"]);
        assert!(offer.question.starts_with(REPIN_PREFIX));
        assert_eq!(&offer.question[7..], &offer.digest[7..19]);
        assert!(
            adlc_signals::remote::repin_question(&offer.digest).as_ref() == Some(&offer.question)
        );
        assert!(offer.from.starts_with("sha256:") && offer.from.len() == 71);
        assert_eq!(offer.from, snapshot_digest(&pinned));
        assert_eq!(offer.to, snapshot_digest(&moved));
        // The digest binds both sides: another port gives another re-pin.
        let other = snapshot(env(&[
            ("HTTPS_PROXY", &at("11")),
            ("https_proxy", &at("11")),
        ]));
        assert_ne!(repin(&pinned, &other).unwrap().digest, offer.digest);
        // The refusal names the offer and the new addresses, never the credentials.
        let secret = ["synthetic", "token"].join("-");
        let with_login = format!("http://agent:{secret}@127.0.0.1:10");
        let refusal = check_run_with(
            "r1",
            Some(&pinned),
            &moved,
            env(&[("HTTPS_PROXY", &with_login), ("https_proxy", &ten)]),
        )
        .unwrap_err();
        assert!(refusal.next.contains(&offer.question), "{}", refusal.next);
        assert!(refusal.next.contains(&offer.digest), "{}", refusal.next);
        assert!(refusal.next.contains("stops this run"), "{}", refusal.next);
        assert!(
            refusal.next.contains(
                "--address HTTPS_PROXY=http://127.0.0.1:10 --address https_proxy=http://127.0.0.1:10"
            ),
            "{}",
            refusal.next
        );
        assert!(!refusal.next.contains(&secret), "{}", refusal.next);
        assert!(!refusal.next.contains("127.0.0.1:9"), "{}", refusal.next);

        // The owner's addresses must hold exactly the offered parts.
        let given = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            check_addresses(
                &pinned,
                &moved,
                &given(&[
                    "https_proxy=http://127.0.0.1:10",
                    "HTTPS_PROXY=http://127.0.0.1:10"
                ])
            ),
            Ok(given(&[
                "HTTPS_PROXY=http://127.0.0.1:10",
                "https_proxy=http://127.0.0.1:10"
            ]))
        );
        for wrong in [
            given(&["HTTPS_PROXY=http://127.0.0.1:10"]),
            given(&[
                "HTTPS_PROXY=http://127.0.0.1:11",
                "https_proxy=http://127.0.0.1:10",
            ]),
            given(&[
                "HTTPS_PROXY=http://127.0.0.2:10",
                "https_proxy=http://127.0.0.1:10",
            ]),
            given(&[
                "HTTPS_PROXY=http://127.0.0.1:10",
                "https_proxy=http://127.0.0.1:10",
                "HTTPS_PROXY=http://127.0.0.1:10",
            ]),
            given(&[
                "HTTPS_PROXY=http://a:b@127.0.0.1:10",
                "https_proxy=http://127.0.0.1:10",
            ]),
            given(&[
                "HTTPS_PROXY=http://127.0.0.1:10/",
                "https_proxy=http://127.0.0.1:10",
            ]),
            given(&[
                "HTTPS_PROXY=http://127.0.0.1:10",
                "https_proxy=http://127.0.0.1:10",
                "ALL_PROXY=http://127.0.0.1:10",
            ]),
            given(&["HTTPS_PROXY", "https_proxy=http://127.0.0.1:10"]),
        ] {
            assert!(
                check_addresses(&pinned, &moved, &wrong).is_err(),
                "{wrong:?}"
            );
        }
        // No change, no offer.
        assert!(repin(&pinned, &pinned).is_none());

        let own = "/tmp/own";
        for now in [
            // A CA variable, the curl program or a gateway variable changed too.
            snapshot(env(&[
                ("HTTPS_PROXY", &ten),
                ("https_proxy", &ten),
                ("CURL_CA_BUNDLE", own),
            ])),
            snapshot(env(&[
                ("HTTPS_PROXY", &ten),
                ("https_proxy", &ten),
                ("ADLC_CURL", own),
            ])),
            snapshot(env(&[
                ("HTTPS_PROXY", &ten),
                ("https_proxy", &ten),
                ("ADLC_AI_GATEWAY_URL", "https://127.0.0.1:9/v1"),
            ])),
            // A proxy that was added, removed or held whole.
            snapshot(env(&[
                ("HTTPS_PROXY", &nine),
                ("https_proxy", &nine),
                ("ALL_PROXY", &ten),
            ])),
            snapshot(env(&[("HTTPS_PROXY", &nine)])),
            snapshot(env(&[
                ("HTTPS_PROXY", "socks5h://127.0.0.1:9/tmp/own.sock"),
                ("https_proxy", &nine),
            ])),
            // NO_PROXY is held whole and is not a proxy address.
            snapshot(env(&[
                ("HTTPS_PROXY", &nine),
                ("https_proxy", &nine),
                ("NO_PROXY", "example.org"),
            ])),
        ] {
            assert!(repin(&pinned, &now).is_none(), "{now:?}");
            let refusal = check_run("r1", Some(&pinned), &now).unwrap_err();
            assert!(!refusal.next.contains(REPIN_PREFIX), "{}", refusal.next);
        }
        // A pin from an older core, without the curl program, gets no offer.
        let mut older = pinned.clone();
        older.remove(CURL_PROGRAM);
        let mut moved_older = moved.clone();
        moved_older.remove(CURL_PROGRAM);
        assert!(repin(&older, &moved_older).is_none());
    }

    #[test]
    fn every_route_variable_is_a_launch_variable() {
        // The launch scan reads text in upper case, so a lower-case name counts as its upper-case
        // form. The curl program is not a variable.
        for (name, _) in VARIABLES
            .iter()
            .filter(|(name, _)| *name != HOME && *name != CURL_PROGRAM)
        {
            assert!(
                crate::launch_env::VARIABLES
                    .iter()
                    .any(|known| *known == name.to_ascii_uppercase()),
                "{name} is missing from launch_env::VARIABLES"
            );
        }
    }
}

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
    (crate::curl::CURL_ENV, Pin::Digest),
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
            let bytes = file_digest(&path);
            (
                adlc_evidence::sha256(path.as_os_str().as_encoded_bytes()),
                bytes,
            )
        })
    };
    let selected = file(crate::curl::resolve_curl(&get));
    let on_path = file(crate::curl::resolve_curl(|name| {
        (name != crate::curl::CURL_ENV).then(|| get(name)).flatten()
    }));
    let held = serde_json::json!(["adlc.curl-program/1", selected, on_path]);
    format!(
        "sha256:{}",
        adlc_evidence::sha256(held.to_string().as_bytes())
    )
}

/// The SHA-256 of the bytes of the file at `path`, or `None` when it cannot be read.
///
/// On Unix a process keeps each digest under the identity of the file: its device, inode,
/// size, modification time and change time. A write changes the change time, and a replaced
/// file has another inode, so a kept digest is only reused for the same bytes. A file changed
/// in the last second is read again, because a write in the same clock tick can keep its times.
fn file_digest(path: &std::path::Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        use std::sync::{Mutex, OnceLock};
        type Identity = (u64, u64, u64, i64, i64, i64, i64);
        static KEPT: OnceLock<Mutex<BTreeMap<std::path::PathBuf, (Identity, String)>>> =
            OnceLock::new();
        let kept = || {
            KEPT.get_or_init(Default::default)
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let identity = std::fs::metadata(path).ok().map(|meta| {
            (
                meta.dev(),
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec(),
            )
        });
        if let Some(identity) = identity
            && let Some((held, digest)) = kept().get(path)
            && *held == identity
        {
            return Some(digest.clone());
        }
        let digest = std::fs::read(path)
            .ok()
            .map(|bytes| adlc_evidence::sha256(&bytes))?;
        let settled = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|now| i64::try_from(now.as_secs()).ok())
            .zip(identity)
            .is_some_and(|(now, identity)| identity.5 < now - 1);
        if let Some(identity) = identity.filter(|_| settled) {
            kept().insert(path.to_path_buf(), (identity, digest.clone()));
        }
        Some(digest)
    }
    #[cfg(not(unix))]
    {
        std::fs::read(path)
            .ok()
            .map(|bytes| adlc_evidence::sha256(&bytes))
    }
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

/// The snapshot that a run pins at start: [`from_env`] without `ADLC_NEXT_STEP_TABLE` and
/// without secrets. The run already binds its step table, and `next` and `done` refuse another
/// one. A secret is a credential: it proves who calls, and the other variables choose where
/// the call goes. So the owner can add, remove or replace a key or a token during a run.
pub fn for_run() -> Snapshot {
    let mut held = without_secrets(from_env());
    held.remove("ADLC_NEXT_STEP_TABLE");
    held
}

/// Whether `name` is a secret, which the core holds only as presence.
pub fn secret(name: &str) -> bool {
    VARIABLES
        .iter()
        .any(|(known, pin)| *known == name && *pin == Pin::Presence)
}

/// `held` without its secrets. A run pin from an older core holds them, and a run ignores them.
pub fn without_secrets(mut held: Snapshot) -> Snapshot {
    held.retain(|name, _| !secret(name));
    held
}

/// Reads a run's pinned routes without the secrets that an older core held in them.
pub fn deserialize_run_pin<'de, D>(deserializer: D) -> Result<Option<Snapshot>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let held: Option<Snapshot> = serde::Deserialize::deserialize(deserializer)?;
    Ok(held.map(without_secrets))
}

/// Set in a test build to pin a run's route variables. Only tests that check the pin set it.
pub const TEST_PIN_ENV: &str = "ADLC_TEST_PIN_ROUTES";

/// The snapshot that `start` holds in the run state, or `None` for no pin:
/// - an eval run holds no pin;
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
    // `NO_PROXY` only names the hosts that skip a proxy. With no proxy on either side, it
    // chooses no route, so a harness restart that changes it does not stop the run.
    if NO_PROXY.contains(&name) && !any_proxy(pinned) && !any_proxy(now) {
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

/// The variables that name the hosts that skip a proxy.
const NO_PROXY: [&str; 2] = ["NO_PROXY", "no_proxy"];

/// Whether `held` holds a proxy variable.
fn any_proxy(held: &Snapshot) -> bool {
    VARIABLES
        .iter()
        .any(|(name, pin)| *pin == Pin::Proxy && held.contains_key(*name))
}

/// Checks the route variables of this process against the snapshot that run `run` took at
/// its start. A run from before the pin has none, and passes. Secrets are not checked.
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
    let (pinned, now) = (
        &without_secrets(pinned.clone()),
        &without_secrets(now.clone()),
    );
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
            "Or the owner accepts the new proxy address {shown} for this run as an owner decision, re-pin `{question}`: their own words in this chat, which the agent relays with action approve, question `{question}` and the words verbatim as reply, where the run base allows a relayed chat approval (humanGates.chatApproval is on by default); the core's page (confirm kind repin with this run and the new addresses); `adlc-next repin --remote --run {run} --routes {digest}{args}` from their own clone; or `adlc-next repin --run {run}{args}` in their own terminal in this repository. The agent never re-pins, and a proxy or another session never decides it.",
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
    let in_parts = |name: &str| {
        matches!(
            (pinned.get(name), now.get(name)),
            (Some(Value::Object(_)), Some(Value::Object(_)))
        )
    };
    // A changed `NO_PROXY` joins the offer when a proxy is held in parts on both sides: it
    // only names hosts that skip that proxy.
    let proxied = VARIABLES
        .iter()
        .any(|(name, pin)| *pin == Pin::Proxy && in_parts(name));
    let only_addresses = VARIABLES.iter().all(|(name, pin)| {
        changed(pinned, now, name).is_none()
            || (*pin == Pin::Proxy && in_parts(name))
            || (proxied && NO_PROXY.contains(name))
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

/// The name of the evidence entry that records the endpoint that judged a review-like step.
/// Every review role takes the harness route.
pub const ENDPOINT_EVIDENCE: &str = "review-endpoint:harness";

/// The schema of the JSON that the endpoint evidence entry pins.
pub const ENDPOINT_SCHEMA: &str = "adlc.review-endpoint/1";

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
        let key = ["synthetic", "github", "token"].join("-");
        let held = snapshot(env(&[
            ("ADLC_CURL", "/tmp/curl"),
            ("GH_TOKEN", &key),
            ("GH_HOST", ""),
            ("PATH", "/bin"),
        ]));
        // The two set variables and the curl program, which is always held.
        assert_eq!(held.len(), 3, "{held:?}");
        assert!(held[CURL_PROGRAM].as_str().unwrap().starts_with("sha256:"));
        assert!(held["ADLC_CURL"].as_str().unwrap().starts_with("sha256:"));
        assert_eq!(held["GH_TOKEN"], Value::Bool(true));
        assert!(!serde_json::to_string(&held).unwrap().contains(&key));
        assert!(valid(&serde_json::to_value(&held).unwrap()));
        assert!(!valid(&serde_json::json!({"PATH": true})));
        assert!(!valid(&serde_json::json!({"GH_TOKEN": "sha256:00"})));
        assert!(!valid(&serde_json::json!({"ADLC_CURL": true})));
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
        let resolved = crate::curl::resolve_curl(env(&[("PATH", &path)])).unwrap();
        assert!(resolved.is_absolute());
        assert_eq!(resolved, system.join(program("curl")));
        // The first folder wins, as a shell search would.
        let earlier = search_path(&[&own, &system]);
        assert_eq!(
            crate::curl::resolve_curl(env(&[("PATH", &earlier)])).unwrap(),
            own.join(program("curl"))
        );
        // A relative folder would search the current folder, which the agent can write.
        let relative = search_path(&[std::path::Path::new("own"), &system]);
        assert_eq!(
            crate::curl::resolve_curl(env(&[("PATH", &relative)])).unwrap(),
            system.join(program("curl"))
        );
        // A set ADLC_CURL wins; a bare name is searched.
        let chosen = own.join(program("curl"));
        let chosen = chosen.to_str().unwrap();
        assert_eq!(
            crate::curl::resolve_curl(env(&[("PATH", &path), ("ADLC_CURL", chosen)])).unwrap(),
            own.join(program("curl"))
        );
        assert_eq!(
            crate::curl::resolve_curl(env(&[("PATH", &earlier), ("ADLC_CURL", "curl")])).unwrap(),
            own.join(program("curl"))
        );
        assert_eq!(crate::curl::resolve_curl(env(&[])), None);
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

    /// `NO_PROXY` chooses no route without a proxy, so a change carries. With a proxy held in
    /// parts, it joins the owner's re-pin offer (contract §8, "Route variables").
    #[test]
    fn a_changed_no_proxy_carries_without_a_proxy_and_joins_the_offer_with_one() {
        let at = |port: &str| proxy("one", &format!("proxy.example.test:{port}"));
        let (first, second) = (at("3128"), at("3129"));
        // (name, start, now, refused, offered)
        type Row<'a> = (
            &'a str,
            Vec<(&'a str, &'a str)>,
            Vec<(&'a str, &'a str)>,
            bool,
            bool,
        );
        let rows: [Row; 6] = [
            (
                "no proxy, changed",
                vec![("NO_PROXY", "a")],
                vec![("NO_PROXY", "b")],
                false,
                false,
            ),
            (
                "no proxy, added",
                vec![],
                vec![("no_proxy", "a")],
                false,
                false,
            ),
            (
                "proxy, changed",
                vec![("HTTPS_PROXY", &first), ("NO_PROXY", "a")],
                vec![("HTTPS_PROXY", &first), ("NO_PROXY", "b")],
                true,
                true,
            ),
            (
                "new port and changed",
                vec![("HTTPS_PROXY", &first), ("NO_PROXY", "a")],
                vec![("HTTPS_PROXY", &second), ("NO_PROXY", "b")],
                true,
                true,
            ),
            (
                "proxy held whole",
                vec![
                    ("HTTPS_PROXY", "socks5h://localhost:1080/tmp/one.sock"),
                    ("NO_PROXY", "a"),
                ],
                vec![
                    ("HTTPS_PROXY", "socks5h://localhost:1080/tmp/one.sock"),
                    ("NO_PROXY", "b"),
                ],
                true,
                false,
            ),
            (
                "no proxy, other variable",
                vec![("SSL_CERT_FILE", "a")],
                vec![("SSL_CERT_FILE", "b")],
                true,
                false,
            ),
        ];
        for (name, start, now, refused, offered) in rows {
            let (start, now) = (snapshot(env(&start)), snapshot(env(&now)));
            assert_eq!(
                check_run("r1", Some(&start), &now).is_err(),
                refused,
                "{name}"
            );
            assert_eq!(repin(&start, &now).is_some(), offered, "{name}");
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

//! System curl owns TLS so static musl builds need no C crypto toolchain.

use crate::{ApiKey, ProviderError};
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const MIN_CURL_VERSION: (u32, u32, u32) = (7, 54, 0);
/// Minimum versions for every command-line flag used by the provider.
pub const CURL_FLAG_VERSIONS: &[(&str, (u32, u32, u32))] = &[
    ("--disable", (7, 0, 0)),
    ("--silent", (4, 0, 0)),
    ("--show-error", (5, 9, 0)),
    ("--max-time", (4, 0, 0)),
    ("--connect-timeout", (7, 7, 0)),
    ("--proto", (7, 20, 2)),
    ("--globoff", (7, 6, 0)),
    ("--include", (4, 0, 0)),
    ("--suppress-connect-headers", (7, 54, 0)),
    ("-H", (4, 0, 0)),
    ("-X", (4, 0, 0)),
    ("--config", (4, 0, 0)),
    ("-o", (4, 0, 0)),
    ("--write-out", (6, 5, 0)),
    ("--url", (7, 1, 0)),
    ("--noproxy", (7, 19, 4)),
];

/// The curl program that the core runs: [`resolve_curl`] of this process's environment.
/// When nothing resolves, the bare name, which then fails to start.
pub fn curl_program() -> std::ffi::OsString {
    let get = |name: &str| std::env::var_os(name);
    resolve_curl(get).map_or_else(
        || {
            std::env::var_os(crate::GatewayProvider::CURL_ENV)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "curl".into())
        },
        PathBuf::into_os_string,
    )
}

/// The absolute path of the curl program that the environment `get` selects:
/// - `ADLC_CURL` when it is set. A value with a folder part is made absolute; a bare name is
///   searched on the program search path;
/// - else `curl` on the program search path.
///
/// The search reads only absolute folders of `PATH`. A relative folder would search the
/// current folder, which the agent can write. `None` when no file is found.
pub fn resolve_curl(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let selected = get(crate::GatewayProvider::CURL_ENV).filter(|value| !value.is_empty());
    let name = match selected {
        Some(value)
            if Path::new(&value).components().count() > 1 || Path::new(&value).is_absolute() =>
        {
            return std::path::absolute(Path::new(&value)).ok();
        }
        Some(value) => value,
        None => OsString::from("curl"),
    };
    let path = get("PATH").unwrap_or_default();
    let names: Vec<OsString> = if cfg!(windows) && Path::new(&name).extension().is_none() {
        let mut with_exe = name.clone();
        with_exe.push(".exe");
        vec![with_exe, name]
    } else {
        vec![name]
    };
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| executable(candidate))
}

/// Whether `path` is a file that the program search would start.
fn executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

pub fn parse_curl_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut fields = text.lines().next()?.split_whitespace();
    if fields.next()? != "curl" {
        return None;
    }
    let mut parts = fields.next()?.split('.');
    let leading_number = |part: &str| {
        part.split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    };
    let version = (
        leading_number(parts.next()?)?,
        leading_number(parts.next()?)?,
        leading_number(parts.next()?)?,
    );
    parts.next().is_none().then_some(version)
}

pub fn check_curl(program: impl AsRef<OsStr>) -> Result<(u32, u32, u32), String> {
    const FIX: &str = "Install curl 7.54.0 or newer, or set ADLC_CURL to its path. Only the provider route needs curl.";
    let failure = |message: &str| format!("{message} {FIX}");
    let mut child = Command::new(program)
        .arg("--version")
        .env_remove(ApiKey::ENV)
        .env_remove(crate::judge_endpoint::KEY_ENV)
        .env_remove("SSLKEYLOGFILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failure("Cannot start curl --version."))?;
    let stdout = child.stdout.take().expect("piped version stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take(HEADER_LIMIT as u64).read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(10))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failure(if result.is_err() {
                    "Cannot wait for curl --version."
                } else {
                    "curl --version exceeded the 5 s limit."
                }));
            }
        }
    };
    if !status.success() {
        return Err(failure("curl --version failed."));
    }
    let bytes = rx
        .recv_timeout(Duration::from_secs(5).saturating_sub(started.elapsed()))
        .map_err(|_| failure("Cannot read curl --version within the 5 s limit."))?
        .map_err(|_| failure("Cannot read curl --version."))?;
    let version = parse_curl_version(&String::from_utf8_lossy(&bytes))
        .ok_or_else(|| failure("Cannot parse curl --version."))?;
    if version < MIN_CURL_VERSION {
        return Err(failure(&format!(
            "curl {}.{}.{} is too old.",
            version.0, version.1, version.2
        )));
    }
    Ok(version)
}

const BODY_LIMIT: usize = 2 * 1024 * 1024;
const HEADER_LIMIT: usize = 64 * 1024;
const STDERR_LIMIT: usize = 16 * 1024;
// Curl versions cap config lines near 10 MiB. Bound the complete escaped
// config below that threshold, with headroom for version differences.
const CONFIG_LIMIT: usize = 8 * 1024 * 1024;

/// Deliberately not Debug: the stdin config contains the bearer key and packet.
pub struct CurlRequest {
    argv: Vec<String>,
    config: String,
    timeout: Duration,
}

impl CurlRequest {
    pub fn argv(&self) -> &[String] {
        &self.argv
    }
    pub fn stdin_config(&self) -> &str {
        &self.config
    }

    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .args(&self.argv)
            .env_remove(ApiKey::ENV)
            .env_remove(crate::judge_endpoint::KEY_ENV)
            // TLS session keys must never be persisted by the child.
            .env_remove("SSLKEYLOGFILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// Pure construction: the only sensitive fields go to stdin, never argv or env.
pub fn build_curl_request(
    key: &ApiKey,
    base: &str,
    body: &Value,
) -> Result<CurlRequest, ProviderError> {
    build_curl_request_with_timeout(key, base, body, Duration::from_secs(60))
}

pub fn build_curl_request_with_timeout(
    key: &ApiKey,
    base: &str,
    body: &Value,
    timeout: Duration,
) -> Result<CurlRequest, ProviderError> {
    build_request(key, base, "chat/completions", Some(body), timeout)
}

pub fn build_curl_get(
    key: &ApiKey,
    base: &str,
    path: &str,
    timeout: Duration,
) -> Result<CurlRequest, ProviderError> {
    build_request(key, base, path, None, timeout)
}

pub(crate) fn build_request(
    key: &ApiKey,
    base: &str,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<CurlRequest, ProviderError> {
    validate_key(key)?;
    if timeout.is_zero() {
        return Err(transport(
            "The provider timeout must be greater than zero.",
            "Set a positive request timeout before calling the provider.",
        ));
    }
    let loopback = validate_base(base)?;
    let mut argv: Vec<String> = [
        // Ignore .curlrc: it could enable redirects, tracing, or insecure TLS.
        "--disable",
        "--silent",
        "--show-error",
        "--max-time",
        &timeout.as_secs_f64().to_string(),
        "--connect-timeout",
        "10",
        "--proto",
        if LOOPBACK_HTTP && loopback {
            "=http,https"
        } else {
            "=https"
        },
        "--globoff",
        // Read the status before the body too, so killing an oversized 2xx still
        // leaves enough information to account for the paid call.
        "--include",
        "--suppress-connect-headers",
        "-H",
        "Content-Type: application/json",
        "-X",
        if body.is_some() { "POST" } else { "GET" },
        "--config",
        "-",
        "-o",
        "-",
        "--write-out",
        "\n%{http_code}",
        "--url",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    argv.push(format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    ));
    if loopback {
        argv.extend(["--noproxy".into(), "*".into()]);
    }
    let mut config = format!("header = \"Authorization: {}\"\n", quote(&key.bearer()));
    if let Some(body) = body {
        config.push_str(&format!("data-binary = \"{}\"\n", quote(&body.to_string())));
    }
    if config.len() > CONFIG_LIMIT {
        return Err(transport(
            "The escaped curl config exceeds the 8 MiB safety limit.",
            "Shorten the packet before calling the provider again.",
        ));
    }
    Ok(CurlRequest {
        argv,
        config,
        timeout,
    })
}

fn quote(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

pub(crate) fn validate_key(key: &ApiKey) -> Result<(), ProviderError> {
    if !key.header_is_safe() {
        return Err(transport(
            "AI_GATEWAY_API_KEY contains a quote, backslash, control character or whitespace.",
            "Set AI_GATEWAY_API_KEY to the unmodified key without quotes, backslashes, control characters or whitespace.",
        ));
    }
    Ok(())
}

/// Plain HTTP reaches only test fixtures: a build with the `stub` feature, which only
/// tests turn on, allows it on loopback. A normal build sends the key only over HTTPS.
const LOOPBACK_HTTP: bool = cfg!(feature = "stub");

/// The base must use HTTPS; see [`LOOPBACK_HTTP`] for the test-only exception. Reject URL
/// credentials, query/fragment and ambiguous authority syntax before invoking curl.
/// `Ok(true)` means the host is loopback.
pub(crate) fn validate_base(base: &str) -> Result<bool, ProviderError> {
    let invalid = || {
        transport(
            "Invalid ADLC_AI_GATEWAY_URL.",
            "Set ADLC_AI_GATEWAY_URL to an HTTPS base URL without credentials, query or fragment.",
        )
    };
    if base
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '?' | '#'))
    {
        return Err(invalid());
    }
    let (scheme, rest) = base.split_once("://").ok_or_else(invalid)?;
    let authority = rest.split('/').next().ok_or_else(invalid)?;
    if authority.is_empty() || authority.contains('@') {
        return Err(invalid());
    }
    let (host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
        let (host, suffix) = ipv6.split_once(']').ok_or_else(invalid)?;
        host.parse::<std::net::Ipv6Addr>().map_err(|_| invalid())?;
        (
            host,
            if suffix.is_empty() {
                None
            } else {
                Some(suffix.strip_prefix(':').ok_or_else(invalid)?)
            },
        )
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(invalid());
        }
        (host, port)
    };
    if let Some(port) = port {
        port.parse::<u16>().map_err(|_| invalid())?;
    }
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if scheme != "https" && !(LOOPBACK_HTTP && scheme == "http" && loopback) {
        return Err(invalid());
    }
    Ok(loopback)
}

pub(crate) fn wall_limit(timeout: Duration) -> Duration {
    timeout.saturating_add(Duration::from_secs(5))
}

pub(crate) fn send_until(
    program: &OsStr,
    request: &CurlRequest,
    key: &ApiKey,
    deadline: Option<Instant>,
    scrub: &dyn Fn(&str) -> String,
) -> Result<(u16, String), ProviderError> {
    let started = Instant::now();
    let limit = wall_limit(request.timeout);
    let limit = deadline.map_or(limit, |deadline| {
        limit.min(deadline.saturating_duration_since(started))
    });
    if limit.is_zero() {
        return Err(timeout_failure(request.timeout, ""));
    }
    let mut child = request.command(program).spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            transport(
                "Cannot find curl.",
                "Install curl, or use the harness route.",
            )
        } else {
            transport(
                "Cannot start curl.",
                "Check that curl is executable, or use the harness route.",
            )
        }
    })?;
    let stderr = child.stderr.take().expect("piped stderr");
    // Drain stderr concurrently, retaining only a bounded prefix. Otherwise an
    // erroring child could block on a full stderr pipe while we read stdout.
    let (errors_tx, errors_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut saved = Vec::new();
        let mut truncated = false;
        let mut reader = BufReader::new(stderr);
        let mut chunk = [0; 4096];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let keep = n.min(STDERR_LIMIT - saved.len());
            saved.extend_from_slice(&chunk[..keep]);
            truncated |= keep != n;
        }
        // Do not expose a partial key if the retention boundary bisects it.
        let _ = errors_tx.send(if truncated { Vec::new() } else { saved });
    });
    let mut stdin = child.stdin.take().expect("piped stdin");
    let config = request.config.clone();
    let (input_tx, input_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = input_tx.send(stdin.write_all(config.as_bytes()));
    });
    let stdout = child.stdout.take().expect("piped stdout");
    let (response_tx, response_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = response_tx.send(read_response(BufReader::new(stdout)));
    });
    let mut response = None;
    let status = loop {
        if response.is_none() {
            response = response_rx.try_recv().ok();
        }
        if response
            .as_ref()
            .is_some_and(|r| r.as_ref().is_err_and(|failure| failure.limit))
        {
            let _ = child.kill();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if result.is_err() {
                    transport(
                        "Cannot wait for curl.",
                        "Check the curl installation before making another paid call.",
                    )
                } else {
                    timeout_failure(request.timeout, "")
                });
            }
        }
    };
    // Never join an I/O thread without a deadline: a wrapper can leave pipe
    // handles open in a descendant even after the curl child has exited.
    let remaining = || limit.saturating_sub(started.elapsed());
    let response = response
        .or_else(|| response_rx.recv_timeout(remaining()).ok())
        .ok_or_else(|| timeout_failure(request.timeout, ""))?;
    let stderr = errors_rx
        .recv_timeout(remaining())
        .map_err(|_| timeout_failure(request.timeout, ""))?;
    let stderr = String::from_utf8_lossy(&stderr);
    if let Err(ReadFailure {
        limit: true,
        status,
    }) = &response
    {
        return Err(read_failure(*status));
    }
    if !status.success() {
        let http_status = match &response {
            Ok((status, _)) => Some(*status),
            Err(failure) => failure.status,
        };
        // Receiving 2xx headers can mean a paid call even when curl later
        // reports a truncated body, timeout or connection reset.
        if http_status.is_some_and(|status| (200..300).contains(&status)) {
            return Err(read_failure(http_status));
        }
        if status.code() == Some(28) {
            return Err(timeout_failure(request.timeout, &scrub(&stderr)));
        }
        return Err(curl_failure(status.code(), &scrub(&stderr), key));
    }
    let input = input_rx
        .recv_timeout(remaining())
        .map_err(|_| timeout_failure(request.timeout, ""))?;
    if input.is_err() {
        return Err(transport(
            "Cannot write the request to curl stdin.",
            "Check the curl installation, or use the harness route.",
        ));
    }
    response.map_err(|failure| read_failure(failure.status))
}

fn timeout_failure(timeout: Duration, scrubbed_stderr: &str) -> ProviderError {
    ProviderError::Timeout {
        call_limit: timeout,
        message: with_stderr(
            &format!(
                "The AI Gateway request timed out (call limit {} s; connect limit 10 s).",
                timeout.as_secs_f64()
            ),
            scrubbed_stderr,
        ),
        next: "Check ADLC_AI_GATEWAY_URL and the network. Retry once, then shorten the packet or use the harness route.",
    }
}

#[derive(Debug)]
struct ReadFailure {
    status: Option<u16>,
    limit: bool,
}

fn read_response(mut reader: impl BufRead) -> Result<(u16, String), ReadFailure> {
    let mut status = None;
    let mut budget = HEADER_LIMIT;
    loop {
        let mut first = true;
        loop {
            let mut line = Vec::new();
            let n = reader
                .by_ref()
                .take(budget as u64 + 1)
                .read_until(b'\n', &mut line)
                .map_err(|_| ReadFailure {
                    status,
                    limit: false,
                })?;
            if n > budget {
                return Err(ReadFailure {
                    status,
                    limit: true,
                });
            }
            budget -= n;
            if n == 0 {
                return Err(ReadFailure {
                    status,
                    limit: false,
                });
            }
            if first {
                let text = String::from_utf8_lossy(&line);
                let mut fields = text.split_whitespace();
                if !fields.next().is_some_and(|s| s.starts_with("HTTP/")) {
                    return Err(drain_invalid_head(&mut reader, status));
                }
                status = fields.next().and_then(|s| s.parse().ok());
                if !status.is_some_and(|s| (100..600).contains(&s)) {
                    return Err(drain_invalid_head(&mut reader, None));
                }
                first = false;
            } else if line == b"\r\n" || line == b"\n" {
                break;
            }
        }
        if status.is_some_and(|s| s >= 200) {
            break;
        }
    }
    let mut body = Vec::new();
    reader
        .take(BODY_LIMIT as u64 + 5)
        .read_to_end(&mut body)
        .map_err(|_| ReadFailure {
            status,
            limit: false,
        })?;
    // Four bytes are reserved for curl's final newline and three-digit status.
    if body.len() > BODY_LIMIT + 4 {
        return Err(ReadFailure {
            status,
            limit: true,
        });
    }
    let text = String::from_utf8(body).map_err(|_| ReadFailure {
        status,
        limit: false,
    })?;
    let (body, code) = text.rsplit_once('\n').ok_or(ReadFailure {
        status,
        limit: false,
    })?;
    if code.len() != 3 || code.parse::<u16>().ok() != status {
        return Err(ReadFailure {
            status,
            limit: false,
        });
    }
    Ok((status.expect("validated status"), body.into()))
}

fn drain_invalid_head(reader: &mut impl BufRead, status: Option<u16>) -> ReadFailure {
    // curl writes a status trailer even on connection failure. Drain it to EOF
    // rather than killing curl before it can return its useful exit code.
    let count = io::copy(&mut reader.take(BODY_LIMIT as u64 + 5), &mut io::sink());
    ReadFailure {
        status,
        limit: count.is_ok_and(|n| n >= BODY_LIMIT as u64 + 5),
    }
}

fn read_failure(status: Option<u16>) -> ProviderError {
    if status.is_some_and(|s| (200..300).contains(&s)) {
        ProviderError::BadReply {
            message: "Cannot read the AI Gateway reply (limit 2 MiB).".into(),
            usage: None,
            next: "Check the connection and keep replies within the 2 MiB read limit. Recover billing information before another paid call.",
        }
    } else {
        transport(
            "Cannot read the AI Gateway reply (limit 2 MiB).",
            "Check the gateway connection and keep replies within the 2 MiB read limit.",
        )
    }
}

fn curl_failure(code: Option<i32>, stderr: &str, key: &ApiKey) -> ProviderError {
    let (message, next) = match code {
        Some(6 | 7) => (
            "Cannot reach the AI Gateway.",
            "Check ADLC_AI_GATEWAY_URL and the network, or use the harness route.",
        ),
        _ => (
            "curl could not complete the AI Gateway request.",
            "Check curl, ADLC_AI_GATEWAY_URL and the network before making another paid call.",
        ),
    };
    ProviderError::Transport {
        message: with_stderr(message, &key.scrub(stderr)),
        next,
    }
}

fn with_stderr(message: &str, scrubbed_stderr: &str) -> String {
    match scrubbed_stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
    {
        Some(line) => format!("{message} {line}"),
        None => message.into(),
    }
}

fn transport(message: &str, next: &'static str) -> ProviderError {
    ProviderError::Transport {
        message: message.into(),
        next,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curl_flag_has_a_minimum_version() {
        let key = ApiKey::new(["synthetic", "key"].join("-")).unwrap();
        let request =
            build_curl_request(&key, "http://127.0.0.1/v1", &serde_json::json!({})).unwrap();
        for flag in request
            .argv()
            .iter()
            .filter(|arg| arg.starts_with('-') && arg.as_str() != "-")
        {
            let version = CURL_FLAG_VERSIONS
                .iter()
                .find(|(name, _)| name == flag)
                .unwrap_or_else(|| panic!("missing minimum for {flag}"));
            assert!(version.1 <= MIN_CURL_VERSION);
        }
        assert_eq!(
            CURL_FLAG_VERSIONS.iter().map(|(_, version)| *version).max(),
            Some(MIN_CURL_VERSION)
        );
        assert_eq!(MIN_CURL_VERSION, (7, 54, 0));
    }

    #[test]
    fn curl_version_line_parses() {
        assert_eq!(
            parse_curl_version("curl 8.7.1 (test) libcurl/8.7.1\nFeatures: test"),
            Some((8, 7, 1))
        );
        assert_eq!(parse_curl_version("curl 7.54.0 test"), Some((7, 54, 0)));
        for (text, patch) in [
            ("curl 8.12.0-DEV (x86_64) libcurl/8.12.0-DEV", 0),
            ("curl 8.12.1-rc1 (test)", 1),
            ("curl 8.12.2+vendor (test)", 2),
            ("curl 8-dev.12-dev.3-dev (test)", 3),
        ] {
            assert_eq!(parse_curl_version(text), Some((8, 12, patch)), "{text}");
        }
        for text in [
            "",
            "not curl 8.7.1",
            "curl 8.7",
            "curl x.7.1",
            "curl 8..1",
            "curl 8.12.-DEV",
            "curl 8.12.0.1",
            "\ncurl 8.7.1",
        ] {
            assert_eq!(parse_curl_version(text), None, "{text}");
        }
    }

    #[test]
    fn curl_error_keeps_only_first_nonempty_trimmed_stderr_line() {
        let raw = format!("{}-{}", ["synthetic", "key"].join("-"), std::process::id());
        let key = ApiKey::new(raw.clone()).unwrap();
        let error = curl_failure(
            Some(26),
            &format!("\n \t\n  curl: failure {raw}  \r\ntry 'curl --help' for more information\n"),
            &key,
        );
        let ProviderError::Transport { message, .. } = &error else {
            panic!("expected transport error");
        };
        assert_eq!(
            message,
            "curl could not complete the AI Gateway request. curl: failure <redacted>"
        );
        assert!(!format!("{error:?} {error}").contains(&raw));
    }

    #[test]
    fn curl_exit_codes_name_the_fix_and_scrub_stderr() {
        let raw = format!("{}-{}", ["synthetic", "key"].join("-"), std::process::id());
        let key = ApiKey::new(raw.clone()).unwrap();
        for (code, message) in [(6, "Cannot reach"), (7, "Cannot reach")] {
            let stderr = format!("peer echoed {raw}");
            let error = curl_failure(Some(code), &stderr, &key);
            assert!(matches!(error, ProviderError::Transport { .. }));
            assert!(error.to_string().contains(message));
            assert!(error.next_action().contains("ADLC_AI_GATEWAY_URL"));
            assert!(!format!("{error:?} {error}").contains(&raw));
        }
    }

    #[test]
    fn generic_curl_failure_only_special_cases_connection_errors() {
        let raw = ["synthetic", "key"].join("-");
        let key = ApiKey::new(raw.clone()).unwrap();
        for code in [None, Some(26), Some(28)] {
            let error = curl_failure(code, &format!("peer echoed {raw}"), &key);
            let ProviderError::Transport { message, next } = &error else {
                panic!("expected transport error");
            };
            assert_eq!(
                message,
                "curl could not complete the AI Gateway request. peer echoed <redacted>"
            );
            assert!(next.contains("Check curl, ADLC_AI_GATEWAY_URL and the network"));
            assert!(!format!("{error:?} {error}").contains(&raw));
        }
    }

    #[test]
    fn response_reader_skips_interim_headers_and_preserves_body_newlines() {
        let response = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 200\r\nx-test: value\r\n\r\nfirst\nsecond\n200\n200";
        assert_eq!(
            read_response(&response[..]).unwrap(),
            (200, "first\nsecond\n200".into())
        );
    }

    #[test]
    fn response_reader_accepts_exact_limit_and_bounds_oversized_body() {
        let head = "HTTP/1.1 200 OK\r\n\r\n";
        let exact = format!("{head}{}\n200", "x".repeat(BODY_LIMIT));
        assert_eq!(read_response(exact.as_bytes()).unwrap().1.len(), BODY_LIMIT);
        let oversized = format!("{head}{}", "x".repeat(BODY_LIMIT + 100));
        let mut input = io::Cursor::new(oversized.as_bytes());
        let error = read_response(&mut input).unwrap_err();
        assert!(error.limit);
        assert_eq!(error.status, Some(200));
        assert_eq!(input.position() as usize, head.len() + BODY_LIMIT + 5);
    }
}

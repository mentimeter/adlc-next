//! System curl owns TLS so static musl builds need no C crypto toolchain.

use crate::{ApiKey, ProviderError};
use serde_json::Value;
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::IpAddr;
use std::process::{Command, Stdio};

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
    validate_key(key)?;
    let loopback = validate_base(base)?;
    let mut argv: Vec<String> = [
        // Ignore .curlrc: it could enable redirects, tracing, or insecure TLS.
        "--disable",
        "--silent",
        "--show-error",
        "--max-time",
        "60",
        "--connect-timeout",
        "10",
        "--proto",
        if loopback { "=http,https" } else { "=https" },
        "--globoff",
        // Read the status before the body too, so killing an oversized 2xx still
        // leaves enough information to account for the paid call.
        "--include",
        "--suppress-connect-headers",
        "-H",
        "Content-Type: application/json",
        "-X",
        "POST",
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
    argv.push(format!("{}/chat/completions", base.trim_end_matches('/')));
    if loopback {
        argv.extend(["--noproxy".into(), "*".into()]);
    }
    let config = format!(
        "header = \"Authorization: {}\"\ndata-binary = \"{}\"\n",
        quote(&key.bearer()),
        quote(&body.to_string())
    );
    if config.len() > CONFIG_LIMIT {
        return Err(transport(
            "The escaped curl config exceeds the 8 MiB safety limit.",
            "Shorten the packet before calling the provider again.",
        ));
    }
    Ok(CurlRequest { argv, config })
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

/// Only explicit IP literals or localhost can opt out of HTTPS. Reject URL
/// credentials, query/fragment and ambiguous authority syntax before invoking curl.
pub(crate) fn validate_base(base: &str) -> Result<bool, ProviderError> {
    let invalid = || {
        transport(
            "Invalid ADLC_AI_GATEWAY_URL.",
            "Set ADLC_AI_GATEWAY_URL to an HTTPS base URL without credentials, query or fragment; plain HTTP is allowed only on loopback.",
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
    if scheme != "https" && !(scheme == "http" && loopback) {
        return Err(invalid());
    }
    Ok(loopback)
}

pub(crate) fn send(
    program: &OsStr,
    request: &CurlRequest,
    key: &ApiKey,
) -> Result<(u16, String), ProviderError> {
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
    let errors = std::thread::spawn(move || {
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
        if truncated { Vec::new() } else { saved }
    });
    let input = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(request.config.as_bytes());
    let stdout = child.stdout.take().expect("piped stdout");
    let response = read_response(BufReader::new(stdout));
    if response.as_ref().is_err_and(|failure| failure.limit) {
        let _ = child.kill();
    }
    let status = child.wait();
    let stderr = String::from_utf8_lossy(&errors.join().unwrap_or_default()).into_owned();
    if let Err(ReadFailure {
        limit: true,
        status,
    }) = &response
    {
        return Err(read_failure(*status));
    }
    let status = status.map_err(|_| {
        transport(
            "Cannot wait for curl.",
            "Check the curl installation before making another paid call.",
        )
    })?;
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
        return Err(curl_failure(status.code(), &stderr, key));
    }
    if input.is_err() {
        return Err(transport(
            "Cannot write the request to curl stdin.",
            "Check the curl installation, or use the harness route.",
        ));
    }
    response.map_err(|failure| read_failure(failure.status))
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
    let stderr = key.scrub(stderr);
    let stderr = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let (message, next) = match code {
        Some(28) => (
            "The AI Gateway request timed out.",
            "Check ADLC_AI_GATEWAY_URL and the network before making another paid call.",
        ),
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
        message: if stderr.is_empty() {
            message.into()
        } else {
            format!("{message} {stderr}")
        },
        next,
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
        for text in [
            "",
            "not curl 8.7.1",
            "curl 8.7",
            "curl x.7.1",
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
        for (code, message) in [(28, "timed out"), (6, "Cannot reach"), (7, "Cannot reach")] {
            let error = curl_failure(Some(code), &format!("peer echoed {raw}"), &key);
            assert!(matches!(error, ProviderError::Transport { .. }));
            assert!(error.to_string().contains(message));
            assert!(error.next_action().contains("ADLC_AI_GATEWAY_URL"));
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

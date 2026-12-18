//! `curl` and `wget` calls that can change GitHub (contract section 8, "GitHub before
//! plan approval").
//!
//! A call can change GitHub when it sends a method other than `GET` or `HEAD`, or a body,
//! to a GitHub API URL or to a URL that the guard cannot read.

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Client {
    Curl,
    Wget,
}

/// `curl` options that take a value. The value is never a target, except for `--url`.
const CURL_VALUED: &[&str] = &[
    "-A", "-b", "-c", "-C", "-d", "-D", "-e", "-E", "-F", "-H", "-K", "-m", "-o", "-P", "-Q", "-r",
    "-t", "-T", "-u", "-U", "-w", "-x", "-X", "-y", "-Y", "-z",
];

/// The long `curl` options that take a value, without the leading `--`.
const CURL_LONG_VALUED: &[&str] = &[
    "abstract-unix-socket",
    "alt-svc",
    "aws-sigv4",
    "cacert",
    "capath",
    "cert",
    "cert-type",
    "ciphers",
    "config",
    "connect-timeout",
    "connect-to",
    "continue-at",
    "cookie",
    "cookie-jar",
    "create-file-mode",
    "crlfile",
    "curves",
    "data",
    "data-ascii",
    "data-binary",
    "data-raw",
    "data-urlencode",
    "delegation",
    "dns-interface",
    "dns-ipv4-addr",
    "dns-ipv6-addr",
    "dns-servers",
    "doh-url",
    "dump-header",
    "egd-file",
    "engine",
    "etag-compare",
    "etag-save",
    "expect100-timeout",
    "form",
    "form-string",
    "ftp-account",
    "ftp-alternative-to-user",
    "ftp-method",
    "ftp-port",
    "ftp-ssl-ccc-mode",
    "happy-eyeballs-timeout-ms",
    "haproxy-clientip",
    "header",
    "hostpubmd5",
    "hostpubsha256",
    "hsts",
    "interface",
    "ipfs-gateway",
    "json",
    "keepalive-time",
    "key",
    "key-type",
    "krb",
    "libcurl",
    "limit-rate",
    "local-port",
    "login-options",
    "mail-auth",
    "mail-from",
    "mail-rcpt",
    "max-filesize",
    "max-redirs",
    "max-time",
    "netrc-file",
    "noproxy",
    "oauth2-bearer",
    "output",
    "output-dir",
    "parallel-max",
    "pass",
    "pinnedpubkey",
    "proto",
    "proto-default",
    "proto-redir",
    "proxy",
    "proxy-cacert",
    "proxy-capath",
    "proxy-cert",
    "proxy-cert-type",
    "proxy-ciphers",
    "proxy-crlfile",
    "proxy-header",
    "proxy-key",
    "proxy-key-type",
    "proxy-pass",
    "proxy-pinnedpubkey",
    "proxy-service-name",
    "proxy-tls13-ciphers",
    "proxy-tlsauthtype",
    "proxy-tlspassword",
    "proxy-tlsuser",
    "proxy-user",
    "proxy1",
    "pubkey",
    "quote",
    "random-file",
    "range",
    "rate",
    "referer",
    "request",
    "request-target",
    "resolve",
    "retry",
    "retry-delay",
    "retry-max-time",
    "sasl-authzid",
    "service-name",
    "socks4",
    "socks4a",
    "socks5",
    "socks5-gssapi-service",
    "socks5-hostname",
    "speed-limit",
    "speed-time",
    "stderr",
    "telnet-option",
    "tftp-blksize",
    "time-cond",
    "tls-max",
    "tls13-ciphers",
    "tlsauthtype",
    "tlspassword",
    "tlsuser",
    "trace",
    "trace-ascii",
    "trace-config",
    "unix-socket",
    "upload-file",
    "url",
    "url-query",
    "user",
    "user-agent",
    "variable",
    "write-out",
];

/// `wget` options that take a value. `-n` takes the letters after it, as in `-nv`.
const WGET_VALUED: &[&str] = &[
    "-a", "-A", "-B", "-D", "-e", "-i", "-I", "-l", "-n", "-o", "-O", "-P", "-Q", "-R", "-t", "-T",
    "-U", "-w", "-X",
];

/// The long `wget` options that take a value, without the leading `--`.
const WGET_LONG_VALUED: &[&str] = &[
    "accept",
    "accept-regex",
    "append-output",
    "backups",
    "base",
    "bind-address",
    "body-data",
    "body-file",
    "ca-certificate",
    "ca-directory",
    "certificate",
    "certificate-type",
    "compression",
    "config",
    "connect-timeout",
    "crl-file",
    "cut-dirs",
    "default-page",
    "directory-prefix",
    "dns-timeout",
    "domains",
    "egd-file",
    "exclude-directories",
    "exclude-domains",
    "execute",
    "ftp-password",
    "ftp-user",
    "header",
    "hsts-file",
    "http-password",
    "http-user",
    "include-directories",
    "input-file",
    "level",
    "limit-rate",
    "load-cookies",
    "local-encoding",
    "max-redirect",
    "method",
    "output-document",
    "output-file",
    "password",
    "pinnedpubkey",
    "post-data",
    "post-file",
    "prefer-family",
    "private-key",
    "private-key-type",
    "progress",
    "proxy-password",
    "proxy-user",
    "quota",
    "random-file",
    "read-timeout",
    "referer",
    "regex-type",
    "reject",
    "reject-regex",
    "rejected-log",
    "remote-encoding",
    "report-speed",
    "restrict-file-names",
    "retry-on-http-error",
    "save-cookies",
    "secure-protocol",
    "timeout",
    "tries",
    "use-askpass",
    "user",
    "user-agent",
    "wait",
    "waitretry",
];

/// What one `curl` or `wget` call does, as far as the guard reads it.
#[derive(Default)]
struct Call {
    /// What makes the call a write, if anything.
    write: Option<String>,
    /// curl `-G`: the `-d` data goes into the query of a GET.
    get: bool,
    /// curl `-d` data, which is a body without `-G`.
    query_data: bool,
    /// A target that may be GitHub: a GitHub API URL, or a URL that the guard cannot read.
    github: Option<&'static str>,
}

/// The first `curl` or `wget` call in `command` that can change GitHub, as `` `curl` with
/// the method `POST` `` or similar. A line that the reader cannot read gives `None`; the
/// rule for unknown lines judges it.
pub(crate) fn github_http_write(command: &str) -> Option<String> {
    let commands = tokenise(command).and_then(split_commands).ok()?;
    commands.iter().find_map(|cmd| {
        let [program, args @ ..] = skip_assignments(&cmd.words) else {
            return None;
        };
        let (client, name) = http_client(program)?;
        let call = read_call(client, args);
        let write = call
            .write
            .or_else(|| (call.query_data && !call.get).then(|| "a body".to_string()))?;
        call.github
            .map(|target| format!("`{name}` with {write} to {target}"))
    })
}

/// The client that the program word runs: its file name, in any folder and in any case,
/// with or without `.exe`.
fn http_client(word: &Word) -> Option<(Client, &'static str)> {
    if word.dollar {
        return None;
    }
    let name = word.text.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "curl" => Some((Client::Curl, "curl")),
        "wget" | "wget2" => Some((Client::Wget, "wget")),
        _ => None,
    }
}

fn read_call(client: Client, args: &[Word]) -> Call {
    let mut call = Call::default();
    let mut words = args.iter();
    let mut options_end = false;
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if options_end || text == "-" || !text.starts_with('-') {
            call.target(text, word.dollar);
            continue;
        }
        if text == "--" {
            options_end = true;
            continue;
        }
        if let Some(long) = text.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            if name.contains('$') {
                call.unknown_option();
                continue;
            }
            // curl `--expand-NAME` reads `{{variables}}` in the value of `--NAME`.
            let (name, expand) = match name.strip_prefix("expand-") {
                Some(base) if client == Client::Curl => (base, true),
                _ => (name, false),
            };
            let valued = match client {
                Client::Curl => CURL_LONG_VALUED.contains(&name),
                Client::Wget => WGET_LONG_VALUED.contains(&name),
            };
            let option = format!("--{name}");
            if !valued {
                call.flag(client, &option);
                continue;
            }
            let (value, unread) = match inline {
                Some(value) => (value, word.dollar),
                None => match words.next() {
                    Some(next) => (next.text.as_str(), next.dollar),
                    None => break,
                },
            };
            call.option(
                client,
                &option,
                value,
                unread || (expand && value.contains("{{")),
            );
            continue;
        }
        let valued = match client {
            Client::Curl => CURL_VALUED,
            Client::Wget => WGET_VALUED,
        };
        for (at, letter) in text.char_indices().skip(1) {
            if letter == '$' {
                call.unknown_option();
                break;
            }
            let option = format!("-{letter}");
            if !valued.contains(&option.as_str()) {
                call.flag(client, &option);
                continue;
            }
            let rest = &text[at + letter.len_utf8()..];
            let (value, unread) = if rest.is_empty() {
                match words.next() {
                    Some(next) => (next.text.as_str(), next.dollar),
                    None => break,
                }
            } else {
                (rest, word.dollar)
            };
            call.option(client, &option, value, unread);
            break;
        }
    }
    call
}

impl Call {
    fn target(&mut self, text: &str, unread: bool) {
        if unread {
            self.unread_target();
        } else if github_api_url(text) {
            self.github = Some("a GitHub API URL");
        }
    }

    fn unread_target(&mut self) {
        self.github
            .get_or_insert("a URL that the guard cannot read");
    }

    /// An option whose name the shell builds can be any option.
    fn unknown_option(&mut self) {
        self.write = Some("an option that the shell expands".into());
        self.unread_target();
    }

    fn flag(&mut self, client: Client, option: &str) {
        if client == Client::Curl && matches!(option, "-G" | "--get") {
            self.get = true;
        }
    }

    fn option(&mut self, client: Client, option: &str, value: &str, unread: bool) {
        match (client, option) {
            (Client::Curl, "-X" | "--request") | (Client::Wget, "--method") => {
                if unread {
                    self.write = Some("a method that the shell expands".into());
                } else if !value.eq_ignore_ascii_case("GET") && !value.eq_ignore_ascii_case("HEAD")
                {
                    self.write = Some(format!("the method `{}`", value.to_ascii_uppercase()));
                }
            }
            (
                Client::Curl,
                "-d" | "--data" | "--data-ascii" | "--data-binary" | "--data-raw"
                | "--data-urlencode",
            ) => self.query_data = true,
            (
                Client::Curl,
                "-F" | "--form" | "--form-string" | "--json" | "-T" | "--upload-file",
            )
            | (Client::Wget, "--post-data" | "--post-file" | "--body-data" | "--body-file") => {
                self.write = Some("a body".into())
            }
            (Client::Curl, "--url") => self.target(value, unread),
            // A config file or a wget setting can set the method, the body and the URL.
            (Client::Curl, "-K" | "--config") | (Client::Wget, "-e" | "--execute" | "--config") => {
                self.write = Some("settings that the guard cannot read".into());
                self.unread_target();
            }
            // The URLs come from a file.
            (Client::Wget, "-i" | "--input-file") => self.unread_target(),
            _ => {}
        }
    }
}

/// Whether `url` names a GitHub API: the host `api.github.com` or `uploads.github.com`, an
/// `api.` host under `ghe.com`, or a path that starts with `/api/v3`, `/api/graphql` or
/// `/api/uploads`, as on a GitHub Enterprise Server host. The scheme may be missing, as
/// curl allows.
fn github_api_url(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if matches!(host.as_str(), "api.github.com" | "uploads.github.com")
        || (host.starts_with("api.") && host.ends_with(".ghe.com"))
    {
        return true;
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    parts
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("api"))
        && parts.next().is_some_and(|part| {
            ["v3", "graphql", "uploads"]
                .iter()
                .any(|name| part.eq_ignore_ascii_case(name))
        })
}

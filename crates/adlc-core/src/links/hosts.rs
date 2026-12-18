//! Links to unknown hosts in text from outside the repository (contract 7.2, linked material).
//!
//! An issue body written by someone outside the repository can link a page that holds
//! instructions, or an address that the planner must not open. The core lists such a link for
//! the planner only when its host is known, or after the owner chose to read it.
use crate::answer_choice::Chosen;
use crate::refusal::Refusal;
use crate::state::{Answer, Question};
use std::path::Path;

/// The prefix of the core question about links to unknown hosts.
pub(crate) const PREFIX: &str = "host-";

/// The hosts whose links the planner reads without an owner question, from
/// `data/known-link-hosts.json`. `subdomains` also takes each subdomain of the host. The vendors
/// or standards bodies write the pages on these hosts. Hosts where anyone can publish, such as
/// package registries and question sites, are not there.
const KNOWN_HOSTS_FILE: &str = include_str!("../../data/known-link-hosts.json");

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KnownHosts {
    known_hosts: Vec<KnownHost>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownHost {
    host: String,
    subdomains: bool,
}

/// The parsed known hosts. The file ships in the binary, so a parse failure is a build bug.
fn known_hosts() -> &'static [KnownHost] {
    static HOSTS: std::sync::OnceLock<Vec<KnownHost>> = std::sync::OnceLock::new();
    HOSTS.get_or_init(|| {
        serde_json::from_str::<KnownHosts>(KNOWN_HOSTS_FILE)
            .expect("data/known-link-hosts.json is valid")
            .known_hosts
    })
}

/// The host of an `http` or `https` link, in lower case, without the user part and the port.
/// `None` when the host is not a plain DNS name, such as an IP v6 literal, a percent-encoded
/// name or a name with characters outside ASCII letters, digits, `-` and `.`.
pub(crate) fn host(link: &str) -> Option<String> {
    let (_, rest) = link.split_once("://")?;
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    // The host follows the last `@`: in `https://github.com@evil.example/` it is `evil.example`.
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = authority
        .split_once(':')
        .map_or(authority, |(host, _)| host)
        .to_ascii_lowercase();
    let plain = !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    plain.then_some(host)
}

/// True when the planner may read `link` without asking the owner: a `linear:<KEY>` line, or
/// a link whose host is in [`known_hosts`] or in `allowed`. A host in `allowed` matches
/// exactly; it takes no subdomain.
pub(crate) fn known(link: &str, allowed: &[String]) -> bool {
    if link.starts_with("linear:") {
        return true;
    }
    let Some(host) = host(link) else {
        return false;
    };
    known_hosts().iter().any(|known| {
        host == known.host
            || known.subdomains
                && host
                    .strip_suffix(known.host.as_str())
                    .is_some_and(|sub| sub.ends_with('.'))
    }) || allowed.contains(&host)
}

/// The hosts that the settings add to [`known_hosts`]: `links.allowedHosts` in
/// `.adlc/config.json` at the run base, then the owner's personal `links.allowedHosts`. The
/// run base is recorded before the core lists links, so a branch or an edit in the working tree
/// cannot add a host. A run folder without a base adds no repository hosts.
pub(crate) fn allowed(top: &Path, run_dir: &Path) -> Result<Vec<String>, Refusal> {
    let invalid = |message: String| {
        Refusal::new(
            "config-invalid",
            message,
            "Fix links.allowedHosts in .adlc/config.json on the base branch, then try again.",
        )
    };
    let text = match adlc_packs::changes::base(run_dir) {
        Err(_) => None,
        Ok(base) => {
            adlc_packs::team_rules::base_text(top, &base, ".adlc/config.json").map_err(|e| {
                invalid(format!(
                    "Cannot read .adlc/config.json at the run base: {e}."
                ))
            })?
        }
    };
    let mut hosts = match text {
        None => Vec::new(),
        Some(text) => {
            let config: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| invalid(format!("Invalid .adlc/config.json at the run base: {e}.")))?;
            adlc_paths::config::links_allowed_hosts(&config).map_err(|e| invalid(e.message))?
        }
    };
    let personal = crate::settings::personal_allowed_hosts().map_err(|e| {
        Refusal::new(
            "settings-invalid",
            format!("{e}."),
            "Fix links.allowedHosts in your personal settings file, then try again.",
        )
    })?;
    hosts.extend(personal);
    Ok(hosts)
}

/// The one question about every link that waits. Its id comes from the links.
pub(crate) fn question(links: &[String]) -> Question {
    let id = format!("{PREFIX}{}", &super::digest(&links.join("\n"))[..8]);
    let mut hosts: Vec<String> = Vec::new();
    for host in links.iter().filter_map(|link| host(link)) {
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    let list: String = links.iter().map(|link| format!("- {link}\n")).collect();
    let mut options = vec!["read".to_string()];
    if links.len() > 1 {
        options.extend(links.iter().cloned());
    }
    options.extend(hosts.iter().map(|host| format!("always allow {host}")));
    options.extend(["skip".to_string(), "stop".to_string()]);
    let pick = if links.len() > 1 {
        " Or pick the links to read; the planner skips the others."
    } else {
        ""
    };
    Question {
        id,
        text: format!(
            "The issue was written by someone outside the repository. It links to hosts that the core does not know, and a page there can hold instructions or point the planner at an address it must not open. The planner opens none of these links before you answer:\n{list}Reply read to let the planner read them all.{pick} Reply always allow and a host to read its links and add the host to your personal settings, so later runs do not ask. Reply skip to plan without them. Or reply stop to end the run."
        ),
        multiple: links.len() > 1,
        options,
        recommended: None,
        reason: None,
        ..Default::default()
    }
}

/// True for the core question about links to unknown hosts.
pub(crate) fn is_question(id: &str) -> bool {
    id.strip_prefix(PREFIX)
        .is_some_and(|rest| rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The links that the question names, in its order.
fn asked_links(question: &Question) -> Vec<&str> {
    question
        .text
        .lines()
        .filter_map(|line| line.strip_prefix("- "))
        .collect()
}

/// Turns the owner's picks into the recorded answer: `stop`, or one line for each link,
/// `read <link>` or `skip <link>`, then `allow <host>` for each host to always allow. The
/// owner's own words stay as the reply.
pub(crate) fn resolve(question: &Question, text: &str) -> Result<Chosen, Refusal> {
    let options = &question.options;
    let not_an_answer = |message: String| {
        Refusal::new(
            "not-an-answer",
            message,
            format!(
                "Ask the owner again: {}. Only stop or skip stands alone. The question stays open.",
                options.join(", ")
            ),
        )
    };
    let picked: Vec<&str> = crate::answer_choice::picks(options, text.trim())
        .filter(|picked| question.multiple || picked.len() == 1)
        .ok_or_else(|| {
            not_an_answer(format!(
                "`{}` does not pick the options of {}.",
                text.trim(),
                question.id
            ))
        })?
        .into_iter()
        .map(|i| options[i].as_str())
        .collect();
    let alone = |word: &str| picked.contains(&word) && picked.len() > 1;
    if alone("stop") || alone("skip") {
        return Err(not_an_answer(format!(
            "`{}` mixes stop or skip with other options.",
            text.trim()
        )));
    }
    let reply = Some(text.to_string());
    if picked == ["stop"] {
        return Ok(Chosen {
            text: "stop".into(),
            reply,
        });
    }
    let allow: Vec<&str> = picked
        .iter()
        .filter_map(|option| option.strip_prefix("always allow "))
        .collect();
    let mut lines = Vec::new();
    for link in asked_links(question) {
        let read = picked.contains(&"read")
            || picked.contains(&link)
            || host(link).is_some_and(|host| allow.contains(&host.as_str()));
        lines.push(format!("{} {link}", if read { "read" } else { "skip" }));
    }
    lines.extend(allow.iter().map(|host| format!("allow {host}")));
    Ok(Chosen {
        text: lines.join("\n"),
        reply,
    })
}

/// The owner's choice for each link in the answers to host questions: `true` to read it.
pub(crate) fn choices(answers: &[Answer]) -> Vec<(String, bool)> {
    answers
        .iter()
        .filter(|answer| is_question(&answer.question))
        .flat_map(|answer| answer.text.lines())
        .filter_map(|line| {
            line.strip_prefix("read ")
                .map(|link| (link.to_string(), true))
                .or_else(|| {
                    line.strip_prefix("skip ")
                        .map(|link| (link.to_string(), false))
                })
        })
        .collect()
}

/// The hosts that a recorded answer chose to always allow.
pub(crate) fn always_allowed(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("allow "))
        .map(String::from)
        .collect()
}

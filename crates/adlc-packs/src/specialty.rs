//! Specialties: the `specialty` block of an external pack (contract §11.2, "Specialties").
//!
//! A specialty names a kind of work, such as UI work from a design file, that a specialist
//! planner on its own model reads first. Rules match the request text. The judge decides a
//! specialty that no rule matched. A specialty only adds a brief for the main planner. It never
//! removes a step, a check or a reviewer.
use serde_json::{Map, Value};

/// The most entries in `hosts` or `words`.
pub const MAX_TRIGGERS: usize = 16;
/// The longest host or word.
pub const MAX_TRIGGER_CHARS: usize = 64;
/// The longest description.
pub const MAX_DESCRIPTION_CHARS: usize = 300;
/// The name of a specialist planner's brief in the run folder.
pub fn brief_file(id: &str) -> String {
    format!("brief-{id}.md")
}
/// The model role of the specialist planner of `id`.
pub fn role(id: &str) -> String {
    format!("planner.{id}")
}

/// The id of the built-in, opt-in `design` pack: a specialty for UI work from a design.
pub const DESIGN_ID: &str = "design";
const DESIGN_PACK: &[u8] = include_bytes!("../specialties/design/pack.json");
const DESIGN_GUIDE: &[u8] = include_bytes!("../specialties/design/guide.md");
/// The `path` that a built-in specialty pack shows in place of a repository folder.
pub const BUILTIN_PATH: &str = "built-in";

/// The files of a built-in specialty pack, in the external pack format.
pub fn builtin_files(id: &str) -> Option<std::collections::BTreeMap<String, Vec<u8>>> {
    (id == DESIGN_ID).then(|| {
        std::collections::BTreeMap::from([
            ("pack.json".to_owned(), DESIGN_PACK.to_vec()),
            ("guide.md".to_owned(), DESIGN_GUIDE.to_vec()),
        ])
    })
}

/// A built-in specialty pack as an external pack, checked by the rules of external packs.
pub fn builtin(id: &str) -> Option<crate::external::External> {
    let files = builtin_files(id)?;
    let config = crate::external::ExternalRef {
        id: id.into(),
        path: format!("{BUILTIN_PATH}/{id}"),
        paths: vec!["**".into()],
        required: true,
    };
    let state = match crate::external::validate(&config, &files) {
        Ok(pack) => crate::external::Loaded::Active(pack),
        Err(reason) => crate::external::Loaded::Refused(reason),
    };
    Some(crate::external::External { config, state })
}

/// A pack's `specialty` block, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Specialty {
    /// One line for the judge: what work this specialty covers.
    pub description: String,
    /// URL hosts in the request that match, with their subdomains. Lowercase.
    pub hosts: Vec<String>,
    /// Words or phrases in the request that match, as whole words, in any letter case.
    pub words: Vec<String>,
    /// The guide of the specialist planner: the file in the pack folder and its text.
    pub guide: (String, String),
}

/// How a specialty matched a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleMatch {
    Host(String),
    Word(String),
}

impl RuleMatch {
    /// The reason that the run records.
    pub fn reason(&self) -> String {
        match self {
            Self::Host(host) => format!("rule: the request links {host}"),
            Self::Word(word) => format!("rule: the request names \"{word}\""),
        }
    }
}

fn host_valid(host: &str) -> bool {
    (1..=MAX_TRIGGER_CHARS).contains(&host.len())
        && host.split('.').count() >= 2
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn word_valid(word: &str) -> bool {
    (1..=MAX_TRIGGER_CHARS).contains(&word.chars().count())
        && word.trim() == word
        && !word.contains("  ")
        && word.chars().any(char::is_alphanumeric)
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-')
}

fn list(fields: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = fields.get(key) else {
        return Ok(Vec::new());
    };
    let entries = value
        .as_array()
        .filter(|list| list.len() <= MAX_TRIGGERS)
        .ok_or_else(|| {
            format!("specialty.{key} must be a list of at most {MAX_TRIGGERS} strings.")
        })?;
    let mut out: Vec<String> = Vec::new();
    for entry in entries {
        let text = entry
            .as_str()
            .ok_or_else(|| format!("specialty.{key} must be a list of strings."))?;
        let valid = if key == "hosts" {
            host_valid(text)
        } else {
            word_valid(text)
        };
        if !valid {
            return Err(if key == "hosts" {
                format!(
                    "specialty.hosts entry `{text}` must be a lowercase host name, such as example.com."
                )
            } else {
                format!(
                    "specialty.words entry `{text}` must be 1 to {MAX_TRIGGER_CHARS} letters, digits, spaces and -."
                )
            });
        }
        let key_text = text.to_lowercase();
        if out.iter().any(|done| done.to_lowercase() == key_text) {
            return Err(format!("specialty.{key} names `{text}` more than once."));
        }
        out.push(text.to_owned());
    }
    Ok(out)
}

/// Check a `specialty` block. `prose_file` reads a prose file of the pack folder by name, with
/// the checks of other prose files.
pub fn parse(
    value: &Value,
    prose_file: &dyn Fn(&str, &str) -> Result<String, String>,
) -> Result<Specialty, String> {
    let fields = value
        .as_object()
        .ok_or_else(|| "specialty must be an object.".to_string())?;
    if fields.contains_key("builder") {
        return Err(
            "specialty.builder is reserved, and this version cannot give a specialty its own builder."
                .into(),
        );
    }
    if let Some(key) = fields
        .keys()
        .find(|key| !["description", "hosts", "words", "guide"].contains(&key.as_str()))
    {
        return Err(format!("pack.json has unknown key `specialty.{key}`."));
    }
    let description = fields
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| {
            !text.is_empty()
                && text.chars().count() <= MAX_DESCRIPTION_CHARS
                && !text.chars().any(char::is_control)
        })
        .ok_or_else(|| {
            format!(
                "specialty.description must be one line of 1 to {MAX_DESCRIPTION_CHARS} characters."
            )
        })?;
    let hosts = list(fields, "hosts")?;
    let words = list(fields, "words")?;
    let file = fields.get("guide").and_then(Value::as_str).ok_or_else(|| {
        "specialty.guide must name the guide file of the specialist planner.".to_string()
    })?;
    let text = prose_file(file, "specialty.guide")?;
    Ok(Specialty {
        description: description.to_owned(),
        hosts,
        words,
        guide: (file.to_owned(), text),
    })
}

/// The hosts of the `http` and `https` URLs in `text`, lowercase, in order of first use.
pub fn url_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let lower = text.to_lowercase();
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("http") {
        let tail = &rest[at..];
        let after = tail
            .strip_prefix("https://")
            .or_else(|| tail.strip_prefix("http://"));
        rest = &rest[at + 4..];
        let Some(after) = after else {
            continue;
        };
        // The authority ends at the path, query, fragment or the end of the URL text.
        let authority_end = after
            .find(|c: char| {
                c.is_whitespace() || ['/', '?', '#', '<', '>', '"', '\'', ')', ']'].contains(&c)
            })
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        // A URL with a user part, with or without a password, is skipped rather than guessed.
        if authority.contains('@') {
            continue;
        }
        let end = authority.find(':').unwrap_or(authority.len());
        let host = authority[..end].trim_end_matches('.');
        if host_valid(host) && !hosts.iter().any(|done| done == host) {
            hosts.push(host.to_owned());
        }
    }
    hosts
}

/// Whether `phrase` is in `text` as whole words, in any letter case.
fn has_phrase(text: &str, phrase: &str) -> bool {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let wanted: Vec<String> = phrase.split(' ').map(str::to_lowercase).collect();
    !wanted.is_empty() && words.windows(wanted.len()).any(|window| window == wanted)
}

impl Specialty {
    /// The first rule that matches `request`: hosts first, then words, each in pack order.
    pub fn rule_match(&self, request: &str) -> Option<RuleMatch> {
        let linked = url_hosts(request);
        for host in &self.hosts {
            if linked
                .iter()
                .any(|seen| seen == host || seen.ends_with(&format!(".{host}")))
            {
                return Some(RuleMatch::Host(host.clone()));
            }
        }
        // Words count only outside URLs, so a word in a link path is not a match.
        let prose: String = request
            .split_whitespace()
            .filter(|word| !word.to_lowercase().contains("://"))
            .collect::<Vec<_>>()
            .join(" ");
        self.words
            .iter()
            .find(|word| has_phrase(&prose, word))
            .map(|word| RuleMatch::Word(word.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn guide(_: &str, _: &str) -> Result<String, String> {
        Ok("# Guide\n".into())
    }

    #[test]
    fn the_builtin_design_pack_is_a_valid_external_pack() {
        let pack = builtin(DESIGN_ID).unwrap();
        let crate::external::Loaded::Active(read) = &pack.state else {
            panic!("{:?}", pack.state);
        };
        let specialty = read.specialty.as_deref().unwrap();
        assert_eq!(specialty.hosts, ["figma.com"]);
        assert!(builtin("other").is_none());
        for (config, ids) in [
            (r#"{"packs":{"use":["design"]}}"#, vec!["design"]),
            (r#"{"packs":{"use":["accessibility"]}}"#, vec![]),
            ("{}", vec![]),
        ] {
            let choice = crate::rule_packs::choice(Some(config)).unwrap();
            let got: Vec<String> = choice
                .specialty_packs()
                .into_iter()
                .map(|pack| pack.config.id)
                .collect();
            assert_eq!(got, ids, "{config}");
        }
    }

    #[test]
    fn a_block_is_checked_as_a_whole() {
        let ok = json!({"description": "UI work from a design file.", "hosts": ["figma.com"], "words": ["mockup"], "guide": "guide.md"});
        assert_eq!(parse(&ok, &guide).unwrap().hosts, ["figma.com"]);
        for (name, block, needle) in [
            (
                "builder reserved",
                json!({"description": "d", "guide": "g.md", "builder": true}),
                "reserved",
            ),
            (
                "unknown key",
                json!({"description": "d", "guide": "g.md", "model": "a/b"}),
                "unknown key `specialty.model`",
            ),
            ("no description", json!({"guide": "g.md"}), "description"),
            (
                "two lines",
                json!({"description": "a\nb", "guide": "g.md"}),
                "description",
            ),
            ("no guide", json!({"description": "d"}), "specialty.guide"),
            (
                "host with scheme",
                json!({"description": "d", "guide": "g.md", "hosts": ["https://figma.com"]}),
                "host name",
            ),
            (
                "upper host",
                json!({"description": "d", "guide": "g.md", "hosts": ["Figma.com"]}),
                "host name",
            ),
            (
                "bare host",
                json!({"description": "d", "guide": "g.md", "hosts": ["localhost"]}),
                "host name",
            ),
            (
                "repeated word",
                json!({"description": "d", "guide": "g.md", "words": ["mock", "Mock"]}),
                "more than once",
            ),
            (
                "word with dot",
                json!({"description": "d", "guide": "g.md", "words": ["a.b"]}),
                "letters",
            ),
            (
                "too many",
                json!({"description": "d", "guide": "g.md", "words": (0..17).map(|i| format!("w{i}")).collect::<Vec<_>>()}),
                "at most 16",
            ),
        ] {
            let error = parse(&block, &guide).unwrap_err();
            assert!(error.contains(needle), "{name}: {error}");
        }
    }
}

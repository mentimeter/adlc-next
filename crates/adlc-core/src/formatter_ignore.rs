//! Repository formatters that can rewrite run documents (contract §7.1, "Formatters and run
//! documents"). A formatter that rewrites an approved `spec.md`, even for whitespace only,
//! voids the approval. `doctor` reports such a formatter and `init` adds the Prettier line.
use std::path::Path;

/// The line that keeps run documents out of a formatter.
pub const IGNORE_LINE: &str = ".adlc/changes/";

/// The Prettier config files at the repository root, besides the `prettier` key of
/// `package.json`.
const PRETTIER_CONFIGS: &[&str] = &[
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.json5",
    ".prettierrc.yaml",
    ".prettierrc.yml",
    ".prettierrc.toml",
    ".prettierrc.js",
    ".prettierrc.cjs",
    ".prettierrc.mjs",
    ".prettierrc.ts",
    ".prettierrc.cts",
    ".prettierrc.mts",
    "prettier.config.js",
    "prettier.config.cjs",
    "prettier.config.mjs",
    "prettier.config.ts",
    "prettier.config.cts",
    "prettier.config.mts",
];

const BIOME_CONFIGS: &[&str] = &["biome.json", "biome.jsonc"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Formatter {
    Prettier,
    Biome,
}

impl Formatter {
    pub fn name(self) -> &'static str {
        match self {
            Self::Prettier => "prettier",
            Self::Biome => "biome",
        }
    }
}

/// A formatter config that does not keep `.adlc/changes/` out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unignored {
    pub formatter: Formatter,
    /// The config file that turns the formatter on.
    pub config: String,
}

impl Unignored {
    /// The `doctor` and `init` line.
    pub fn line(&self) -> String {
        let fix = match self.formatter {
            Formatter::Prettier => format!("add the line {IGNORE_LINE} to .prettierignore"),
            Formatter::Biome => format!(
                "in {}, add \"!**/.adlc/changes\" to files.includes (Biome 1: add \".adlc/changes\" to files.ignore)",
                self.config
            ),
        };
        format!(
            "formatter: note: {} ({}) does not ignore {IGNORE_LINE}, so it can rewrite an approved spec.md and void the approval. Fix: {fix}",
            match self.formatter {
                Formatter::Prettier => "Prettier",
                Formatter::Biome => "Biome",
            },
            self.config,
        )
    }
}

/// The formatters at the repository root whose config does not ignore `.adlc/changes/`.
pub fn unignored(top: &Path) -> Vec<Unignored> {
    let mut found = Vec::new();
    if let Some(config) = prettier_config(top)
        && !prettier_ignores(top)
    {
        found.push(Unignored {
            formatter: Formatter::Prettier,
            config,
        });
    }
    for config in BIOME_CONFIGS {
        let Ok(text) = std::fs::read_to_string(top.join(config)) else {
            continue;
        };
        // Any mention of the run documents counts as an ignore: the check stays quiet
        // rather than misread a config it does not parse.
        if !text.contains(".adlc") {
            found.push(Unignored {
                formatter: Formatter::Biome,
                config: (*config).into(),
            });
        }
        break;
    }
    found
}

/// The `doctor` lines: one per formatter that does not ignore run documents.
pub fn doctor_lines(top: &Path) -> Vec<String> {
    unignored(top).iter().map(Unignored::line).collect()
}

fn prettier_config(top: &Path) -> Option<String> {
    if let Some(config) = PRETTIER_CONFIGS
        .iter()
        .find(|config| top.join(config).is_file())
    {
        return Some((*config).into());
    }
    let package = std::fs::read(top.join("package.json")).ok()?;
    let package: serde_json::Value = serde_json::from_slice(&package).ok()?;
    package
        .get("prettier")
        .is_some()
        .then(|| "package.json".into())
}

/// Whether `.prettierignore` holds a line that ignores `.adlc/` or `.adlc/changes/`.
fn prettier_ignores(top: &Path) -> bool {
    std::fs::read_to_string(top.join(".prettierignore"))
        .is_ok_and(|text| text.lines().any(ignores_run_documents))
}

fn ignores_run_documents(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_prefix('/').unwrap_or(line);
    let line = line.strip_prefix("**/").unwrap_or(line);
    let line = line.strip_suffix("/**").unwrap_or(line);
    let line = line.strip_suffix('/').unwrap_or(line);
    matches!(line, ".adlc" | ".adlc/changes")
}

/// Adds [`IGNORE_LINE`] to `.prettierignore` when Prettier does not ignore run documents.
/// Returns the `init` line, or `None` when nothing was needed.
pub fn add_prettier_ignore(top: &Path) -> Result<Option<String>, String> {
    if !unignored(top)
        .iter()
        .any(|found| found.formatter == Formatter::Prettier)
    {
        return Ok(None);
    }
    let path = top.join(".prettierignore");
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(".prettierignore is not a regular file".into());
        }
        _ => {}
    }
    let original = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("cannot read .prettierignore: {error}")),
    };
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let separator = if original.is_empty() || original.ends_with('\n') {
        ""
    } else {
        newline
    };
    let text = format!("{original}{separator}{IGNORE_LINE}{newline}");
    std::fs::write(&path, text)
        .map_err(|error| format!("cannot write .prettierignore: {error}"))?;
    Ok(Some(format!(
        ".prettierignore: added {IGNORE_LINE} (Prettier could rewrite an approved spec.md)"
    )))
}

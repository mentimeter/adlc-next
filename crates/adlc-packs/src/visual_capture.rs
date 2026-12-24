//! Running the capture command of the `visual-check` pack (contract §11.2, "Visual-check
//! pack", "Capture commands").
//!
//! The core runs the repository's command once per side per retake: in a raw export of the
//! run base with the checkout's installed dependencies (side `base`), and in the working tree
//! (side `head`). The command writes one PNG file per shot into an empty folder. The core reads
//! only those files. Browsers and Storybook stay in the command.
use crate::visual_check::{Rung, Settings};
use crate::{
    PackError,
    base_proof::{BaseExport, resolve_commit},
    command,
};
use adlc_evidence::visual::{Capture, MAX_SHOT_BYTES, valid_shot_name};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Duration,
};

/// The most shots of one capture.
pub const MAX_SHOTS: usize = 64;
/// The time limit of one capture command.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(600);

/// The environment variables that the core sets for the capture command.
pub const ENV_SIDE: &str = "ADLC_VISUAL_SIDE";
pub const ENV_RETAKE: &str = "ADLC_VISUAL_RETAKE";
pub const ENV_OUT: &str = "ADLC_VISUAL_OUT";
pub const ENV_TARGETS: &str = "ADLC_VISUAL_TARGETS";
pub const ENV_URL: &str = "ADLC_VISUAL_URL";

/// The result of the capture.
#[derive(Debug)]
pub enum Captured {
    /// The shots of every retake of both sides.
    Shots(Vec<Capture>),
    /// The capture did not run or gave no usable shots. The core records `not-run` with this
    /// reason and asks no person.
    NotRun(String),
}

/// Read the shots that one capture wrote into `out`. The folder may hold only regular files
/// named `<shot>.png`.
fn read_shots(out: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let entries = std::fs::read_dir(out)
        .map_err(|e| format!("the core could not read the capture folder: {e}"))?;
    let mut shots = BTreeMap::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| format!("the core could not read the capture folder: {e}"))?;
        let file = entry.file_name();
        let file = file.to_str().unwrap_or("<not UTF-8>");
        let Some(name) = file
            .strip_suffix(".png")
            .filter(|name| valid_shot_name(name))
        else {
            return Err(format!(
                "it wrote `{file}`; each file must be `<shot>.png` with a shot name of lowercase letters, digits, `.`, `_` and `-`"
            ));
        };
        let meta = std::fs::symlink_metadata(entry.path())
            .map_err(|e| format!("the core could not read `{file}`: {e}"))?;
        if !meta.is_file() {
            return Err(format!("`{file}` is not a regular file"));
        }
        if meta.len() > MAX_SHOT_BYTES as u64 {
            return Err(format!(
                "`{file}` has {} bytes; the limit is {MAX_SHOT_BYTES}",
                meta.len()
            ));
        }
        if shots.len() == MAX_SHOTS {
            return Err(format!("it wrote more than {MAX_SHOTS} shots"));
        }
        let bytes = std::fs::read(entry.path())
            .map_err(|e| format!("the core could not read `{file}`: {e}"))?;
        shots.insert(name.to_owned(), bytes);
    }
    Ok(shots)
}

fn exit_text(exit: command::Exit) -> String {
    match exit {
        command::Exit::Code(code) => format!("exited with code {code}"),
        command::Exit::Signal => "was stopped by a signal".into(),
        command::Exit::TimedOut => format!(
            "did not finish within {} seconds",
            CAPTURE_TIMEOUT.as_secs()
        ),
    }
}

/// Capture the shots of `rung` for the change at `top` against the run base `base`.
///
/// A rung without capture, a command that fails or output that breaks the rules gives
/// [`Captured::NotRun`] with the reason. An error is only a problem of the core itself.
pub fn capture(
    top: &Path,
    base: &str,
    settings: &Settings,
    rung: &Rung,
) -> Result<Captured, PackError> {
    let (command, targets, url) = match rung {
        Rung::None { reason } => return Ok(Captured::NotRun(reason.clone())),
        Rung::Stories { command, targets } => (command, targets.clone(), None),
        Rung::Preview { preview } => (&preview.command, preview.pages.clone(), preview.url.clone()),
    };
    let export = match resolve_commit(top, base)
        .and_then(|base| Ok((base, resolve_commit(top, "HEAD")?)))
        .and_then(|(base, head)| BaseExport::new(top, &base, &head, &[]))
    {
        Ok(export) => export,
        Err(error) => {
            return Ok(Captured::NotRun(format!(
                "The core could not export the run base for capture: {}",
                error.message
            )));
        }
    };
    let targets_file = export.folder("targets")?.join("targets.txt");
    std::fs::write(&targets_file, targets.join("\n") + "\n").map_err(|e| {
        PackError::new(
            format!("Cannot write the capture targets: {e}."),
            "Make the temporary folder writable, then call done again.",
        )
    })?;
    let retakes = usize::from(settings.retakes);
    let mut sides: [BTreeMap<String, Vec<Vec<u8>>>; 2] = Default::default();
    let mut any = false;
    for retake in 1..=retakes {
        for (index, side, dir) in [(0, "base", export.path()), (1, "head", PathBuf::from(top))] {
            let out = export.folder(&format!("out-{side}-{retake}"))?;
            let retake_text = retake.to_string();
            let mut env: Vec<(&str, &OsStr)> = vec![
                (ENV_SIDE, OsStr::new(side)),
                (ENV_RETAKE, OsStr::new(&retake_text)),
                (ENV_OUT, out.as_os_str()),
                (ENV_TARGETS, targets_file.as_os_str()),
            ];
            if let Some(url) = &url {
                env.push((ENV_URL, OsStr::new(url)));
            }
            let limits = command::Limits {
                kind: command::Kind::Other,
                id: "visual-check".into(),
                timeout: CAPTURE_TIMEOUT,
                tail_bytes: 4096,
                log: None,

                git_config: Default::default(),
            };
            let ran = match command::run_with_env(&dir, command, &limits, &env) {
                Ok(ran) => ran,
                Err(error) => {
                    return Ok(Captured::NotRun(format!(
                        "The capture command did not start on the {side} side: {}",
                        error.message
                    )));
                }
            };
            if !ran.passed() {
                return Ok(Captured::NotRun(format!(
                    "The capture command {} on the {side} side, retake {retake}.",
                    exit_text(ran.exit)
                )));
            }
            let shots = match read_shots(&out) {
                Ok(shots) => shots,
                Err(reason) => {
                    return Ok(Captured::NotRun(format!(
                        "The capture output on the {side} side, retake {retake}, is not usable: {reason}."
                    )));
                }
            };
            any |= !shots.is_empty();
            for (name, bytes) in shots {
                sides[index].entry(name).or_default().push(bytes);
            }
        }
    }
    if !any {
        return Ok(Captured::NotRun(
            "The capture command wrote no shot on either side.".into(),
        ));
    }
    let [mut base_shots, mut head_shots] = sides;
    let names: std::collections::BTreeSet<String> = base_shots
        .keys()
        .chain(head_shots.keys())
        .cloned()
        .collect();
    Ok(Captured::Shots(
        names
            .into_iter()
            .map(|name| Capture {
                base: base_shots.remove(&name).unwrap_or_default(),
                head: head_shots.remove(&name).unwrap_or_default(),
                name,
            })
            .collect(),
    ))
}

//! `setup`, `disable` and `uninstall`: connect the core to agent harnesses, and record which.
//! `setup` also puts the install folder on `PATH` for new shells, see [`crate::shell_profile`].
//!
//! The record is the `harnesses` object of the personal settings file. Doctor, and so
//! `update`, refresh exactly the harnesses that it names `"on"`. A harness without an entry
//! counts as on when its adapter files are installed, so a lost record loses nothing.

use serde_json::{Value, json};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;

/// An agent harness that the core has an adapter for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harness {
    ClaudeCode,
    OpenCode,
}

impl Harness {
    pub const ALL: [Self; 2] = [Self::ClaudeCode, Self::OpenCode];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|harness| harness.name() == name)
    }

    /// The name on the command line and in the record.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::OpenCode => "opencode",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::OpenCode => "OpenCode",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::ClaudeCode => 0,
            Self::OpenCode => 1,
        }
    }
}

/// Whether the core is connected to a harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Set up: doctor and update keep its adapter current.
    On,
    /// Turned off with `disable`: `setup` turns it back on.
    Off,
    /// Never set up.
    None,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::None => "none",
        }
    }
}

/// The state of each harness.
pub struct States([State; 2]);

impl States {
    pub fn get(&self, harness: Harness) -> State {
        self.0[harness.index()]
    }
}

fn claude_target() -> io::Result<crate::claude_install::Target> {
    crate::claude_install::target(|name| std::env::var(name).ok()).map_err(io::Error::other)
}

fn opencode_config() -> io::Result<PathBuf> {
    crate::doctor::opencode_config_dir(|name| std::env::var_os(name))
        .ok_or_else(|| io::Error::other("Cannot find the OpenCode config folder: set HOME"))
}

fn installed(harness: Harness) -> bool {
    match harness {
        Harness::ClaudeCode => {
            claude_target().is_ok_and(|target| target.dir.join("adlc-next/hook.mjs").is_file())
        }
        Harness::OpenCode => {
            opencode_config().is_ok_and(|config| crate::doctor::opencode_installed(&config))
        }
    }
}

/// Whether the harness looks installed on this machine.
fn detected(harness: Harness) -> bool {
    match harness {
        Harness::ClaudeCode => {
            on_path("claude") || claude_target().is_ok_and(|target| target.dir.is_dir())
        }
        Harness::OpenCode => {
            opencode_config().is_ok_and(|config| crate::doctor::opencode_detected(&config))
        }
    }
}

fn on_path(program: &str) -> bool {
    let names = if cfg!(windows) {
        vec![format!("{program}.exe"), format!("{program}.cmd")]
    } else {
        vec![program.to_string()]
    };
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| names.iter().any(|name| dir.join(name).is_file()))
    })
}

/// Each harness's state: the record's entry, or else whether its adapter is installed.
pub(crate) fn states() -> io::Result<States> {
    let record = crate::settings::harness_record()?;
    let mut states = [State::None; 2];
    for harness in Harness::ALL {
        states[harness.index()] = match record.get(harness.name()).and_then(Value::as_str) {
            Some("on") => State::On,
            Some("off") => State::Off,
            _ if installed(harness) => State::On,
            _ => State::None,
        };
    }
    Ok(States(states))
}

/// Sets the record's entry for `harness`. `None` removes the entry.
fn record(harness: Harness, state: Option<State>, out: &mut impl Write) -> io::Result<()> {
    let before = crate::settings::harness_record()?;
    let mut record = before.clone();
    match state {
        Some(state) => {
            record.insert(harness.name().into(), Value::from(state.label()));
        }
        None => {
            record.remove(harness.name());
        }
    }
    if record == before {
        return Ok(());
    }
    if !crate::settings::write_harness_record(&record)? {
        writeln!(
            out,
            "harnesses: not recorded, because there is no personal settings file. Doctor and update find {} by its files",
            harness.title()
        )?;
    }
    Ok(())
}

fn titles(harnesses: &[Harness]) -> String {
    harnesses
        .iter()
        .map(|harness| harness.title())
        .collect::<Vec<_>>()
        .join(", ")
}

fn repository_top() -> Option<PathBuf> {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok())
        .map(|repo| repo.top)
}

/// The options of `setup`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SetupOptions {
    /// The harnesses that the person named. Empty: the harnesses that `setup` finds.
    pub harnesses: Vec<Harness>,
    /// Also add the Claude Code hooks and MCP server to the current repository.
    pub project: bool,
    /// Print the harnesses that `setup` finds, as JSON, and change nothing.
    pub detect: bool,
}

/// The JSON of `setup --detect`: each harness, whether it looks installed, and its state.
pub fn detection() -> io::Result<Value> {
    let states = states()?;
    let found: Vec<Harness> = candidates(&states);
    let harnesses: Vec<Value> = Harness::ALL
        .into_iter()
        .map(|harness| {
            json!({
                "name": harness.name(),
                "title": harness.title(),
                "detected": detected(harness),
                "state": states.get(harness).label(),
            })
        })
        .collect();
    let names: Vec<&str> = found.iter().map(|harness| harness.name()).collect();
    Ok(json!({
        "harnesses": harnesses,
        "found": names,
        "next": match names.as_slice() {
            [] => "Install OpenCode or Claude Code, or name a harness: adlc-next setup claude-code|opencode".to_string(),
            [one] => format!("Ask the person whether to set up {one}, then run adlc-next setup {one}"),
            _ => format!(
                "Ask the person which of {} to set up, then run adlc-next setup with those names",
                names.join(", ")
            ),
        },
    }))
}

/// The harnesses that a bare `setup` offers: those that look installed or that are recorded.
fn candidates(states: &States) -> Vec<Harness> {
    Harness::ALL
        .into_iter()
        .filter(|harness| detected(*harness) || states.get(*harness) != State::None)
        .collect()
}

/// Asks the person, harness by harness, in a terminal. Enter means yes.
fn ask(found: &[Harness], out: &mut impl Write) -> io::Result<Vec<Harness>> {
    let mut chosen = Vec::new();
    let stdin = io::stdin();
    for harness in found {
        write!(out, "Set up {}? [Y/n] ", harness.title())?;
        out.flush()?;
        let mut answer = String::new();
        stdin.lock().read_line(&mut answer)?;
        if matches!(answer.trim().to_lowercase().as_str(), "" | "y" | "yes") {
            chosen.push(*harness);
        }
    }
    Ok(chosen)
}

/// `adlc-next setup`.
pub fn setup(options: &SetupOptions, out: &mut impl Write) -> i32 {
    finish("setup", setup_inner(options, out), out)
}

fn setup_inner(options: &SetupOptions, out: &mut impl Write) -> io::Result<()> {
    if options.detect {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&detection()?).expect("JSON value")
        )?;
        return Ok(());
    }
    let top = repository_top();
    if options.project && top.is_none() {
        return Err(io::Error::other(
            "setup --project needs a Git repository. Run it inside the repository",
        ));
    }
    let mut chosen = options.harnesses.clone();
    if chosen.is_empty() {
        let mut found = candidates(&states()?);
        if options.project && !found.contains(&Harness::ClaudeCode) {
            found.insert(0, Harness::ClaudeCode);
        }
        if found.is_empty() {
            return Err(io::Error::other(
                "No harness found: neither OpenCode nor Claude Code looks installed. Install one, or name it: adlc-next setup claude-code|opencode",
            ));
        }
        writeln!(out, "setup: found {}", titles(&found))?;
        chosen = if io::stdin().is_terminal() && io::stdout().is_terminal() {
            ask(&found, out)?
        } else {
            writeln!(
                out,
                "setup: no terminal to ask in, so setup connects each harness it found. Name harnesses to choose: adlc-next setup claude-code|opencode"
            )?;
            found
        };
        if chosen.is_empty() {
            writeln!(out, "setup: nothing chosen, so nothing changed.")?;
            return Ok(());
        }
    }
    let pin = crate::doctor::adapter_pin()?;
    // Refuse before any change, so no harness is left half set up.
    let opencode = preflight(&chosen)?;
    let mut restart = Vec::new();
    for harness in &chosen {
        match harness {
            Harness::OpenCode => {
                let config = opencode.as_deref().expect("checked OpenCode folder");
                crate::doctor::setup_opencode(config, &pin, out)?;
                restart.push("Restart OpenCode for this change to take effect. Existing runs are not stopped.");
            }
            Harness::ClaudeCode => {
                let target = claude_target()?;
                // The person chose Claude Code, so a missing folder is made, as before a first start.
                std::fs::create_dir_all(&target.dir).map_err(|e| {
                    io::Error::other(format!(
                        "Cannot make {}: {e}. Check that its parent folder is writable",
                        target.dir.display()
                    ))
                })?;
                let project = if options.project {
                    top.as_deref()
                } else {
                    None
                };
                if crate::claude_install::enable(&target, project, &pin, out)? {
                    restart.push("Restart Claude Code for the hook change to take effect.");
                }
            }
        }
        record(*harness, Some(State::On), out)?;
    }
    if cfg!(target_os = "macos")
        && let Some(folder) = crate::iterm_icon::folder()
        && folder.is_dir()
    {
        for line in crate::iterm_icon::install(&folder)? {
            writeln!(out, "{line}")?;
        }
        writeln!(out, "Restart iTerm2 to show the icon in the tab.")?;
    }
    writeln!(out, "ADLC Next set up for {}.", titles(&chosen))?;
    for line in restart {
        writeln!(out, "{line}")?;
    }
    // Agent tool shells then run `adlc-next` by name. It never fails setup.
    crate::shell_profile::add_to_path(out)?;
    if let Some(top) = top
        && !top.join(".adlc/config.json").is_file()
    {
        writeln!(
            out,
            "next: this repository has no .adlc/config.json. Run adlc-next init here to set it up for runs."
        )?;
    }
    Ok(())
}

/// `adlc-next disable`: removes the adapters of `harnesses`, or of every harness that is on,
/// and records them as off.
pub fn disable(harnesses: &[Harness], out: &mut impl Write) -> i32 {
    let result = (|| -> io::Result<()> {
        let chosen: Vec<Harness> = if harnesses.is_empty() {
            let states = states()?;
            Harness::ALL
                .into_iter()
                .filter(|harness| states.get(*harness) == State::On)
                .collect()
        } else {
            harnesses.to_vec()
        };
        if chosen.is_empty() {
            writeln!(out, "disable: no harness is set up, so nothing changed.")?;
            return Ok(());
        }
        let restart = remove(&chosen, out)?;
        for harness in &chosen {
            record(*harness, Some(State::Off), out)?;
        }
        writeln!(
            out,
            "ADLC Next disabled for {}. Settings and run data were kept. Run adlc-next setup to turn it back on.",
            titles(&chosen)
        )?;
        for line in restart {
            writeln!(out, "{line}")?;
        }
        Ok(())
    })();
    finish("disable", result, out)
}

/// `adlc-next uninstall`: removes every adapter and the record, then offers to remove the binary.
pub fn uninstall(out: &mut impl Write) -> i32 {
    let result = (|| -> io::Result<()> {
        let restart = remove(&Harness::ALL, out)?;
        if cfg!(target_os = "macos")
            && let Some(folder) = crate::iterm_icon::folder()
        {
            for line in crate::iterm_icon::remove(&folder)? {
                writeln!(out, "{line}")?;
            }
        }
        for harness in Harness::ALL {
            record(harness, None, out)?;
        }
        writeln!(
            out,
            "ADLC Next integration uninstalled. Settings and run data were kept."
        )?;
        for line in restart {
            writeln!(out, "{line}")?;
        }
        crate::uninstall_binary::offer(out)
    })();
    finish("uninstall", result, out)
}

/// Removes the adapters of `harnesses`. Returns the restart lines for the harnesses that changed.
fn remove(harnesses: &[Harness], out: &mut impl Write) -> io::Result<Vec<&'static str>> {
    let opencode = preflight(harnesses)?;
    let mut restart = Vec::new();
    for harness in harnesses {
        match harness {
            Harness::OpenCode => {
                let config = opencode.as_deref().expect("checked OpenCode folder");
                if crate::doctor::remove_opencode(config)? {
                    restart.push("Restart OpenCode for this change to take effect. Existing runs are not stopped.");
                }
            }
            Harness::ClaudeCode => {
                let top = repository_top();
                if crate::claude_install::remove_all(&claude_target()?, top.as_deref(), out)? {
                    restart.push("Restart Claude Code for the hook change to take effect.");
                }
            }
        }
    }
    Ok(restart)
}

/// The checks that must pass before any harness changes. Returns the OpenCode folder when
/// `harnesses` holds OpenCode: it refuses when OpenCode reads another folder, or when an
/// adapter folder is a symlink.
fn preflight(harnesses: &[Harness]) -> io::Result<Option<PathBuf>> {
    if harnesses.contains(&Harness::ClaudeCode) {
        claude_target()?;
    }
    if !harnesses.contains(&Harness::OpenCode) {
        return Ok(None);
    }
    let config = crate::doctor::opencode_folder()?;
    crate::doctor::check_integration_paths(&config)?;
    Ok(Some(config))
}

fn finish(verb: &str, result: io::Result<()>, out: &mut impl Write) -> i32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(
                out,
                "{verb}: {error}. Check the paths and permissions, then retry or follow the instructions above."
            );
            1
        }
    }
}

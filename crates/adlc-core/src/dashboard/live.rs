//! Unix live dashboard. The terminal guard restores the saved mode on every return.
use super::{Dashboard, Open, Row};
use std::{io, path::Path};

/// The live UI needs both ends of an interactive, ANSI-capable Unix terminal.
pub fn available(stdin: bool, stdout: bool, term: Option<&str>) -> bool {
    cfg!(unix) && stdin && stdout && term != Some("dumb")
}

fn unsafe_text(text: &str) -> bool {
    super::width::clean(text) != text
        || text
            .chars()
            .any(|c| matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'))
}

fn checked_open(row: &Row) -> Option<(&Open, &str)> {
    let open = row.open.as_ref()?;
    let [program, flag, session] = open.command.as_slice() else {
        return None;
    };
    if program != "opencode"
        || flag != "--session"
        || session.is_empty()
        || session.starts_with('-')
        || session.len() > 512
        || unsafe_text(session)
    {
        return None;
    }
    Some((open, session))
}

/// A shell-readable command for a non-interactive caller; never execute this text.
pub fn open_command(row: &Row) -> Option<String> {
    let (open, _) = checked_open(row)?;
    let cwd = open.cwd.to_str()?;
    if cwd.chars().any(char::is_control)
        || open
            .command
            .iter()
            .any(|arg| arg.chars().any(char::is_control))
    {
        return None;
    }
    fn quote(value: &str) -> String {
        if cfg!(windows) {
            format!("'{}'", value.replace('\'', "''"))
        } else {
            format!("'{}'", value.replace('\'', "'\\''"))
        }
    }
    let command = open
        .command
        .iter()
        .map(|part| quote(part))
        .collect::<Vec<_>>()
        .join(" ");
    let command = if cfg!(windows) {
        format!("Set-Location -LiteralPath {}; & {command}", quote(cwd))
    } else {
        format!("cd {} && {command}", quote(cwd))
    };
    // A sanitized command would no longer preserve the path or arguments.
    (!unsafe_text(&command)).then_some(command)
}

/// Open directly with argument boundaries preserved, without a shell.
pub fn open_session(row: &Row) -> io::Result<std::process::ExitStatus> {
    let (open, session) = checked_open(row).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "No valid session command is available. Check the run's session and worktree.",
        )
    })?;
    std::process::Command::new("opencode")
        .arg("--session")
        .arg(session)
        .current_dir(&open.cwd)
        .status()
}

#[cfg(unix)]
mod unix {
    use super::super::{
        keys::{Decoder, Key},
        opencode, render,
        view::{Action, View},
    };
    use super::*;
    use std::{
        io::{Read, Write},
        process::{Command, Stdio},
        sync::{Arc, Mutex, MutexGuard, mpsc},
        thread::{self, JoinHandle},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    trait Control {
        fn enter(&mut self) -> io::Result<()>;
        fn leave(&mut self) -> io::Result<()>;
    }

    use signal_hook::{
        consts::signal::{SIGALRM, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2},
        iterator::{Signals, backend::Handle},
    };

    struct Guard<T: Control> {
        terminal: T,
        active: bool,
    }
    impl<T: Control> Guard<T> {
        #[cfg(test)]
        fn new(terminal: T) -> io::Result<Self> {
            let mut guard = Self {
                terminal,
                active: true,
            };
            guard.terminal.enter()?;
            Ok(guard)
        }
        fn leave(&mut self) -> io::Result<()> {
            let result = self.terminal.leave();
            if result.is_ok() {
                self.active = false;
            }
            result
        }
        fn enter(&mut self) -> io::Result<()> {
            self.active = true;
            self.terminal.enter()
        }
    }
    impl<T: Control> Drop for Guard<T> {
        fn drop(&mut self) {
            if self.active {
                let _ = self.terminal.leave();
            }
        }
    }

    fn lock_guard<T: Control>(guard: &Mutex<Guard<T>>) -> MutexGuard<'_, Guard<T>> {
        guard.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn restore_for_signal<T: Control>(guard: &Mutex<Guard<T>>, terminate: impl FnOnce()) {
        let mut guard = lock_guard(guard);
        if guard.active && guard.leave().is_err() {
            let _ = guard.leave();
        }
        // Keep entry and redraw locked until termination.
        terminate();
    }

    // Signal handlers only notify this thread. Terminal I/O and stty run here,
    // not in the async signal handler, including while another program is open.
    struct SignalTerminal<T: Control> {
        guard: Arc<Mutex<Guard<T>>>,
        handle: Handle,
        thread: Option<JoinHandle<()>>,
    }

    impl<T: Control + Send + 'static> SignalTerminal<T> {
        fn new(terminal: T) -> io::Result<Self> {
            let guard = Arc::new(Mutex::new(Guard {
                terminal,
                active: false,
            }));
            let mut signals =
                Signals::new([SIGINT, SIGTERM, SIGHUP, SIGQUIT, SIGUSR1, SIGUSR2, SIGALRM])?;
            let handle = signals.handle();
            let shared = Arc::clone(&guard);
            let thread = thread::Builder::new()
                .name("dashboard-signals".into())
                .spawn(move || {
                    if let Some(signal) = signals.forever().next() {
                        restore_for_signal(&shared, || {
                            let _ = signal_hook::low_level::emulate_default_handler(signal);
                            std::process::exit(128 + signal);
                        });
                    }
                })?;
            let mut result = Self {
                guard,
                handle,
                thread: Some(thread),
            };
            result.enter()?;
            Ok(result)
        }

        fn enter(&mut self) -> io::Result<()> {
            lock_guard(&self.guard).enter()
        }

        fn leave(&mut self) -> io::Result<()> {
            lock_guard(&self.guard).leave()
        }
    }

    impl<T: Control> Drop for SignalTerminal<T> {
        fn drop(&mut self) {
            // Keep the signal thread armed until restoration has been attempted.
            let _ = lock_guard(&self.guard).leave();
            self.handle.close();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct Terminal {
        saved: Option<String>,
        raw: bool,
        alternate: bool,
    }
    fn stty(args: &[&str]) -> io::Result<std::process::Output> {
        let out = Command::new("stty")
            .args(args)
            .stdin(Stdio::inherit())
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(format!(
                "stty failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        Ok(out)
    }
    impl Control for Terminal {
        fn enter(&mut self) -> io::Result<()> {
            if self.saved.is_none() {
                self.saved = Some(
                    String::from_utf8_lossy(&stty(&["-g"])?.stdout)
                        .trim()
                        .to_owned(),
                );
            }
            // Restore even if stty changes the mode and then reports an error.
            self.raw = true;
            stty(&["raw", "-echo", "min", "0", "time", "2"])?;
            self.alternate = true;
            let mut out = io::stdout().lock();
            write!(out, "\x1b[?1049h\x1b[?25l")?;
            out.flush()
        }
        fn leave(&mut self) -> io::Result<()> {
            // Restore input first even if writing to the terminal blocks or fails.
            let mode = if self.raw {
                self.saved
                    .as_deref()
                    .map_or(Ok(()), |saved| stty(&[saved]).map(|_| ()))
            } else {
                Ok(())
            };
            if mode.is_ok() {
                self.raw = false;
            }
            let output = if self.alternate {
                (|| {
                    let mut out = io::stdout().lock();
                    write!(out, "\x1b[0m\x1b[?25h\x1b[?1049l")?;
                    out.flush()
                })()
            } else {
                Ok(())
            };
            if output.is_ok() {
                self.alternate = false;
            }
            mode.and(output)
        }
    }

    fn dimensions_with(
        size: Option<&str>,
        fallback_columns: impl FnOnce() -> usize,
    ) -> (usize, usize) {
        let parsed = size.and_then(|text| {
            let mut fields = text.split_whitespace();
            let rows = fields.next()?.parse::<usize>().ok()?;
            let cols = fields.next()?.parse::<usize>().ok()?;
            (rows > 0 && cols > 0 && fields.next().is_none()).then_some((rows, cols))
        });
        parsed.unwrap_or_else(|| (24, fallback_columns()))
    }

    fn dimensions() -> (usize, usize) {
        let size = stty(&["size"])
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok());
        dimensions_with(size.as_deref(), || render::terminal_columns(true))
    }
    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_millis().min(u64::MAX as u128) as u64)
    }

    fn confirm<R: io::BufRead, W: Write>(text: &str, input: &mut R, output: &mut W) -> bool {
        let summary = text
            .lines()
            .map(super::super::width::clean)
            .collect::<Vec<_>>()
            .join("\n");
        if writeln!(output, "{summary}\n\nType stop to stop this run:")
            .and_then(|()| output.flush())
            .is_err()
        {
            return false;
        }
        let mut line = String::new();
        input.read_line(&mut line).is_ok() && line.trim_end_matches(['\r', '\n']) == "stop"
    }
    struct PersonConfirm;
    impl crate::stop::Confirm for PersonConfirm {
        fn confirm(&mut self, text: &str) -> bool {
            confirm(text, &mut io::stdin().lock(), &mut io::stdout().lock())
        }
    }
    fn stop(row: &Row, eval: Option<&crate::eval::EvalMode>) -> String {
        let repo = crate::git::Repo {
            top: row.folder.clone().unwrap_or_else(|| row.common_dir.clone()),
            common_dir: row.common_dir.clone(),
            branch: row.branch.clone(),
        };
        match crate::stop::stop_with_eval(&repo, Some(&row.run), &mut PersonConfirm, eval) {
            Ok(value) => value["notice"]
                .as_str()
                .unwrap_or("Run stopped.")
                .to_owned(),
            Err(error) => format!("{} {}", error.message, error.next),
        }
    }

    fn open(row: &Row) -> String {
        match open_session(row) {
            Ok(status) if status.success() => "Session closed.".into(),
            Ok(status) => format!("Session exited with {status}. Check OpenCode and try again."),
            Err(error) => format!(
                "Cannot open session: {error}. Check OpenCode and the worktree, then try again."
            ),
        }
    }

    pub fn run(
        cwd: &Path,
        list: Option<&Path>,
        initial: Dashboard,
        all: bool,
        ascii: bool,
        eval: Option<&crate::eval::EvalMode>,
    ) -> io::Result<()> {
        let mut terminal = SignalTerminal::new(Terminal {
            saved: None,
            raw: false,
            alternate: false,
        })?;
        let mut view = View::new(initial, all);
        let mut decoder = Decoder::default();
        let mut last_refresh = Instant::now();
        let mut input = io::stdin();
        let mut redraw = true;
        // OpenCode data loads on a worker so a slow server cannot delay keys or redraws.
        let mut known = std::collections::BTreeMap::new();
        let start_loading = |rows: &[super::super::Row]| {
            let ids = opencode::session_ids(rows);
            let (sender, receiver) = mpsc::channel();
            thread::Builder::new()
                .name("dashboard-opencode".into())
                .spawn(move || {
                    let _ = sender.send(opencode::load(&ids));
                })
                .ok()
                .map(|_| receiver)
        };
        let mut loading = start_loading(&view.dashboard.runs);
        loop {
            if let Some(receiver) = &loading {
                match receiver.try_recv() {
                    Ok(result) => {
                        // No server clears the costs; a missed reply keeps the last known one.
                        match result {
                            Some(costs) => known.extend(costs),
                            None => known.clear(),
                        }
                        opencode::apply(&mut view.dashboard.runs, &known);
                        loading = None;
                        redraw = true;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => loading = None,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if redraw {
                let (rows, cols) = dimensions();
                view.now = Some(now());
                let screen = view.draw(cols, rows, render::Style::from_env(true, ascii));
                let _terminal_lock = lock_guard(&terminal.guard);
                let mut out = io::stdout().lock();
                write!(out, "\x1b[H\x1b[2J{screen}")?;
                out.flush()?;
                redraw = false;
            }
            let mut byte = [0];
            let key = match input.read(&mut byte) {
                Ok(0) => decoder.timeout(),
                Ok(_) => decoder.push(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => Some(Key::Interrupt),
                Err(e) => return Err(e),
            };
            let old_all = view.all;
            if let Some(key) = key {
                redraw = true;
                match view.handle(key) {
                    Action::None => {}
                    Action::Quit => break,
                    Action::Open(row) => {
                        terminal.leave()?;
                        let message = open(&row);
                        terminal.enter()?;
                        view.message = message;
                    }
                    Action::Stop(row) => {
                        terminal.leave()?;
                        let message = stop(&row, eval);
                        println!(
                            "{}\n\nPress Enter to return to the dashboard.",
                            super::super::width::clean(&message)
                        );
                        io::stdout().flush()?;
                        let mut line = String::new();
                        io::stdin().read_line(&mut line)?;
                        terminal.enter()?;
                        view.message = message;
                        last_refresh = Instant::now() - Duration::from_secs(2);
                    }
                }
            }
            if old_all != view.all || last_refresh.elapsed() >= Duration::from_secs(2) {
                match super::super::collect(cwd, list, view.all, now()) {
                    Ok(mut snapshot) => {
                        opencode::apply(&mut snapshot.runs, &known);
                        view.refresh(snapshot);
                        loading = loading.or_else(|| start_loading(&view.dashboard.runs));
                    }
                    Err(error) => view.message = format!("{} {}", error.message, error.next),
                }
                last_refresh = Instant::now();
                redraw = true;
            }
        }
        terminal.leave()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{cell::RefCell, rc::Rc};
        struct Fake {
            calls: Rc<RefCell<Vec<&'static str>>>,
            fail: bool,
        }
        impl Control for Fake {
            fn enter(&mut self) -> io::Result<()> {
                self.calls.borrow_mut().push("enter");
                if self.fail {
                    Err(io::Error::other("enter failed"))
                } else {
                    Ok(())
                }
            }
            fn leave(&mut self) -> io::Result<()> {
                self.calls.borrow_mut().push("leave");
                Ok(())
            }
        }
        #[test]
        fn dimensions_use_current_stty_size_and_only_fallback_on_failure() {
            assert_eq!(
                dimensions_with(Some("30 91\n"), || panic!("fallback used")),
                (30, 91)
            );
            assert_eq!(
                dimensions_with(Some("8 17"), || panic!("fallback used")),
                (8, 17)
            );
            for invalid in [
                None,
                Some("0 80"),
                Some("24 0"),
                Some("24"),
                Some("24 80 extra"),
                Some("bad 80"),
            ] {
                assert_eq!(dimensions_with(invalid, || 123), (24, 123));
            }
        }

        #[test]
        fn confirmation_uses_the_core_summary_and_requires_exact_stop() {
            for (answer, expected) in [
                ("stop\n", true),
                ("stop\r\n", true),
                (" stop\n", false),
                ("stop now\n", false),
                ("", false),
            ] {
                let mut output = Vec::new();
                assert_eq!(
                    confirm(
                        "Run: T-example\nBranch: topic",
                        &mut answer.as_bytes(),
                        &mut output
                    ),
                    expected
                );
                let prompt = String::from_utf8(output).unwrap();
                assert!(prompt.contains("Run: T-example\nBranch: topic"));
            }
        }
        #[test]
        fn external_signals_restore_before_terminating() {
            use std::os::unix::process::ExitStatusExt;

            struct SignalFake;
            impl Control for SignalFake {
                fn enter(&mut self) -> io::Result<()> {
                    Ok(())
                }
                fn leave(&mut self) -> io::Result<()> {
                    print!("terminal-restored");
                    io::stdout().flush()
                }
            }

            const CHILD: &str = "ADLC_DASHBOARD_SIGNAL_TEST";
            if let Ok(value) = std::env::var(CHILD) {
                let signal: i32 = value.parse().unwrap();
                let _terminal = SignalTerminal::new(SignalFake).unwrap();
                signal_hook::low_level::raise(signal).unwrap();
                loop {
                    thread::park();
                }
            }
            // SIGQUIT's default action may create a core dump; exercise the
            // same restoration path with the other terminating signals.
            for signal in [SIGINT, SIGTERM, SIGHUP, SIGUSR1, SIGUSR2, SIGALRM] {
                let output = Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "dashboard::live::unix::tests::external_signals_restore_before_terminating",
                        "--nocapture",
                    ])
                    .env(CHILD, signal.to_string())
                    .output()
                    .unwrap();
                assert_eq!(output.status.signal(), Some(signal), "{output:?}");
                assert!(
                    String::from_utf8_lossy(&output.stdout).contains("terminal-restored"),
                    "{output:?}"
                );
            }
        }

        #[test]
        fn signal_restores_before_termination_even_after_a_panic() {
            let calls = Rc::new(RefCell::new(Vec::new()));
            let guard = Mutex::new(
                Guard::new(Fake {
                    calls: calls.clone(),
                    fail: false,
                })
                .unwrap(),
            );
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _locked = guard.lock().unwrap();
                panic!("synthetic panic");
            }));
            restore_for_signal(&guard, || {
                assert_eq!(*calls.borrow(), ["enter", "leave"]);
            });
        }

        #[test]
        fn guard_restores_on_quit_error_and_failed_entry() {
            for fail in [false, true] {
                let calls = Rc::new(RefCell::new(Vec::new()));
                let guard = Guard::new(Fake {
                    calls: calls.clone(),
                    fail,
                });
                drop(guard);
                assert_eq!(*calls.borrow(), ["enter", "leave"]);
            }
            fn error(calls: Rc<RefCell<Vec<&'static str>>>) -> io::Result<()> {
                let _guard = Guard::new(Fake { calls, fail: false })?;
                Err(io::Error::other("read failed"))
            }
            let calls = Rc::new(RefCell::new(Vec::new()));
            assert!(error(calls.clone()).is_err());
            assert_eq!(*calls.borrow(), ["enter", "leave"]);

            let calls = Rc::new(RefCell::new(Vec::new()));
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _guard = Guard::new(Fake {
                    calls: calls.clone(),
                    fail: false,
                })
                .unwrap();
                panic!("synthetic panic");
            }));
            assert_eq!(*calls.borrow(), ["enter", "leave"]);
        }
    }
}

#[cfg(unix)]
pub use unix::run;

#[cfg(not(unix))]
pub fn run(
    _cwd: &Path,
    _list: Option<&Path>,
    _initial: Dashboard,
    _all: bool,
    _ascii: bool,
    _eval: Option<&crate::eval::EvalMode>,
) -> io::Result<()> {
    Err(io::Error::other(
        "The live dashboard needs a Unix terminal. Use --once.",
    ))
}

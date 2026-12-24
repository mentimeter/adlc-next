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
    let known = match program.as_str() {
        "opencode" => flag == "--session",
        super::claude_code::PROGRAM => {
            flag == super::claude_code::RESUME_FLAG && super::claude_code::plain(session)
        }
        _ => false,
    };
    if !known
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
    // The program and its flag are fixed strings. Only the checked session id comes from the row.
    let (program, flag) = if open.command[0] == super::claude_code::PROGRAM {
        (super::claude_code::PROGRAM, super::claude_code::RESUME_FLAG)
    } else {
        ("opencode", "--session")
    };
    std::process::Command::new(program)
        .arg(flag)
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
            // Save the tab title on the terminal's title stack; `leave` puts it back.
            write!(out, "\x1b[22;0t\x1b[?1049h\x1b[?25l\x1b[H\x1b[2J")?;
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
                    write!(out, "\x1b[0m\x1b[?25h\x1b[?1049l\x1b[23;0t")?;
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

    /// The person already answered the dashboard's own y/n question.
    struct AnsweredInView;
    impl crate::stop::Confirm for AnsweredInView {
        fn confirm(&mut self, _text: &str) -> bool {
            true
        }
    }
    fn stop_one(row: &Row, eval: Option<&crate::eval::EvalMode>) -> Result<(), String> {
        let repo = crate::git::Repo {
            top: row.folder.clone().unwrap_or_else(|| row.common_dir.clone()),
            common_dir: row.common_dir.clone(),
            branch: row.branch.clone(),
        };
        crate::stop::stop_from_dashboard(&repo, &row.run, &mut AnsweredInView, eval)
            .map(|_| ())
            .map_err(|error| format!("{} {}", error.message, error.next))
    }
    fn stop(row: &Row, eval: Option<&crate::eval::EvalMode>) -> String {
        match stop_one(row, eval) {
            Ok(()) => format!(
                "Stopped the run on {}.",
                row.branch.as_deref().unwrap_or("(detached)")
            ),
            Err(error) => error,
        }
    }

    /// Stop each run in order. One result line names the stopped runs and the first failure.
    fn stop_all(rows: &[Row], eval: Option<&crate::eval::EvalMode>) -> String {
        if let [row] = rows {
            return stop(row, eval);
        }
        let mut stopped = vec![];
        let mut failed = vec![];
        for row in rows {
            match stop_one(row, eval) {
                Ok(()) => stopped.push(row.branch.as_deref().unwrap_or("(detached)")),
                Err(error) => failed.push(format!("#{}: {error}", row.n)),
            }
        }
        let mut message = format!("Stopped {} of {} runs", stopped.len(), rows.len());
        if !stopped.is_empty() {
            message.push_str(&format!(": {}", stopped.join(", ")));
        }
        message.push('.');
        if let Some(first) = failed.first() {
            message.push_str(&format!(" {first}"));
        }
        message
    }

    /// Overwrite the previous frame in place. A full clear can push the old frame
    /// into scrollback on some terminals, which shows as stacked copies. Lines are
    /// erased before they are written: erasing after a full-width line would also
    /// erase its last cell on some terminals.
    fn frame(screen: &str, cols: usize, rows: usize) -> String {
        let used: usize = screen
            .split("\r\n")
            .map(|line| super::super::view::line_height(line, cols))
            .sum();
        let mut out = format!("\x1b[H\x1b[2K{}", screen.replace("\r\n", "\r\n\x1b[2K"));
        if used < rows {
            out.push_str(&format!("\x1b[{};1H\x1b[J", used + 1));
        }
        out
    }

    fn open(row: &Row) -> String {
        let harness = if row.harness == Some(crate::claude_code::HARNESS) {
            "Claude Code"
        } else {
            "OpenCode"
        };
        match open_session(row) {
            Ok(status) if status.success() => "Session closed.".into(),
            Ok(status) => format!("Session exited with {status}. Check {harness} and try again."),
            Err(error) => format!(
                "Cannot open session: {error}. Check {harness} and the worktree, then try again."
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
        // The tab title last written, so an unchanged title is not sent again.
        let mut title: Option<String> = None;
        // OpenCode data loads on a worker so a slow server cannot delay keys or redraws.
        let mut known = std::collections::BTreeMap::new();
        let start_loading = |rows: &[super::super::Row]| {
            let ids = opencode::session_ids(rows);
            let watched = opencode::watched_ids(rows, &ids);
            let (sender, receiver) = mpsc::channel();
            thread::Builder::new()
                .name("dashboard-opencode".into())
                .spawn(move || {
                    let _ = sender.send(opencode::load(&ids, &watched));
                })
                .ok()
                .map(|_| receiver)
        };
        let mut loading = start_loading(&view.dashboard.runs);
        // Runs are collected on a worker too, so a slow or stuck file read cannot stop the
        // quit key. One collection runs at a time; it remembers the `all` it was asked for.
        let start_collecting = |all: bool| {
            let cwd = cwd.to_path_buf();
            let list = list.map(Path::to_path_buf);
            let (sender, receiver) = mpsc::channel();
            thread::Builder::new()
                .name("dashboard-collect".into())
                .spawn(move || {
                    let _ = sender.send(super::super::collect(&cwd, list.as_deref(), all, now()));
                })
                .ok()
                .map(|_| (receiver, all))
        };
        type Collected = Result<super::super::Dashboard, crate::refusal::Refusal>;
        let mut collecting: Option<(mpsc::Receiver<Collected>, bool)> = None;
        'main: loop {
            if let Some((receiver, all)) = &collecting {
                match receiver.try_recv() {
                    Ok(result) => {
                        if *all == view.all {
                            match result {
                                Ok(mut snapshot) => {
                                    opencode::apply(&mut snapshot.runs, &known);
                                    view.refresh(snapshot);
                                    loading =
                                        loading.or_else(|| start_loading(&view.dashboard.runs));
                                }
                                Err(error) => {
                                    view.message = format!("{} {}", error.message, error.next);
                                }
                            }
                            redraw = true;
                        } else {
                            // The view changed while this ran: collect again now.
                            last_refresh = Instant::now() - Duration::from_secs(2);
                        }
                        collecting = None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => collecting = None,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some(receiver) = &loading {
                match receiver.try_recv() {
                    Ok(result) => {
                        // No server clears names; a missed reply keeps the last known one.
                        match result {
                            Some(infos) => known.extend(infos),
                            None => known.clear(),
                        }
                        opencode::apply(&mut view.dashboard.runs, &known);
                        view.set_titles(opencode::titles(&known));
                        loading = None;
                        redraw = true;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => loading = None,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if redraw {
                let (rows, cols) = dimensions();
                let style = render::Style::from_env(true, ascii);
                let screen = view.draw(cols, rows, style);
                let tab = render::tab_title(&view.dashboard.runs, style);
                let _terminal_lock = lock_guard(&terminal.guard);
                let mut out = io::stdout().lock();
                if title.as_ref() != Some(&tab) {
                    write!(out, "\x1b]2;{tab}\x07")?;
                    title = Some(tab);
                }
                write!(out, "{}", frame(&screen, cols, rows))?;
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
            for key in key.into_iter().chain(decoder.queued()) {
                redraw = true;
                match view.handle(key) {
                    Action::None => {}
                    Action::Quit => break 'main,
                    Action::Open(row) => {
                        terminal.leave()?;
                        let message = open(&row);
                        terminal.enter()?;
                        // Leaving put the old tab title back, so write the title again.
                        title = None;
                        view.message = message;
                    }
                    Action::Stop(rows) => {
                        view.message = stop_all(&rows, eval);
                        last_refresh = Instant::now() - Duration::from_secs(2);
                    }
                }
            }
            if old_all != view.all {
                last_refresh = Instant::now() - Duration::from_secs(2);
            }
            if collecting.is_none() && last_refresh.elapsed() >= Duration::from_secs(2) {
                collecting = start_collecting(view.all);
                last_refresh = Instant::now();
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
        fn frames_overwrite_in_place_without_a_full_clear() {
            let drawn = frame("one\r\ntwo", 80, 24);
            assert_eq!(drawn, "\x1b[H\x1b[2Kone\r\n\x1b[2Ktwo\x1b[3;1H\x1b[J");
            assert!(!drawn.contains("\x1b[2J"));
            // A full screen has nothing left below it, and a full-width last line
            // must not be followed by an erase that can take its last cell.
            let full = frame(&format!("one\r\n{}", "x".repeat(80)), 80, 2);
            assert!(full.ends_with(&"x".repeat(80)), "{full:?}");
            // Wrapped lines count every terminal row they take.
            let wrapped = frame(&"x".repeat(81), 80, 24);
            assert!(wrapped.ends_with("\x1b[3;1H\x1b[J"), "{wrapped:?}");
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

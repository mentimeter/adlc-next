//! The clock that product code reads. Production uses the system clock. A test installs a
//! [`Manual`] clock on its thread and moves it forward.
use std::cell::RefCell;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

thread_local! {
    static ACTIVE: RefCell<Option<Manual>> = const { RefCell::new(None) };
}

struct State {
    inner: Mutex<Inner>,
    changed: Condvar,
}

struct Inner {
    instant: Instant,
    system: SystemTime,
}

/// A manual clock for tests. Clones share one clock, so a helper thread can move the clock
/// that the test thread reads. `advance` moves both the monotonic and the system time.
#[derive(Clone)]
pub struct Manual {
    state: Arc<State>,
}

impl Default for Manual {
    fn default() -> Self {
        Self::new()
    }
}

impl Manual {
    /// A manual clock that starts at the real current time.
    #[expect(
        clippy::disallowed_methods,
        reason = "the shared clock itself seeds a manual clock from the system clock"
    )]
    pub fn new() -> Self {
        Self {
            state: Arc::new(State {
                inner: Mutex::new(Inner {
                    instant: Instant::now(),
                    system: SystemTime::now(),
                }),
                changed: Condvar::new(),
            }),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.state
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Moves the manual clock forward by `by`.
    pub fn advance(&self, by: Duration) {
        let mut inner = self.inner();
        inner.instant += by;
        inner.system += by;
        drop(inner);
        self.state.changed.notify_all();
    }

    /// Sets the system time that [`system_now`] and [`now_ms`] return.
    pub fn set_system(&self, time: SystemTime) {
        self.inner().system = time;
        self.state.changed.notify_all();
    }

    /// Installs this clock for the current thread. The returned guard restores the clock
    /// that was active before, also on unwind.
    pub fn install(&self) -> ManualGuard {
        let previous = ACTIVE.replace(Some(self.clone()));
        ManualGuard { previous }
    }

    fn now(&self) -> Instant {
        self.inner().instant
    }

    fn system_now(&self) -> SystemTime {
        self.inner().system
    }
}

/// Restores the clock that was active before [`Manual::install`].
pub struct ManualGuard {
    previous: Option<Manual>,
}

impl Drop for ManualGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        ACTIVE.replace(previous);
    }
}

/// The manual clock of this thread, if one is installed.
pub fn current() -> Option<Manual> {
    ACTIVE.with(|active| active.borrow().clone())
}

/// Wraps `f` so that a thread that runs it reads the same manual clock as this thread.
pub fn carried<F, T>(f: F) -> impl FnOnce() -> T
where
    F: FnOnce() -> T,
{
    let clock = current();
    move || {
        let _guard = clock.as_ref().map(Manual::install);
        f()
    }
}

/// The current monotonic time.
#[expect(
    clippy::disallowed_methods,
    reason = "the shared clock itself reads the system clock when no manual clock is installed"
)]
pub fn now() -> Instant {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map_or_else(Instant::now, Manual::now)
    })
}

/// The current system time.
#[expect(
    clippy::disallowed_methods,
    reason = "the shared clock itself reads the system clock when no manual clock is installed"
)]
pub fn system_now() -> SystemTime {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map_or_else(SystemTime::now, Manual::system_now)
    })
}

/// Milliseconds since the Unix epoch, or 0 before it.
pub fn now_ms() -> u64 {
    system_now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

/// The time since `start` by this clock.
pub fn since(start: Instant) -> Duration {
    now().saturating_duration_since(start)
}

/// The most time a wait on an outside event may sleep before it reads the clock again.
pub fn poll_slice(remaining: Duration) -> Duration {
    if current().is_some() {
        remaining.min(Duration::from_millis(5))
    } else {
        remaining
    }
}

/// Waits until this clock reaches `deadline`. With a manual clock, a helper thread moves
/// the clock forward.
#[expect(
    clippy::disallowed_methods,
    reason = "the shared clock itself waits on the real system clock when no manual clock is installed"
)]
pub fn wait_until(deadline: Instant) {
    let manual = current();
    if let Some(manual) = manual {
        let mut inner = manual.inner();
        while inner.instant < deadline {
            inner = manual
                .state
                .changed
                .wait(inner)
                .unwrap_or_else(PoisonError::into_inner);
        }
        return;
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if !remaining.is_zero() {
        std::thread::sleep(remaining);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_clock_moves_both_times_and_restores_the_real_clock() {
        let real_before = Instant::now();
        let manual = Manual::new();
        let base_instant = {
            let _guard = manual.install();
            let base_instant = now();
            let base_system = system_now();
            assert_eq!(now(), base_instant);
            assert_eq!(system_now(), base_system);
            manual.advance(Duration::from_secs(90));
            assert_eq!(now(), base_instant + Duration::from_secs(90));
            assert_eq!(system_now(), base_system + Duration::from_secs(90));
            assert_eq!(
                now_ms(),
                (base_system + Duration::from_secs(90))
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64
            );
            let fixed = UNIX_EPOCH + Duration::from_secs(1_000_000);
            manual.set_system(fixed);
            assert_eq!(system_now(), fixed);
            assert_eq!(now_ms(), 1_000_000_000);
            base_instant
        };
        assert!(now() >= real_before);
        assert_ne!(now(), base_instant + Duration::from_secs(90));
    }

    #[test]
    fn wait_until_wakes_when_another_thread_advances_the_shared_clock() {
        let manual = Manual::new();
        let _guard = manual.install();
        let deadline = now() + Duration::from_secs(30);
        let helper = manual.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            helper.advance(Duration::from_secs(30));
        });
        wait_until(deadline);
        assert_eq!(now(), deadline);
        thread.join().unwrap();
    }
}

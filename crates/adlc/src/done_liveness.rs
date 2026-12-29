//! A fresh challenge proves that the exact `done` guard was active during a probe.
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

#[cfg(target_os = "linux")]
mod pending;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)] // Stable std lacks nonblocking connect and kernel peer PID queries.
mod socket;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Stable std lacks the process-start identity query.
mod loopback;
/// How long one liveness probe, and one client at the responder, may take.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const PROBE_LIMIT: std::time::Duration = std::time::Duration::from_millis(250);
/// How long the guard waits for its responder to start, and to stop.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const THREAD_LIMIT: std::time::Duration = std::time::Duration::from_millis(250);

/// Reads a limit. A test build can change it with `ADLC_NEXT_TEST_LIMITS`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn limit(name: &str, fallback: std::time::Duration) -> std::time::Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration(name, fallback)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        let _ = name;
        fallback
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn probe_limit() -> std::time::Duration {
    limit("liveness-probe", PROBE_LIMIT)
}

#[cfg(test)]
thread_local! {
    static HIDE_PROCESS_START: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(target_os = "linux")]
    static TEST_ROOTS: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
    #[cfg(target_os = "macos")]
    static DENY_LOOPBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(target_os = "macos")]
    static DENY_RANDOM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn without_process_start<T>(f: impl FnOnce() -> T) -> T {
    HIDE_PROCESS_START.with(|hidden| {
        hidden.set(true);
        struct Restore<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _restore = Restore(hidden);
        f()
    })
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn with_socket_roots<T>(roots: Vec<PathBuf>, f: impl FnOnce() -> T) -> T {
    TEST_ROOTS.with(|slot| {
        let previous = slot.replace(Some(roots));
        struct Restore<'a>(
            &'a std::cell::RefCell<Option<Vec<PathBuf>>>,
            Option<Vec<PathBuf>>,
        );
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.replace(self.1.take());
            }
        }
        let _restore = Restore(slot, previous);
        f()
    })
}

#[cfg(target_os = "linux")]
fn endpoint(id: &str, dir: &Path, start: u64) -> Option<socket::Endpoint> {
    #[cfg(test)]
    if let Some(roots) = TEST_ROOTS.with(|roots| roots.borrow().clone()) {
        return roots
            .into_iter()
            .find_map(|root| socket::Endpoint::bind(id, &root, dir, start).ok());
    }
    socket::roots().find_map(|root| socket::Endpoint::bind(id, &root, dir, start).ok())
}

pub(crate) fn owner_start(pid: u32) -> Option<u64> {
    #[cfg(test)]
    if HIDE_PROCESS_START.with(std::cell::Cell::get) {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        socket::owner_start(pid)
    }
    #[cfg(target_os = "macos")]
    {
        loopback::owner_start(pid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

fn locals() -> &'static Mutex<BTreeMap<String, Weak<Activity>>> {
    static LOCALS: OnceLock<Mutex<BTreeMap<String, Weak<Activity>>>> = OnceLock::new();
    LOCALS.get_or_init(Default::default)
}

fn try_locals() -> Option<MutexGuard<'static, BTreeMap<String, Weak<Activity>>>> {
    match locals().try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

#[cfg(test)]
pub(crate) fn while_registry_busy(f: impl FnOnce()) {
    let _guard = locals()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f();
}

struct Activity {
    active: AtomicBool,
    digest: OnceLock<[u8; 32]>,
    #[cfg(target_os = "linux")]
    socket_identity: OnceLock<(u64, u64)>,
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    clients: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    evictions: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, target_os = "macos"))]
    hold_clients: AtomicBool,
}

/// Owned by the `done` guard, not by the responder thread.
pub(crate) struct Liveness {
    id: String,
    dir: PathBuf,
    owner_start: Option<u64>,
    activity: Arc<Activity>,
    #[cfg(target_os = "linux")]
    root: Option<PathBuf>,
    #[cfg(target_os = "macos")]
    port: Option<u16>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    stopped: Option<std::sync::mpsc::Receiver<()>>,
    #[cfg(target_os = "macos")]
    public: Option<String>,
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) listener: Option<std::os::unix::net::UnixListener>,
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) listener: Option<std::net::TcpListener>,
}

impl Liveness {
    pub(crate) fn acquire(dir: &Path) -> io::Result<Self> {
        #[cfg(target_os = "macos")]
        let id = match liveness_random() {
            Ok(bytes) => adlc_evidence::lower_hex(&bytes),
            Err(_) => {
                // A failed OS RNG cannot produce cross-process proof. Use an invalid
                // per-process id so the check may run but no marker can claim liveness.
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                format!("unavailable-{}", NEXT.fetch_add(1, Ordering::Relaxed))
            }
        };
        #[cfg(not(target_os = "macos"))]
        let id = adlc_evidence::lower_hex(&crate::forward::random()?);
        let activity = Arc::new(Activity {
            active: AtomicBool::new(true),
            digest: OnceLock::new(),
            #[cfg(target_os = "linux")]
            socket_identity: OnceLock::new(),
            #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
            clients: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
            evictions: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, target_os = "macos"))]
            hold_clients: AtomicBool::new(false),
        });
        let mut locals = locals()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if locals.contains_key(&id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A done liveness identity already exists; retry done",
            ));
        }
        locals.insert(id.clone(), Arc::downgrade(&activity));
        drop(locals);
        let held = Self {
            id,
            dir: dir.to_path_buf(),
            owner_start: owner_start(std::process::id()),
            activity,
            #[cfg(target_os = "linux")]
            root: None,
            #[cfg(target_os = "macos")]
            port: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            stopped: None,
            #[cfg(target_os = "macos")]
            public: None,
            #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
            listener: None,
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let mut held = held;
        #[cfg(target_os = "linux")]
        if let Some(start) = held.owner_start
            && let Some(bound) = endpoint(&held.id, dir, start)
        {
            held.start(bound);
        }
        #[cfg(target_os = "macos")]
        if valid_id(&held.id)
            && held.owner_start.is_some()
            && let Ok(bound) = loopback::bind()
        {
            held.start(bound);
        }
        Ok(held)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn start(
        &mut self,
        #[cfg(target_os = "linux")] bound: socket::Endpoint,
        #[cfg(target_os = "macos")] bound: std::net::TcpListener,
    ) {
        #[cfg(target_os = "macos")]
        let Ok(addr) = bound.local_addr() else { return };
        #[cfg(target_os = "linux")]
        let root = bound.root().to_path_buf();
        #[cfg(target_os = "linux")]
        let identity = bound.identity;
        #[cfg(target_os = "linux")]
        let Ok(listener) = bound.listener.try_clone() else {
            return;
        };
        #[cfg(all(test, target_os = "linux"))]
        let fixture = bound.listener.try_clone().ok();
        #[cfg(all(test, target_os = "macos"))]
        let fixture = bound.try_clone().ok();
        let proof = Arc::clone(&self.activity);
        let (done, stopped) = std::sync::mpsc::sync_channel(1);
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("done-liveness".into())
            .spawn(move || {
                // Keep the private key inside the responder thread. No key is sent with any FD.
                #[cfg(target_os = "macos")]
                let Ok((key, bytes)) = loopback::apple_key::Key::generate() else {
                    return;
                };
                #[cfg(target_os = "macos")]
                let public = adlc_evidence::lower_hex(&bytes);
                #[cfg(target_os = "linux")]
                let public = ();
                if ready.send(public).is_err() {
                    return;
                }
                #[cfg(target_os = "linux")]
                {
                    socket::serve(listener, &proof);
                    drop(bound);
                }
                #[cfg(target_os = "macos")]
                loopback::serve(bound, &proof, key);
                let _ = done.send(());
            })
            .is_err()
        {
            return;
        }
        let Ok(public) = started.recv_timeout(limit("liveness-start", THREAD_LIMIT)) else {
            return;
        };
        #[cfg(target_os = "linux")]
        let () = public;
        #[cfg(target_os = "macos")]
        {
            self.public = Some(public);
        }
        #[cfg(test)]
        {
            self.listener = fixture;
        }
        #[cfg(target_os = "linux")]
        {
            self.root = Some(root);
            let _ = self.activity.socket_identity.set(identity);
        }
        #[cfg(target_os = "macos")]
        {
            self.port = Some(addr.port());
        }
        self.stopped = Some(stopped);
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn process_start(&self) -> Option<u64> {
        self.owner_start
    }

    pub(crate) fn socket_root(&self) -> Option<&Path> {
        #[cfg(target_os = "linux")]
        {
            self.root.as_deref()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    pub(crate) fn socket_port(&self) -> Option<u16> {
        #[cfg(target_os = "macos")]
        {
            self.port
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    pub(crate) fn socket_key(&self) -> Option<&str> {
        #[cfg(target_os = "macos")]
        {
            self.public.as_deref()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn hold_idle_clients(&self, hold: bool) {
        self.activity.hold_clients.store(hold, Ordering::SeqCst);
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn socket_counts(&self) -> (usize, usize) {
        (
            self.activity.clients.load(Ordering::SeqCst),
            self.activity.evictions.load(Ordering::SeqCst),
        )
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn challenge_socket(&self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            socket::challenge(
                self.root.as_deref().unwrap(),
                &self.id,
                std::process::id(),
                self.owner_start.unwrap(),
                *self.activity.digest.get().unwrap(),
            )
        }
        #[cfg(target_os = "macos")]
        {
            loopback::challenge(
                self.port.unwrap(),
                std::process::id(),
                self.owner_start.unwrap(),
                *self.activity.digest.get().unwrap(),
                self.public.as_deref().unwrap(),
            )
        }
    }

    /// Only the immutable bytes published by this guard can authorize a response.
    pub(crate) fn bind(&self, marker: &[u8]) -> io::Result<()> {
        self.activity
            .digest
            .set(marker_digest(&self.dir, marker)?)
            .map_err(|_| io::Error::other("The done liveness proof is already bound"))
    }
}

impl Drop for Liveness {
    fn drop(&mut self) {
        // Revoke first. Neither filesystem cleanup nor thread shutdown is needed for this.
        self.activity.active.store(false, Ordering::SeqCst);
        // Let the responder remove its endpoint before a short-lived CLI exits, but
        // never wait indefinitely for a stalled filesystem or responder.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            if let Some(stopped) = self.stopped.take() {
                let _ = stopped.recv_timeout(limit("liveness-stop", THREAD_LIMIT));
            }
        }
        locals()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn marker_digest(dir: &Path, marker: &[u8]) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    // The endpoint is outside the run directory. Do not let a copied marker lend proof
    // to a different run, even when the whole JSON is unchanged.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::MetadataExt;
        let info = std::fs::metadata(dir)?;
        hash.update(info.dev().to_be_bytes());
        hash.update(info.ino().to_be_bytes());
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let path = dir.as_os_str().as_encoded_bytes();
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path);
    }
    hash.update(marker);
    Ok(hash.finalize().into())
}

pub(crate) struct Probe<'a> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    id: String,
    dir: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pid: u32,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    start: Option<u64>,
    #[cfg(target_os = "linux")]
    root: Option<&'a Path>,
    #[cfg(target_os = "macos")]
    port: Option<u16>,
    #[cfg(target_os = "macos")]
    public: Option<&'a str>,
    digest: [u8; 32],
    marker: &'a [u8],
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    local: bool,
    activity: Option<Arc<Activity>>,
}

impl<'a> Probe<'a> {
    pub(crate) fn open(
        dir: &Path,
        id: &str,
        pid: u32,
        start: Option<u64>,
        root: Option<&'a Path>,
        endpoint: (Option<u16>, Option<&'a str>),
        marker: &'a [u8],
    ) -> Option<Self> {
        let (port, public) = endpoint;
        if !valid_id(id) || pid == 0 {
            return None;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = start;
        #[cfg(not(target_os = "linux"))]
        let _ = root;
        #[cfg(not(target_os = "macos"))]
        let _ = (port, public);
        // Never hold the registry across a filesystem or socket operation.
        let activity = try_locals()?.get(id).and_then(Weak::upgrade);
        let local = activity.is_some();
        if local != (pid == std::process::id()) {
            return None;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        if !local {
            return None;
        }
        Some(Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            id: id.into(),
            dir: dir.to_path_buf(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            pid,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            start,
            #[cfg(target_os = "linux")]
            root,
            #[cfg(target_os = "macos")]
            port,
            #[cfg(target_os = "macos")]
            public,
            digest: marker_digest(dir, marker).ok()?,
            marker,
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            local,
            activity,
        })
    }

    pub(crate) fn is_live(&self) -> bool {
        if marker_digest(&self.dir, self.marker).ok() != Some(self.digest) {
            return false;
        }
        if let Some(activity) = &self.activity
            && (activity.digest.get() != Some(&self.digest)
                || !activity.active.load(Ordering::SeqCst))
        {
            return false;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(activity) = &self.activity {
            #[cfg(target_os = "linux")]
            if let Some(root) = self.root {
                let Some(expected) = activity.socket_identity.get().copied() else {
                    return false;
                };
                if socket::socket_identity(&socket::path_at(root, &self.id)).ok() != Some(expected)
                {
                    return false;
                }
            }
            return activity.active.load(Ordering::SeqCst);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            #[cfg(target_os = "linux")]
            let live = self.start.zip(self.root).is_some_and(|(start, root)| {
                socket::challenge(root, &self.id, self.pid, start, self.digest).is_ok()
            });
            #[cfg(target_os = "macos")]
            let live = self.start.zip(self.port).zip(self.public).is_some_and(
                |((start, port), public)| {
                    loopback::challenge(port, self.pid, start, self.digest, public).is_ok()
                },
            );
            if !live || marker_digest(&self.dir, self.marker).ok() != Some(self.digest) {
                return false;
            }
            // Another local call may have started while the foreign socket was queried.
            try_locals().is_some_and(|locals| !locals.contains_key(&self.id))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            self.local
        }
    }
}

pub(crate) fn retain_cleanup(dir: &Path, marker: &serde_json::Value) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        pending::record(dir, marker)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, marker);
        Ok(())
    }
}

pub(crate) fn sweep_cleanup(dir: &Path) {
    #[cfg(target_os = "linux")]
    pending::sweep(dir);
    #[cfg(not(target_os = "linux"))]
    let _ = dir;
}

#[cfg(target_os = "linux")]
fn root_matches(marker: &serde_json::Value) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let Some(root) = marker["socketRoot"].as_str() else {
            return false;
        };
        let Some((device, inode)) = marker["rootDevice"]
            .as_u64()
            .zip(marker["rootInode"].as_u64())
        else {
            return false;
        };
        Path::new(root).is_absolute()
            && std::fs::metadata(root)
                .is_ok_and(|meta| meta.is_dir() && (meta.dev(), meta.ino()) == (device, inode))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = marker;
        false
    }
}

#[cfg(target_os = "linux")]
fn endpoint_gone(marker: &serde_json::Value) -> bool {
    #[cfg(target_os = "linux")]
    {
        let (Some(root), Some(id)) = (marker["socketRoot"].as_str(), marker["livenessId"].as_str())
        else {
            return false;
        };
        valid_id(id) && root_matches(marker) && socket::endpoint_gone(Path::new(root), id)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = marker;
        false
    }
}

pub(crate) fn reap(dir: &Path, marker: &serde_json::Value) {
    #[cfg(target_os = "linux")]
    if let (Some(root), Some(id), Some(pid), Some(start)) = (
        marker["socketRoot"].as_str(),
        marker["livenessId"].as_str(),
        marker["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok()),
        marker["processStart"].as_u64(),
    ) {
        socket::reap(Path::new(root), id, pid, start, dir);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (dir, marker);
}

#[cfg(target_os = "macos")]
fn liveness_random() -> io::Result<[u8; 32]> {
    #[cfg(test)]
    if DENY_RANDOM.with(std::cell::Cell::get) {
        return Err(io::Error::other("Synthetic random source failure"));
    }
    crate::forward::random()
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn without_liveness_random<T>(f: impl FnOnce() -> T) -> T {
    DENY_RANDOM.with(|slot| {
        let previous = slot.replace(true);
        struct Restore<'a>(&'a std::cell::Cell<bool>, bool);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let _restore = Restore(slot, previous);
        f()
    })
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn without_loopback<T>(f: impl FnOnce() -> T) -> T {
    DENY_LOOPBACK.with(|slot| {
        let previous = slot.replace(true);
        struct Restore<'a>(&'a std::cell::Cell<bool>, bool);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let _restore = Restore(slot, previous);
        f()
    })
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn wrong_socket_signer() -> impl Fn(&[u8]) -> Vec<u8> {
    let (key, _) = loopback::apple_key::Key::generate().unwrap();
    move |request| key.sign(request).to_vec()
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn socket_path(marker: &serde_json::Value) -> PathBuf {
    socket::path_at(
        Path::new(marker["socketRoot"].as_str().expect("socket root")),
        marker["livenessId"].as_str().expect("liveness id"),
    )
}

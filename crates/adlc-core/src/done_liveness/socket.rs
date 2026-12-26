//! Short per-call Unix sockets. Every challenge has a fresh nonce and a fixed deadline.
use super::{Activity, valid_id};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

mod linux_sender;

const DEADLINE: Duration = Duration::from_millis(250);
const POLL_SLICE: Duration = Duration::from_millis(10);
const MESSAGE: usize = 64;
const MAX_CLIENTS: usize = 8;

pub(super) fn path_at(root: &Path, id: &str) -> PathBuf {
    // 128 random bits leave room for the runtime root in sockaddr_un.
    root.join(format!("adlc-live-{}", &id[..32])).join("s")
}

pub(super) fn roots() -> impl Iterator<Item = PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .into_iter()
        // scratch: allow: production liveness runtime directory, removed on endpoint drop.
        .chain([std::env::temp_dir(), PathBuf::from("/tmp")])
}

fn address_fits(path: &Path) -> bool {
    // Darwin has a 104-byte sun_path; Linux allows 108 bytes.
    path.is_absolute()
        && path.as_os_str().as_bytes().len() < 104
        && !path.as_os_str().as_bytes().contains(&0)
}

pub(super) struct Endpoint {
    pub(super) listener: UnixListener,
    path: PathBuf,
    pub(super) identity: (u64, u64),
    origin: Option<(u64, u64)>,
}

impl Endpoint {
    pub(super) fn bind(id: &str, root: &Path, run_dir: &Path, start: u64) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let metadata = fs::metadata(&root)?;
        // SAFETY: geteuid has no arguments and returns this process's effective user id.
        let user_number = unsafe { libc::geteuid() };
        if !metadata.is_dir()
            || (metadata.uid() != user_number && metadata.uid() != 0)
            || (metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Done socket root is not private or sticky",
            ));
        }
        let path = path_at(&root, id);
        if root.to_str().is_none() || !address_fits(&path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Done socket root is not supported",
            ));
        }
        let parent = path.parent().expect("socket parent");
        // Persist the cleanup identity before any socket can survive a crash. The
        // origin record below remains the authority for deleting an endpoint.
        let candidate = serde_json::json!({"socketRoot":root, "livenessId":id,
            "pid":std::process::id(), "processStart":start});
        super::pending::record(run_dir, &candidate)?;
        // A pending record can be swept only while this call holds the run lock.
        // There is no socket, or private directory, before the record is durable.
        fs::DirBuilder::new().mode(0o700).create(parent)?;
        let listener = match UnixListener::bind(&path) {
            Ok(listener) => listener,
            Err(error) => {
                let _ = fs::remove_dir(parent);
                return Err(error);
            }
        };
        if let Err(error) = listener.set_nonblocking(true) {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_dir(parent);
            return Err(error);
        }
        let identity = match socket_identity(&path) {
            Ok(identity) => identity,
            Err(error) => {
                let _ = fs::remove_file(&path);
                let _ = fs::remove_dir(parent);
                return Err(error);
            }
        };
        // A private, create-new origin record binds the full generation and endpoint
        // identity. The pending record remains even if this write is interrupted.
        let origin_path = parent.join("origin");
        #[cfg(test)]
        let inject_failure = match std::env::var("ADLC_TEST_DONE_CRASH_ORIGIN").as_deref() {
            Ok("before") => std::process::exit(17),
            Ok("write-failure") => {
                fs::create_dir(&origin_path)?;
                true
            }
            _ => false,
        };
        let mut origin = None;
        let result = (|| -> io::Result<()> {
            let provenance =
                origin_record(&root, id, std::process::id(), start, run_dir, identity)?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&origin_path)?;
            let meta = file.metadata()?;
            origin = Some((meta.dev(), meta.ino()));
            file.write_all(provenance.as_bytes())?;
            file.sync_all()?;
            adlc_evidence::sync_dir(parent);
            Ok(())
        })();
        let endpoint = Self {
            listener,
            path,
            identity,
            origin,
        };
        #[cfg(test)]
        if inject_failure
            && result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists)
        {
            std::process::exit(17);
        }
        result?;
        Ok(endpoint)
    }

    pub(super) fn root(&self) -> &Path {
        self.path
            .parent()
            .and_then(Path::parent)
            .expect("socket root")
    }
}

pub(super) fn serve(listener: UnixListener, activity: &Activity) {
    let digest = loop {
        if !activity.active.load(Ordering::SeqCst) {
            return;
        }
        if let Some(digest) = activity.digest.get() {
            break digest;
        }
        std::thread::sleep(POLL_SLICE);
    };
    let mut clients = Vec::new();
    while activity.active.load(Ordering::SeqCst) {
        for _ in 0..MAX_CLIENTS {
            match listener.accept() {
                Ok((stream, _)) if stream.set_nonblocking(true).is_ok() => {
                    let full = clients.len() == MAX_CLIENTS;
                    if full {
                        // Evict the oldest unfinished request first. A full set of silent
                        // clients cannot keep a newly accepted probe in the queue.
                        let victim = clients
                            .iter()
                            .position(|(_, _, read, _)| *read < MESSAGE)
                            .unwrap_or(0);
                        clients.remove(victim);
                        #[cfg(test)]
                        activity.evictions.fetch_add(1, Ordering::SeqCst);
                    }
                    clients.push((
                        stream,
                        [0u8; MESSAGE],
                        0,
                        adlc_base::clock::now() + DEADLINE,
                    ));
                    if full {
                        break;
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            }
        }
        clients.retain_mut(|(stream, request, read, until)| {
            if adlc_base::clock::now() >= *until {
                return false;
            }
            if *read == MESSAGE {
                // Keep the peer attached until the client has checked its PID after the
                // response. The deadline also evicts clients that never close.
                return matches!(stream.read(&mut [0u8; 1]), Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted));
            }
            match stream.read(&mut request[*read..]) {
                Ok(0) => false,
                Ok(n) => {
                    *read += n;
                    if *read != MESSAGE {
                        return true;
                    }
                    if request[32..] == digest[..] && activity.active.load(Ordering::SeqCst) {
                        // Fixed-size response to an empty send buffer. A partial or failed
                        // nonblocking write is no proof; never wait behind this client.
                        let reply = *request;
                        if !activity.active.load(Ordering::SeqCst) { return false; }
                        return matches!(stream.write(&reply), Ok(n) if n == reply.len());
                    }
                    false
                }
                Err(error) => matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ),
            }
        });
        #[cfg(test)]
        activity.clients.store(clients.len(), Ordering::SeqCst);
        if clients.is_empty() {
            let _ = wait(
                listener.as_raw_fd(),
                libc::POLLIN,
                adlc_base::clock::now() + POLL_SLICE,
            );
        } else {
            // Revisit every pending client and newly queued connections on the next pass.
            std::thread::sleep(POLL_SLICE);
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        // Only clean up the endpoint that this call created. Keep its provenance
        // if removing the socket failed, so locked recovery can retry safely.
        let gone = match socket_identity(&self.path) {
            Ok(identity) if identity == self.identity => fs::remove_file(&self.path).is_ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            _ => false,
        };
        if gone && let Some(parent) = self.path.parent() {
            let origin = parent.join("origin");
            if let Some(expected) = self.origin
                && fs::symlink_metadata(&origin)
                    .is_ok_and(|meta| (meta.dev(), meta.ino()) == expected)
            {
                let _ = fs::remove_file(origin);
            }
            let _ = fs::remove_dir(parent);
        }
    }
}

fn origin_record(
    root: &Path,
    id: &str,
    pid: u32,
    start: u64,
    run_dir: &Path,
    socket: (u64, u64),
) -> io::Result<String> {
    let socket_meta = fs::symlink_metadata(path_at(root, id))?;
    let root = fs::metadata(root)?;
    let run = fs::metadata(run_dir)?;
    Ok(format!(
        "{id} {pid} {start} {} {} {} {} {} {} {} {} {:?}",
        root.dev(),
        root.ino(),
        run.dev(),
        run.ino(),
        socket.0,
        socket.1,
        socket_meta.mtime(),
        socket_meta.mtime_nsec(),
        socket_meta.created().ok()
    ))
}

// Validate the complete saved origin when the socket metadata is no longer available.
fn absent_origin_matches(
    contents: &str,
    root: &Path,
    id: &str,
    pid: u32,
    start: u64,
    run_dir: &Path,
) -> bool {
    let (Ok(root), Ok(run)) = (fs::metadata(root), fs::metadata(run_dir)) else {
        return false;
    };
    let prefix = format!(
        "{id} {pid} {start} {} {} {} {} ",
        root.dev(),
        root.ino(),
        run.dev(),
        run.ino()
    );
    let Some(rest) = contents.strip_prefix(&prefix) else {
        return false;
    };
    let mut parts = rest.splitn(5, ' ');
    if parts.next().and_then(|s| s.parse::<u64>().ok()).is_none()
        || parts.next().and_then(|s| s.parse::<u64>().ok()).is_none()
        || parts.next().and_then(|s| s.parse::<i64>().ok()).is_none()
        || !parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|n| (0..1_000_000_000).contains(&n))
    {
        return false;
    }
    let Some(created) = parts.next() else {
        return false;
    };
    if created == "None" {
        return true;
    }
    let Some(inner) = created
        .strip_prefix("Some(SystemTime { tv_sec: ")
        .and_then(|s| s.strip_suffix(" })"))
    else {
        return false;
    };
    let Some((seconds, nanos)) = inner.split_once(", tv_nsec: ") else {
        return false;
    };
    seconds.parse::<i64>().is_ok() && nanos.parse::<u32>().is_ok_and(|n| n < 1_000_000_000)
}

pub(super) fn endpoint_gone(root: &Path, id: &str) -> bool {
    let path = path_at(root, id);
    if !address_fits(&path) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    matches!(fs::symlink_metadata(parent), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

pub(super) fn reap(root: &Path, id: &str, pid: u32, start: u64, run_dir: &Path) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid <= 0 || !valid_id(id) {
        return;
    }
    // SAFETY: signal zero queries this positive PID; it does not signal the process.
    if unsafe { libc::kill(pid, 0) } != -1
        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    {
        return;
    }
    let path = path_at(root, id);
    let parent = path.parent().expect("socket parent");
    // SAFETY: geteuid has no arguments and returns the current effective user id.
    let user_number = unsafe { libc::geteuid() };
    if !address_fits(&path) {
        return;
    }
    let Ok(parent_meta) = fs::symlink_metadata(parent) else {
        return;
    };
    if !parent_meta.is_dir() || parent_meta.uid() != user_number || parent_meta.mode() & 0o077 != 0
    {
        return;
    }
    let identity = match socket_identity(&path) {
        Ok(identity) => Some(identity),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return,
    };
    let origin = parent.join("origin");
    let Ok(origin_meta) = fs::symlink_metadata(&origin) else {
        return;
    };
    if !origin_meta.is_file()
        || origin_meta.uid() != user_number
        || origin_meta.nlink() != 1
        || origin_meta.mode() & 0o077 != 0
    {
        return;
    }
    let mut contents = String::new();
    let Ok(file) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&origin)
    else {
        return;
    };
    let Ok(opened) = file.metadata() else { return };
    if (opened.dev(), opened.ino()) != (origin_meta.dev(), origin_meta.ino())
        || file.take(512).read_to_string(&mut contents).is_err()
    {
        return;
    }
    let verified = match identity {
        Some(identity) => origin_record(root, id, pid as u32, start, run_dir, identity)
            .is_ok_and(|expected| contents == expected),
        None => absent_origin_matches(&contents, root, id, pid as u32, start, run_dir),
    };
    if !verified {
        return;
    }
    let unchanged = || {
        fs::symlink_metadata(parent)
            .is_ok_and(|meta| (meta.dev(), meta.ino()) == (parent_meta.dev(), parent_meta.ino()))
            && fs::symlink_metadata(&origin).is_ok_and(|meta| {
                (meta.dev(), meta.ino()) == (origin_meta.dev(), origin_meta.ino())
            })
    };
    // A listener can outlive the named process, or belong to a different PID namespace.
    // Neither an error other than refusal nor a reachable listener allows cleanup.
    if let Some(identity) = identity
        && (connect(&path, adlc_base::clock::now())
            .err()
            .and_then(|e| e.raw_os_error())
            != Some(libc::ECONNREFUSED)
            || socket_identity(&path).ok() != Some(identity)
            || !unchanged()
            || fs::remove_file(&path).is_err())
    {
        return;
    }
    // Recheck the absence as well as both path identities before removing provenance.
    if unchanged()
        && matches!(fs::symlink_metadata(&path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        && fs::remove_file(&origin).is_ok()
        && fs::symlink_metadata(parent)
            .is_ok_and(|meta| (meta.dev(), meta.ino()) == (parent_meta.dev(), parent_meta.ino()))
    {
        let _ = fs::remove_dir(parent);
    }
}

pub(super) fn socket_identity(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.nlink() != 1 {
        return Err(io::Error::other("The done socket changed"));
    }
    Ok((meta.dev(), meta.ino()))
}

pub(super) fn challenge(
    root: &Path,
    id: &str,
    pid: u32,
    start: u64,
    digest: [u8; 32],
) -> io::Result<()> {
    if !valid_id(id) || !root.is_absolute() || owner_start(pid) != Some(start) {
        return Err(io::Error::other("The done process identity is uncertain"));
    }
    let deadline = adlc_base::clock::now() + DEADLINE;
    let path = path_at(root, id);
    let identity = socket_identity(&path)?;
    let mut stream = connect(&path, deadline)?;
    if peer_pid(&stream)? != pid || owner_start(pid) != Some(start) {
        return Err(io::Error::other("The done socket owner is uncertain"));
    }
    let mut request = [0u8; MESSAGE];
    request[..32].copy_from_slice(&crate::forward::random()?);
    request[32..].copy_from_slice(&digest);
    linux_sender::enable(&stream)?;
    transfer_write(&mut stream, &request, deadline)?;
    let mut reply = [0u8; MESSAGE];
    linux_sender::read(&stream, &mut reply, pid, deadline)?;
    if reply != request {
        return Err(io::Error::other("The done challenge is uncertain"));
    }
    if owner_start(pid) != Some(start)
        || socket_identity(&path)? != identity
        || adlc_base::clock::now() >= deadline
    {
        return Err(io::Error::other("The done challenge is uncertain"));
    }
    Ok(())
}

fn wait(fd: i32, events: i16, deadline: Instant) -> io::Result<()> {
    loop {
        let left = deadline.saturating_duration_since(adlc_base::clock::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Done liveness probe timed out",
            ));
        }
        let mut poll = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let timeout = left.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
        // SAFETY: poll points to one initialized pollfd for the duration of the system call.
        let result = unsafe { libc::poll(&mut poll, 1, timeout) };
        if result > 0 {
            return Ok(());
        }
        if result == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Done liveness probe timed out",
            ));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn transfer_write(stream: &mut UnixStream, mut bytes: &[u8], deadline: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        match stream.write(bytes) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "Done proof ended")),
            Ok(n) => bytes = &bytes[n..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait(stream.as_raw_fd(), libc::POLLOUT, deadline)?
            }
            Err(error) => return Err(error),
        }
        if adlc_base::clock::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Done liveness probe timed out",
            ));
        }
    }
    Ok(())
}

fn connect(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: zero is a valid initial value for a socket address; all used fields are set below.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.contains(&0) || bytes.len() >= address.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Done socket path is too long",
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, src) in address.sun_path.iter_mut().zip(bytes) {
        *dst = *src as libc::c_char;
    }
    let kind = libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
    // SAFETY: socket has no borrowed arguments; the returned descriptor is immediately owned.
    let raw = unsafe { libc::socket(libc::AF_UNIX, kind, 0) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: raw is a fresh descriptor returned by socket and is not owned elsewhere.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: address is initialized, has the declared sockaddr_un size, and remains alive.
    let result = unsafe {
        libc::connect(
            raw,
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if result < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(error);
        }
        wait(raw, libc::POLLOUT, deadline)?;
        let mut code: libc::c_int = 0;
        let mut len = std::mem::size_of_val(&code) as libc::socklen_t;
        // SAFETY: code and len are valid writable buffers of the sizes supplied.
        if unsafe {
            libc::getsockopt(
                raw,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut code as *mut libc::c_int).cast(),
                &mut len,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
    }
    Ok(UnixStream::from(fd))
}

fn peer_pid(stream: &UnixStream) -> io::Result<u32> {
    // SAFETY: zero is a valid initial representation and getsockopt fills the structure.
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    // SAFETY: cred and len are writable and sized for SO_PEERCRED.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    } < 0
        || len as usize != std::mem::size_of_val(&cred)
    {
        return Err(io::Error::last_os_error());
    }
    u32::try_from(cred.pid).map_err(|_| io::Error::other("Invalid done peer pid"))
}

pub(crate) fn owner_start(pid: u32) -> Option<u64> {
    let mut text = String::new();
    fs::File::open(format!("/proc/{pid}/stat"))
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > 4096 {
        return None;
    }
    let mut fields = text[text.rfind(')')? + 1..].split_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    // State is field 3; process start is field 22.
    fields.nth(18)?.parse().ok()
}

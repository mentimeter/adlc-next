//! macOS liveness over numeric loopback. The port is a locator, not a proof.
use super::Activity;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[path = "socket/apple_key.rs"]
pub(super) mod apple_key;

const DEADLINE: Duration = Duration::from_millis(250);
const POLL_SLICE: Duration = Duration::from_millis(5);
const MESSAGE: usize = 64;
const MAX_CLIENTS: usize = 8;

pub(super) fn address(port: u16) -> SocketAddr {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into()
}

pub(super) fn bind() -> io::Result<TcpListener> {
    #[cfg(test)]
    if super::DENY_LOOPBACK.with(std::cell::Cell::get) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Synthetic loopback denial",
        ));
    }
    let listener = TcpListener::bind(address(0))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

pub(super) fn serve(listener: TcpListener, activity: &Activity, key: apple_key::Key) {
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
                Ok((stream, peer))
                    if peer.ip().is_loopback() && stream.set_nonblocking(true).is_ok() =>
                {
                    let full = clients.len() == MAX_CLIENTS;
                    if full {
                        // A silent client cannot keep a fresh probe in the queue.
                        clients.remove(0);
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
            #[cfg(test)]
            let held = activity.hold_clients.load(Ordering::SeqCst);
            #[cfg(not(test))]
            let held = false;
            if !held && adlc_base::clock::now() >= *until {
                return false;
            }
            match stream.read(&mut request[*read..]) {
                Ok(0) => false,
                Ok(n) => {
                    *read += n;
                    if *read != MESSAGE {
                        return true;
                    }
                    if request[32..] == digest[..] && activity.active.load(Ordering::SeqCst) {
                        let reply = key.sign(request);
                        if activity.active.load(Ordering::SeqCst) {
                            // Fixed-size reply. A failed or partial nonblocking write is no proof.
                            let _ = stream.write(&reply);
                        }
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
        std::thread::sleep(POLL_SLICE);
    }
}

pub(super) fn challenge(
    port: u16,
    pid: u32,
    start: u64,
    digest: [u8; 32],
    public: &str,
) -> io::Result<()> {
    if port == 0 || owner_start(pid) != Some(start) {
        return Err(io::Error::other("The done process identity is uncertain"));
    }
    let deadline = adlc_base::clock::now() + DEADLINE;
    let mut request = [0u8; MESSAGE];
    request[..32].copy_from_slice(&crate::forward::random()?);
    request[32..].copy_from_slice(&digest);
    let mut stream = TcpStream::connect_timeout(&address(port), remaining(deadline)?)?;
    let mut sent = 0;
    while sent < request.len() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        match stream.write(&request[sent..]) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "Done proof ended")),
            Ok(n) => sent += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let mut reply = [0u8; apple_key::REPLY];
    let mut read = 0;
    while read < reply.len() {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        match stream.read(&mut reply[read..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Done proof ended",
                ));
            }
            Ok(n) => read += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    #[cfg(test)]
    if let Some(path) = std::env::var_os("ADLC_TEST_DONE_SIGNATURE_RECEIVED") {
        let _ = std::fs::write(path, "received");
    }
    apple_key::Key::verify(public, &request, &reply)?;
    if owner_start(pid) != Some(start) {
        return Err(io::Error::other("The done process identity changed"));
    }
    remaining(deadline)?;
    Ok(())
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(adlc_base::clock::now());
    if left.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Done liveness probe timed out",
        ));
    }
    Ok(left)
}

pub(super) fn owner_start(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: zero is a valid initial representation and proc_pidinfo fills the structure.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info);
    // SAFETY: info is a writable buffer of exactly the supplied size for PROC_PIDTBSDINFO.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size as i32,
        )
    };
    if read != size as i32 || info.pbi_status == libc::SZOMB || info.pbi_start_tvusec >= 1_000_000 {
        return None;
    }
    info.pbi_start_tvsec
        .checked_mul(1_000_000)?
        .checked_add(info.pbi_start_tvusec)
}

//! Linux attaches the credentials of the process that sent each response fragment.
use super::{Instant, UnixStream, io, wait};
use std::os::fd::AsRawFd;

pub(super) fn enable(stream: &UnixStream) -> io::Result<()> {
    let enabled: libc::c_int = 1;
    // SAFETY: SO_PASSCRED takes a pointer to one initialized C int.
    if unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PASSCRED,
            (&enabled as *const libc::c_int).cast(),
            std::mem::size_of_val(&enabled) as libc::socklen_t,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn read(
    stream: &UnixStream,
    mut bytes: &mut [u8],
    pid: u32,
    deadline: Instant,
) -> io::Result<()> {
    while !bytes.is_empty() {
        if adlc_base::clock::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Done liveness probe timed out",
            ));
        }
        let n = match receive(stream, bytes, pid) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Done proof ended",
                ));
            }
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait(stream.as_raw_fd(), libc::POLLIN, deadline)?;
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        bytes = &mut bytes[n..];
    }
    Ok(())
}

fn receive(stream: &UnixStream, bytes: &mut [u8], pid: u32) -> io::Result<usize> {
    // An aligned buffer can hold credentials and a small unexpected rights message.
    let mut control = [0usize; 16];
    let mut iov = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: zero is a valid initial msghdr; writable buffers are assigned below.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&control) as _;
    // SAFETY: msg references live writable buffers, and recvmsg uses this valid socket fd.
    let count = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    if count == 0 {
        return Ok(0);
    }
    let mut sender = None;
    let mut unexpected = false;
    // SAFETY: recvmsg initialized the control buffer and the CMSG helpers check its bounds.
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&msg);
        while !header.is_null() {
            let cmsg = &*header;
            #[allow(clippy::unnecessary_cast)] // musl exposes socklen_t rather than size_t.
            let payload = (cmsg.cmsg_len as usize).saturating_sub(libc::CMSG_LEN(0) as usize);
            if cmsg.cmsg_level == libc::SOL_SOCKET
                && cmsg.cmsg_type == libc::SCM_CREDENTIALS
                && payload == std::mem::size_of::<libc::ucred>()
            {
                let cred = std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<libc::ucred>());
                if sender.replace(cred.pid).is_some() {
                    unexpected = true;
                }
            } else {
                if cmsg.cmsg_level == libc::SOL_SOCKET && cmsg.cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(header).cast::<libc::c_int>();
                    for n in 0..(payload / std::mem::size_of::<libc::c_int>()) {
                        libc::close(std::ptr::read_unaligned(data.add(n)));
                    }
                }
                unexpected = true;
            }
            header = libc::CMSG_NXTHDR(&msg, header);
        }
    }
    if msg.msg_flags & libc::MSG_CTRUNC != 0
        || unexpected
        || sender.and_then(|pid| u32::try_from(pid).ok()) != Some(pid)
    {
        return Err(io::Error::other("The done response sender is uncertain"));
    }
    Ok(count as usize)
}

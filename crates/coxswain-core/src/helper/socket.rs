//! The line between the helper and the apps: a Unix socket in the cache folder (`index.sock`) on
//! the BSDs, illumos, Linux and macOS, a named pipe on Windows. The kernel checks who connects:
//! the folder is the user's alone (0700), and each side asks the system for the other's user and
//! hangs up on any other; the pipe lets in the user alone (its DACL) and no other machine. The
//! token in `index.addr` is a second check on top.
//!
//! `index.addr`'s first line is the endpoint: `index.sock`, a name in the same folder, or the
//! pipe's name, random for each helper so no other program can take it first.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

pub(super) use imp::{Listener, Stream};

/// A listener for the helper in `dir`, with the endpoint to write in `index.addr`.
pub(super) fn bind(dir: &Path) -> io::Result<(Listener, String)> {
    imp::bind(dir)
}

/// The helper leaving: its socket goes with it (a pipe goes with its last handle).
pub(super) fn unbind(dir: &Path, endpoint: &str) {
    #[cfg(unix)]
    if endpoint == imp::NAME {
        let _ = std::fs::remove_file(dir.join(endpoint));
    }
    #[cfg(windows)]
    let _ = (dir, endpoint);
}

/// The helper whose `index.addr` in `dir` names `endpoint`, waiting at most `wait` for a place.
pub(super) fn connect(dir: &Path, endpoint: &str, wait: Duration) -> io::Result<Stream> {
    imp::connect(dir, endpoint, wait)
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    /// The socket's name in the cache folder.
    pub(super) const NAME: &str = "index.sock";

    pub struct Listener(UnixListener);
    pub struct Stream(UnixStream);

    pub(super) fn bind(dir: &Path) -> io::Result<(Listener, String)> {
        let path = dir.join(NAME);
        // The helper holds the lock: a socket one that was killed left is nobody's.
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(&path).map_err(|e| {
            io::Error::new(e.kind(), format!("the helper's socket {}: {e}", path.display()))
        })?;
        // The folder is 0700 already; the socket too, whatever the umask.
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        Ok((Listener(listener), NAME.into()))
    }

    pub(super) fn connect(dir: &Path, endpoint: &str, _wait: Duration) -> io::Result<Stream> {
        // Only the name the helper writes: never a path elsewhere.
        if endpoint != NAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not the helper's socket"));
        }
        let stream = UnixStream::connect(dir.join(NAME))?;
        // Only a helper of this user: the folder lets in no other, but root could have bound it.
        if !ours(&stream)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Stream(stream))
    }

    impl Listener {
        /// The next connection of this user; any other is closed unanswered.
        pub fn accept(&self) -> io::Result<Stream> {
            loop {
                let (stream, _) = self.0.accept()?;
                if ours(&stream).unwrap_or(false) {
                    return Ok(Stream(stream));
                }
                crate::helper::note_once("a connection of another user was closed".into());
            }
        }
    }

    impl Stream {
        pub fn try_clone(&self) -> io::Result<Stream> {
            self.0.try_clone().map(Stream)
        }
        /// For this stream and its copies, as a socket's own timeout is.
        pub fn set_read_timeout(&self, wait: Option<Duration>) -> io::Result<()> {
            self.0.set_read_timeout(wait)
        }
        /// Ends reads and writes on this stream and every copy of it.
        pub fn shutdown(&self) {
            let _ = self.0.shutdown(std::net::Shutdown::Both);
        }
    }

    impl Read for &Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (&self.0).read(buf)
        }
    }

    impl Write for &Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            (&self.0).write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Whether the other end runs as this process's user, as the kernel says.
    fn ours(stream: &UnixStream) -> io::Result<bool> {
        // SAFETY: geteuid cannot fail.
        Ok(peer_uid(stream)? == unsafe { libc::geteuid() })
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
        // SAFETY: a ucred of the size given, filled by the kernel.
        unsafe {
            let mut cred: libc::ucred = std::mem::zeroed();
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            if libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(cred.uid)
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: two numbers filled by the kernel.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }

    #[cfg(any(target_os = "illumos", target_os = "solaris"))]
    fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
        // SAFETY: the credentials the system allocates are read, then freed once.
        unsafe {
            let mut cred: *mut libc::ucred_t = std::ptr::null_mut();
            if libc::getpeerucred(stream.as_raw_fd(), &mut cred) != 0 {
                return Err(io::Error::last_os_error());
            }
            let uid = libc::ucred_geteuid(cred);
            libc::ucred_free(cred);
            if uid == libc::uid_t::MAX {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(uid)
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{
        ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ,
        GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        WaitNamedPipeW,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
    };

    /// Every pipe's name starts so: `index.addr` names no other kind of file.
    const PREFIX: &str = r"\\.\pipe\coxswain-helper-";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn os(e: u32) -> io::Error {
        io::Error::from_raw_os_error(e as i32)
    }

    /// A security descriptor the system allocated, freed with it.
    struct Descriptor(PSECURITY_DESCRIPTOR);
    // SAFETY: read only, by the calls that make pipes, after it is made.
    unsafe impl Send for Descriptor {}
    unsafe impl Sync for Descriptor {}
    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(self.0.cast()) };
        }
    }

    /// Full access for this process's user alone, nothing inherited: no other user, no
    /// AppContainer and (by the default label) nothing of low integrity may connect.
    fn users_alone() -> io::Result<Descriptor> {
        // SAFETY: the token and the strings the system hands back are closed and freed once
        // each; the token's user is read within the buffer it was written to.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(token);
            let mut buf = vec![0u64; 64];
            let mut len = 0u32;
            if GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut len,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut sid: windows_sys::core::PWSTR = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
                return Err(io::Error::last_os_error());
            }
            let n = (0..).take_while(|&i| *sid.add(i) != 0).count();
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
            LocalFree(sid.cast());
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(&format!("D:P(A;;GA;;;{text})")).as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Descriptor(sd))
        }
    }

    pub struct Listener {
        name: Vec<u16>,
        security: Descriptor,
        /// The instance the next app connects to.
        next: Mutex<Option<OwnedHandle>>,
    }

    struct Inner {
        pipe: OwnedHandle,
        /// Shared by the copies, as a socket's timeout is.
        read_timeout: Mutex<Option<Duration>>,
        server: bool,
    }

    pub struct Stream(Arc<Inner>);

    fn instance(name: &[u16], security: &Descriptor, first: bool) -> io::Result<OwnedHandle> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0,
            bInheritHandle: 0,
        };
        let mode = PIPE_ACCESS_DUPLEX
            | FILE_FLAG_OVERLAPPED
            | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        // SAFETY: a name ending in 0 and attributes that live through the call.
        let h = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 << 10,
                64 << 10,
                0,
                &sa,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a handle just made, owned here alone.
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }

    pub(super) fn bind(_dir: &Path) -> io::Result<(Listener, String)> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let endpoint = format!(
            "{PREFIX}{}",
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let (name, security) = (wide(&endpoint), users_alone()?);
        // The first instance: fails if some other program made a pipe of that name first.
        let first = instance(&name, &security, true)?;
        Ok((Listener { name, security, next: Mutex::new(Some(first)) }, endpoint))
    }

    pub(super) fn connect(_dir: &Path, endpoint: &str, wait: Duration) -> io::Result<Stream> {
        if !endpoint.starts_with(PREFIX) || endpoint[PREFIX.len()..].contains(['\\', '/']) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not the helper's pipe"));
        }
        let name = wide(endpoint);
        let until = Instant::now() + wait;
        loop {
            // Identification only: the helper may learn who we are, never act as us.
            // SAFETY: a name ending in 0; no attributes, no template.
            let h = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    std::ptr::null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                // SAFETY: a handle just opened, owned here alone.
                let pipe = unsafe { OwnedHandle::from_raw_handle(h) };
                return Ok(Stream(Arc::new(Inner { pipe, read_timeout: Mutex::new(None), server: false })));
            }
            // SAFETY: reads this thread's last error.
            let e = unsafe { GetLastError() };
            let left = until.saturating_duration_since(Instant::now());
            // Busy: the helper is making the next instance.
            if e != ERROR_PIPE_BUSY || left.is_zero() {
                return Err(os(e));
            }
            // SAFETY: a name ending in 0.
            unsafe { WaitNamedPipeW(name.as_ptr(), (left.as_millis() as u32).max(1)) };
        }
    }

    impl Listener {
        /// The next connection; only this user's can be made.
        pub fn accept(&self) -> io::Result<Stream> {
            let mut next = self.next.lock().unwrap();
            let pipe = match next.take() {
                Some(p) => p,
                None => instance(&self.name, &self.security, false)?,
            };
            let h = pipe.as_raw_handle();
            let (_, r) = overlapped(h, None, |ov| {
                // SAFETY: an instance of ours and an OVERLAPPED that outlives the wait.
                unsafe { ConnectNamedPipe(h, ov) }
            });
            // The next app finds an instance as soon as can be (it waits for one while busy),
            // also when this one is spent: with none the name would be gone.
            *next = instance(&self.name, &self.security, false).ok();
            match r {
                Ok(()) => {}
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => {}
                // An app that came and went before we looked: this instance is spent.
                Err(e) => return Err(e),
            }
            Ok(Stream(Arc::new(Inner { pipe, read_timeout: Mutex::new(None), server: true })))
        }
    }

    /// One overlapped call on `h`, waited for at most `wait` (then cancelled: TimedOut), with
    /// the bytes it moved.
    fn overlapped(
        h: HANDLE,
        wait: Option<Duration>,
        call: impl FnOnce(*mut OVERLAPPED) -> i32,
    ) -> (u32, io::Result<()>) {
        // SAFETY: the event and the OVERLAPPED live until the call is over: it is waited for,
        // or cancelled and then waited for, before either goes.
        unsafe {
            let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if event.is_null() {
                return (0, Err(io::Error::last_os_error()));
            }
            let event = OwnedHandle::from_raw_handle(event);
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = event.as_raw_handle();
            let mut timed_out = false;
            if call(&mut ov) == 0 {
                let e = GetLastError();
                if e != ERROR_IO_PENDING {
                    return (0, Err(os(e)));
                }
                let ms = wait.map_or(INFINITE, |w| (w.as_millis() as u64).clamp(1, INFINITE as u64 - 1) as u32);
                if WaitForSingleObject(event.as_raw_handle(), ms) == WAIT_TIMEOUT {
                    timed_out = true;
                    CancelIoEx(h, &ov);
                }
            }
            let mut n = 0u32;
            if GetOverlappedResult(h, &ov, &mut n, 1) == 0 {
                let e = GetLastError();
                return (
                    n,
                    Err(if timed_out && e == ERROR_OPERATION_ABORTED {
                        io::ErrorKind::TimedOut.into()
                    } else {
                        os(e)
                    }),
                );
            }
            (n, Ok(()))
        }
    }

    impl Stream {
        pub fn try_clone(&self) -> io::Result<Stream> {
            Ok(Stream(self.0.clone()))
        }
        pub fn set_read_timeout(&self, wait: Option<Duration>) -> io::Result<()> {
            if wait.is_some_and(|w| w.is_zero()) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            *self.0.read_timeout.lock().unwrap() = wait;
            Ok(())
        }
        /// Ends reads and writes on this stream and every copy of it.
        pub fn shutdown(&self) {
            let h = self.0.pipe.as_raw_handle();
            // SAFETY: a handle of ours; cancelling and disconnecting touch nothing else.
            unsafe {
                if self.0.server {
                    DisconnectNamedPipe(h);
                }
                CancelIoEx(h, std::ptr::null());
            }
        }
    }

    impl Read for &Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let h = self.0.pipe.as_raw_handle();
            let wait = *self.0.read_timeout.lock().unwrap();
            let len = buf.len().min(u32::MAX as usize) as u32;
            let (n, r) = overlapped(h, wait, |ov| {
                // SAFETY: a buffer of `len` bytes that outlives the call.
                unsafe { ReadFile(h, buf.as_mut_ptr(), len, std::ptr::null_mut(), ov) }
            });
            match r {
                Ok(()) => Ok(n as usize),
                // The other end closed: the end of the stream.
                Err(e)
                    if [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA, ERROR_OPERATION_ABORTED]
                        .iter()
                        .any(|&c| e.raw_os_error() == Some(c as i32)) =>
                {
                    Ok(0)
                }
                Err(e) => Err(e),
            }
        }
    }

    impl Write for &Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let h = self.0.pipe.as_raw_handle();
            let len = buf.len().min(u32::MAX as usize) as u32;
            let (n, r) = overlapped(h, None, |ov| {
                // SAFETY: a buffer of `len` bytes that outlives the call.
                unsafe { WriteFile(h, buf.as_ptr(), len, std::ptr::null_mut(), ov) }
            });
            r.map(|()| n as usize)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

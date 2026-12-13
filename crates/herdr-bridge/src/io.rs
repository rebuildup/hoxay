//! Transport primitives for one herdr connection (issue #329).
//!
//! A `Connection` decouples the byte stream from the read loop: the
//! connector spawns a reader thread that forwards chunks, errors, and the
//! close event over a channel, so `rpc`/`subscribe` can apply deadlines
//! uniformly on unix sockets and Windows named pipes alike.

use std::io::{self, Read, Write};
use std::sync::mpsc::{channel, Receiver};
use std::thread::JoinHandle;

/// One chunk or terminal event from a connection's read side.
#[derive(Debug)]
pub enum ConnEvent {
    Data(Vec<u8>),
    /// Transport-level failure; the stream is finished afterwards.
    Error(String),
    /// Peer closed (or local shutdown completed).
    Closed,
}

/// An established connection: write side plus an event stream.
pub struct Connection {
    pub events: Receiver<ConnEvent>,
    writer: Box<dyn Write + Send>,
    closer: Box<dyn FnMut() + Send>,
    reader: Option<JoinHandle<()>>,
}

impl Connection {
    /// Write a request frame and flush.
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.writer.write_all(data)?;
        self.writer.flush()
    }

    /// End the write side (half-close where supported).
    pub fn end(&mut self) {
        let _ = self.writer.flush();
        (self.closer)();
    }

    /// Consume the connection, waiting briefly for the reader thread.
    pub fn join(self) {
        if let Some(reader) = self.reader {
            let _ = reader.join();
        }
    }

    /// Assemble a `Connection` from raw parts — crate-internal
    /// transports (e.g. the ssh process pipe) that drive their own
    /// reader/supervisor loop instead of `spawn_reader`.
    pub(crate) fn from_parts(
        events: Receiver<ConnEvent>,
        writer: Box<dyn Write + Send>,
        closer: Box<dyn FnMut() + Send>,
        reader: Option<JoinHandle<()>>,
    ) -> Self {
        Self {
            events,
            writer,
            closer,
            reader,
        }
    }

    /// Split into the pieces a long-lived protocol link needs
    /// (issue #598): the event stream for the pump thread, the writer
    /// for the send thread, the transport closer, and the reader join
    /// handle. `end()`/`join()` semantics are preserved by calling
    /// `closer` then joining `reader` once the pump sees `Closed`.
    pub fn into_parts(self) -> LinkParts {
        (self.events, self.writer, self.closer, self.reader)
    }
}

/// The split pieces of a [`Connection`], see [`Connection::into_parts`].
pub type LinkParts = (
    Receiver<ConnEvent>,
    Box<dyn Write + Send>,
    Box<dyn FnMut() + Send>,
    Option<JoinHandle<()>>,
);

/// Opens one transport to a herdr endpoint. Called once per connection —
/// herdr closes the socket after each answer, so callers connect per call.
pub trait Connector: Send + Sync {
    fn connect(&self) -> Result<Connection, String>;
}

/// Spawn the reader thread that turns a `Read` half into `ConnEvent`s.
/// `closer` runs on `end()`; it should unblock the reader if the transport
/// supports half-close.
pub fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    closer: Box<dyn FnMut() + Send>,
) -> Connection {
    let (tx, rx) = channel();
    let handle = std::thread::spawn(move || {
        let mut buf = [0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(ConnEvent::Closed);
                    break;
                }
                Ok(n) => {
                    if tx.send(ConnEvent::Data(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(ConnEvent::Error(e.to_string()));
                    break;
                }
            }
        }
    });
    Connection {
        events: rx,
        writer,
        closer,
        reader: Some(handle),
    }
}

/// Connector over a local unix socket or Windows named pipe.
pub struct SocketConnector {
    address: String,
}

impl SocketConnector {
    pub fn new(address: String) -> Self {
        Self { address }
    }
}

impl Connector for SocketConnector {
    fn connect(&self) -> Result<Connection, String> {
        platform::connect(&self.address)
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::net::UnixStream;

    pub fn connect(address: &str) -> Result<Connection, String> {
        let stream = UnixStream::connect(address)
            .map_err(|e| format!("cannot reach herdr at {address}: {e}"))?;
        let writer_stream = stream
            .try_clone()
            .map_err(|e| format!("cannot clone herdr socket: {e}"))?;
        let shutdown_stream = stream
            .try_clone()
            .map_err(|e| format!("cannot clone herdr socket: {e}"))?;
        Ok(spawn_reader(
            Box::new(stream),
            Box::new(writer_stream),
            Box::new(move || {
                let _ = shutdown_stream.shutdown(std::net::Shutdown::Both);
            }),
        ))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::RawHandle;
    use windows_sys::Win32::Foundation::{
        CloseHandle, DuplicateHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
        ERROR_IO_PENDING,
    };
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::CancelIoEx;

    /// Overlapped handle wrapper: `ReadFile`/`WriteFile` go through
    /// `overlapped_op`, which waits on a per-call event. Blocking waits
    /// are fine — reads run on the reader thread, writes are small
    /// requests — but the *kernel* I/O is asynchronous so a pending
    /// read never serializes a concurrent write (issue #1047).
    /// `HANDLE` values are valid to move between threads (each `PipeHandle`
    /// owns its own duplicated reference), so the raw pointer is `Send`.
    struct PipeHandle(RawHandle);

    unsafe impl Send for PipeHandle {}

    /// Run one overlapped pipe operation to completion. The handle is
    /// opened `FILE_FLAG_OVERLAPPED`, so every `ReadFile`/`WriteFile`
    /// must carry an `OVERLAPPED`; the kernel signals `hEvent` on
    /// completion and `GetOverlappedResult` reports the byte count.
    ///
    /// Overlapped is required, not cosmetic: `DuplicateHandle` gives
    /// reader and writer references to the *same* pipe file object,
    /// and a pending synchronous `ReadFile` blocks a concurrent
    /// `WriteFile` on the sibling handle (observed on Windows 11 as an
    /// attach handshake that never sends `TerminalHello` — issue
    /// #1047). Async kernel I/O does not hold that serialization.
    unsafe fn overlapped_op(
        handle: RawHandle,
        write: bool,
        buf: *mut u8,
        len: u32,
    ) -> io::Result<u32> {
        let event = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut done: u32 = 0;
        let ok = if write {
            WriteFile(handle, buf as *const u8, len, std::ptr::null_mut(), &mut ov)
        } else {
            ReadFile(handle, buf, len, std::ptr::null_mut(), &mut ov)
        };
        let result = if ok != 0 {
            GetOverlappedResult(handle, &ov, &mut done, 0)
        } else {
            let err = GetLastError();
            if err == ERROR_IO_PENDING {
                WaitForSingleObject(event, u32::MAX);
                GetOverlappedResult(handle, &ov, &mut done, 0)
            } else {
                0
            }
        };
        CloseHandle(event);
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(done)
    }

    impl Read for PipeHandle {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            unsafe { overlapped_op(self.0, false, buf.as_mut_ptr(), buf.len() as u32) }
                .map(|n| n as usize)
        }
    }

    impl Write for PipeHandle {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            unsafe { overlapped_op(self.0, true, buf.as_ptr() as *mut u8, buf.len() as u32) }
                .map(|n| n as usize)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for PipeHandle {
        fn drop(&mut self) {
            unsafe {
                // A pending overlapped op would otherwise keep the file
                // object alive past CloseHandle; cancel first.
                CancelIoEx(self.0, std::ptr::null());
                CloseHandle(self.0);
            }
        }
    }

    /// `CreateFileW` on `\\.\pipe\…` blocks until the server accepts (or
    /// fails). The handle is duplicated so reader and writer halves own
    /// independent references.
    pub fn connect(address: &str) -> Result<Connection, String> {
        let wide: Vec<u16> = address.encode_utf16().chain(std::iter::once(0)).collect();
        if crate::trace_enabled() {
            eprintln!("[trace] pipe.CreateFileW begin {address}");
        }
        let handle: HANDLE = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            if crate::trace_enabled() {
                eprintln!("[trace] pipe.CreateFileW INVALID {address} err={}", io::Error::last_os_error());
            }
            return Err(format!(
                "cannot reach herdr at {address}: {}",
                io::Error::last_os_error()
            ));
        }
        if crate::trace_enabled() {
            eprintln!("[trace] pipe.CreateFileW ok {address}");
        }
        let mut dup: HANDLE = std::ptr::null_mut();
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                handle,
                GetCurrentProcess(),
                &mut dup,
                0,
                0,
                2, // DUPLICATE_SAME_ACCESS
            )
        };
        if ok == 0 {
            unsafe {
                CloseHandle(handle);
            }
            return Err(format!(
                "cannot duplicate herdr pipe handle: {}",
                io::Error::last_os_error()
            ));
        }
        // `end()` cancels the blocked ReadFile on the reader thread so
        // `join` can return; the handle stays owned by PipeHandle until
        // the Connection drops after join. The cancel closure crosses
        // threads, so the raw handle travels as a usize (Send) — HANDLE
        // values remain valid because PipeHandle owns the reference.
        let read_handle = handle as usize;
        Ok(spawn_reader(
            Box::new(PipeHandle(handle)),
            Box::new(PipeHandle(dup)),
            Box::new(move || unsafe {
                CancelIoEx(read_handle as HANDLE, std::ptr::null());
            }),
        ))
    }
}

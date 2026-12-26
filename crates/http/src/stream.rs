use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use rustls::{ClientConnection, StreamOwned};
use zb_core::util::{os_error_text, zb_err, Res};

/// A time budget that starts when it is made.
#[derive(Debug, Clone, Copy)]
pub struct Deadline {
    started: Instant,
    pub(crate) total: Duration,
}

impl Deadline {
    pub fn new(total: Duration) -> Self {
        Deadline {
            started: Instant::now(),
            total,
        }
    }

    pub(crate) fn remaining(&self) -> Res<Duration> {
        self.total
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| timeout_error(self.total))
    }
}

pub(crate) fn timeout_error(total: Duration) -> String {
    format!("request timed out after {}s", total.as_secs_f64())
}

pub(crate) fn connect_phase_timeout(
    authority: &str,
    deadline: Deadline,
    capped: bool,
    budget: Duration,
    handshake: bool,
) -> String {
    if !capped || deadline.remaining().is_err() {
        timeout_error(deadline.total)
    } else if handshake {
        format!(
            "TLS handshake with {} timed out after {}s",
            authority,
            budget.as_secs_f64()
        )
    } else {
        format!(
            "connect to {} timed out after {}s",
            authority,
            budget.as_secs_f64()
        )
    }
}

#[derive(Debug)]
pub(crate) struct SocketIo {
    tcp: TcpStream,
    pub(crate) deadline: Option<Deadline>,
    streaming_read: Option<Duration>,
    streaming_write: Option<Duration>,
    pub(crate) active: Option<Deadline>,
}

impl SocketIo {
    pub(crate) fn new(tcp: TcpStream, deadline: Deadline) -> Self {
        SocketIo {
            tcp,
            deadline: Some(deadline),
            streaming_read: None,
            streaming_write: None,
            active: None,
        }
    }

    fn set_streaming_timeouts(&mut self, timeout: Duration) {
        self.deadline = None;
        self.streaming_read = Some(timeout);
        self.streaming_write = Some(timeout);
        self.active = None;
    }

    fn set_streaming_read_timeout(&mut self, timeout: Duration) {
        self.deadline = None;
        self.streaming_read = Some(timeout);
        self.active = None;
    }

    fn begin_read(&mut self) {
        self.active = self
            .deadline
            .or_else(|| self.streaming_read.map(Deadline::new));
    }

    fn begin_write(&mut self) {
        self.active = self
            .deadline
            .or_else(|| self.streaming_write.map(Deadline::new));
    }

    fn effective_deadline(&self) -> Option<Deadline> {
        self.active.or(self.deadline)
    }

    fn arm_timeout(&self, write: bool) -> io::Result<()> {
        let Some(deadline) = self.effective_deadline() else {
            return Ok(());
        };
        let remaining = deadline
            .remaining()
            .map_err(|message| io::Error::new(io::ErrorKind::TimedOut, message))?;
        if write {
            self.tcp.set_write_timeout(Some(remaining))
        } else {
            self.tcp.set_read_timeout(Some(remaining))
        }
    }

    fn map_timeout(&self, e: io::Error) -> io::Error {
        if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock {
            if let Some(deadline) = self.effective_deadline() {
                return io::Error::new(io::ErrorKind::TimedOut, timeout_error(deadline.total));
            }
        }
        e
    }

    fn check_deadline(&self) -> io::Result<()> {
        let Some(deadline) = self.effective_deadline() else {
            return Ok(());
        };
        deadline
            .remaining()
            .map(|_| ())
            .map_err(|message| io::Error::new(io::ErrorKind::TimedOut, message))
    }

    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.arm_timeout(false)?;
        let read = match self.tcp.read(buf) {
            Ok(read) => read,
            Err(e) => return Err(self.map_timeout(e)),
        };
        self.check_deadline()?;
        Ok(read)
    }

    fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.arm_timeout(true)?;
        let written = match self.tcp.write(buf) {
            Ok(written) => written,
            Err(e) => return Err(self.map_timeout(e)),
        };
        self.check_deadline()?;
        Ok(written)
    }

    fn flush_raw(&mut self) -> io::Result<()> {
        self.arm_timeout(true)?;
        match self.tcp.flush() {
            Ok(()) => self.check_deadline(),
            Err(e) => Err(self.map_timeout(e)),
        }
    }
}

impl Read for SocketIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_raw(buf)
    }
}

impl Write for SocketIo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_raw(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_raw()
    }
}

#[derive(Debug)]
enum Transport {
    Plain(SocketIo),
    Tls(Box<StreamOwned<ClientConnection, SocketIo>>),
}

/// A connected stream, plain or TLS, whose reads and writes keep a deadline.
#[derive(Debug)]
pub struct DeadlineStream {
    transport: Transport,
}

impl DeadlineStream {
    pub(crate) fn new(stream: TcpStream, deadline: Deadline) -> Self {
        DeadlineStream {
            transport: Transport::Plain(SocketIo::new(stream, deadline)),
        }
    }

    pub(crate) fn new_tls(stream: StreamOwned<ClientConnection, SocketIo>) -> Self {
        DeadlineStream {
            transport: Transport::Tls(Box::new(stream)),
        }
    }

    fn socket_mut(&mut self) -> &mut SocketIo {
        match &mut self.transport {
            Transport::Plain(socket) => socket,
            Transport::Tls(stream) => &mut stream.sock,
        }
    }

    pub(crate) fn set_streaming_timeouts(&mut self, timeout: Duration) -> Res<()> {
        self.socket_mut().set_streaming_timeouts(timeout);
        Ok(())
    }

    /// Drop the deadline: from now on each read may take up to `timeout`.
    pub fn set_streaming_read_timeout(&mut self, timeout: Duration) -> Res<()> {
        self.socket_mut().set_streaming_read_timeout(timeout);
        Ok(())
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.transport {
            Transport::Plain(socket) => {
                socket.begin_read();
                socket.read_raw(buf)
            }
            Transport::Tls(stream) => {
                stream.sock.begin_read();
                let read = stream.read(buf);
                match read {
                    Ok(read) => {
                        stream.sock.check_deadline()?;
                        Ok(read)
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.transport {
            Transport::Plain(socket) => {
                socket.begin_write();
                socket.write_raw(buf)
            }
            Transport::Tls(stream) => {
                stream.sock.begin_write();
                let written = stream.write(buf);
                match written {
                    Ok(written) => {
                        stream.sock.check_deadline()?;
                        Ok(written)
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.transport {
            Transport::Plain(socket) => {
                socket.begin_write();
                socket.flush_raw()
            }
            Transport::Tls(stream) => {
                stream.sock.begin_write();
                let flushed = stream.flush();
                match flushed {
                    Ok(()) => stream.sock.check_deadline(),
                    Err(e) => Err(e),
                }
            }
        }
    }
}

pub(crate) fn resolve_addrs(
    host: &str,
    port: u16,
    authority: &str,
    deadline: Deadline,
) -> Res<Vec<SocketAddr>> {
    deadline.remaining()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let target = host.to_string();
    let _resolve = std::thread::Builder::new()
        .name("zb-resolve".to_string())
        .spawn(move || {
            let result = (target.as_str(), port)
                .to_socket_addrs()
                .map(|addrs| addrs.collect::<Vec<SocketAddr>>());
            let _ = sender.send(result);
        })
        .map_err(|e| format!("cannot resolve {}: {}", authority, os_error_text(&e)))?;
    let remaining = deadline.remaining()?;
    match receiver.recv_timeout(remaining) {
        Ok(Ok(addrs)) if !addrs.is_empty() => Ok(addrs),
        Ok(Ok(_)) => zb_err(format!("cannot resolve {}", authority)),
        Ok(Err(e)) => zb_err(format!(
            "cannot resolve {}: {}",
            authority,
            os_error_text(&e)
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => zb_err(timeout_error(deadline.total)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            zb_err(format!("cannot resolve {}", authority))
        }
    }
}

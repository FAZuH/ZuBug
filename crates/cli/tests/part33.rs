//! Exit contracts when the reader of an output pipe goes away.

mod common;
use common::*;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Stdio};

/// A pipe whose reader is already gone, so the first write fails with EPIPE
/// whatever the pipe capacity or the scheduling. Both ends are
/// close-on-exec: without it, a child spawned by a parallel test inherits
/// the read end and the write no longer fails.
fn closed_pipe() -> Stdio {
    let mut fds = [0i32; 2];
    assert_eq!(
        unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) },
        0,
        "create pipe"
    );
    assert_eq!(unsafe { libc::close(fds[0]) }, 0, "close read end");
    unsafe { Stdio::from(OwnedFd::from_raw_fd(fds[1])) }
}

fn assert_quiet_sigpipe_end(status: ExitStatus) {
    assert!(
        status.code() == Some(141) || status.signal() == Some(libc::SIGPIPE),
        "unexpected exit: {:?}",
        status
    );
}

#[test]
fn stdout_write_with_no_reader_exits_quietly_instead_of_panicking() {
    // Arrange + Act: zb schema writes a large JSON document to stdout.
    let t = T::new();
    let mut cmd = Command::new(zb_bin());
    cmd.arg("schema");
    isolate_zb_env(&mut cmd, &t.home);
    let out = cmd
        .stdout(closed_pipe())
        .stderr(Stdio::piped())
        .output()
        .expect("run zb");

    // Assert: no stdio panic message and a quiet, conventional ending.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("panicked"),
        "panic on closed pipe: {}",
        stderr
    );
    assert!(
        !stderr.contains("failed printing to"),
        "stdio panic: {}",
        stderr
    );
    assert_quiet_sigpipe_end(out.status);
}

#[test]
fn stderr_write_with_no_reader_exits_quietly_instead_of_panicking() {
    // Arrange + Act: an unknown command reports its usage error on stderr.
    let t = T::new();
    let mut cmd = Command::new(zb_bin());
    cmd.arg("no-such-command");
    isolate_zb_env(&mut cmd, &t.home);
    let out = cmd
        .stdout(Stdio::null())
        .stderr(closed_pipe())
        .output()
        .expect("run zb");

    // Assert: the eprintln panic is turned into the conventional ending too.
    assert_quiet_sigpipe_end(out.status);
}

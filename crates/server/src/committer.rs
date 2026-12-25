//! Commits the documents of the store after writes, see
//! [`zb_core::history`]. It runs on a thread of its own, so that a slow or
//! failed commit cannot slow or fail the write before it.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc::sync_channel;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use zb_core::history;
use zb_core::store::Store;

/// Says that something may have been written. Signals that arrive while a
/// commit runs make one more run together.
#[derive(Clone)]
pub(crate) struct Written(SyncSender<()>);

impl Written {
    pub(crate) fn channel() -> (Written, Receiver<()>) {
        let (sender, receiver) = sync_channel(1);
        (Written(sender), receiver)
    }

    pub(crate) fn signal(&self) {
        // Full: the run that is waiting covers this write too.
        let _ = self.0.try_send(());
    }
}

/// Commit after each signal until `stop`, and then what is still pending.
pub(crate) fn start(root: PathBuf, stop: Arc<AtomicBool>, written: Receiver<()>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let store = Store::new(root);
        let commit = || history::update(&store, "zb serve");
        loop {
            match written.recv_timeout(Duration::from_millis(100)) {
                Ok(()) => commit(),
                Err(RecvTimeoutError::Timeout) if !stop.load(Ordering::SeqCst) => {}
                Err(_) => break,
            }
        }
        if written.try_recv().is_ok() {
            commit();
        }
    })
}

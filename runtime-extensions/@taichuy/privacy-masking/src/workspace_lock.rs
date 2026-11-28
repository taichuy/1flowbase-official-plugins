//! Serialize workspace config access both within one runtime and across Host per-call workers.
use crate::{fail_status, Result};
use std::{
    collections::HashMap,
    io,
    os::linux::net::SocketAddrExt,
    os::unix::net::{SocketAddr, UnixDatagram},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

static WORKSPACES: OnceLock<Mutex<HashMap<String, Weak<AsyncMutex<()>>>>> = OnceLock::new();

pub(crate) struct WorkspaceLock {
    // Close the socket (release the interprocess lock) before handing off the Tokio guard.
    _process_guard: UnixDatagram,
    _local_guard: OwnedMutexGuard<()>,
}

pub(crate) fn try_process_lock(workspace_id: &str) -> io::Result<UnixDatagram> {
    // Abstract Unix socket names are kernel-owned: no files, listeners, traffic, or TCP ports.
    // The Host gives each per-call worker the same local namespace. A process exit releases it.
    let name = format!("1flowbase/privacy-masking/{workspace_id}");
    UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(name)?)
}

impl WorkspaceLock {
    pub(crate) async fn acquire(workspace_id: &str) -> Result<Self> {
        let local_lock = {
            let mut slots = WORKSPACES.get_or_init(Mutex::default).lock().unwrap();
            match slots.get(workspace_id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    slots.retain(|_, lock| lock.strong_count() != 0);
                    let lock = Arc::new(AsyncMutex::new(()));
                    slots.insert(workspace_id.to_string(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        let local_guard = local_lock.lock_owned().await;
        // Wait asynchronously so other workspace invocations can progress in this worker.
        loop {
            match try_process_lock(workspace_id) {
                Ok(process_guard) => {
                    return Ok(Self {
                        _process_guard: process_guard,
                        _local_guard: local_guard,
                    })
                }
                Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(_) => {
                    return Err(fail_status(
                        "privacy_policy_workspace_lock_unavailable",
                        503,
                    ))
                }
            }
        }
    }
}

//! Finds the daemon and its shared memory (root ADR 0262).

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use super::request::PlayerLink;
use crate::engine::{
    EngineError, IpcEndpoint, IpcRequest, IpcResponse, STREAM_HELLO_PROTOCOL_VERSION,
    engine_endpoint, is_runtime_lock_held, send_ipc_request,
};
use crate::stream_shm::StreamRegion;

/// How often the daemon is asked. Streams are attached within a second.
const ASK_INTERVAL: Duration = Duration::from_millis(500);

/// A change of the connection.
pub enum LinkEvent {
    Connected(Arc<StreamRegion>),
    Lost(PlayerLink),
}

/// Asks on a thread of its own, because a busy daemon answers late.
pub struct Link {
    pub events: Receiver<LinkEvent>,
    /// Dropping it ends the thread after the question that waits for its answer.
    _alive: Sender<()>,
}

impl Link {
    pub fn spawn(runtime_dir: &Path) -> Result<Self, EngineError> {
        let (alive, stop) = channel::<()>();
        let (tx, events) = channel();
        let runtime_dir = runtime_dir.to_path_buf();
        std::thread::Builder::new()
            .name("voxid-player-link".to_string())
            .spawn(move || {
                let endpoint = engine_endpoint(&runtime_dir);
                let mut epoch = None;
                let mut lost = None;
                loop {
                    let event = match ask(&endpoint) {
                        Ok((name, new_epoch)) if epoch != Some(new_epoch) => {
                            match StreamRegion::open(&name, new_epoch) {
                                Ok(region) => {
                                    epoch = Some(new_epoch);
                                    lost = None;
                                    Some(LinkEvent::Connected(Arc::new(region)))
                                }
                                Err(err) => {
                                    Some(LinkEvent::Lost(PlayerLink::Refused(err.to_string())))
                                }
                            }
                        }
                        Ok(_) => None,
                        Err(Some(reason)) => Some(LinkEvent::Lost(PlayerLink::Refused(reason))),
                        // A daemon that holds its lock is only busy.
                        Err(None) if is_runtime_lock_held(&runtime_dir) => None,
                        Err(None) => Some(LinkEvent::Lost(PlayerLink::NotRunning)),
                    };
                    let event = event.filter(|event| match event {
                        LinkEvent::Connected(_) => true,
                        LinkEvent::Lost(link) => {
                            epoch = None;
                            lost.replace(link.clone()).as_ref() != Some(link)
                        }
                    });
                    if event.is_some_and(|event| tx.send(event).is_err())
                        || stop.recv_timeout(ASK_INTERVAL) != Err(RecvTimeoutError::Timeout)
                    {
                        return;
                    }
                }
            })
            .map_err(|err| EngineError::Ipc(format!("start the link to the daemon: {err}")))?;
        Ok(Self {
            events,
            _alive: alive,
        })
    }
}

/// Returns the name and the epoch of the shared memory, the reason why the daemon gives none, or
/// `None` when it does not answer.
fn ask(endpoint: &IpcEndpoint) -> Result<(String, u64), Option<String>> {
    let hello = IpcRequest::Hello {
        protocol_version: STREAM_HELLO_PROTOCOL_VERSION,
    };
    match send_ipc_request(endpoint, &hello) {
        Ok(IpcResponse::StreamHello { name, epoch }) => Ok((name, epoch)),
        Ok(IpcResponse::Error { message, .. }) => Err(Some(message)),
        Ok(_) => Err(Some("the daemon has no audio streams".to_string())),
        Err(_) => Err(None),
    }
}

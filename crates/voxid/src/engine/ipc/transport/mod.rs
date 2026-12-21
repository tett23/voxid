//! OS transports for the engine IPC (root ADR 0226 section 4).
//!
//! Both transports expose the same names: the endpoint [`IpcEndpoint`] and
//! [`engine_endpoint`], the listener, client connect, the peer identity check,
//! and the [`WakeupPipe`] that wakes `IpcServer::wait_for_readiness`.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

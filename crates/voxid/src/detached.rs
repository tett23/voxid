//! Programs that go on when the one that started them, or its terminal, ends.

use std::process::Command;

/// Detaches the program of `command` from this one. Its standard streams must be set already.
#[cfg(unix)]
pub fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid` is async-signal-safe, and nothing else runs between `fork` and `exec`.
    unsafe {
        command.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
}

#[cfg(windows)]
pub fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    keep_std_handles_from_children();
}

/// Stops children from inheriting the standard handles of this process.
///
/// `CreateProcessW` passes on every inheritable handle, not only the ones chosen for the child.
/// A detached program would keep the output pipe of this process open, and a caller that reads
/// it to the end, as the GUI does, would wait until the program exits.
#[cfg(windows)]
fn keep_std_handles_from_children() {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(object: RawHandle, mask: u32, flags: u32) -> i32;
    }
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: The call only clears a flag; a missing or console handle makes it fail harmlessly.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

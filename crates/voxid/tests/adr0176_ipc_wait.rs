#![cfg(all(unix, feature = "ipc"))]

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::engine::ipc::MAX_IPC_CONNECTIONS;
use voxid::engine::ipc_wire::{LiveCommitPayload, encode_live_commit_frame};
use voxid::engine::{
    DEFAULT_DAEMON_WAIT_TIMEOUT, EngineCommand, EngineError, IpcResponse, IpcServer,
    IpcWaitOutcome, WakeupPipe, socket_file_path,
};
use voxid::mixer::InputId;

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx176-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0176_i1_i2_wait_timeout_with_zero_and_max_clients() {
    let dir = temp_dir("bounds");
    let sock_path = socket_file_path(&dir.join("rt"));
    let server = Arc::new(IpcServer::bind(&sock_path).expect("bind IpcServer"));

    assert_eq!(DEFAULT_DAEMON_WAIT_TIMEOUT, Duration::from_millis(10));

    // Negative wakeup_fd must be rejected cleanly.
    let err = server
        .wait_for_readiness(Duration::from_millis(10), Some(-1))
        .expect_err("negative wakeup_fd must fail");
    assert!(matches!(err, EngineError::Ipc(_)));

    // 0 clients, wakeup_fd = None, timeout = 10 ms -> TimedOut.
    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(10), None)
        .expect("wait with 0 clients");
    assert_eq!(out, IpcWaitOutcome::TimedOut);
    assert!(
        start.elapsed() >= Duration::from_millis(5),
        "timed out too early: {:?}",
        start.elapsed()
    );

    // Fill up to MAX_IPC_CONNECTIONS (16) + WakeupPipe -> nfds == 18.
    let mut clients = Vec::with_capacity(MAX_IPC_CONNECTIONS);
    for _ in 0..MAX_IPC_CONNECTIONS {
        let stream = UnixStream::connect(&sock_path).expect("connect client");
        clients.push(stream);
    }
    server.poll(|_| IpcResponse::Ok).expect("accept clients");
    assert_eq!(server.active_connection_count(), MAX_IPC_CONNECTIONS);

    let wakeup = WakeupPipe::new().expect("create WakeupPipe");
    let out = server
        .wait_for_readiness(Duration::from_millis(10), Some(wakeup.read_fd()))
        .expect("wait with MAX_IPC_CONNECTIONS + wakeup_fd");
    assert_eq!(out, IpcWaitOutcome::TimedOut);

    // Invariant I1: internal state mutex must NOT be held while blocked in poll(2).
    let server_bg = Arc::clone(&server);
    let waiter = std::thread::spawn(move || {
        server_bg
            .wait_for_readiness(Duration::from_millis(150), None)
            .expect("wait while concurrent lock check runs")
    });

    std::thread::sleep(Duration::from_millis(15));
    let lock_check_start = Instant::now();
    let count = server.active_connection_count();
    let lock_elapsed = lock_check_start.elapsed();
    assert_eq!(count, MAX_IPC_CONNECTIONS);
    assert!(
        lock_elapsed < Duration::from_millis(50),
        "active_connection_count blocked while wait_for_readiness was waiting: {lock_elapsed:?}"
    );

    assert_eq!(waiter.join().unwrap(), IpcWaitOutcome::TimedOut);

    drop(clients);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0176_i3_a4_wait_wakes_on_connect_frame_and_wakeup_pipe() {
    let dir = temp_dir("wake");
    let sock_path = socket_file_path(&dir.join("rt"));
    let server = IpcServer::bind(&sock_path).expect("bind IpcServer");

    // Case A: new connection wakes before 500 ms timeout.
    let sock_bg = sock_path.clone();
    let connector = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        UnixStream::connect(&sock_bg).expect("connect client")
    });
    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(500), None)
        .expect("wait for connect");
    let elapsed = start.elapsed();
    let mut client = connector.join().unwrap();
    assert_eq!(
        out,
        IpcWaitOutcome::Ready {
            wakeup_ready: false
        }
    );
    assert!(
        elapsed < Duration::from_millis(100),
        "connect wake took too long: {elapsed:?}"
    );

    server.poll(|_| IpcResponse::Ok).expect("accept client");
    assert_eq!(server.active_connection_count(), 1);

    // Case B: LiveCommitReq frame on persistent client wakes immediately.
    let payload = LiveCommitPayload {
        expected_revision: 0,
        commands: vec![EngineCommand::SetInputGainDb {
            id: InputId(0),
            gain_db: -3.0,
        }],
        input_driver_toggles: Vec::new(),
        output_driver_toggles: Vec::new(),
    };
    let frame = encode_live_commit_frame(&payload).expect("encode LiveCommitReq");
    let writer = std::thread::spawn(move || {
        use std::io::Write;
        std::thread::sleep(Duration::from_millis(5));
        client.write_all(&frame).expect("write frame");
        client
    });
    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(500), None)
        .expect("wait for frame");
    let elapsed = start.elapsed();
    let client = writer.join().unwrap();
    assert_eq!(
        out,
        IpcWaitOutcome::Ready {
            wakeup_ready: false
        }
    );
    assert!(
        elapsed < Duration::from_millis(100),
        "frame wake took too long: {elapsed:?}"
    );

    let handled = server
        .poll(|_| IpcResponse::Ok)
        .expect("drain LiveCommitReq frame");
    assert_eq!(handled, 1);

    // Case C: WakeupPipe coalesces 10 rapid notifies and drains in a single call.
    let wakeup = Arc::new(WakeupPipe::new().expect("create WakeupPipe"));
    let wakeup_bg = Arc::clone(&wakeup);
    let notifier = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        for _ in 0..10 {
            wakeup_bg.notify();
        }
    });
    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(500), Some(wakeup.read_fd()))
        .expect("wait for wakeup pipe");
    let elapsed = start.elapsed();
    notifier.join().unwrap();
    assert_eq!(out, IpcWaitOutcome::Ready { wakeup_ready: true });
    assert!(
        elapsed < Duration::from_millis(100),
        "wakeup pipe took too long: {elapsed:?}"
    );

    wakeup.drain();
    let out = server
        .wait_for_readiness(Duration::from_millis(20), Some(wakeup.read_fd()))
        .expect("wait after drain");
    assert_eq!(out, IpcWaitOutcome::TimedOut);

    drop(client);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0176_i3_i6_a4_client_eof_wakes_and_does_not_spin() {
    let dir = temp_dir("eof");
    let sock_path = socket_file_path(&dir.join("rt"));
    let server = IpcServer::bind(&sock_path).expect("bind IpcServer");

    let client = UnixStream::connect(&sock_path).expect("connect client");
    server.poll(|_| IpcResponse::Ok).expect("accept client");
    assert_eq!(server.active_connection_count(), 1);

    let closer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        drop(client);
    });

    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(500), None)
        .expect("wait for EOF");
    let elapsed = start.elapsed();
    closer.join().unwrap();
    assert_eq!(
        out,
        IpcWaitOutcome::Ready {
            wakeup_ready: false
        }
    );
    assert!(
        elapsed < Duration::from_millis(100),
        "EOF wake took too long: {elapsed:?}"
    );

    server.poll(|_| IpcResponse::Ok).expect("reap EOF client");
    assert_eq!(server.active_connection_count(), 0);

    // Must wait full timeout without spinning after disconnected fd is removed.
    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(20), None)
        .expect("wait after EOF cleanup");
    assert_eq!(out, IpcWaitOutcome::TimedOut);
    assert!(
        start.elapsed() >= Duration::from_millis(12),
        "spun after EOF cleanup: {:?}",
        start.elapsed()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0176_i5_timeout_behavior_boundaries() {
    let dir = temp_dir("timeout");
    let sock_path = socket_file_path(&dir.join("rt"));
    let server = IpcServer::bind(&sock_path).expect("bind IpcServer");

    // Zero timeout returns immediately as non-blocking poll.
    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::ZERO, None)
        .expect("zero timeout poll");
    assert_eq!(out, IpcWaitOutcome::TimedOut);
    assert!(
        start.elapsed() < Duration::from_millis(20),
        "zero timeout took too long: {:?}",
        start.elapsed()
    );

    // Positive sub-millisecond timeout rounds up to 1 ms and returns TimedOut cleanly.
    let out = server
        .wait_for_readiness(Duration::from_micros(200), None)
        .expect("sub-ms timeout poll");
    assert_eq!(out, IpcWaitOutcome::TimedOut);

    // 10 ms nominal timeout.
    let out = server
        .wait_for_readiness(Duration::from_millis(10), None)
        .expect("10 ms timeout poll");
    assert_eq!(out, IpcWaitOutcome::TimedOut);

    let _ = fs::remove_dir_all(&dir);
}

static SIGALRM_FIRED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigalrm(_sig: libc::c_int) {
    SIGALRM_FIRED.store(true, Ordering::SeqCst);
}

struct SigalrmGuard {
    prev: libc::sigaction,
}

impl Drop for SigalrmGuard {
    fn drop(&mut self) {
        // SAFETY: Restores the exact sigaction saved during test setup.
        unsafe {
            libc::sigaction(libc::SIGALRM, &self.prev, std::ptr::null_mut());
        }
    }
}

#[derive(Clone, Copy)]
struct SendPthread(libc::pthread_t);
// SAFETY: `pthread_t` is an opaque thread identifier safe to send to another
// thread solely for `pthread_kill` while the target thread is alive.
unsafe impl Send for SendPthread {}

#[test]
fn adr0176_i4_eintr_handling() {
    let dir = temp_dir("eintr");
    let sock_path = socket_file_path(&dir.join("rt"));
    let server = IpcServer::bind(&sock_path).expect("bind IpcServer");

    SIGALRM_FIRED.store(false, Ordering::SeqCst);

    // Install non-SA_RESTART SIGALRM handler and guarantee restoration on drop.
    let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
    sa.sa_sigaction = handle_sigalrm as *const () as libc::sighandler_t;
    sa.sa_flags = 0; // Explicitly omit SA_RESTART so poll(2) returns EINTR.
    // SAFETY: Valid sigaction structs and signal number.
    let _guard = unsafe {
        libc::sigemptyset(&mut sa.sa_mask);
        let mut prev: libc::sigaction = std::mem::zeroed();
        assert_eq!(libc::sigaction(libc::SIGALRM, &sa, &mut prev), 0);
        SigalrmGuard { prev }
    };

    // SAFETY: Returns calling thread's identifier.
    let target_tid = SendPthread(unsafe { libc::pthread_self() });
    let killer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(15));
        // SAFETY: `target_tid` stays alive until `killer.join()` after wait returns.
        let rc = unsafe { libc::pthread_kill(target_tid.0, libc::SIGALRM) };
        assert_eq!(rc, 0);
    });

    let start = Instant::now();
    let out = server
        .wait_for_readiness(Duration::from_millis(500), None)
        .expect("wait interrupted by SIGALRM");
    let elapsed = start.elapsed();
    killer.join().unwrap();

    assert!(SIGALRM_FIRED.load(Ordering::SeqCst), "SIGALRM did not fire");
    assert_eq!(out, IpcWaitOutcome::Interrupted);
    assert!(
        elapsed < Duration::from_millis(200),
        "EINTR wakeup took too long: {elapsed:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

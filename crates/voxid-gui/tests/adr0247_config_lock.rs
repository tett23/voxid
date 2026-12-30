//! Tests for root ADR 0247: the GUI holds the configuration lock from the read to the write.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use voxid::config::{
    BuiltInVoicePreset, InputDevice, OutputDevice, SpeakerBaseline, UiLayoutConfig,
    VoiceProfileConfig, VoiceTuningMode, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    engine_endpoint, negotiate_hello_response,
};
use voxid::fs::{ConfigLock, load_config, load_profile, profile_path, save_config};
use voxid_gui::bridge::{ConfigReloadOutcome, GuiEngineBridge, SAVE_DEBOUNCE};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.ui_layout.show_bottom_deck = true;
    cfg.normalized()
}

struct Dir(PathBuf);

impl Dir {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        // Unix socket paths have a short limit.
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("vx247g-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("conf")).unwrap();
        save_config(&dir.join("conf/config.toml"), &base_config()).unwrap();
        Self(dir)
    }

    fn config(&self) -> PathBuf {
        self.0.join("conf/config.toml")
    }

    fn runtime(&self) -> PathBuf {
        self.0.join("run")
    }

    fn file(&self) -> VoxidConfig {
        load_config(&self.config()).unwrap().unwrap()
    }

    /// A bridge whose only configuration events are those that it schedules itself.
    fn bridge(&self) -> GuiEngineBridge {
        let mut bridge = GuiEngineBridge::startup_for_test(self.config(), self.runtime()).unwrap();
        let (_, no_events) = mpsc::channel();
        bridge.inject_config_watch_rx_for_test(no_events);
        bridge
    }

    /// The change of the GUI and the one of another program are both in the file.
    fn assert_both_changes(&self) {
        let file = self.file();
        assert!(!file.ui_layout.show_bottom_deck, "the GUI change is lost");
        assert!(file.inputs[1].mute, "the external change is lost");
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn close_deck(bridge: &mut GuiEngineBridge) {
    let layout = UiLayoutConfig {
        show_bottom_deck: false,
        ..bridge.config().ui_layout.clone()
    };
    bridge.set_ui_layout(layout);
}

fn lock(path: &Path) -> ConfigLock {
    ConfigLock::acquire(path, Duration::ZERO).unwrap()
}

/// Mutes `mic-2` as another program does.
fn mute_mic_2(lock: &ConfigLock) {
    let mut cfg = lock.load_config().unwrap().unwrap();
    cfg.inputs[1].mute = true;
    lock.save_config(&cfg).unwrap();
}

/// A daemon that runs `on_get_config` before it answers `GetConfig` with the first
/// configuration, and accepts every other request.
struct FakeDaemon {
    stop: Arc<AtomicBool>,
    get_config: Arc<AtomicUsize>,
    commit_config: Arc<AtomicUsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &Dir, on_get_config: impl Fn(usize) + Send + 'static) -> Self {
        let runtime_dir = dir.runtime();
        let runtime_lock = RuntimeLock::acquire(&runtime_dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(&runtime_dir)).unwrap();
        let cfg = base_config();
        let mut status =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                .unwrap()
                .status();
        status.running = true;
        let stop = Arc::new(AtomicBool::new(false));
        let get_config = Arc::new(AtomicUsize::new(0));
        let commit_config = Arc::new(AtomicUsize::new(0));
        let thread = std::thread::spawn({
            let stop = Arc::clone(&stop);
            let get_config = Arc::clone(&get_config);
            let commit_config = Arc::clone(&commit_config);
            move || {
                let _runtime_lock = runtime_lock;
                while !stop.load(Ordering::Relaxed) {
                    let _ = server.poll(|req| match req {
                        IpcRequest::Hello { protocol_version } => {
                            negotiate_hello_response(protocol_version, None, 0)
                        }
                        IpcRequest::Status => IpcResponse::Status(status.clone()),
                        IpcRequest::GetConfig => {
                            on_get_config(get_config.fetch_add(1, Ordering::Relaxed));
                            IpcResponse::Config(cfg.clone())
                        }
                        IpcRequest::CommitConfig { config } => {
                            commit_config.fetch_add(1, Ordering::Relaxed);
                            IpcResponse::Config(*config)
                        }
                        _ => IpcResponse::Ok,
                    });
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            stop,
            get_config,
            commit_config,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> (usize, usize) {
        (
            self.get_config.load(Ordering::Relaxed),
            self.commit_config.load(Ordering::Relaxed),
        )
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

/// Another program saves while the GUI, on its way to a save, asks the daemon. It gets the lock
/// without a wait (`I3`), and its change stays (`I1`).
fn assert_change_during_request_stays(label: &str, save: impl FnOnce(&mut GuiEngineBridge)) {
    let dir = Dir::new(label);
    let armed = Arc::new(AtomicBool::new(false));
    let was_free = Arc::new(AtomicBool::new(false));
    let _daemon = FakeDaemon::start(&dir, {
        let (armed, was_free, path) = (Arc::clone(&armed), Arc::clone(&was_free), dir.config());
        move |_| {
            if armed.swap(false, Ordering::Relaxed)
                && let Ok(lock) = ConfigLock::acquire(&path, Duration::ZERO)
            {
                mute_mic_2(&lock);
                was_free.store(true, Ordering::Relaxed);
            }
        }
    });
    let mut bridge = dir.bridge();
    close_deck(&mut bridge);
    armed.store(true, Ordering::Relaxed);

    save(&mut bridge);

    assert!(
        was_free.load(Ordering::Relaxed),
        "{label}: no request, or the lock was held"
    );
    dir.assert_both_changes();
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i1_i3_change_made_while_the_gui_asks_the_daemon_stays() {
    assert_change_during_request_stays("debounced", |bridge| {
        bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
        bridge.flush_debounced_save().unwrap();
        assert!(!bridge.pending_save());
    });
    assert_change_during_request_stays("flush", |bridge| bridge.flush_pending_save().unwrap());
    assert_change_during_request_stays("now", |bridge| bridge.save_config_now().unwrap());
    assert_change_during_request_stays("shutdown", |bridge| bridge.shutdown().unwrap());
}

/// Another program holds the lock when `save` begins, and writes before it releases the lock.
/// A save that gives up is tried again, so a slow machine cannot fail the test.
fn assert_save_waits_for_the_other_writer(
    label: &str,
    mut save: impl FnMut(&mut GuiEngineBridge) -> bool,
) {
    let dir = Dir::new(label);
    let mut bridge = dir.bridge();
    close_deck(&mut bridge);
    let held = lock(&dir.config());
    let mut muted = held.load_config().unwrap().unwrap();
    muted.inputs[1].mute = true;
    let muted = muted.to_toml_string().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            fs::write(dir.config(), &muted).unwrap();
            drop(held);
        });
        while !save(&mut bridge) {}
    });
    dir.assert_both_changes();
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i1_immediate_saves_read_the_file_after_they_get_the_lock() {
    assert_save_waits_for_the_other_writer("wait-flush", |b| b.flush_pending_save().is_ok());
    assert_save_waits_for_the_other_writer("wait-shutdown", |b| b.shutdown().is_ok());
    assert_save_waits_for_the_other_writer("wait-structural", |b| {
        let mut next = b.config().clone();
        next.inputs[0].name = "Renamed".to_string();
        b.apply_structural_config_for_test(next).is_ok()
    });
    // This one is saved after the daemon has taken it (root ADR 0278).
    assert_save_waits_for_the_other_writer("wait-device", |b| {
        if b.config().inputs.len() == 2 {
            let mut next = b.config().clone();
            next.inputs.push(InputDevice::new("mic-3", "Mic 3"));
            b.apply_structural_config_for_test(next).unwrap();
        }
        b.finish_background_commit_for_test().unwrap();
        b.flush_debounced_save().unwrap();
        !b.pending_save()
    });
}

#[test]
fn adr0247_i1_deleting_the_active_profile_keeps_an_external_change() {
    let dir = Dir::new("delete");
    let mut bridge = dir.bridge();
    bridge
        .save_config_profile_as("show", "Show", None, false, true, false)
        .unwrap();
    close_deck(&mut bridge);
    mute_mic_2(&lock(&dir.config()));

    bridge.delete_config_profile("show", true).unwrap();

    dir.assert_both_changes();
    assert_eq!(dir.file().active_config_profile, None);
    assert_eq!(bridge.config().active_config_profile, None);
    assert!(!dir.0.join("conf/config-profiles/show.toml").exists());

    // The external change reaches the GUI with the reload that the save schedules.
    std::thread::sleep(Duration::from_millis(200));
    assert!(matches!(
        bridge.poll_config_watch(),
        Some(ConfigReloadOutcome::Applied { .. })
    ));
    assert!(bridge.config().inputs[1].mute);
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i4_missing_active_profile_file_changes_nothing() {
    let dir = Dir::new("delete-missing");
    let mut bridge = dir.bridge();
    bridge
        .save_config_profile_as("show", "Show", None, false, true, false)
        .unwrap();
    fs::remove_file(dir.0.join("conf/config-profiles/show.toml")).unwrap();
    let before = fs::read(dir.config()).unwrap();

    assert!(bridge.delete_config_profile("show", true).is_err());

    assert_eq!(fs::read(dir.config()).unwrap(), before);
    assert_eq!(
        bridge.config().active_config_profile.as_deref(),
        Some("show")
    );
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i6_debounced_save_tries_again_without_an_error_or_a_second_request() {
    let dir = Dir::new("busy-debounced");
    let daemon = FakeDaemon::start(&dir, |_| {});
    let mut bridge = dir.bridge();
    close_deck(&mut bridge);
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    let before = fs::read(dir.config()).unwrap();
    let (gets, commits) = daemon.requests();

    let held = lock(&dir.config());
    for _ in 0..5 {
        bridge.flush_debounced_save().unwrap();
        assert!(bridge.pending_save());
    }
    assert_eq!(fs::read(dir.config()).unwrap(), before);
    assert_eq!(daemon.requests(), (gets + 1, commits + 1));

    mute_mic_2(&held);
    drop(held);
    bridge.flush_debounced_save().unwrap();
    assert!(!bridge.pending_save());
    dir.assert_both_changes();
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i6_new_edit_while_waiting_is_sent() {
    let dir = Dir::new("busy-edit");
    let daemon = FakeDaemon::start(&dir, |_| {});
    let mut bridge = dir.bridge();
    let _held = lock(&dir.config());
    close_deck(&mut bridge);
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    bridge.flush_debounced_save().unwrap();
    let (_, commits) = daemon.requests();

    let layout = UiLayoutConfig {
        show_eq_panel: !bridge.config().ui_layout.show_eq_panel,
        ..bridge.config().ui_layout.clone()
    };
    bridge.set_ui_layout(layout);
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    bridge.flush_debounced_save().unwrap();

    assert_eq!(daemon.requests().1, commits + 1);
}

#[test]
fn adr0247_i4_i6_immediate_saves_give_up_and_keep_the_edits() {
    let dir = Dir::new("busy-now");
    let mut bridge = dir.bridge();
    let before = fs::read(dir.config()).unwrap();
    let held = lock(&dir.config());

    // The edit is in the GUI already, so it waits for the next save.
    close_deck(&mut bridge);
    assert!(bridge.flush_pending_save().is_err());
    assert!(bridge.pending_save());
    bridge.save_config_now().unwrap();
    assert!(bridge.pending_save());

    // An operation fails and leaves the configuration of the GUI as it was.
    let config = bridge.config().clone();
    let mut next = config.clone();
    next.inputs[0].name = "Renamed".to_string();
    assert!(bridge.apply_structural_config_for_test(next).is_err());
    assert_eq!(bridge.config(), &config);
    assert!(bridge.pending_save());
    assert_eq!(fs::read(dir.config()).unwrap(), before);

    drop(held);
    bridge.flush_pending_save().unwrap();
    assert!(!dir.file().ui_layout.show_bottom_deck);
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i6_shutdown_writes_without_the_lock_after_its_wait() {
    let dir = Dir::new("busy-shutdown");
    let mut bridge = dir.bridge();
    close_deck(&mut bridge);
    let held = lock(&dir.config());
    mute_mic_2(&held);

    let started = Instant::now();
    bridge.shutdown().unwrap();

    assert!(started.elapsed() >= Duration::from_secs(1));
    dir.assert_both_changes();
}

/// Writes the profile file as another program does that holds the lock already.
fn write_voice_profile(path: &Path, profile: &VoiceProfileConfig) {
    let file = profile_path(path, &profile.id).unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, profile.to_toml_string().unwrap()).unwrap();
}

fn external_pitch(path: &Path) {
    let mut profile = load_profile(path, "warm").unwrap();
    profile.params.pitch_semitones = 3.0;
    write_voice_profile(path, &profile);
}

#[test]
fn adr0247_i1_voice_profile_changes_keep_an_external_change() {
    let dir = Dir::new("vp");
    let mut bridge = dir.bridge();
    bridge
        .create_profile("warm", Some("Warm"), VoiceTuningMode::Manual)
        .unwrap();
    external_pitch(&dir.config());

    let copy = bridge.duplicate_profile("warm", "copy", None).unwrap();
    assert_eq!(copy.params.pitch_semitones, 3.0);

    let renamed = bridge.rename_profile("warm", "Renamed").unwrap();
    assert_eq!(renamed.params.pitch_semitones, 3.0);
    let file = load_profile(&dir.config(), "warm").unwrap();
    assert_eq!(file, renamed);
    assert_eq!(file.name, "Renamed");
    assert!(bridge.profiles().contains(&file));
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i1_calibration_keeps_an_external_change_of_the_voice_profile() {
    let dir = Dir::new("vp-cal");
    let mut cfg = base_config();
    cfg.graph = Some(voxid::config::AudioGraphConfig {
        nodes: vec![voxid::config::GraphNodeConfig {
            id: "vc-1".to_string(),
            kind: voxid::config::GraphNodeKind::VoiceConversion,
            label: None,
            device_id: None,
            enabled: true,
            bypass: false,
            position: voxid::config::NodePosition { x: 0.0, y: 0.0 },
            params: std::collections::BTreeMap::new(),
        }],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    save_config(&dir.config(), &cfg).unwrap();
    let mut bridge = dir.bridge();
    bridge
        .create_profile("warm", Some("Warm"), VoiceTuningMode::Manual)
        .unwrap();
    bridge.switch_profile("warm").unwrap();
    external_pitch(&dir.config());

    let baseline = SpeakerBaseline {
        f0_median_hz: 180.0,
        f0_iqr_hz: 12.0,
        formant_ratios: [1.0; 3],
        sample_duration_ms: 1_000,
    };
    bridge
        .apply_voice_conversion_calibration("vc-1", baseline)
        .unwrap();

    let file = load_profile(&dir.config(), "warm").unwrap();
    assert_eq!(file.params.pitch_semitones, 3.0);
    assert_eq!(file.baseline, Some(baseline));
    assert_eq!(file.mode, VoiceTuningMode::Sampled);
    bridge.shutdown().unwrap();
}

/// Without the file, the GUI writes what it has in memory, as before root ADR 0247.
#[test]
fn adr0247_i1_missing_voice_profile_file_is_made_from_memory() {
    let dir = Dir::new("vp-gone");
    let mut bridge = dir.bridge();
    bridge
        .create_profile("warm", Some("Warm"), VoiceTuningMode::Sampled)
        .unwrap();
    fs::remove_file(profile_path(&dir.config(), "warm").unwrap()).unwrap();

    bridge.rename_profile("warm", "Renamed").unwrap();

    let file = load_profile(&dir.config(), "warm").unwrap();
    assert_eq!(file.name, "Renamed");
    assert_eq!(file.mode, VoiceTuningMode::Sampled);
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i1_new_voice_profiles_do_not_replace_an_external_file() {
    let dir = Dir::new("vp-new");
    let mut bridge = dir.bridge();
    bridge
        .create_profile("warm", Some("Warm"), VoiceTuningMode::Manual)
        .unwrap();
    let preset = BuiltInVoicePreset::MoeVoice;
    let external = |id: &str| {
        let profile =
            voxid::edit::create_voice_profile(id, Some("Other"), VoiceTuningMode::Manual).unwrap();
        write_voice_profile(&dir.config(), &profile);
        profile
    };
    let mut embedded = external("embedded");
    embedded.name = "From a chain".to_string();
    external("copy");
    external(preset.id());

    assert!(bridge.duplicate_profile("warm", "copy", None).is_err());
    assert!(
        !bridge
            .save_embedded_voice_profile_if_missing(&embedded)
            .unwrap()
    );
    assert_eq!(bridge.ensure_preset_profile(preset).unwrap().name, "Other");

    for id in ["embedded", "copy", preset.id()] {
        assert_eq!(load_profile(&dir.config(), id).unwrap().name, "Other");
    }
    bridge.shutdown().unwrap();
}

#[test]
fn adr0247_i4_i6_voice_profile_changes_fail_while_the_lock_is_held() {
    let dir = Dir::new("vp-busy");
    let mut bridge = dir.bridge();
    bridge
        .create_profile("warm", Some("Warm"), VoiceTuningMode::Manual)
        .unwrap();
    let before = bridge.profiles().to_vec();
    let held = lock(&dir.config());

    assert!(bridge.rename_profile("warm", "Renamed").is_err());
    assert!(bridge.duplicate_profile("warm", "copy", None).is_err());
    assert!(
        bridge
            .create_profile("new", None, VoiceTuningMode::Manual)
            .is_err()
    );
    assert!(bridge.delete_profile("warm").is_err());

    assert_eq!(bridge.profiles(), before);
    assert_eq!(voxid::fs::list_profiles(&dir.config()).unwrap(), before);
    drop(held);
    bridge.rename_profile("warm", "Renamed").unwrap();
    bridge.shutdown().unwrap();
}

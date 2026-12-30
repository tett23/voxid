//! Tests for root ADR 0241: unsaved GUI edits survive external `config.toml` changes.

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use voxid::config::{InputDevice, OutputDevice, RecordingTarget, UiLayoutConfig, VoxidConfig};
use voxid::engine::{
    EngineReconciler, IpcRequest, IpcResponse, ReconcilePlan, engine_endpoint, send_ipc_request,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{
    CONFIG_WATCH_DEBOUNCE, ConfigReloadOutcome, ConfigWatchEvent, DaemonRestartController,
    DaemonRestartError, DaemonRestartOutcome, GuiEngineBridge, SAVE_DEBOUNCE,
};
use voxid_gui::tray::DaemonLifecycleState;

use deck_support::{change_files, save_files, saved_files};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    deck_support::add_bgm_track(&mut cfg, "bgm-1", "BGM 1", "/nonexistent/bgm-1.wav");
    deck_support::add_bgm_track(&mut cfg, "bgm-2", "BGM 2", "/nonexistent/bgm-2.wav");
    cfg.bgm_deck.active_track_id = Some("bgm-1".to_string());
    cfg.ui_layout.show_bottom_deck = true;
    cfg.normalized()
}

/// A bridge attached to a daemon of this process, whose watcher events the test sends.
struct Gui {
    dir: PathBuf,
    path: PathBuf,
    events: mpsc::Sender<ConfigWatchEvent>,
    bridge: GuiEngineBridge,
}

impl Gui {
    fn start(label: &str) -> Self {
        Self::start_with(label, Some(&base_config()))
    }

    fn start_with(label: &str, config: Option<&VoxidConfig>) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx241-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("conf")).unwrap();
        let path = dir.join("conf/config.toml");
        if let Some(config) = config {
            save_files(&path, config);
        }
        let mut bridge = GuiEngineBridge::startup_for_test(path.clone(), dir.join("run")).unwrap();
        let (events, rx) = mpsc::channel();
        bridge.inject_config_watch_rx_for_test(rx);
        Self {
            dir,
            path,
            events,
            bridge,
        }
    }

    /// Changes `config.toml` and the items of the player as another program does.
    fn external_edit(&self, edit: impl FnOnce(&mut VoxidConfig)) {
        change_files(&self.path, &self.dir.join("run"), edit);
    }

    /// Lets the watcher report the file and the debounce elapse.
    fn take_in(&mut self) -> Option<ConfigReloadOutcome> {
        self.events.send(ConfigWatchEvent::PathModified).unwrap();
        assert_eq!(self.bridge.poll_config_watch(), None);
        std::thread::sleep(CONFIG_WATCH_DEBOUNCE + Duration::from_millis(30));
        let outcome = self.bridge.poll_config_watch();
        self.bridge.finish_player_changes_for_test().unwrap();
        outcome
    }

    fn set_deck_open(&mut self, open: bool) {
        self.bridge.set_ui_layout(UiLayoutConfig {
            show_bottom_deck: open,
            ..self.bridge.config().ui_layout.clone()
        });
    }

    /// Sets the gain of `id`, which reaches the daemon at once but not the file.
    fn set_gain(&mut self, id: &str, gain_db: f32) {
        let mut desired = self.bridge.config().clone();
        input_mut(&mut desired, id).gain_db = gain_db;
        self.bridge.commit(desired).unwrap();
    }

    /// The daemon runs what the GUI shows (`I7`).
    fn assert_daemon_agrees(&self) {
        assert_eq!(
            EngineReconciler::diff(&self.daemon(), &daemon_part(self.bridge.config())).unwrap(),
            ReconcilePlan::NoOp
        );
    }

    fn file(&self) -> VoxidConfig {
        load_file(&self.path)
    }

    fn daemon(&self) -> VoxidConfig {
        self.bridge.runtime_config_for_test().unwrap()
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        let _ = self.bridge.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Stands in for `voxid daemon restart`. The restart lasts until the test sends the
/// configuration that the new daemon starts with, or the failure.
struct RestartUntil(std::sync::Mutex<mpsc::Receiver<Result<VoxidConfig, String>>>);

impl RestartUntil {
    fn install(bridge: &mut GuiEngineBridge) -> mpsc::Sender<Result<VoxidConfig, String>> {
        let (finish, finished) = mpsc::channel();
        bridge.set_daemon_restart_controller_for_test(Self(std::sync::Mutex::new(finished)));
        finish
    }
}

impl DaemonRestartController for RestartUntil {
    fn restart_and_wait(
        &self,
        _: &Path,
        runtime_dir: &Path,
        _: Option<voxid::daemon::ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError> {
        let config = self.0.lock().unwrap().recv().unwrap()?;
        let commit = IpcRequest::CommitConfig {
            config: Box::new(config),
        };
        match send_ipc_request(engine_endpoint(runtime_dir), &commit) {
            Ok(IpcResponse::Config(_)) => Ok(()),
            other => Err(format!("{other:?}").into()),
        }
    }
}

/// Polls until the restart that `finish` ended is over.
fn await_restart<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(outcome) = poll() {
            return outcome;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn input<'a>(cfg: &'a VoxidConfig, id: &str) -> &'a InputDevice {
    cfg.inputs.iter().find(|d| d.id == id).unwrap()
}

fn input_mut<'a>(cfg: &'a mut VoxidConfig, id: &str) -> &'a mut InputDevice {
    cfg.inputs.iter_mut().find(|d| d.id == id).unwrap()
}

fn select_track(cfg: &mut VoxidConfig, id: &str) {
    cfg.bgm_deck.active_track_id = Some(id.to_string());
}

fn load_file(path: &Path) -> VoxidConfig {
    saved_files(path).normalized()
}

/// What the daemon knows of `cfg` (root ADR 0262).
fn daemon_part(cfg: &VoxidConfig) -> VoxidConfig {
    cfg.clone().without_items().normalized()
}

#[test]
fn adr0241_i3_closed_panel_stays_closed_when_cli_changes_the_bgm_track() {
    let mut gui = Gui::start("panel");
    gui.set_deck_open(false);
    gui.external_edit(|c| {
        select_track(c, "bgm-2");
        input_mut(c, "mic-2").gain_db = -3.0;
    });

    let outcome = gui.take_in();

    assert!(!gui.bridge.config().ui_layout.show_bottom_deck);
    assert_eq!(
        gui.bridge.config().bgm_deck.active_track_id.as_deref(),
        Some("bgm-2")
    );
    assert!(gui.bridge.pending_save());
    assert_eq!(
        outcome,
        Some(ConfigReloadOutcome::Applied {
            ui_layout_changed: false
        })
    );
}

#[test]
fn adr0241_i1_i7_gain_and_external_edits_of_other_items_are_both_kept() {
    let mut gui = Gui::start("other-items");
    gui.set_gain("mic-1", -6.0);
    gui.external_edit(|c| {
        input_mut(c, "mic-1").mute = true;
        input_mut(c, "mic-2").gain_db = -3.0;
    });

    assert!(matches!(
        gui.take_in(),
        Some(ConfigReloadOutcome::Applied { .. })
    ));

    let config = gui.bridge.config();
    assert_eq!(input(config, "mic-1").gain_db, -6.0);
    assert!(input(config, "mic-1").mute);
    assert_eq!(input(config, "mic-2").gain_db, -3.0);
    gui.assert_daemon_agrees();
    assert_eq!(input(&gui.daemon(), "mic-1").gain_db, -6.0);
}

#[test]
fn adr0241_i1_i7_same_gain_changed_by_both_keeps_the_gui_value_in_the_engine() {
    let mut gui = Gui::start("same-item");
    gui.set_gain("mic-1", -6.0);
    gui.external_edit(|c| input_mut(c, "mic-1").gain_db = -3.0);

    gui.take_in();

    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, -6.0);
    assert_eq!(input(&gui.daemon(), "mic-1").gain_db, -6.0);
    gui.assert_daemon_agrees();
    assert!(gui.bridge.pending_save());
}

#[test]
fn adr0241_i7_unsaved_gain_returns_to_the_engine_after_an_external_layout_edit() {
    let mut gui = Gui::start("layout-only");
    gui.set_gain("mic-1", -6.0);
    gui.external_edit(|c| c.ui_layout.graph_zoom = 1.5);

    gui.take_in();

    assert_eq!(gui.bridge.config().ui_layout.graph_zoom, 1.5);
    assert_eq!(input(&gui.daemon(), "mic-1").gain_db, -6.0);
}

#[test]
fn adr0241_i3_equal_changes_leave_nothing_to_save() {
    let mut gui = Gui::start("equal");
    gui.set_gain("mic-1", -6.0);
    gui.external_edit(|c| input_mut(c, "mic-1").gain_db = -6.0);

    gui.take_in();

    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, -6.0);
    assert!(!gui.bridge.pending_save());
}

#[test]
fn adr0241_i3_without_unsaved_edits_the_external_values_apply() {
    let mut gui = Gui::start("clean");
    gui.external_edit(|c| {
        c.ui_layout.show_bottom_deck = false;
        input_mut(c, "mic-1").gain_db = -3.0;
    });

    assert_eq!(
        gui.take_in(),
        Some(ConfigReloadOutcome::Applied {
            ui_layout_changed: true
        })
    );
    assert_eq!(gui.bridge.config().normalized(), gui.file());
    assert!(!gui.bridge.pending_save());
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i3_two_external_changes_keep_the_edit_and_its_deadline() {
    let mut gui = Gui::start("twice");
    gui.set_deck_open(false);
    gui.bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);

    gui.external_edit(|c| select_track(c, "bgm-2"));
    gui.take_in();
    gui.external_edit(|c| input_mut(c, "mic-2").gain_db = -3.0);
    gui.take_in();
    assert!(gui.bridge.pending_save());

    // The deadline passed before the external changes, so the save happens at once.
    gui.bridge.flush_debounced_save().unwrap();
    assert!(!gui.bridge.pending_save());
    let mut expected = base_config();
    expected.ui_layout.show_bottom_deck = false;
    select_track(&mut expected, "bgm-2");
    input_mut(&mut expected, "mic-2").gain_db = -3.0;
    assert_eq!(gui.file(), expected);
    assert_eq!(gui.bridge.config().normalized(), expected);
}

#[test]
fn adr0241_i1_i7_external_sample_rate_change_keeps_unsaved_edits() {
    let mut gui = Gui::start("rate");
    gui.set_gain("mic-1", -6.0);
    gui.set_deck_open(false);
    gui.external_edit(|c| c.audio.sample_rate = 44_100);

    gui.take_in();

    assert_eq!(gui.bridge.config().audio.sample_rate, 44_100);
    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, -6.0);
    assert!(!gui.bridge.config().ui_layout.show_bottom_deck);
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i1_external_change_back_to_the_own_text_is_taken_in() {
    let mut gui = Gui::start("back");
    gui.set_deck_open(false);
    gui.bridge.flush_pending_save().unwrap();
    let own_text = fs::read_to_string(&gui.path).unwrap();
    let own_gain = input(gui.bridge.config(), "mic-1").gain_db;
    gui.external_edit(|c| input_mut(c, "mic-1").gain_db = own_gain - 5.0);
    gui.take_in();
    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, own_gain - 5.0);

    fs::write(&gui.path, own_text).unwrap();
    gui.take_in();

    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, own_gain);
}

/// Edits the layout and the gain, lets another program change the file, and saves with `save`
/// before the GUI takes that in.
fn assert_save_keeps_external_change(label: &str, save: impl FnOnce(&mut GuiEngineBridge)) -> Gui {
    let mut gui = Gui::start(label);
    gui.set_gain("mic-1", -6.0);
    gui.set_deck_open(false);
    gui.external_edit(|c| {
        select_track(c, "bgm-2");
        input_mut(c, "mic-2").gain_db = -3.0;
    });

    save(&mut gui.bridge);
    // The change of a device is saved once the daemon has it (root ADR 0278).
    gui.bridge.finish_background_commit_for_test().unwrap();

    let file = gui.file();
    assert_eq!(input(&file, "mic-1").gain_db, -6.0);
    assert!(!file.ui_layout.show_bottom_deck);
    let active = file.bgm_deck.active_track_id.as_deref();
    assert_eq!(active, Some("bgm-2"), "{label}");
    assert_eq!(input(&file, "mic-2").gain_db, -3.0);
    gui
}

#[test]
fn adr0241_i4_save_before_the_reload_keeps_the_external_change() {
    let mut gui = assert_save_keeps_external_change("i4-debounced", |bridge| {
        bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
        bridge.flush_debounced_save().unwrap();
        assert!(!bridge.pending_save());
    });

    // The save schedules the reload by itself, which shows the external change.
    std::thread::sleep(CONFIG_WATCH_DEBOUNCE + Duration::from_millis(30));
    assert!(matches!(
        gui.bridge.poll_config_watch(),
        Some(ConfigReloadOutcome::Applied { .. })
    ));
    assert_eq!(gui.bridge.config().normalized(), gui.file());
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i4_every_immediate_save_keeps_the_external_change() {
    assert_save_keeps_external_change("i4-shutdown", |bridge| bridge.shutdown().unwrap());
    assert_save_keeps_external_change("i4-now", |bridge| bridge.save_config_now().unwrap());
    let gui = assert_save_keeps_external_change("i4-structural", |bridge| {
        let mut next = bridge.config().clone();
        next.inputs.push(InputDevice::new("mic-3", "Mic 3"));
        bridge.apply_structural_config_for_test(next).unwrap();
    });
    assert!(gui.file().inputs.iter().any(|d| d.id == "mic-3"));
    assert_save_keeps_external_change("i4-profile", |bridge| {
        bridge
            .save_config_profile_as("live", "Live", None, false, true, false)
            .unwrap();
        bridge.switch_config_profile("live", None).unwrap();
    });
}

#[test]
fn adr0241_i4_save_does_not_rewrite_a_file_that_already_says_the_same() {
    let mut gui = Gui::start("i4-same");
    gui.set_gain("mic-1", -6.0);
    let mut external = daemon_part(&gui.file());
    input_mut(&mut external, "mic-1").gain_db = -6.0;
    let text = format!("# by hand\n{}", external.to_toml_string().unwrap());
    fs::write(&gui.path, &text).unwrap();

    gui.bridge.flush_pending_save().unwrap();

    assert!(!gui.bridge.pending_save());
    assert_eq!(gui.bridge.config_save_count(), 0);
    assert_eq!(fs::read_to_string(&gui.path).unwrap(), text);
}

#[test]
fn adr0241_i5_invalid_text_changes_nothing_and_delays_the_save() {
    let mut gui = Gui::start("i5-invalid");
    gui.set_deck_open(false);
    let before = gui.bridge.config().clone();
    fs::write(&gui.path, "inputs = [").unwrap();

    assert!(matches!(
        gui.take_in(),
        Some(ConfigReloadOutcome::Rejected(_))
    ));
    assert_eq!(gui.bridge.config(), &before);
    assert!(gui.bridge.pending_save());

    gui.bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    gui.bridge.flush_debounced_save().unwrap();
    assert!(gui.bridge.pending_save());
    assert_eq!(fs::read_to_string(&gui.path).unwrap(), "inputs = [");
    // The delay is a full interval: the next poll still does not save.
    gui.bridge
        .backdate_dirty_for_test(SAVE_DEBOUNCE - Duration::from_millis(500));
    save_config(&gui.path, &daemon_part(&base_config())).unwrap();
    gui.bridge.flush_debounced_save().unwrap();
    assert!(gui.bridge.pending_save());

    // An immediate save writes over the invalid text.
    fs::write(&gui.path, "inputs = [").unwrap();
    gui.bridge.flush_pending_save().unwrap();
    assert_eq!(gui.file(), before.normalized());
}

#[test]
fn adr0241_i5_unanswered_daemon_leaves_the_gui_as_it_was() {
    let mut gui = Gui::start("i5-daemon");
    gui.set_gain("mic-1", -6.0);
    gui.set_deck_open(false);
    let before = gui.bridge.config().clone();
    gui.bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    gui.external_edit(|c| input_mut(c, "mic-2").gain_db = -3.0);
    let _ = gui.bridge.send_ipc_request_for_test(IpcRequest::Shutdown);

    assert!(matches!(
        gui.take_in(),
        Some(ConfigReloadOutcome::Rejected(_))
    ));
    assert_eq!(gui.bridge.config(), &before);
    assert!(gui.bridge.pending_save());

    // The deadline and the base are kept too: the save is due and still merges.
    gui.bridge.flush_debounced_save().unwrap();
    assert!(!gui.bridge.pending_save());
    assert_eq!(input(&gui.file(), "mic-1").gain_db, -6.0);
    assert_eq!(input(&gui.file(), "mic-2").gain_db, -3.0);
}

#[cfg(unix)]
#[test]
fn adr0241_i5_failed_save_keeps_the_edit_which_the_daemon_already_has() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut gui = Gui::start("i5-write");
    gui.set_deck_open(false);
    let conf = gui.path.parent().unwrap().to_path_buf();
    let set_mode = |mode| fs::set_permissions(&conf, fs::Permissions::from_mode(mode)).unwrap();

    set_mode(0o555);
    let result = gui.bridge.flush_pending_save();
    // The layout, which no command carries, is sent before the write.
    let daemon = gui.daemon();
    set_mode(0o755);

    assert!(result.is_err());
    assert!(gui.bridge.pending_save());
    assert!(!gui.bridge.config().ui_layout.show_bottom_deck);
    assert!(!daemon.ui_layout.show_bottom_deck);
    gui.bridge.flush_pending_save().unwrap();
    assert!(!gui.file().ui_layout.show_bottom_deck);
}

#[test]
fn adr0241_i3_without_a_file_at_start_unsaved_edits_keep_the_gui_configuration() {
    let mut gui = Gui::start_with("no-base", None);
    gui.set_deck_open(true);
    save_config(&gui.path, &daemon_part(&base_config())).unwrap();
    let before = gui.bridge.config().normalized();

    gui.take_in();

    assert_eq!(gui.bridge.config().normalized(), before);
    assert!(gui.bridge.pending_save());
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i2_dropped_edits_are_reported() {
    let mut gui = Gui::start("dropped");
    let mut desired = gui.bridge.config().clone();
    desired.recording.target = RecordingTarget::Input {
        id: "mic-2".to_string(),
    };
    gui.bridge.commit(desired).unwrap();
    gui.set_deck_open(false);
    gui.external_edit(|c| c.inputs.retain(|input| input.id != "mic-2"));

    gui.take_in();

    assert_eq!(
        gui.bridge.config().recording.target,
        RecordingTarget::MonitorOutput
    );
    assert!(!gui.bridge.config().ui_layout.show_bottom_deck);
    assert!(
        gui.bridge
            .take_warnings()
            .iter()
            .any(|w| w.contains("dropped: recording"))
    );
}

#[test]
fn adr0241_i5_reload_waits_while_the_daemon_restarts() {
    let mut gui = Gui::start("restart");
    gui.external_edit(|c| input_mut(c, "mic-1").gain_db = -3.0);
    let running = gui.bridge.daemon_lifecycle_state().clone();
    gui.bridge
        .set_daemon_lifecycle_state_for_test(DaemonLifecycleState::Restarting);
    assert_eq!(gui.take_in(), None);

    gui.bridge.set_daemon_lifecycle_state_for_test(running);
    assert_eq!(gui.bridge.poll_config_watch(), None);
    std::thread::sleep(CONFIG_WATCH_DEBOUNCE + Duration::from_millis(30));
    assert!(matches!(
        gui.bridge.poll_config_watch(),
        Some(ConfigReloadOutcome::Applied { .. })
    ));
    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, -3.0);
}

#[test]
fn adr0241_i6_daemon_keeps_the_unsaved_gain_before_the_gui_sends_it_again() {
    let mut gui = Gui::start("i6-daemon");
    gui.set_gain("mic-1", -6.0);
    gui.external_edit(|c| input_mut(c, "mic-2").gain_db = -3.0);

    // The GUI has not taken in the file yet: every value comes from the daemon alone.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let daemon = gui.daemon();
        assert_eq!(input(&daemon, "mic-1").gain_db, -6.0);
        if input(&daemon, "mic-2").gain_db == -3.0 {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }

    gui.take_in();
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i6_structural_save_replaces_the_value_that_the_daemon_had_unsaved() {
    let mut gui = Gui::start("i6-structural");
    gui.set_gain("mic-1", -6.0);
    let mut next = gui.bridge.config().clone();
    input_mut(&mut next, "mic-1").gain_db = -9.0;
    next.inputs.push(InputDevice::new("mic-3", "Mic 3"));
    gui.bridge.apply_structural_config_for_test(next).unwrap();
    gui.bridge.finish_background_commit_for_test().unwrap();

    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(input(&gui.daemon(), "mic-1").gain_db, -9.0);
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i6_applying_the_active_profile_again_replaces_the_unsaved_gain() {
    let mut gui = Gui::start("i6-profile");
    gui.bridge
        .save_config_profile_as("live", "Live", None, false, true, false)
        .unwrap();
    gui.set_gain("mic-1", -6.0);
    gui.bridge.switch_config_profile("live", None).unwrap();

    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(input(gui.bridge.config(), "mic-1").gain_db, 0.0);
    assert_eq!(input(&gui.daemon(), "mic-1").gain_db, 0.0);
    gui.assert_daemon_agrees();
}

#[test]
fn adr0241_i7_edits_made_while_the_daemon_restarts_are_kept_and_sent() {
    let mut gui = Gui::start("restart-edits");
    gui.set_gain("mic-1", -6.0);
    let finish = RestartUntil::install(&mut gui.bridge);
    assert!(gui.bridge.begin_daemon_restart().unwrap());
    // The gain is saved before the restart. The new daemon does not know these edits.
    gui.set_deck_open(false);
    let _ = gui
        .bridge
        .set_monitor_device(Some("Headphones".to_string()));
    gui.bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    // Another program changes the file before the new daemon reads it.
    gui.external_edit(|c| {
        input_mut(c, "mic-2").gain_db = -3.0;
        c.ui_layout.graph_zoom = 1.5;
    });
    finish.send(Ok(gui.file())).unwrap();

    let (outcome, _) = await_restart(|| gui.bridge.poll_daemon_restart());
    assert!(matches!(outcome, DaemonRestartOutcome::Restarted(_)));

    let config = gui.bridge.config();
    assert!(!config.ui_layout.show_bottom_deck);
    assert_eq!(config.monitor_device.as_deref(), Some("Headphones"));
    assert_eq!(config.ui_layout.graph_zoom, 1.5);
    assert_eq!(input(config, "mic-1").gain_db, -6.0);
    assert_eq!(input(config, "mic-2").gain_db, -3.0);
    gui.bridge.finish_background_commit_for_test().unwrap();
    assert_eq!(
        gui.daemon().monitor_device.as_deref(),
        Some("Headphones"),
        "the daemon gets the edit without waiting for the save"
    );
    gui.assert_daemon_agrees();

    // The change of a device is saved as soon as the daemon has it (root ADR 0278).
    assert!(!gui.bridge.pending_save());
    assert_eq!(gui.file(), gui.bridge.config().normalized());
}

#[test]
fn adr0241_i3_restart_without_edits_takes_the_configuration_of_the_daemon() {
    let mut gui = Gui::start("restart-clean");
    let finish = RestartUntil::install(&mut gui.bridge);
    assert!(gui.bridge.begin_daemon_restart().unwrap());
    // As when `config.toml` disappeared (root ADR 0244): nothing of the old configuration stays.
    let default = VoxidConfig::default().normalized();
    finish.send(Ok(default.clone())).unwrap();
    await_restart(|| gui.bridge.poll_daemon_restart());
    assert_eq!(daemon_part(gui.bridge.config()), default);
    assert!(!gui.bridge.pending_save());
}

#[test]
fn adr0241_i5_failed_restart_keeps_the_edits() {
    let mut gui = Gui::start("restart-failed");
    let finish = RestartUntil::install(&mut gui.bridge);
    assert!(gui.bridge.begin_daemon_restart().unwrap());
    gui.set_deck_open(false);
    let before = gui.bridge.config().clone();
    finish.send(Err("no daemon".to_string())).unwrap();
    let (outcome, _) = await_restart(|| gui.bridge.poll_daemon_restart());
    assert!(matches!(outcome, DaemonRestartOutcome::Failed { .. }));
    assert_eq!(gui.bridge.config(), &before);
    assert!(gui.bridge.pending_save());
}

#[test]
fn adr0241_i2_edits_that_no_longer_fit_after_a_restart_are_reported() {
    let mut gui = Gui::start("restart-dropped");
    let finish = RestartUntil::install(&mut gui.bridge);
    assert!(gui.bridge.begin_daemon_restart().unwrap());
    gui.set_deck_open(false);
    let mut next = gui.bridge.config().clone();
    next.sends.push(voxid::config::MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "main".to_string(),
        level_db: -6.0,
        tap: voxid::config::SendTap::PostFader,
        enabled: true,
    });
    gui.bridge.commit(next).unwrap();
    let _ = gui.bridge.take_warnings();
    let mut started_with = base_config();
    started_with.outputs[0].id = "other".to_string();
    finish.send(Ok(started_with)).unwrap();
    await_restart(|| gui.bridge.poll_daemon_restart());
    assert!(!gui.bridge.config().ui_layout.show_bottom_deck);
    assert_eq!(gui.bridge.config().sends, []);
    let warnings = gui.bridge.take_warnings();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("no longer fit were dropped: sends")),
        "{warnings:?}"
    );
}

#[gpui::test]
fn adr0241_i3_app_shows_the_kept_panel_and_the_external_layout_after_a_restart(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    let dir = PathBuf::from("/tmp").join(format!("vx241-app-r-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    save_files(&path, &base_config());
    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, path.clone(), dir.join("run"))
    });

    app.update(cx, |this, _| {
        let finish = RestartUntil::install(this.bridge_mut_for_test().unwrap());
        assert!(
            this.bridge_mut_for_test()
                .unwrap()
                .begin_daemon_restart()
                .unwrap()
        );
        this.layout_mut_for_test()
            .edit_for_test(|c| c.show_bottom_deck = false);
        // Puts the whole layout, with the closed panel, into the unsaved configuration.
        this.set_ui_text_scale(1.25);
        let mut external = load_file(&path);
        external.ui_layout.graph_zoom = 1.5;
        external.ui_layout.right_pane_collapsed = !external.ui_layout.right_pane_collapsed;
        let right_pane_collapsed = external.ui_layout.right_pane_collapsed;
        let external = daemon_part(&external);
        save_config(&path, &external).unwrap();
        finish.send(Ok(external)).unwrap();
        await_restart(|| this.poll_daemon_restart().then_some(()));

        assert!(!this.layout().show_bottom_deck());
        assert_eq!(this.state.right_pane_collapsed, right_pane_collapsed);
        // The next layout edit writes what the screen shows.
        this.set_ui_text_scale(1.5);
        this.flush_pending_save().unwrap();
        let file = load_file(&path);
        assert!(!file.ui_layout.show_bottom_deck);
        assert_eq!(file.ui_layout.graph_zoom, 1.5);
        assert_eq!(file.ui_layout.right_pane_collapsed, right_pane_collapsed);
        this.bridge_mut().unwrap().shutdown().unwrap();
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0241_i3_app_keeps_the_panel_closed_and_saves_both_changes(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    let dir = PathBuf::from("/tmp").join(format!("vx241-app-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    save_files(&path, &base_config());
    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, path.clone(), dir.join("run"))
    });

    app.update(cx, |this, _| {
        this.layout_mut_for_test()
            .edit_for_test(|c| c.show_bottom_deck = false);
        // Puts the whole layout, with the closed panel, into the unsaved configuration.
        this.set_ui_text_scale(1.25);
        change_files(&path, &dir.join("run"), |external| {
            select_track(external, "bgm-2");
            // Another layout field makes the app apply the layout again.
            external.ui_layout.graph_zoom = 1.5;
        });

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            this.apply_external_config_str_for_test(&text),
            ConfigReloadOutcome::Applied {
                ui_layout_changed: true
            }
        );

        assert!(!this.layout().show_bottom_deck());
        assert_eq!(this.layout().graph_zoom(), 1.5);
        this.finish_loading_audio_for_test();
        this.flush_pending_save().unwrap();
        let file = load_file(&path);
        assert!(!file.ui_layout.show_bottom_deck);
        assert_eq!(file.bgm_deck.active_track_id.as_deref(), Some("bgm-2"));
        this.bridge_mut().unwrap().shutdown().unwrap();
    });
    let _ = fs::remove_dir_all(&dir);
}

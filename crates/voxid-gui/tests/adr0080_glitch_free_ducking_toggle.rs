use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::AppContext as _;
use voxid::config::{
    DuckingTarget, InputDevice, OutputDevice, SidechainDuckingConfig, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, IpcRequest, IpcResponse, IpcServer,
    RuntimeLock, RuntimeMode, engine_endpoint,
};
use voxid::fs::{load_config, save_config};
use voxid::ui_state::{ChannelId, WaveformBucket};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET, SAVE_DEBOUNCE};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0080-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.ducking.push(SidechainDuckingConfig::new(
        "duck-a",
        "mic",
        DuckingTarget::Input("bgm".to_string()),
    ));
    cfg.normalized()
}

fn sample_bucket(channel_id: ChannelId, seq: u64) -> WaveformBucket {
    WaveformBucket {
        channel_id,
        seq,
        peak_l_linear: 0.4,
        peak_r_linear: 0.35,
        rms_l_linear: 0.25,
        rms_r_linear: 0.2,
        true_peak_dbtp: -8.0,
        lufs_momentary: -12.0,
        clipped: false,
    }
}

#[test]
fn adr0080_i1_i3_a1_a3_set_ducking_rule_enabled_live_and_debounced_save() {
    let dir = temp_dir("bridge");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt-emb");
    fs::create_dir_all(&rt_dir).unwrap();
    let initial = sample_config();
    save_config(&cfg_path, &initial).unwrap();

    // 1. In-process test daemon: 10 consecutive toggles without save, debounced save timing, missing ID error.
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let saves_before = bridge.config_save_count();

    for i in 0..10 {
        let target_enabled = i % 2 == 1;
        bridge
            .set_ducking_rule_enabled("duck-a", target_enabled)
            .expect("toggle ducking rule");
        assert_eq!(bridge.ducking_rules()[0].enabled, target_enabled);
        assert!(bridge.pending_save());
        assert_eq!(bridge.config_save_count(), saves_before);
    }
    // After 10 iterations (i = 0..10), last i = 9 -> target_enabled = true.
    assert!(bridge.ducking_rules()[0].enabled);

    // Toggle to false for persistence verification.
    bridge
        .set_ducking_rule_enabled("duck-a", false)
        .expect("disable duck-a");
    assert!(!bridge.ducking_rules()[0].enabled);
    assert!(bridge.pending_save());
    assert_eq!(bridge.config_save_count(), saves_before);

    // < 5s: must not flush.
    bridge.backdate_dirty_for_test(Duration::from_millis(4900));
    bridge.flush_debounced_save().unwrap();
    assert!(bridge.pending_save());
    assert_eq!(bridge.config_save_count(), saves_before);
    assert!(load_config(&cfg_path).unwrap().unwrap().ducking[0].enabled);

    // >= SAVE_DEBOUNCE (5s): flushes once.
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    bridge.flush_debounced_save().unwrap();
    assert!(!bridge.pending_save());
    assert_eq!(bridge.config_save_count(), saves_before + 1);
    assert!(!load_config(&cfg_path).unwrap().unwrap().ducking[0].enabled);

    // Missing rule id returns Err without dirtying or saving.
    let err = bridge
        .set_ducking_rule_enabled("missing-rule", false)
        .expect_err("missing rule must fail");
    assert!(matches!(err, EngineError::InvalidConfig(_)));
    assert!(!bridge.pending_save());
    assert_eq!(bridge.config_save_count(), saves_before + 1);

    bridge.shutdown().unwrap();

    // 2. AttachedClient: 10 toggles send only SetDuckingRuleEnabled and zero ReloadConfig.
    save_config(&cfg_path, &initial).unwrap();
    let rt_dir_att = dir.join("rt-att");
    fs::create_dir_all(&rt_dir_att).unwrap();
    let _daemon_lock = RuntimeLock::acquire(&rt_dir_att).unwrap();
    let sock_path = engine_endpoint(&rt_dir_att);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime = AudioEngineRuntime::new_in_process(initial.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime");
    let status = runtime.status();
    let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let cfg_srv = initial.clone();

    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                recorded_srv.lock().unwrap().push(req.clone());
                match req {
                    IpcRequest::Status => IpcResponse::Status(status.clone()),
                    IpcRequest::GetConfig => IpcResponse::Config(cfg_srv.clone()),
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let mut attached = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir_att).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);
    recorded.lock().unwrap().clear();

    for i in 0..10 {
        let target_enabled = i % 2 == 1;
        attached
            .set_ducking_rule_enabled("duck-a", target_enabled)
            .expect("attached toggle");
    }

    let reqs = {
        let mut guard = recorded.lock().unwrap();
        std::mem::take(&mut *guard)
    };
    assert!(
        !reqs.iter().any(|r| matches!(r, IpcRequest::ReloadConfig)),
        "ReloadConfig must not be sent during ducking enable toggle"
    );
    let sent: Vec<(usize, bool)> = reqs
        .iter()
        .filter_map(|r| match r {
            IpcRequest::SendCommand(EngineCommand::SetDuckingRuleEnabled { index, enabled }) => {
                Some((*index, *enabled))
            }
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 10);
    for (i, (index, enabled)) in sent.iter().enumerate() {
        assert_eq!(*index, 0);
        assert_eq!(*enabled, i % 2 == 1);
    }

    let err = attached
        .set_ducking_rule_enabled("missing-rule", true)
        .expect_err("missing rule must fail in attached mode");
    assert!(matches!(err, EngineError::InvalidConfig(_)));
    assert!(recorded.lock().unwrap().is_empty());

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    attached.shutdown().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0080_i1_i3_a1_a3_toggle_channel_ducking_strip_multi_rule_gpui(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("gpui");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    // Multi-rule channel: two rules targeting `stream` output bus.
    cfg.ducking.push(SidechainDuckingConfig::new(
        "duck-stream-1",
        "mic",
        DuckingTarget::OutputBus("stream".to_string()),
    ));
    cfg.ducking.push(SidechainDuckingConfig::new(
        "duck-stream-2",
        "bgm",
        DuckingTarget::OutputBus("stream".to_string()),
    ));
    save_config(&cfg_path, &cfg.normalized()).unwrap();

    let app = cx
        .new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir));

    app.update(cx, |this, _cx| {
        let bgm_cid = ChannelId(0);
        let stream_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);

        // 1. Channel with 0 rules: first click creates rule (structural), next 10 clicks are live.
        assert!(this.channel_ducking_rules(bgm_cid).is_empty());
        let saves_initial = this.config_save_count();
        this.toggle_channel_ducking_strip(bgm_cid);
        assert_eq!(this.channel_ducking_rules(bgm_cid).len(), 1);
        assert_eq!(this.config_save_count(), saves_initial + 1);

        let saves_after_create = this.config_save_count();
        for i in 0..10 {
            this.toggle_channel_ducking_strip(bgm_cid);
            assert_eq!(this.config_save_count(), saves_after_create);
            assert!(this.bridge_mut().unwrap().pending_save());
            assert_eq!(this.channel_ducking_rules(bgm_cid)[0].enabled, i % 2 == 1);

            // Waveform history continues updating on every tick without interruption.
            assert!(this.push_waveform_bucket_for_test(sample_bucket(bgm_cid, i as u64 + 1)));
            assert!(this.tick_waveform());
        }

        // 2. Multi-rule channel (`stream_cid`): toggles both rules without saving.
        let stream_rules = this.channel_ducking_rules(stream_cid);
        assert_eq!(stream_rules.len(), 2);
        assert!(stream_rules.iter().all(|r| r.enabled));

        this.toggle_channel_ducking_strip(stream_cid);
        assert_eq!(this.config_save_count(), saves_after_create);
        assert!(
            this.channel_ducking_rules(stream_cid)
                .iter()
                .all(|r| !r.enabled)
        );

        this.toggle_channel_ducking_strip(stream_cid);
        assert_eq!(this.config_save_count(), saves_after_create);
        assert!(
            this.channel_ducking_rules(stream_cid)
                .iter()
                .all(|r| r.enabled)
        );

        this.toggle_channel_ducking_strip(stream_cid);
        assert!(
            this.channel_ducking_rules(stream_cid)
                .iter()
                .all(|r| !r.enabled)
        );

        // Flush and verify config.toml reflects all toggled states.
        this.bridge_mut().unwrap().flush_pending_save().unwrap();
        assert!(!this.bridge_mut().unwrap().pending_save());
        let saved = load_config(&cfg_path).unwrap().unwrap();
        let stream_saved: Vec<_> = saved
            .ducking
            .iter()
            .filter(|r| r.target_id == DuckingTarget::OutputBus("stream".to_string()))
            .collect();
        assert_eq!(stream_saved.len(), 2);
        assert!(stream_saved.iter().all(|r| !r.enabled));
    });

    let _ = fs::remove_dir_all(&dir);
}

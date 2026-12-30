#![cfg(feature = "ipc")]

use std::io::Cursor;

use voxid::config::{
    EqBandConfig, EqFilterType, HowlingProtectionMode, InputChannelMode, MAX_EQ_BANDS,
};
use voxid::engine::ipc_wire::{
    IPC_FRAME_HEADER_BYTES, IPC_FRAME_MAGIC, IPC_FRAME_VERSION, MAX_DRIVER_TOGGLES,
    MAX_IPC_PAYLOAD_BYTES, MAX_LIVE_COMMANDS, decode_ack_payload, decode_engine_command,
    decode_frame_header, decode_hello_req, decode_hello_resp, decode_live_commit_payload,
    decode_revision_mismatch_payload, decode_status_resp, encode_ack_frame, encode_ack_payload,
    encode_engine_command, encode_frame_header, encode_hello_req, encode_hello_resp,
    encode_live_commit_frame, encode_live_commit_payload, encode_revision_mismatch_frame,
    encode_revision_mismatch_payload, encode_status_frame, encode_status_resp, read_frame,
};
use voxid::engine::{
    AckPayload, EngineCommand, GraphNodeParamKey, HelloRespPayload, IpcFrameKind,
    LiveCommitPayload, RevisionMismatchPayload, compiled_graph::ParametricEqSnapshot,
};
use voxid::mixer::{BusId, GroupId, InputId, SendTap, SoloMode};
use voxid::ui_state::{AudioEngineStatus, DeviceLatencyMetrics, IoClockMode};

fn sample_eq(band_count: u8) -> ParametricEqSnapshot {
    let mut bands = [EqBandConfig::default(); MAX_EQ_BANDS];
    let filter_types = [
        EqFilterType::LowShelf,
        EqFilterType::Peaking,
        EqFilterType::HighShelf,
        EqFilterType::LowPass,
        EqFilterType::HighPass,
    ];
    for i in 0..(usize::from(band_count).min(MAX_EQ_BANDS)) {
        bands[i] = EqBandConfig {
            enabled: i % 2 == 0,
            filter_type: filter_types[i % filter_types.len()],
            freq_hz: 100.0 + (i as f32) * 500.0,
            gain_db: (i as f32) - 3.5,
            q: 0.707 + (i as f32) * 0.25,
            slope_db_oct: match i % 3 {
                0 => 12,
                1 => 24,
                _ => 48,
            },
        };
    }
    ParametricEqSnapshot {
        bypass: band_count % 2 == 1,
        band_count,
        bands,
    }
}

#[test]
fn adr0166_i2_frame_header_rejects_bad_magic_version_kind_and_overflow() {
    // Valid boundary: payload_len == MAX_IPC_PAYLOAD_BYTES
    let max_hdr = encode_frame_header(IpcFrameKind::CommitConfigFullReq, MAX_IPC_PAYLOAD_BYTES)
        .expect("max payload length must succeed");
    assert_eq!(
        decode_frame_header(&max_hdr).unwrap(),
        (IpcFrameKind::CommitConfigFullReq, MAX_IPC_PAYLOAD_BYTES)
    );

    // Overflow: payload_len == MAX_IPC_PAYLOAD_BYTES + 1
    assert!(encode_frame_header(IpcFrameKind::LiveCommitReq, MAX_IPC_PAYLOAD_BYTES + 1).is_err());
    let mut over_hdr = max_hdr;
    over_hdr[8..12].copy_from_slice(&(MAX_IPC_PAYLOAD_BYTES + 1).to_le_bytes());
    assert!(decode_frame_header(&over_hdr).is_err());
    // read_frame must reject before allocating payload buffer.
    assert!(read_frame(&mut Cursor::new(&over_hdr)).is_err());

    // Bad magic
    let mut bad_magic = encode_frame_header(IpcFrameKind::StatusReq, 0).unwrap();
    bad_magic[0] = b'X';
    assert!(decode_frame_header(&bad_magic).is_err());

    // Unsupported versions: 0 and 2
    for bad_ver in [0u16, 2u16] {
        let mut hdr = [0u8; IPC_FRAME_HEADER_BYTES];
        hdr[0..4].copy_from_slice(&IPC_FRAME_MAGIC);
        hdr[4..6].copy_from_slice(&bad_ver.to_le_bytes());
        hdr[6..8].copy_from_slice(&(IpcFrameKind::StatusReq as u16).to_le_bytes());
        assert!(decode_frame_header(&hdr).is_err());
    }

    // Unknown kind
    let mut bad_kind = [0u8; IPC_FRAME_HEADER_BYTES];
    bad_kind[0..4].copy_from_slice(&IPC_FRAME_MAGIC);
    bad_kind[4..6].copy_from_slice(&IPC_FRAME_VERSION.to_le_bytes());
    bad_kind[6..8].copy_from_slice(&0x9999u16.to_le_bytes());
    assert!(decode_frame_header(&bad_kind).is_err());

    // Truncated EOF: header declares 29 bytes, stream ends after 10 bytes
    let mut trunc = encode_frame_header(IpcFrameKind::LiveCommitReq, 29)
        .unwrap()
        .to_vec();
    trunc.extend_from_slice(&[0u8; 10]);
    assert!(read_frame(&mut Cursor::new(&trunc)).is_err());

    // MAX_LIVE_COMMANDS exact boundary succeeds; +1 rejected
    let exact_cmds = LiveCommitPayload {
        expected_revision: 42,
        commands: vec![
            EngineCommand::SetInputGainDb {
                id: InputId(0),
                gain_db: -3.0,
            };
            MAX_LIVE_COMMANDS
        ],
        input_driver_toggles: Vec::new(),
        output_driver_toggles: Vec::new(),
    };
    let encoded_exact = encode_live_commit_payload(&exact_cmds).expect("MAX_LIVE_COMMANDS fits");
    let decoded_exact = decode_live_commit_payload(&encoded_exact).expect("decode exact max");
    assert_eq!(decoded_exact.commands.len(), MAX_LIVE_COMMANDS);

    let mut too_many_cmds = exact_cmds;
    too_many_cmds
        .commands
        .push(EngineCommand::BgmSetFade { fade_seconds: 1.0 });
    assert!(encode_live_commit_payload(&too_many_cmds).is_err());

    let mut forged_count = [0u8; 20];
    forged_count[8..12].copy_from_slice(&((MAX_LIVE_COMMANDS as u32) + 1).to_le_bytes());
    assert!(decode_live_commit_payload(&forged_count).is_err());

    let mut forged_in_toggles = [0u8; 20];
    forged_in_toggles[12..16].copy_from_slice(&((MAX_DRIVER_TOGGLES as u32) + 1).to_le_bytes());
    assert!(decode_live_commit_payload(&forged_in_toggles).is_err());

    let mut forged_out_toggles = [0u8; 20];
    forged_out_toggles[16..20].copy_from_slice(&((MAX_DRIVER_TOGGLES as u32) + 1).to_le_bytes());
    assert!(decode_live_commit_payload(&forged_out_toggles).is_err());

    // Unknown command tag rejected
    assert!(decode_engine_command(&[0xFF]).is_err());

    // EQ band_count == 9 rejected
    let mut bad_eq = vec![0x0Cu8, 0, 0, 0, 0, 0, 9];
    bad_eq.extend_from_slice(&[0u8; 9 * 15]);
    assert!(decode_engine_command(&bad_eq).is_err());
}

#[test]
fn adr0166_i4_roundtrip_all_live_commands_and_status() {
    let all_param_keys = [
        GraphNodeParamKey::GainDb,
        GraphNodeParamKey::Pan,
        GraphNodeParamKey::DelayMs,
        GraphNodeParamKey::ThresholdDb,
        GraphNodeParamKey::Ratio,
        GraphNodeParamKey::AttackMs,
        GraphNodeParamKey::ReleaseMs,
        GraphNodeParamKey::MakeupDb,
        GraphNodeParamKey::CeilingDb,
        GraphNodeParamKey::LowGainDb,
        GraphNodeParamKey::MidGainDb,
        GraphNodeParamKey::HighGainDb,
        GraphNodeParamKey::Strength,
        GraphNodeParamKey::PitchSemitones,
        GraphNodeParamKey::FormantShiftSt,
        GraphNodeParamKey::StereoWidthPct,
        GraphNodeParamKey::MixPct,
        GraphNodeParamKey::BreathinessPct,
        GraphNodeParamKey::SpectralTiltDb,
        GraphNodeParamKey::VoiceTuningMode,
        GraphNodeParamKey::LatencyMode,
        GraphNodeParamKey::TargetF0Hz,
        GraphNodeParamKey::BaselineF0Hz,
        GraphNodeParamKey::AzimuthDeg,
        GraphNodeParamKey::ElevationDeg,
        GraphNodeParamKey::DistanceM,
        GraphNodeParamKey::ReferenceYawDeg,
        GraphNodeParamKey::BinauralMode,
        GraphNodeParamKey::RoomSize,
        GraphNodeParamKey::Damping,
        GraphNodeParamKey::PreDelayMs,
        GraphNodeParamKey::LowCutHz,
        GraphNodeParamKey::StereoWidth,
    ];

    let mut commands = vec![
        EngineCommand::SetHowlingProtectionMode(HowlingProtectionMode::AutoAttenuate),
        EngineCommand::SetHowlingProtectionMode(HowlingProtectionMode::AutoDisable),
        EngineCommand::SetHowlingProtectionMode(HowlingProtectionMode::Off),
        EngineCommand::SetMasterEq { eq: sample_eq(0) },
        EngineCommand::SetMasterEq { eq: sample_eq(8) },
        EngineCommand::SetInputEnabled {
            id: InputId(1),
            enabled: false,
        },
        EngineCommand::SetInputGainDb {
            id: InputId(2),
            gain_db: -6.25,
        },
        EngineCommand::SetInputPan {
            id: InputId(3),
            pan: -50.0,
        },
        EngineCommand::SetInputMute {
            id: InputId(4),
            muted: true,
        },
        EngineCommand::SetInputSolo {
            id: InputId(5),
            solo: SoloMode::Off,
        },
        EngineCommand::SetInputSolo {
            id: InputId(5),
            solo: SoloMode::Pfl,
        },
        EngineCommand::SetInputSolo {
            id: InputId(5),
            solo: SoloMode::Afl,
        },
        EngineCommand::SetInputPhaseInvert {
            id: InputId(6),
            phase_invert: true,
        },
        EngineCommand::SetInputDelayMs {
            id: InputId(7),
            delay_ms: 12.5,
        },
        EngineCommand::SetInputBypass {
            id: InputId(8),
            bypass: true,
        },
        EngineCommand::SetInputChannelMode {
            id: InputId(9),
            channel_mode: InputChannelMode::Stereo,
        },
        EngineCommand::SetInputChannelMode {
            id: InputId(9),
            channel_mode: InputChannelMode::MonoL,
        },
        EngineCommand::SetInputChannelMode {
            id: InputId(9),
            channel_mode: InputChannelMode::MonoR,
        },
        EngineCommand::SetInputChannelMode {
            id: InputId(9),
            channel_mode: InputChannelMode::MonoSum,
        },
        EngineCommand::SetInputEq {
            id: InputId(0),
            eq: sample_eq(8),
        },
        EngineCommand::SetBusGainDb {
            id: BusId(1),
            gain_db: 3.5,
        },
        EngineCommand::SetBusMute {
            id: BusId(2),
            muted: true,
        },
        EngineCommand::SetBusMonitor {
            id: BusId(3),
            monitor: true,
        },
        EngineCommand::SetBusEq {
            id: BusId(0),
            eq: sample_eq(5),
        },
        EngineCommand::SetGroupEnabled {
            id: GroupId(0),
            enabled: false,
        },
        EngineCommand::SetGroupMute {
            id: GroupId(1),
            muted: true,
        },
        EngineCommand::SetGroupSolo {
            id: GroupId(2),
            solo: true,
        },
        EngineCommand::SetGroupMonitor {
            id: GroupId(3),
            monitor: false,
        },
        EngineCommand::SetGroupGainDb {
            id: GroupId(4),
            gain_db: -12.0,
        },
        EngineCommand::SetSend {
            input_id: InputId(1),
            bus_id: BusId(2),
            level_db: -9.5,
            tap: SendTap::PreFader,
            enabled: true,
        },
        EngineCommand::SetSend {
            input_id: InputId(1),
            bus_id: BusId(2),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: false,
        },
        EngineCommand::SetDuckingRuleEnabled {
            index: 7,
            enabled: false,
        },
        EngineCommand::SetGraphNodeEnabled {
            node_index: 3,
            enabled: false,
        },
        EngineCommand::SetGraphNodeBypass {
            node_index: 4,
            bypass: true,
        },
        EngineCommand::SetGraphNodeGainPan {
            node_index: 5,
            gain_db: -1.5,
            pan: 0.25,
        },
        EngineCommand::SetGraphNodeDelayMs {
            node_index: 6,
            delay_ms: 42.0,
        },
        EngineCommand::SetNodeGroupEnabled {
            group_index: 1,
            enabled: false,
        },
        EngineCommand::SetNodeGroupBypass {
            group_index: 2,
            bypass: true,
        },
        EngineCommand::BgmSetFade { fade_seconds: 2.5 },
    ];
    for (i, key) in all_param_keys.into_iter().enumerate() {
        commands.push(EngineCommand::SetGraphNodeParam {
            node_index: i,
            key,
            value: (i as f32) * 0.5,
        });
    }

    for cmd in &commands {
        let enc = encode_engine_command(cmd).expect("encode command");
        let dec = decode_engine_command(&enc).expect("decode command");
        assert_eq!(&dec, cmd, "roundtrip mismatch for {cmd:?}");
    }

    // f32 IEEE 754 bit-exact roundtrip boundaries including -0.0, NaN, INFINITY
    for val in [-0.0_f32, 0.0, -60.0, 12.0, f32::NAN, f32::INFINITY] {
        let cmd = EngineCommand::SetInputGainDb {
            id: InputId(0),
            gain_db: val,
        };
        let enc = encode_engine_command(&cmd).unwrap();
        let EngineCommand::SetInputGainDb { gain_db, .. } = decode_engine_command(&enc).unwrap()
        else {
            panic!("expected SetInputGainDb");
        };
        assert_eq!(gain_db.to_bits(), val.to_bits());
    }

    // LiveCommitPayload with toggles roundtrip
    let payload = LiveCommitPayload {
        expected_revision: 99,
        commands,
        input_driver_toggles: vec![(0, false), (2, true)],
        output_driver_toggles: vec![(1, false)],
    };
    let enc_lc = encode_live_commit_payload(&payload).unwrap();
    let dec_lc = decode_live_commit_payload(&enc_lc).unwrap();
    assert_eq!(dec_lc, payload);

    // HelloReq / HelloResp / Ack / RevisionMismatch roundtrip
    let hello_req = encode_hello_req(1);
    assert_eq!(decode_hello_req(&hello_req).unwrap(), 1);
    let hello_resp = HelloRespPayload {
        protocol_version: 1,
        engine_version: "0.1.0".to_string(),
        shm_protocol_version: 3,
        telemetry_shm_name: Some("/voxid-telemetry-1".to_string()),
        config_revision: 77,
    };
    assert_eq!(
        decode_hello_resp(&encode_hello_resp(&hello_resp).unwrap()).unwrap(),
        hello_resp
    );
    let ack = AckPayload {
        config_revision: 1234,
    };
    assert_eq!(decode_ack_payload(&encode_ack_payload(ack)).unwrap(), ack);
    let mm = RevisionMismatchPayload {
        current_revision: 5678,
    };
    assert_eq!(
        decode_revision_mismatch_payload(&encode_revision_mismatch_payload(mm)).unwrap(),
        mm
    );

    // StatusResp without path must be exactly 82 bytes (12 header + 70 payload)
    let status_none = AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 128,
        estimated_latency_ms: 4.5,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 128,
            device_latency_frames: 64,
            safety_offset_frames: 32,
            graph_latency_frames: 16,
            input_device_latency_frames: 48,
            asrc_buffer_frames: 24,
        },
        clock_mode: IoClockMode::OutputCallbackDirect,
        howling_mode: HowlingProtectionMode::AutoDisable,
        howling_tripped: true,
        current_attenuation_db: -6.0,
        recording_active: true,
        recording_elapsed_ms: 12_345,
        recording_dropped_frames: 7,
        recording_output_path: None,
        recording_start_path: None,
        recording_error: None,
        config_revision: 999,
    };
    let st_frame = encode_status_frame(&status_none).unwrap();
    assert_eq!(st_frame.len(), 82);
    assert_eq!(
        decode_status_resp(&encode_status_resp(&status_none).unwrap()).unwrap(),
        status_none
    );

    // StatusResp with Some(path)
    let mut status_some = status_none;
    status_some.recording_output_path = Some("/tmp/recording.wav".to_string());
    assert_eq!(
        decode_status_resp(&encode_status_resp(&status_some).unwrap()).unwrap(),
        status_some
    );
}

#[test]
fn adr0166_i1_a1_single_gain_live_commit_roundtrip_bytes_under_budget() {
    let req = LiveCommitPayload {
        expected_revision: 1,
        commands: vec![EngineCommand::SetInputGainDb {
            id: InputId(0),
            gain_db: -3.0,
        }],
        input_driver_toggles: Vec::new(),
        output_driver_toggles: Vec::new(),
    };
    let req_frame = encode_live_commit_frame(&req).unwrap();
    let ack_frame = encode_ack_frame(AckPayload { config_revision: 2 });
    let mm_frame = encode_revision_mismatch_frame(RevisionMismatchPayload {
        current_revision: 2,
    });

    assert_eq!(req_frame.len(), 41);
    assert_eq!(ack_frame.len(), 20);
    assert_eq!(mm_frame.len(), 20);
    assert!(req_frame.len() + ack_frame.len() == 61);
    assert!(req_frame.len() + ack_frame.len() <= 128);
}

#[test]
fn timeout_is_named_instead_of_the_os_error() {
    use std::io::{Error, ErrorKind};
    use voxid::engine::EngineError;
    use voxid::engine::ipc_wire::FrameIoError;

    for kind in [ErrorKind::WouldBlock, ErrorKind::TimedOut] {
        let message = EngineError::from(FrameIoError::Io(Error::from(kind))).to_string();
        assert_eq!(
            message,
            "IPC error: timed out waiting for the audio service to answer; it may be busy"
        );
    }
}

#[cfg(any(unix, windows))]
#[test]
fn adr0262_stream_hello_leaves_legacy_hello_unchanged() {
    use voxid::engine::{
        IPC_PROTOCOL_VERSION, IpcResponse, STREAM_HELLO_PROTOCOL_VERSION, negotiate_hello_response,
        negotiate_stream_hello_response,
    };

    let legacy = negotiate_hello_response(IPC_PROTOCOL_VERSION, Some("/telemetry".into()), 7);
    let stream = Some(("/stream", 42));
    assert_eq!(
        negotiate_stream_hello_response(IPC_PROTOCOL_VERSION, Some("/telemetry".into()), 7, stream),
        legacy,
    );
    assert_eq!(
        negotiate_stream_hello_response(STREAM_HELLO_PROTOCOL_VERSION, None, 7, stream),
        IpcResponse::StreamHello {
            name: "/stream".into(),
            epoch: 42,
        },
    );
    assert!(matches!(
        negotiate_stream_hello_response(STREAM_HELLO_PROTOCOL_VERSION, None, 7, None),
        IpcResponse::Error { code, .. } if code == "stream_shm_unavailable"
    ));
    assert!(matches!(
        negotiate_hello_response(STREAM_HELLO_PROTOCOL_VERSION, None, 7),
        IpcResponse::Error { code, .. } if code == "protocol_mismatch"
    ));
}

#[cfg(any(unix, windows))]
#[test]
fn adr0262_stream_hello_has_a_separate_binary_response() {
    use voxid::engine::IpcResponse;
    use voxid::engine::ipc::{decode_frame_to_response, encode_response_to_frame};

    let response = IpcResponse::StreamHello {
        name: "/stream".into(),
        epoch: 42,
    };
    let (kind, mut frame) = encode_response_to_frame(&response).unwrap();
    assert_eq!(kind, IpcFrameKind::StreamHelloResp);
    assert_eq!(decode_frame_to_response(kind, &frame).unwrap(), response);
    frame.push(0);
    assert!(decode_frame_to_response(kind, &frame).is_err());
}

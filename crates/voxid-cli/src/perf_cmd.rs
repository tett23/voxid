//! Embedded profiler inspection and offline benchmark subcommands (`voxid perf`)
//! (docs/adr/0017-embedded-profiler-and-telemetry.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Subcommand, ValueEnum};
use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MemoryAudioBackend, RealtimeAudioSlice,
    VirtualDeviceSpec,
};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::{CompiledAudioGraph, IpcRequest, IpcResponse};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use voxid::engine::{default_runtime_dir, send_ipc_request, socket_file_path};
use voxid::profiler::{
    ProfilerAggregator, ProfilerReport, drain_global_samples, now_ns, reset_global_profiler,
    set_enabled,
};
use voxid::rt_workgroup::{NoopAudioWorkgroup, RtScheduleConfig, RtWorkgroupGuard};

use crate::engine_cmd::CliResult;

/// Output format for `voxid perf report` and `voxid perf bench`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PerfFormat {
    Text,
    Json,
    ChromeTrace,
}

impl PerfFormat {
    const fn extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Json | Self::ChromeTrace => "json",
        }
    }
}

/// Subcommands under `voxid perf`.
#[derive(Debug, Subcommand)]
pub enum PerfCommand {
    #[command(about = "Show profiler state, memory counters, and overrun summary")]
    Status,
    #[command(about = "Enable runtime profiler sampling on the running engine")]
    Enable,
    #[command(about = "Disable runtime profiler sampling on the running engine")]
    Disable,
    #[command(about = "Reset accumulated profiler counters and histograms")]
    Reset,
    #[command(about = "Export hotspot ranking, JSON report, or Chrome Trace events")]
    Report {
        #[arg(long, value_enum, default_value_t = PerfFormat::Text, help = "Output format")]
        format: PerfFormat,
        #[arg(long, default_value_t = 15, help = "Maximum hotspots to include")]
        top: usize,
        #[arg(
            long,
            value_name = "PATH",
            help = "Write output to PATH instead of stdout"
        )]
        out: Option<PathBuf>,
        #[arg(long, help = "Save a timestamped snapshot into docs/benchmarks/")]
        snapshot: bool,
        #[arg(
            long,
            value_name = "DIR",
            default_value = "docs/benchmarks",
            help = "Directory for --snapshot output"
        )]
        snapshot_dir: PathBuf,
    },
    #[command(about = "Run an offline MemoryAudioBackend benchmark and print hotspots")]
    Bench {
        #[arg(
            long,
            default_value_t = 10_000,
            help = "Number of audio blocks to execute"
        )]
        blocks: usize,
        #[arg(long, default_value_t = 48_000, help = "Sample rate in Hz")]
        sample_rate: u32,
        #[arg(long, default_value_t = 128, help = "Frames per audio block")]
        frames: usize,
        #[arg(long, value_enum, default_value_t = PerfFormat::Text, help = "Output format")]
        format: PerfFormat,
        #[arg(long, default_value_t = 15, help = "Maximum hotspots to include")]
        top: usize,
        #[arg(
            long,
            value_name = "PATH",
            help = "Write output to PATH instead of stdout"
        )]
        out: Option<PathBuf>,
        #[arg(long, help = "Save a timestamped snapshot into docs/benchmarks/")]
        snapshot: bool,
        #[arg(
            long,
            value_name = "DIR",
            default_value = "docs/benchmarks",
            help = "Directory for --snapshot output"
        )]
        snapshot_dir: PathBuf,
    },
}

/// Executes `voxid perf <subcommand>`.
pub fn run_perf(command: PerfCommand) -> CliResult<()> {
    match command {
        PerfCommand::Status => run_status(),
        PerfCommand::Enable => run_control(true, false, "profiler enabled"),
        PerfCommand::Disable => run_control(false, false, "profiler disabled"),
        PerfCommand::Reset => run_control(false, true, "profiler reset"),
        PerfCommand::Report {
            format,
            top,
            out,
            snapshot,
            snapshot_dir,
        } => run_report(format, top, out.as_deref(), snapshot, &snapshot_dir),
        PerfCommand::Bench {
            blocks,
            sample_rate,
            frames,
            format,
            top,
            out,
            snapshot,
            snapshot_dir,
        } => run_bench(
            blocks,
            sample_rate,
            frames,
            format,
            top,
            out.as_deref(),
            snapshot,
            &snapshot_dir,
        ),
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn ipc_send(req: &IpcRequest) -> CliResult<IpcResponse> {
    let sock = socket_file_path(&default_runtime_dir());
    Ok(send_ipc_request(&sock, req)?)
}

#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
fn ipc_send(_req: &IpcRequest) -> CliResult<IpcResponse> {
    Err("live IPC is not supported on this target".into())
}

fn run_status() -> CliResult<()> {
    match ipc_send(&IpcRequest::ProfilerStatus) {
        Ok(IpcResponse::ProfilerReport(report)) => {
            print!("{}", report.to_text_table(5));
            Ok(())
        }
        Ok(IpcResponse::Error { message, .. }) => Err(message.into()),
        Ok(other) => Err(format!("unexpected IPC response: {other:?}").into()),
        Err(err) => Err(format!(
            "daemon is not reachable ({err}); run `voxid perf bench` for offline metrics"
        )
        .into()),
    }
}

fn run_control(enabled: bool, reset: bool, msg: &str) -> CliResult<()> {
    match ipc_send(&IpcRequest::ProfilerControl { enabled, reset })? {
        IpcResponse::Ok => {
            println!("{msg}");
            Ok(())
        }
        IpcResponse::Error { message, .. } => Err(message.into()),
        other => Err(format!("unexpected IPC response: {other:?}").into()),
    }
}

fn run_report(
    format: PerfFormat,
    top: usize,
    out: Option<&Path>,
    snapshot: bool,
    snapshot_dir: &Path,
) -> CliResult<()> {
    let payload = match format {
        PerfFormat::Text | PerfFormat::Json => {
            let report = match ipc_send(&IpcRequest::ProfilerReport { top_n: top })? {
                IpcResponse::ProfilerReport(r) => r,
                IpcResponse::Error { message, .. } => return Err(message.into()),
                other => return Err(format!("unexpected IPC response: {other:?}").into()),
            };
            format_report(&report, format, top)
        }
        PerfFormat::ChromeTrace => match ipc_send(&IpcRequest::ProfilerTrace)? {
            IpcResponse::ProfilerTraceJson(json) => json,
            IpcResponse::Error { message, .. } => return Err(message.into()),
            other => return Err(format!("unexpected IPC response: {other:?}").into()),
        },
    };
    emit_output(&payload, format, out, snapshot, snapshot_dir)
}

#[allow(clippy::too_many_arguments)]
fn run_bench(
    blocks: usize,
    sample_rate: u32,
    frames: usize,
    format: PerfFormat,
    top: usize,
    out: Option<&Path>,
    snapshot: bool,
    snapshot_dir: &Path,
) -> CliResult<()> {
    let cfg = benchmark_config(sample_rate, frames);
    let mut graph = CompiledAudioGraph::compile(&cfg, frames)?;

    let mut backend = MemoryAudioBackend::new();
    backend.add_device(VirtualDeviceSpec {
        id: DeviceId(1),
        name: "bench-in".to_string(),
        direction: DeviceDirection::Input,
        format: AudioFormat::stereo_48khz(frames),
        enabled: true,
    })?;
    backend.add_device(VirtualDeviceSpec {
        id: DeviceId(2),
        name: "bench-out".to_string(),
        direction: DeviceDirection::Output,
        format: AudioFormat::stereo_48khz(frames),
        enabled: true,
    })?;

    let mut in_interleaved = vec![0.25_f32; frames * 2];
    let mut out_interleaved = vec![0.0_f32; frames * 2];
    let mut in_frames = vec![[0.0_f32, 0.0_f32]; frames];
    let mut out_frames = vec![[0.0_f32, 0.0_f32]; frames];

    reset_global_profiler();
    set_enabled(true);

    let mut agg = ProfilerAggregator::for_audio(sample_rate, frames);
    let _rt_guard = RtWorkgroupGuard::enter(
        NoopAudioWorkgroup::new(),
        &RtScheduleConfig {
            sample_rate_hz: sample_rate,
            block_frames: frames as u32,
            rt_priority: 70,
        },
    );
    agg.set_rt_schedule(Some(_rt_guard.outcome()));
    for _ in 0..blocks {
        let t0 = now_ns();
        backend.process_realtime_slice(&mut RealtimeAudioSlice {
            id: DeviceId(1),
            direction: DeviceDirection::Input,
            enabled: true,
            samples: &mut in_interleaved,
        });
        let (in_chunks, _) = in_interleaved.as_chunks::<2>();
        in_frames.copy_from_slice(in_chunks);
        let inputs: [&[[f32; 2]]; 1] = [&in_frames];
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_frames];
        graph.process_block(&inputs, &mut outputs, frames);
        let (out_chunks, _) = out_interleaved.as_chunks_mut::<2>();
        out_chunks.copy_from_slice(&out_frames);
        backend.process_realtime_slice(&mut RealtimeAudioSlice {
            id: DeviceId(2),
            direction: DeviceDirection::Output,
            enabled: true,
            samples: &mut out_interleaved,
        });
        let elapsed = now_ns().saturating_sub(t0);
        agg.record_block_duration(elapsed);
        drain_global_samples(&mut agg);
    }

    set_enabled(false);
    drain_global_samples(&mut agg);

    let payload = match format {
        PerfFormat::Text | PerfFormat::Json => {
            let report = agg.report(top);
            format_report(&report, format, top)
        }
        PerfFormat::ChromeTrace => agg.to_chrome_trace_json(),
    };
    emit_output(&payload, format, out, snapshot, snapshot_dir)
}

fn format_report(report: &ProfilerReport, format: PerfFormat, top: usize) -> String {
    match format {
        PerfFormat::Text => report.to_text_table(top),
        PerfFormat::Json => report.to_json_string(),
        PerfFormat::ChromeTrace => unreachable!(),
    }
}

fn emit_output(
    payload: &str,
    format: PerfFormat,
    out: Option<&Path>,
    snapshot: bool,
    snapshot_dir: &Path,
) -> CliResult<()> {
    if snapshot {
        fs::create_dir_all(snapshot_dir)?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let file_name = format!("perf-{ts}.{}", format.extension());
        let snap_path = snapshot_dir.join(file_name);
        fs::write(&snap_path, payload)?;
        println!("saved snapshot: {}", snap_path.display());
    }
    if let Some(path) = out {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, payload)?;
    } else if !snapshot {
        println!("{payload}");
    }
    Ok(())
}

fn benchmark_config(sample_rate: u32, frames: usize) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = sample_rate.max(1);
    cfg.audio.buffer_frames = frames.max(1) as u32;
    cfg.inputs.push(InputDevice::new("in-1", "Bench In"));
    cfg.outputs.push(OutputDevice::new("out-1", "Bench Out"));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                params: BTreeMap::new(),
                position: NodePosition { x: 40.0, y: 80.0 },
            },
            GraphNodeConfig {
                id: "n-gain".to_string(),
                kind: GraphNodeKind::GainPan,
                label: None,
                device_id: None,
                enabled: true,
                bypass: false,
                params: BTreeMap::new(),
                position: NodePosition { x: 240.0, y: 80.0 },
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                params: BTreeMap::new(),
                position: NodePosition { x: 440.0, y: 80.0 },
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: Vec::new(),
    });
    cfg
}

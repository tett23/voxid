//! I/O driver without devices, for tests of changes to the configuration. It runs the real callback
//! processing block by block, and its clock moves only while somebody waits (root ADR 0279).

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use voxid::capture::CaptureProducer;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSourceKind, MixerSend, NodePosition, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, AudioGraph};
use voxid::io::{
    DirectCallbackProcessor, IoClockMode, IoClockPlan, IoInputHandles, IoInputs, IoStartupOutcome,
    ReconfigurableIo, select_clock_plan_with_resolver,
};
use voxid::mixer::StereoFrame;

pub const BLOCK: usize = 128;

/// Phase step of the tone of `device`, by the number at the end of its name.
fn phase_step(device: &str) -> f64 {
    let number = device
        .rsplit(' ')
        .next()
        .and_then(|n| n.parse::<u32>().ok());
    0.02 + 0.011 * f64::from(number.unwrap_or(0))
}

/// Signal of a device: a tone that differs between devices, or silence for a name that starts with
/// `silent`.
pub fn tone(device: &str, frame: u64) -> StereoFrame {
    if device.starts_with("silent") {
        return [0.0, 0.0];
    }
    let phase = frame as f64 * phase_step(device);
    [(phase.sin() * 0.2) as f32, (phase.cos() * 0.1) as f32]
}

/// How loud the tone of `device` is in the left channel of `frames`, where 0.2 is as it was sent.
pub fn level_of(device: &str, frames: &[StereoFrame]) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, frame) in frames.iter().enumerate() {
        let phase = n as f64 * phase_step(device);
        // The window keeps the other tones out.
        let window = 1.0 - (std::f64::consts::TAU * n as f64 / frames.len() as f64).cos();
        re += f64::from(frame[0]) * phase.cos() * window;
        im += f64::from(frame[0]) * phase.sin() * window;
    }
    re.hypot(im) * 2.0 / frames.len() as f64
}

#[derive(Clone)]
struct Slot {
    id: String,
    device: String,
    has_device: bool,
    is_on: bool,
    is_open: bool,
    is_direct: bool,
    frames: u64,
    producer: Option<CaptureProducer>,
    enabled: Option<Arc<AtomicBool>>,
    reset: Option<Arc<AtomicU64>>,
}

impl Slot {
    fn new(input: &InputDevice, is_on: bool) -> Self {
        Self {
            id: input.id.clone(),
            device: input.driver_device.clone().unwrap_or_default(),
            has_device: matches!(
                input.source_kind,
                InputSourceKind::PhysicalDevice
                    | InputSourceKind::SystemAudio
                    | InputSourceKind::Application
            ),
            is_on,
            is_open: false,
            is_direct: false,
            frames: 0,
            producer: None,
            enabled: None,
            reset: None,
        }
    }
}

/// When the audio thread stops for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// Before it sees another command.
    Now,
    /// After this many blocks.
    AfterBlocks(u32),
}

/// Called with the callback of one block, which it has to run.
pub type AroundBlock = Box<dyn FnMut(&mut dyn FnMut())>;

#[derive(Default)]
pub struct FakeIo {
    processor: Option<DirectCallbackProcessor>,
    plan: Option<IoClockPlan>,
    config: Option<VoxidConfig>,
    slots: Vec<Slot>,
    ending: Vec<Slot>,
    /// `open <id>` and `close <id>` of each stream, and `stop` and `start` of all.
    pub log: Vec<String>,
    /// What each output played, the monitor first.
    pub heard: Vec<Vec<StereoFrame>>,
    pub faulted: BTreeSet<String>,
    /// Devices that do not open.
    pub broken: BTreeSet<String>,
    /// Inputs whose open stream has lost its device.
    pub lost: BTreeSet<String>,
    pub has_lost_master: bool,
    /// The master loses its device once this time has passed.
    pub loses_master_after: Option<Duration>,
    /// An input that loses its device while a swap is on its way.
    pub loses_while_waiting: Option<String>,
    pub stuck: Option<Stuck>,
    /// The stuck callback runs once more just before the streams have stopped.
    pub runs_late: bool,
    pub around: Option<AroundBlock>,
    elapsed: Duration,
    pub stream_epoch: u64,
    /// Switches of all slots that were made for a swap.
    made: std::cell::RefCell<Vec<Weak<AtomicBool>>>,
}

impl FakeIo {
    /// Starts all streams of the configuration of `runtime`.
    pub fn started(runtime: &mut AudioEngineRuntime) -> Self {
        let mut io = Self::default();
        let config = runtime.config().clone();
        let graph = runtime.take_graph().expect("graph");
        let outcome = io.start_streams(graph, &config, runtime);
        assert!(outcome.unrecovered_graph.is_none());
        io.log.clear();
        io
    }

    pub const fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub fn advance(&mut self, time: Duration) {
        self.elapsed += time;
    }

    pub const fn running_config(&self) -> Option<&VoxidConfig> {
        self.config.as_ref()
    }

    /// Slots made for a swap that are still in memory, and those of them that are in use.
    pub fn swapped_slots(&self) -> (usize, usize) {
        let made = self.made.borrow();
        let live: Vec<_> = made.iter().filter_map(Weak::upgrade).collect();
        let is_used = |flag: &&Arc<AtomicBool>| {
            let mut slots = self.slots.iter().filter_map(|slot| slot.enabled.as_ref());
            slots.any(|used| Arc::ptr_eq(used, flag))
        };
        (live.len(), live.iter().filter(is_used).count())
    }

    /// Lets the devices play long enough for all ramps and buffers, and returns what the first
    /// output plays after that.
    pub fn listen(&mut self) -> Vec<StereoFrame> {
        self.run_blocks(150);
        let heard = &self.heard[1];
        heard[heard.len() - 8192..].to_vec()
    }

    pub fn open_inputs(&self) -> Vec<&str> {
        let slots = self.slots.iter().filter(|slot| slot.is_open);
        slots.map(|slot| slot.id.as_str()).collect()
    }

    /// Runs `count` callbacks of [`BLOCK`] frames, with the sound of every open device before each.
    pub fn run_blocks(&mut self, count: usize) {
        for _ in 0..count {
            self.run_block();
        }
    }

    fn run_block(&mut self) {
        match &mut self.stuck {
            Some(Stuck::Now) => return,
            Some(Stuck::AfterBlocks(left)) => match left.checked_sub(1) {
                Some(less) => *left = less,
                None => return,
            },
            None => {}
        }
        let lost = &self.lost;
        let open = self.slots.iter_mut().chain(&mut self.ending);
        let mut direct = None;
        for slot in open.filter(|slot| slot.is_open && !lost.contains(&slot.id)) {
            let frames: Vec<StereoFrame> = (0..BLOCK as u64)
                .map(|n| tone(&slot.device, slot.frames + n))
                .collect();
            slot.frames += BLOCK as u64;
            if slot.is_direct {
                direct = Some(frames);
            } else if let Some(producer) = &slot.producer {
                producer.push_stereo_frames(&frames);
            }
        }
        let Some(processor) = &mut self.processor else {
            return;
        };
        let mut master = vec![[0.0, 0.0]; BLOCK];
        let mut callback = || {
            processor.process_callback(direct.as_deref(), &mut master);
        };
        match &mut self.around {
            Some(around) => around(&mut callback),
            None => callback(),
        }
        self.heard[0].extend_from_slice(&master);
        for (index, heard) in self.heard[1..].iter_mut().enumerate() {
            if let Some(ring) = processor.extra_output_ring(index) {
                let mut samples = vec![0.0; BLOCK * 2];
                let count = ring.as_view().read_frames(&mut samples);
                heard.extend(samples.chunks(2).take(count).map(|s| [s[0], s[1]]));
            }
        }
    }

    /// The callback processing, to run a block of it without the devices.
    pub const fn processor_mut(&mut self) -> Option<&mut DirectCallbackProcessor> {
        self.processor.as_mut()
    }

    fn open(&mut self, index: usize) {
        let broken = &self.broken;
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        if !slot.has_device || slot.is_open || slot.is_direct {
            return;
        }
        if broken.contains(&slot.device) {
            slot.is_on = false;
            self.faulted.insert(slot.id.clone());
            self.log.push(format!("fail {}", slot.id));
            return;
        }
        if let Some(reset) = &slot.reset {
            reset.fetch_add(1, Ordering::Release);
        }
        if let Some(producer) = &slot.producer {
            producer.reset_for_reconnect(true);
        }
        if let Some(enabled) = &slot.enabled {
            enabled.store(true, Ordering::Release);
        }
        slot.is_open = true;
        self.faulted.remove(&slot.id);
        self.log.push(format!("open {}", slot.id));
    }
}

fn plan_of(config: &VoxidConfig) -> IoClockPlan {
    select_clock_plan_with_resolver(config, |_| None)
}

fn direct_ids(config: &VoxidConfig) -> Vec<String> {
    let plan = plan_of(config);
    let inputs = config.inputs.iter().zip(plan.direct_input_slots);
    inputs
        .filter(|(_, is_direct)| *is_direct)
        .map(|(input, _)| input.id.clone())
        .collect()
}

impl ReconfigurableIo for FakeIo {
    fn stop_streams(&mut self) -> Option<AudioGraph> {
        self.log.push("stop".to_string());
        if self.stuck.take().is_some() && self.runs_late {
            self.run_block();
        }
        self.slots.clear();
        self.ending.clear();
        self.lost.clear();
        self.processor
            .take()
            .map(DirectCallbackProcessor::into_graph)
    }

    fn start_streams(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        _runtime: &AudioEngineRuntime,
    ) -> IoStartupOutcome {
        self.log.push("start".to_string());
        let plan = plan_of(config);
        let mode = IoClockMode::OutputCallbackDirect;
        let processor = DirectCallbackProcessor::from_plan(
            graph,
            config,
            config.audio.buffer_frames as usize,
            mode,
            &plan,
            Arc::new(AtomicU64::new(0)),
        );
        let slots = config.inputs.iter().enumerate();
        self.slots = slots
            .map(|(index, input)| Slot {
                is_direct: plan.direct_input_slots[index],
                producer: processor.input_producer(index),
                enabled: processor.slot_enabled_handle(index),
                reset: processor.slot_reset_handle(index),
                ..Slot::new(input, input.enabled)
            })
            .collect();
        self.processor = Some(processor);
        self.plan = Some(plan);
        self.config = Some(config.clone());
        self.faulted.clear();
        self.heard.resize(config.outputs.len() + 1, Vec::new());
        self.stream_epoch += 1;
        let on: Vec<usize> = (0..self.slots.len())
            .filter(|index| self.slots[*index].is_on)
            .collect();
        for index in on {
            self.open(index);
        }
        IoStartupOutcome {
            unrecovered_graph: None,
            warnings: Vec::new(),
        }
    }

    fn switch_devices(&mut self, inputs: &[(usize, bool)], outputs: &[(usize, bool)]) {
        for &(index, enabled) in inputs {
            if self.has_lost_stream() {
                return;
            }
            self.stream_epoch += 1;
            if let Some(input) = self.config.as_mut().and_then(|c| c.inputs.get_mut(index)) {
                input.enabled = enabled;
            }
            let Some(slot) = self.slots.get_mut(index) else {
                continue;
            };
            slot.is_on = enabled;
            if enabled {
                self.open(index);
            } else if slot.has_device {
                if let Some(flag) = &slot.enabled {
                    flag.store(false, Ordering::Release);
                }
                if std::mem::take(&mut slot.is_open) {
                    self.log.push(format!("close {}", slot.id));
                }
                self.faulted.remove(&slot.id);
            }
        }
        for &(index, enabled) in outputs {
            let config = self.config.as_mut();
            if let Some(output) = config.and_then(|c| c.outputs.get_mut(index)) {
                output.enabled = enabled;
                self.log.push(format!("output {} {enabled}", output.id));
            }
        }
    }

    fn has_lost_stream(&self) -> bool {
        self.has_lost_master
            || (self.slots.iter()).any(|slot| slot.is_open && self.lost.contains(&slot.id))
    }

    fn has_lost_master(&self) -> bool {
        self.has_lost_master
    }

    fn must_restart_for(
        &self,
        _committed: &VoxidConfig,
        next: &VoxidConfig,
        _from: &[Option<usize>],
    ) -> bool {
        let running = self.config.as_ref();
        self.processor.is_none()
            || running.is_none_or(|config| {
                plan_of(config).mode != plan_of(next).mode || direct_ids(config) != direct_ids(next)
            })
    }

    fn new_inputs(
        &self,
        config: &VoxidConfig,
        from: &[Option<usize>],
    ) -> (IoInputs, IoInputHandles) {
        let frames = config.audio.buffer_frames as usize;
        let made = IoInputs::new(config, from, frames, frames);
        let flags = (0..from.len()).filter_map(|index| made.1.enabled_flag(index));
        self.made.borrow_mut().extend(flags.map(Arc::downgrade));
        made
    }

    fn adopt_inputs(
        &mut self,
        config: &VoxidConfig,
        from: &[Option<usize>],
        handles: IoInputHandles,
    ) {
        let mut old: Vec<Option<Slot>> = self.slots.drain(..).map(Some).collect();
        let slots = config.inputs.iter().zip(from).enumerate();
        self.slots = slots
            .map(|(index, (input, from))| {
                let kept = from.and_then(|from| old[from].take());
                kept.unwrap_or_else(|| Slot {
                    producer: handles.producer(index).cloned(),
                    enabled: handles.enabled_flag(index).cloned(),
                    reset: handles.reset_handle(index).cloned(),
                    ..Slot::new(input, false)
                })
            })
            .collect();
        self.ending = old.into_iter().flatten().collect();
        for slot in &self.ending {
            self.faulted.remove(&slot.id);
        }
        let mut config = config.clone();
        for (input, slot) in config.inputs.iter_mut().zip(&self.slots) {
            assert_eq!(input.id, slot.id);
            input.enabled = slot.is_on;
        }
        self.config = Some(config);
        self.stream_epoch += 1;
    }

    fn has_lost_ending_input(&self) -> bool {
        let mut ending = self.ending.iter();
        ending.any(|slot| slot.is_open && self.lost.contains(&slot.id))
    }

    fn close_ending_inputs(&mut self) {
        for slot in self.ending.drain(..).filter(|slot| slot.is_open) {
            self.lost.remove(&slot.id);
            self.log.push(format!("close {}", slot.id));
        }
    }

    fn now(&self) -> Instant {
        *EPOCH + self.elapsed
    }

    fn wait_a_moment(&mut self) {
        self.elapsed += Duration::from_millis(1);
        self.lost.extend(self.loses_while_waiting.take());
        if self
            .loses_master_after
            .is_some_and(|time| self.elapsed >= time)
        {
            self.has_lost_master = true;
        }
        self.run_block();
    }
}

static EPOCH: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// Input that gets its sound from `device`.
pub fn mic(id: &str, device: &str) -> InputDevice {
    InputDevice {
        source_kind: InputSourceKind::PhysicalDevice,
        driver_device: Some(device.to_string()),
        ..InputDevice::new(id, id)
    }
}

/// Configuration with one mixer path from each input to the outputs `out-a` and `out-b`, which are
/// devices of their own beside the monitor.
pub fn config_with(inputs: Vec<InputDevice>) -> VoxidConfig {
    let mut config = VoxidConfig {
        monitor_device: Some("speaker".to_string()),
        ..Default::default()
    };
    config.audio.buffer_frames = BLOCK as u32;
    for id in ["out-a", "out-b"] {
        config.outputs.push(OutputDevice {
            target_kind: OutputTargetKind::PhysicalDevice,
            driver_device: Some(format!("device of {id}")),
            monitor: true,
            ..OutputDevice::new(id, id)
        });
    }
    for input in inputs {
        add_input(&mut config, input);
    }
    config.normalized()
}

pub fn add_input(config: &mut VoxidConfig, input: InputDevice) {
    for output in config.outputs.clone() {
        config.sends.push(MixerSend {
            input_id: input.id.clone(),
            output_id: output.id,
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    if let Some(graph) = &mut config.graph {
        connect(graph, &input.id);
    }
    config.inputs.push(input);
}

pub fn remove_input(config: &mut VoxidConfig, id: &str) {
    config.inputs.retain(|input| input.id != id);
    config.sends.retain(|send| send.input_id != id);
    if let Some(graph) = &mut config.graph {
        let node = format!("node of {id}");
        graph.nodes.retain(|n| n.id != node);
        graph
            .edges
            .retain(|e| e.from.node_id != node && e.to.node_id != node);
    }
}

pub fn input_mut<'a>(config: &'a mut VoxidConfig, id: &str) -> &'a mut InputDevice {
    let mut inputs = config.inputs.iter_mut();
    inputs.find(|input| input.id == id).expect("input")
}

fn node(id: &str, kind: GraphNodeKind, device: Option<&str>) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: BTreeMap::new(),
    }
}

fn edge(from: &str, to: &str) -> GraphEdgeConfig {
    let port = |node: &str, port: &str| GraphPortRef {
        node_id: node.to_string(),
        port: port.to_string(),
    };
    GraphEdgeConfig {
        from: port(from, "out"),
        to: port(to, "in"),
        enabled: true,
    }
}

fn connect(graph: &mut AudioGraphConfig, input: &str) {
    let id = format!("node of {input}");
    graph
        .nodes
        .push(node(&id, GraphNodeKind::Input, Some(input)));
    graph.edges.push(edge(&id, "reverb"));
}

/// The same configuration with a node graph: all inputs go through one reverb and one limiter.
pub fn with_node_graph(mut config: VoxidConfig) -> VoxidConfig {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            node("reverb", GraphNodeKind::Reverb, None),
            node("limiter", GraphNodeKind::Limiter, None),
        ],
        edges: vec![edge("reverb", "limiter")],
        ..Default::default()
    };
    for output in &config.outputs {
        let id = format!("node of {}", output.id);
        graph
            .nodes
            .push(node(&id, GraphNodeKind::Output, Some(&output.id)));
        graph.edges.push(edge("limiter", &id));
    }
    for input in &config.inputs {
        connect(&mut graph, &input.id);
    }
    config.graph = Some(graph);
    config.normalized()
}

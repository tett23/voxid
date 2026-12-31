//! The audio thread neither allocates nor frees while it swaps the inputs (root ADR 0279 I3), and
//! the swap takes a small part of a block (A3).
#![cfg(not(target_arch = "wasm32"))]

#[path = "common/fake_io.rs"]
mod fake_io;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use voxid::config::{DuckingTarget, SidechainDuckingConfig, VoxidConfig};
use voxid::engine::{AudioEngineRuntime, RuntimeMode, commit_config_on_runtime};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

use fake_io::{FakeIo, add_input, config_with, input_mut, mic, remove_input, with_node_graph};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// Starts the I/O with `count` inputs and a ducking rule.
fn start(count: usize, has_node_graph: bool) -> (AudioEngineRuntime, FakeIo) {
    let inputs = (1..=count).map(|n| mic(&format!("in-{n:02}"), &format!("mic {n}")));
    let mut config = config_with(inputs.collect());
    let target = DuckingTarget::Input("in-02".to_string());
    let rule = SidechainDuckingConfig::new("duck", "in-01", target);
    config.ducking.push(rule);
    if has_node_graph {
        config = with_node_graph(config);
    }
    let mut runtime =
        AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
    let mut io = FakeIo::started(&mut runtime);
    io.run_blocks(20);
    (runtime, io)
}

fn commit(runtime: &mut AudioEngineRuntime, io: &mut FakeIo, change: &dyn Fn(&mut VoxidConfig)) {
    let mut next = runtime.config().clone();
    change(&mut next);
    commit_config_on_runtime(runtime, next, Some(io)).unwrap();
    assert!(io.log.iter().all(|line| line != "stop"), "{:?}", io.log);
}

#[test]
fn adr0279_i3_blocks_of_a_swap_use_no_heap() {
    let changes: [&dyn Fn(&mut VoxidConfig); 5] = [
        &|c| add_input(c, mic("in-00", "mic 40")),
        &|c| add_input(c, mic("in-99", "mic 41")),
        &|c| input_mut(c, "in-03").driver_device = Some("mic 42".to_string()),
        // With the rule that it starts, and with a change of the rest.
        &|c| {
            remove_input(c, "in-01");
            c.ducking.clear();
            add_input(c, mic("in-50", "mic 43"));
            input_mut(c, "in-02").gain_db = -6.0;
        },
        &|c| {
            for id in ["in-00", "in-02", "in-03", "in-50"] {
                remove_input(c, id);
            }
        },
    ];
    for has_node_graph in [false, true] {
        let (mut runtime, mut io) = start(6, has_node_graph);
        let used = Rc::new(RefCell::new((0, 0, 0)));
        let count = Rc::clone(&used);
        io.around = Some(Box::new(move |callback| {
            reset_thread_counters();
            set_thread_counting(true);
            callback();
            set_thread_counting(false);
            let mut count = count.borrow_mut();
            count.0 += thread_alloc_count();
            count.1 += thread_dealloc_count();
            count.2 += 1;
        }));
        for (index, change) in changes.into_iter().enumerate() {
            commit(&mut runtime, &mut io, change);
            io.run_blocks(10);
            let (allocs, frees, blocks) = *used.borrow();
            assert_eq!((allocs, frees), (0, 0), "nodes: {has_node_graph}, {index}");
            assert!(blocks > 10 * (index + 1));
        }
    }
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

/// The limit holds for a release build. See `docs/budgets.md`.
#[test]
fn adr0279_a3_swap_of_32_inputs_takes_a_small_part_of_a_block() {
    let (mut runtime, mut io) = start(31, true);
    let last = Rc::new(RefCell::new(Duration::ZERO));
    let measured = Rc::clone(&last);
    io.around = Some(Box::new(move |callback| {
        let start = Instant::now();
        callback();
        *measured.borrow_mut() = start.elapsed();
    }));
    let (mut swaps, mut others) = (Vec::new(), Vec::new());
    let rounds = if cfg!(debug_assertions) { 3 } else { 101 };
    for _ in 0..rounds {
        // The commit waits no longer than for the block that makes the swap.
        commit(&mut runtime, &mut io, &|c| {
            add_input(c, mic("in-00", "mic 40"));
        });
        swaps.push(*last.borrow());
        io.run_blocks(10);
        others.push(*last.borrow());
        commit(&mut runtime, &mut io, &|c| remove_input(c, "in-00"));
        io.run_blocks(10);
    }
    let extra = median(swaps).saturating_sub(median(others));
    let extra_us = extra.as_secs_f64() * 1e6;
    println!("ADR0279_SWAP_EXTRA_US={extra_us:.1}");
    if !cfg!(debug_assertions) {
        assert!(extra_us <= 267.0, "{extra_us:.1} us");
    }
}

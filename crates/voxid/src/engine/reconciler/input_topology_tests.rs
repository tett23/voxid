use super::*;
use crate::config::{InputDevice, MixerSend, OutputDevice, SendTap};

fn input(id: &str, device: &str) -> InputDevice {
    InputDevice {
        source_kind: InputSourceKind::PhysicalDevice,
        driver_device: Some(device.to_string()),
        ..InputDevice::new(id, id)
    }
}

fn config(inputs: &[InputDevice]) -> VoxidConfig {
    let mut config = VoxidConfig {
        inputs: inputs.to_vec(),
        outputs: vec![OutputDevice::new("main", "main")],
        ..Default::default()
    };
    for input in inputs {
        config.sends.push(MixerSend {
            input_id: input.id.clone(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    config.normalized()
}

fn plan(from: &VoxidConfig, to: &VoxidConfig) -> InputTopologyPlan {
    match EngineReconciler::diff(from, to).unwrap() {
        ReconcilePlan::InputTopology(plan) => *plan,
        other => panic!("{other:?}"),
    }
}

#[test]
fn adr0279_i4_numbers_follow_the_ids_for_any_set_of_inputs() {
    // A linear congruential generator is enough to pick sets.
    let mut state = 11_u32;
    let mut next = |below: u32| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) % below
    };
    for _ in 0..300 {
        let mut pick = || -> Vec<InputDevice> {
            let mut inputs = Vec::new();
            for n in 0..40 {
                if next(3) == 0 {
                    let device = format!("device {}", next(5) / 4);
                    inputs.push(input(&format!("in-{n}"), &device));
                }
            }
            inputs.truncate(32);
            inputs
        };
        let (from, to) = (config(&pick()), config(&pick()));
        if from == to {
            continue;
        }
        let plan = plan(&from, &to);
        assert_eq!(plan.intermediate().inputs, to.inputs);
        assert_eq!(plan.inputs().len(), to.inputs.len());
        for (now, old) in to.inputs.iter().zip(plan.inputs()) {
            let same = from.inputs.iter().position(|old| old == now);
            assert_eq!(*old, same, "{}", now.id);
        }
        for (old, now) in from.inputs.iter().zip(&plan.recording) {
            assert_eq!(*now, to.inputs.iter().position(|i| i.id == old.id));
        }
        // They only grow, on which the swap of the meters relies.
        let kept: Vec<usize> = plan.inputs().iter().copied().flatten().collect();
        assert!(kept.is_sorted());
    }
}

#[test]
fn adr0279_i7_other_changes_stay_in_the_rest() {
    let from = config(&[input("in-1", "a"), input("in-2", "b")]);
    let mut to = config(&[input("in-1", "a"), input("in-3", "c")]);
    to.inputs[0].gain_db = -6.0;
    to.outputs[0].mute = true;
    let plan = plan(&from, &to);
    let intermediate = plan.intermediate();
    assert!((intermediate.inputs[0].gain_db).abs() < f32::EPSILON);
    assert!(!intermediate.outputs[0].mute);
    let sends: Vec<_> = (intermediate.sends.iter()).map(|s| &*s.input_id).collect();
    assert_eq!(sends, ["in-1", "in-3"]);
    let ReconcilePlan::LiveCommands { commands, .. } = plan.rest() else {
        panic!("{:?}", plan.rest());
    };
    assert_eq!(commands.len(), 2);
}

#[test]
fn adr0279_i7_rest_that_opens_streams_makes_no_swap() {
    let from = config(&[input("in-1", "a")]);
    let with_two = config(&[input("in-1", "a"), input("in-2", "b")]);
    let changes: [fn(&mut VoxidConfig); 5] = [
        |c| c.audio.buffer_frames = 512,
        |c| c.monitor_device = Some("speaker".to_string()),
        |c| c.outputs.push(OutputDevice::new("second", "second")),
        |c| {
            c.inputs.push(InputDevice {
                source_kind: InputSourceKind::BgmDeck,
                ..InputDevice::new("deck", "deck")
            });
        },
        |c| {
            c.inputs.push(InputDevice {
                source_kind: InputSourceKind::Virtual,
                ..InputDevice::new("virtual", "virtual")
            });
        },
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut to = with_two.clone();
        change(&mut to);
        let plan = EngineReconciler::diff(&from, &to.normalized()).unwrap();
        assert!(
            matches!(
                plan,
                ReconcilePlan::Structural {
                    requires_stream_rebuild: true,
                    ..
                }
            ),
            "{index}: {plan:?}"
        );
    }
}

//! Integration tests for ADR 0076: core `edit::add_se_queue_input` and `edit::add_se_button`
//! (docs/adr/0076-input-picker-foley-se-queue-and-deck-visibility.md).

use voxid::config::{
    AudioGraphConfig, Collection, DEFAULT_SE_QUEUE_CAPACITY, GraphNodeKind, InputSourceKind,
    OutputDevice, SeButtonConfig, SeQueueConfig, ValidationError, VoxidConfig,
};
use voxid::edit::{self, EditError};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};

#[test]
fn adr0076_i1_a1_edit_add_se_queue_input_links_and_rejects_duplicates() {
    let mut base = VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        graph: Some(AudioGraphConfig::default()),
        ..VoxidConfig::default()
    };

    // 1. Creating a brand-new SE queue also creates the matching SeQueue input and graph node.
    let cfg =
        edit::add_se_queue_input(&base, "se-queue-1", "SE Queue 1", DEFAULT_SE_QUEUE_CAPACITY)
            .expect("new SE queue input should succeed");
    assert_eq!(cfg.se_queues.len(), 1);
    assert_eq!(cfg.se_queues[0].id, "se-queue-1");
    assert_eq!(cfg.se_queues[0].name, "SE Queue 1");
    assert_eq!(cfg.se_queues[0].max_queue_len, DEFAULT_SE_QUEUE_CAPACITY);
    assert_eq!(cfg.inputs.len(), 1);
    assert_eq!(cfg.inputs[0].id, "se-queue-1");
    assert_eq!(cfg.inputs[0].source_kind, InputSourceKind::SeQueue);
    assert!(cfg.inputs[0].enabled);
    assert!(
        cfg.graph
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.id == "in-se-queue-1" && n.kind == GraphNodeKind::Input)
    );

    let mut rt = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("AudioEngineRuntime::new_in_process should succeed");
    let graph = rt.take_graph().expect("graph should be present");
    assert_eq!(graph.se_queue_input_indices(), &[Some(0)]);

    // 2. Duplicate input ID is rejected with DuplicateId { collection: Inputs, id }.
    let dup = edit::add_se_queue_input(&cfg, "se-queue-1", "Dup", DEFAULT_SE_QUEUE_CAPACITY);
    assert_eq!(
        dup,
        Err(EditError::Invalid(ValidationError::DuplicateId {
            collection: Collection::Inputs,
            id: "se-queue-1".to_string(),
        }))
    );

    // 3. Output ID collision is rejected with AmbiguousDevice.
    let amb = edit::add_se_queue_input(&cfg, "main", "Main", DEFAULT_SE_QUEUE_CAPACITY);
    assert_eq!(
        amb,
        Err(EditError::AmbiguousDevice {
            id: "main".to_string(),
        })
    );

    // 4. Linking an existing unlinked SeQueueConfig preserves its queue definition without duplication.
    base.se_queues.push(SeQueueConfig {
        id: "q-foley".to_string(),
        name: "Foley Queue".to_string(),
        max_queue_len: 16,
    });
    let linked =
        edit::add_se_queue_input(&base, "q-foley", "Ignored Name", DEFAULT_SE_QUEUE_CAPACITY)
            .expect("linking unlinked SeQueueConfig should succeed");
    assert_eq!(linked.se_queues.len(), 1);
    assert_eq!(linked.se_queues[0].id, "q-foley");
    assert_eq!(linked.se_queues[0].name, "Foley Queue");
    assert_eq!(linked.se_queues[0].max_queue_len, 16);
    assert_eq!(linked.inputs.len(), 1);
    assert_eq!(linked.inputs[0].id, "q-foley");
    assert_eq!(linked.inputs[0].source_kind, InputSourceKind::SeQueue);

    let mut linked_rt =
        AudioEngineRuntime::new_in_process(linked.clone(), RuntimeMode::HeadlessDaemon)
            .expect("AudioEngineRuntime::new_in_process should succeed");
    let linked_graph = linked_rt.take_graph().expect("graph should be present");
    assert_eq!(linked_graph.se_queue_input_indices(), &[Some(0)]);

    // 5. add_se_button validates queue existence and asset_path.
    let with_btn = edit::add_se_button(
        &linked,
        SeButtonConfig {
            id: "se-btn-1".to_string(),
            label: "Door Slam".to_string(),
            queue_id: "q-foley".to_string(),
            asset_path: "foley/door.wav".to_string(),
            shortcut: None,
        },
    )
    .expect("add_se_button should succeed");
    assert_eq!(with_btn.se_buttons.len(), 1);

    let dangling = edit::add_se_button(
        &linked,
        SeButtonConfig {
            id: "se-btn-bad".to_string(),
            label: "Bad".to_string(),
            queue_id: "missing-q".to_string(),
            asset_path: "foley/door.wav".to_string(),
            shortcut: None,
        },
    );
    assert!(matches!(
        dangling,
        Err(EditError::Invalid(
            ValidationError::DanglingSeButtonQueue { .. }
        ))
    ));
}

//! Cut list journey: three squares on three layers through the command API.
//! The job runs the layers in cut list order and leaves out the layer with
//! Output off.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;

/// The estimated seconds of the job just prepared.
fn estimate(handle: &lasercraft::session::SessionHandle) -> f64 {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let status = serde_json::to_value(handle.ordinary_process_estimate_status()).unwrap();
        if status["state"] == "ready" {
            return status["duration"]["raw_seconds"].as_f64().unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "{status}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// One square whose layer cuts, then engraves: the job on the simulator runs
/// both, in that order when it is kept by hand.
#[test]
fn the_simulator_job_runs_a_layers_operations_as_listed() {
    let (harness, handle, output, owner) = fixture("cut");
    action(&handle, "set_run_order", json!({"mode":"manual"}));
    action(
        &handle,
        "set_layer",
        json!({"layer":1,"cut":{"power_percent":60}}),
    );
    prepare(&handle);
    let cut_only = estimate(&handle);
    action(
        &handle,
        "add_layer_operation",
        json!({"layer":1,"operation":"fill"}),
    );
    action(
        &handle,
        "set_layer",
        json!({"layer":1,"number":2,"fill":{"power_percent":25}}),
    );
    let prepared = prepare(&handle);
    let both = estimate(&handle);
    assert!(both > cut_only, "{both} s after {cut_only} s");
    let preview = upload_preview(&handle, &output, &prepared);
    let mut burned: Vec<i64> = (preview.segments.iter())
        .filter(|segment| segment.laser && segment.power > 0.)
        .map(|segment| (segment.power * 100.).round() as i64)
        .collect();
    burned.dedup();
    assert_eq!(burned, [60, 25]);
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}

#[test]
fn the_simulator_job_follows_the_cut_list_order_and_output() {
    let (harness, handle, output, owner) = fixture("cut");
    let a = handle.document().shapes[0].id();
    let b = handle.add_rectangle(20., 10., 2., 2.).unwrap();
    let c = handle.add_rectangle(30., 10., 2., 2.).unwrap();
    for (id, layer) in [(b, 2), (c, 3)] {
        action(
            &handle,
            "set_targets_layer",
            json!({"targets":[{"kind":"shape","id":id}],"layer":layer}),
        );
    }
    action(
        &handle,
        "set_layer",
        json!({"layer":2,"operation":"score","score":{"power_percent":30}}),
    );
    action(&handle, "move_layer", json!({"layer":2,"position":0}));
    action(&handle, "set_layer", json!({"layer":3,"output":false}));
    let layers = handle
        .action("list_layers", json!({}), false)
        .result
        .unwrap();
    let order: Vec<_> = layers["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["layer"].as_u64().unwrap(),
                row["output"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(order, [(2, true), (1, true), (3, false)]);
    let document = handle.document();
    assert_eq!(document.vector_assignment(a).unwrap().layer, 1);

    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burns: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser && segment.power > 0.)
        .collect();
    let within = |x: f64, low: f64| (low - 0.5..=low + 2.5).contains(&x);
    let square = |segment: &&lasercraft_simulator::toolpath::Segment| {
        [10., 20., 30.]
            .into_iter()
            .position(|low| within(segment.from[0], low) && within(segment.to[0], low))
    };
    let visits: Vec<_> = burns.iter().map(square).collect();
    assert!(visits.iter().all(Option::is_some), "{visits:?}");
    // Layer 2 (square b) burns first, then layer 1 (a); layer 3 (c) is off.
    let first_a = visits.iter().position(|v| *v == Some(0)).unwrap();
    let last_b = visits.iter().rposition(|v| *v == Some(1)).unwrap();
    assert!(last_b < first_a, "{visits:?}");
    assert!(!visits.contains(&Some(2)), "{visits:?}");
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}

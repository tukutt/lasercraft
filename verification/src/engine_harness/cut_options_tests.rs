//! Cut options journeys: a rectangle set to Cut with kerf, overcut and tabs, or
//! perforated, through the command API, processed to the in-memory simulator.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use crate::material_test_tests::uploaded_gcode;
use serde_json::json;

#[test]
fn cut_with_kerf_overcut_and_tabs_uploads_to_the_simulator() {
    let (harness, handle, output, owner) = fixture("cut");
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "patch_targets_process_settings",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut","patch":{
            "kerf_enabled":true,"kerf_distance_mm":0.2,"overcut_enabled":true,
            "tabs_enabled":true,"tab_count":2,"tab_power_percent":5}}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    assert!(preview.segments.iter().any(|segment| segment.laser));
    // The simulator holds the uploaded job; its G-code carries the tabs.
    let gcode = uploaded_gcode(&output);
    assert_eq!(gcode.matches("# breakPointStart\n").count(), 2, "{gcode}");
    assert_eq!(gcode.matches("# breakPointEnd\n").count(), 2, "{gcode}");
    // Tabs run at 5 % (S50); the kerf moves the 2 mm square out to 9.8..12.2.
    assert!(gcode.contains("S50F"), "{gcode}");
    assert!(gcode.contains("X9.8Y9.8"), "{gcode}");
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}

/// The 2 mm square is 8 mm round: four dashes of 1.5 mm, 0.5 mm apart. The
/// simulator reads the job on its own and must see the laser off in each gap.
#[test]
fn a_perforated_cut_runs_with_the_laser_off_in_its_gaps() {
    let (harness, handle, output, owner) = fixture("cut");
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "patch_targets_process_settings",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut","patch":{
            "perforation_enabled":true,"perforation_cut_mm":1.5,"perforation_skip_mm":0.5}}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burned: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser)
        .map(|segment| (segment.from, segment.to))
        .collect();
    assert_eq!(
        burned,
        [
            ([10., 10.], [11.5, 10.]),
            ([12., 10.], [12., 11.5]),
            ([12., 12.], [10.5, 12.]),
            ([10., 12.], [10., 10.5]),
        ]
    );
    assert!(!uploaded_gcode(&output).contains("S0F"));
    finish(harness, &owner);
}

/// Two 2 mm squares side by side: the simulator sees their common edge once.
#[test]
fn a_shared_edge_is_burned_once() {
    let (harness, handle, output, owner) = fixture("cut");
    let first = handle.document().shapes[0].id();
    let second = handle.add_rectangle(12., 10., 2., 2.).unwrap();
    let targets = json!([{"kind":"shape","id":first}, {"kind":"shape","id":second}]);
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":targets,"mode":"cut"}),
    );
    action(
        &handle,
        "patch_targets_process_settings",
        json!({"targets":targets,"mode":"cut","patch":{
            "power_percent":20,"speed_mm_s":10,"passes":1,"shared_edges_enabled":true}}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burned: Vec<_> = preview.segments.iter().filter(|s| s.laser).collect();
    let length: f64 = burned
        .iter()
        .map(|s| (s.to[0] - s.from[0]).hypot(s.to[1] - s.from[1]))
        .sum();
    assert!((length - 14.).abs() < 1e-6, "{length}");
    let common = burned
        .iter()
        .filter(|s| s.from[0] == 12. && s.to[0] == 12.)
        .count();
    assert_eq!(common, 1);
    finish(harness, &owner);
}

/// Tabs placed by hand and moved with their object reach the simulator as
/// unpowered stretches where they were put.
#[test]
fn placed_tabs_move_with_the_object_to_the_simulator() {
    let (harness, handle, output, owner) = fixture("cut");
    let id = handle.document().shapes[0].id();
    let targets = json!([{"kind":"shape","id":id}]);
    action(
        &handle,
        "patch_targets_process_settings",
        json!({"targets":targets,"mode":"cut","patch":{"tabs_enabled":true,"tab_size_mm":0.4}}),
    );
    // The 2 mm square starts at 10, 10; both tabs move 20 mm with it.
    action(
        &handle,
        "set_hand_tabs",
        json!({"id":id,"points":[{"x":11,"y":10},{"x":10,"y":11.5}]}),
    );
    action(
        &handle,
        "set_bounds",
        json!({"id":id,"x":30,"y":10,"width":2,"height":2}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burned: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser)
        .map(|segment| (segment.from, segment.to))
        .collect();
    assert_eq!(
        burned,
        [
            ([30., 10.], [30.8, 10.]),
            ([31.2, 10.], [32., 10.]),
            ([32., 10.], [32., 12.]),
            ([32., 12.], [30., 12.]),
            ([30., 12.], [30., 11.7]),
            ([30., 11.3], [30., 10.]),
        ]
    );
    finish(harness, &owner);
}

/// The simulator burns a lead into the picked start point and out of it, in the
/// waste above the 2 mm square.
#[test]
fn leads_and_a_start_point_reach_the_simulator() {
    let (harness, handle, output, owner) = fixture("cut");
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "patch_targets_process_settings",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut","patch":{
            "leads_enabled":true,"lead_in_mm":1,"lead_in_angle_degrees":90,
            "lead_out_mm":0.5,"lead_out_angle_degrees":90}}),
    );
    action(
        &handle,
        "set_start_points",
        json!({"id":id,"points":[{"x":11,"y":10}]}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burned: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser)
        .map(|segment| (segment.from, segment.to))
        .collect();
    assert_eq!(
        burned,
        [
            ([11., 9.], [11., 10.]),
            ([11., 10.], [12., 10.]),
            ([12., 10.], [12., 12.]),
            ([12., 12.], [10., 12.]),
            ([10., 12.], [10., 10.]),
            ([10., 10.], [11., 10.]),
            ([11., 10.], [11., 9.5]),
        ]
    );
    finish(harness, &owner);
}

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

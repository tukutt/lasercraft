//! Image mode journeys: the reference picture engraved with Threshold,
//! Halftone and Pass-through through the command API, processed to the
//! in-memory simulator.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;

/// The burned stretches the simulator decodes, as `(y, length, power %)`.
fn burned(settings: serde_json::Value) -> Vec<(f64, f64, f64)> {
    let (harness, handle, output, owner) = fixture("raster");
    let id = handle.document().shapes[0].id();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    let mut all = json!({"power_percent":40,"speed_mm_s":80,"passes":1,"density_lines_cm":60});
    all.as_object_mut()
        .unwrap()
        .extend(settings.as_object().unwrap().clone());
    action(
        &handle,
        "set_engrave_settings",
        json!({"targets":[{"kind":"shape","id":id}],"settings":all,"expected_selection_epoch":epoch}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burned = preview
        .segments
        .iter()
        .filter(|segment| segment.laser && segment.power > 0.)
        .map(|s| (s.from[1], (s.to[0] - s.from[0]).abs(), s.power))
        .collect();
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
    burned
}

fn powers(burned: &[(f64, f64, f64)]) -> Vec<f64> {
    let mut powers: Vec<_> = burned.iter().map(|b| b.2).collect();
    powers.sort_by(f64::total_cmp);
    powers.dedup();
    powers
}

#[test]
fn threshold_and_halftone_reach_the_simulator_at_one_power() {
    let length = |b: &[(f64, f64, f64)]| b.iter().map(|b| b.1).sum::<f64>();
    let dark = burned(json!({"mode":"threshold","threshold":60}));
    let more = burned(json!({"mode":"threshold","threshold":200}));
    assert_eq!(powers(&dark).len(), 1);
    assert_eq!(powers(&dark), powers(&more));
    assert!(length(&more) > length(&dark), "a higher level burns more");
    let dots = burned(json!({"mode":"halftone","halftone":{"spacing_mm":0.5,"angle_degrees":45}}));
    assert_eq!(powers(&dots), powers(&dark));
}

#[test]
fn pass_through_reaches_the_simulator_one_line_per_pixel_row() {
    let burned = burned(json!({"mode":"pass_through"}));
    assert!(powers(&burned).len() > 1, "the picture's tones are kept");
    // 72 pixels to the inch, on the G-code's thousandths of a millimetre.
    let pixel = 25.4 / 72.;
    let top = burned.iter().map(|b| b.0).fold(f64::INFINITY, f64::min);
    let mut rows = std::collections::BTreeSet::new();
    for (y, length, _) in &burned {
        let (row, columns) = ((y - top) / pixel, length / pixel);
        assert!((row - row.round()).abs() < 0.01, "{y}");
        assert!(columns > 0.99 && (columns - columns.round()).abs() < 0.01);
        rows.insert(row.round() as u32);
    }
    assert!(rows.len() > 2 && rows.last() < Some(&12), "{rows:?}");
}

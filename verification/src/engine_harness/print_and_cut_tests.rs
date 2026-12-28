//! Print and Cut on the simulator: two points marked with the crosshair, the
//! design moved onto them, and the job burned where they are.
use crate::air_tests::{action, finish, fixture_with, prepare, upload_preview};
use crate::engine_harness::HarnessOptions;
use lasercraft::session::SessionHandle;
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};

fn read(handle: &SessionHandle, name: &str, args: Value) -> Value {
    let reply = handle.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
    reply.result.unwrap()
}

fn marking(handle: &SessionHandle, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = read(handle, "mark_area_status", json!({}))["marking"].clone();
        if ready(&state) {
            return state;
        }
        assert!(Instant::now() < deadline, "{what}: {state}");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn two_crosshair_marks_place_the_cut_on_the_simulator() {
    let (harness, handle, output, owner) = fixture_with(
        "cut",
        HarnessOptions {
            studio_events: true,
        },
    );
    let draft = |name: &str, mut args: Value| {
        let state = marking(&handle, name, |s| s["draft"].is_object());
        args["marking_id"] = state["draft"]["id"].clone();
        args["expected_marking_revision"] = state["marking_revision"].clone();
        action(&handle, name, args);
    };
    // The material lies a quarter turn round, 100 mm between its marks.
    action(
        &handle,
        "mark_area_open",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,
            "include_existing":false,"shape":"line"}),
    );
    marking(&handle, "guide", |s| s["draft"]["phase"] == "guide");
    draft("mark_area_start", json!({"shape":"line"}));
    marking(&handle, "collecting", |s| {
        s["draft"]["phase"] == "collecting"
    });
    for (count, (x, y)) in [(1, (150., 50.)), (2, (150., 150.))] {
        harness
            .operator(json!({"action":"vendor_mark_point","reported_x":x,"reported_y":y}))
            .unwrap();
        marking(&handle, "point", |s| {
            s["draft"]["temporary"]
                .as_array()
                .is_some_and(|points| points.len() == count)
        });
    }
    draft("mark_area_done", json!({}));
    let state = marking(&handle, "done", |s| s["draft"].is_null());
    let line = &state["overlays"][0];
    assert_eq!(line["shape"], "line");
    let measured: Vec<Value> = line["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| json!({"x":p["x_mm"],"y":p["y_mm"]}))
        .collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    while handle
        .device_connection_snapshot()
        .pending_operation
        .is_some()
    {
        assert!(Instant::now() < deadline, "marking keeps the device");
        thread::sleep(Duration::from_millis(1));
    }
    // The same marks in the design: the corner of the 2 mm square, and a point
    // 100 mm to its right.
    let marks = json!({"design":[{"x":10,"y":10},{"x":110,"y":10}],"measured":measured});
    let fit = read(&handle, "check_marks", marks.clone())["fit"].clone();
    assert!((fit["rotation_degrees"].as_f64().unwrap() - 90.).abs() < 1e-9);
    assert_eq!(fit["error_mm"], 0.);
    let before = handle.document();
    action(&handle, "align_to_marks", marks);
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burned: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser)
        .map(|segment| (segment.from, segment.to))
        .collect();
    // The square now lies left of its mark. An outline starts at its corner
    // nearest the head, which waits at the origin.
    assert_eq!(
        burned,
        [
            ([148., 50.], [150., 50.]),
            ([150., 50.], [150., 52.]),
            ([150., 52.], [148., 52.]),
            ([148., 52.], [148., 50.]),
        ]
    );
    action(&handle, "undo", json!({}));
    assert_eq!(handle.document().shapes, before.shapes);
    finish(harness, &owner);
}

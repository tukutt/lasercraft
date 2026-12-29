//! A design with laser and blade layers against a simulator reached like a real
//! machine: the warning, the fitted-tool checks and one task with two programs.
#[path = "support/peer.rs"]
mod peer;
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    automation::ActionError,
    job::PlanarAccessories,
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::{OrdinaryProcessPrepared, SessionHandle},
};
use peer::{connect, idle, operator, simulator, unverified_device, wait};
use serde_json::{Value, json};
use std::io::Read;

fn head(port: u64, driving: u64, drived: u64) {
    operator(
        port,
        json!({"action":"head","value":{"driving":driving,"drived":drived,"drivingLock":1,"drivingError":0}}),
    );
}

fn edit(h: &SessionHandle, action: &str, arguments: Value) -> Value {
    let reply = h.action(action, arguments, false);
    assert!(reply.ok, "{action}: {reply:?}");
    reply.result.unwrap_or(Value::Null)
}

fn distance(h: &SessionHandle) -> Value {
    edit(h, "preparation_distance_status", json!({}))["preparation"].clone()
}

fn prepare(h: &SessionHandle) -> Result<OrdinaryProcessPrepared, ActionError> {
    let meta = h.metadata();
    let selected = h
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy: ProcessAccessoryPolicy::Explicit(PlanarAccessories::neutral()),
                material: ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::DocumentCoordinates {},
            },
            h.ordinary_process_context_status().selection_revision,
        )
        .unwrap();
    h.prepare_ordinary_process(
        &meta.document_id,
        meta.revision,
        selected.selection_revision,
        distance(h)["revision"].as_u64().unwrap(),
    )
}

/// A 20 mm square on its own layer for each of `tools`.
fn draw(h: &SessionHandle, tools: &[&str]) {
    for (index, tool) in tools.iter().enumerate() {
        let layer = index + 1;
        let x = 60.0 + 40.0 * index as f64;
        let shape = json!({"x":x,"y":100.0,"width":20.0,"height":20.0});
        let id = edit(h, "add_rectangle", shape)["id"].clone();
        let targets = json!([{"kind":"shape","id":id}]);
        edit(
            h,
            "set_targets_layer",
            json!({"targets":targets,"layer":layer}),
        );
        edit(h, "set_tool", json!({"tool":tool,"layer":layer}));
    }
}

fn send(h: &SessionHandle, id: &str) -> Result<(), ActionError> {
    let meta = h.metadata();
    let epoch = h.device_connection_snapshot().epoch;
    h.begin_ordinary_process(id, &meta.document_id, meta.revision, epoch)
        .map(|_| ())
}

#[test]
fn laser_then_fine_blade_is_one_job_after_the_warning_and_with_both_tools_fitted() {
    let (peer, port, out) = simulator("mixed-tools");
    for (offset, point) in [
        ("1", json!({"X":-0.3,"Y":-0.2,"Z":0.0})),
        ("3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
    ] {
        operator(
            port,
            json!({"action":"calibration_point","type":"Zcontrol","offset":offset,"point":point}),
        );
    }
    head(port, 3, 43);
    let bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    connect(&h);
    idle(&h);
    edit(
        &h,
        "set_preparation_distance",
        json!({"value_mm":12.0,"expected_preparation_revision":distance(&h)["revision"]}),
    );
    draw(&h, &["laser", "fine_blade"]);
    let trace = || std::fs::read_to_string(out.join("trace.jsonl")).unwrap();

    // Nothing is sent before somebody has read about the laser and the mat.
    let ready = prepare(&h).unwrap().candidate.candidate_id;
    assert_eq!(send(&h, &ready).unwrap_err().code, "laser_over_mat");
    assert!(!trace().contains("/v1/filetransfer/"));
    edit(&h, "confirm_laser_over_mat", json!({}));

    // The blade is taken out, or a pen put in its place, while connected.
    for other in [41, 42] {
        head(port, 3, other);
        let ready = prepare(&h).unwrap().candidate.candidate_id;
        send(&h, &ready).unwrap();
        idle(&h);
        let status = format!("{:?}", h.upload_status().unwrap());
        assert!(status.contains("fine_blade_not_fitted"), "{status}");
        assert!(!trace().contains("/v1/filetransfer/"));
    }

    head(port, 3, 43);
    let ready = prepare(&h).unwrap().candidate.candidate_id;
    send(&h, &ready).unwrap();
    let processing = || edit(&h, "processing_status", json!({}))["state"].clone();
    wait("sent", || processing() == "prepared");
    let raw = std::fs::read(out.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let mut read = |name: &str| {
        let mut text = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    let description: Value = serde_json::from_str(&read("describe.json")).unwrap();
    assert_eq!(description["task_total"], 2);
    // In the order of the layers.
    assert_eq!(description["t_0"]["tool_type"], "Laser");
    assert_eq!(description["t_1"]["tool_type"], "Knife_Drived");
    let laser = read(description["t_0"]["file_name"].as_str().unwrap());
    let blade = read(description["t_1"]["file_name"].as_str().unwrap());
    assert!(
        laser.contains("M4010 S1\n") && laser.contains("G0Z12.000\n"),
        "{laser}"
    );
    // The blade keeps its own height reference, whatever the laser's Distance.
    assert!(
        blade.contains("M4010 S4\n") && blade.contains("V23.800"),
        "{blade}"
    );
    assert!(!blade.contains("M4010 S1\n") && !laser.contains("M4010 S4\n"));

    operator(port, json!({"action":"start"}));
    wait("working", || processing() == "working");
    operator(port, json!({"action":"advance","ms":3_600_000}));
    wait("finished", || processing() == "finished");
    idle(&h);
    assert!(bridge.stats().tls_connections >= 1);
    drop(peer);
}

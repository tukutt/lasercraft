//! Both blades of the multi-function carriage against a simulator reached like a
//! real machine: frame, job, and refusals when the other blade is fitted.
#[path = "support/peer.rs"]
mod peer;
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    automation::ActionError,
    device::ConnectionState,
    frame_position::FramePositionState,
    job::PlanarAccessories,
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::{OrdinaryProcessPrepared, SessionHandle},
    upload::FrameOutcome,
};
use peer::{connect, idle, operator, simulator, unverified_device, wait};
use serde_json::{Value, json};
use std::io::Read;

fn head(port: u64, driving: u64) {
    operator(
        port,
        json!({"action":"head","value":{"driving":driving,"drived":41,"drivingLock":1,"drivingError":0}}),
    );
}

/// How the machine names its blade; the real one takes 3.7 s.
fn blade_read(port: u64, answer: Value, delay_ms: u64) {
    operator(
        port,
        json!({"action":"blade_read","answer":answer,"delay_ms":delay_ms}),
    );
}

fn reconnect(h: &SessionHandle, port: u64, driving: u64) {
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || {
        h.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    head(port, driving);
    connect(h);
    idle(h);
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

/// Sends the frame of the sheet; how it ended, or `None` once it moves.
fn frame(h: &SessionHandle) -> Option<FrameOutcome> {
    let epoch = h.device_connection_snapshot().epoch;
    let meta = h.metadata();
    h.refresh_frame_position(epoch).unwrap();
    wait("position", || {
        h.frame_position_status().state == FramePositionState::Available
    });
    idle(h);
    let observation = h.frame_position_status().observation.unwrap();
    let candidate = h
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            80,
            &observation.observation_id,
            epoch,
        )
        .unwrap();
    let gcode = h
        .get_frame_candidate_program(&candidate.candidate_id, &meta.document_id, meta.revision)
        .unwrap()
        .gcode;
    // Without power, and offset like the blade's own job.
    assert!(
        gcode.contains(r#""powerFactor":0,"offset":{"x":29.5,"y":-0.2}"#),
        "{gcode}"
    );
    // The blade stays up: nothing moves its height, which is the V axis.
    let height = |line: &str| line.starts_with('G') && line.contains('V');
    assert!(!gcode.lines().any(height), "{gcode}");
    let attempt = h
        .begin_ordinary_frame(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    let progress = || h.frame_status().and_then(|status| status.progress);
    wait("frame", || {
        progress().is_some_and(|p| {
            p.outcome.is_some()
                || p.phase
                    == lasercraft::upload::FramePhase::ConfigurationAcknowledgedExecutionUnknown
        })
    });
    let outcome = progress().unwrap().outcome;
    if outcome.is_none() {
        h.stop_frame(attempt.attempt_id, epoch).unwrap();
    }
    idle(h);
    outcome
}

#[test]
fn both_blades_frame_and_cut_and_the_wrong_one_is_refused() {
    let (peer, port, out) = simulator("carriage-blades");
    blade_read(port, json!("tool"), 200);
    for (offset, point) in [
        ("1", json!({"X":0.5,"Y":-0.2,"Z":0.0})),
        ("3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
        ("4", json!({"X":2.0,"Y":0.0,"Z":0.0})),
    ] {
        operator(
            port,
            json!({"action":"calibration_point","type":"drivingCut","offset":offset,"point":point}),
        );
    }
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
    edit(
        &h,
        "add_rectangle",
        json!({"x":100.0,"y":100.0,"width":20.0,"height":20.0}),
    );
    let tool = |name: &str| {
        edit(&h, "set_tool", json!({"tool":name}));
    };
    let trace = || std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    tool("rotary_blade");
    tool("laser");
    assert_eq!(distance(&h)["value_mm"], 12.0);
    for (name, module, other, entry, start, refusal) in [
        (
            "cutting_blade",
            23,
            24,
            "1-active_cut_gcode.txt",
            "G0 X73.600 Y100.200",
            "cutting_blade_not_fitted",
        ),
        (
            "rotary_blade",
            24,
            23,
            "1-active_disc_gcode.txt",
            "G0 X70.500 Y100.200",
            "rotary_blade_not_fitted",
        ),
    ] {
        tool(name);
        // The blade works at its own height; the laser's Distance waits.
        assert_eq!(distance(&h)["provenance"]["kind"], "not_needed");
        // Connected with the laser, then with the other blade: nothing starts.
        assert_eq!(prepare(&h).err().unwrap().code, refusal);
        reconnect(&h, port, other);
        assert_eq!(prepare(&h).err().unwrap().code, refusal);
        reconnect(&h, port, module);
        assert_eq!(frame(&h), None);

        let first = prepare(&h).unwrap();
        let send = |id: &str| {
            let meta = h.metadata();
            let epoch = h.device_connection_snapshot().epoch;
            h.begin_ordinary_process(id, &meta.document_id, meta.revision, epoch)
                .unwrap()
        };
        // Swapped while connected: the head is read before anything is sent.
        head(port, other);
        let sent = trace().len();
        send(&first.candidate.candidate_id);
        idle(&h);
        assert!(
            format!("{:?}", h.upload_status().unwrap()).contains(refusal),
            "{:?}",
            h.upload_status()
        );
        assert!(!trace()[sent..].contains("/v1/filetransfer/"));
        // A frame keeps any blade up, so the module is enough, once it is
        // locked and without a fault. The machine is not made to name it.
        let asked = trace().matches("\"blade_asked\"").count();
        assert_eq!(frame(&h), None);
        for (code, lock, error, outcome) in [
            (other, 0, 0, FrameOutcome::ModuleNotReady),
            (other, 1, 7, FrameOutcome::ModuleNotReady),
            (31, 1, 0, FrameOutcome::ModuleNotFitted),
        ] {
            operator(
                port,
                json!({"action":"head","value":{"driving":code,"drived":41,"drivingLock":lock,"drivingError":error}}),
            );
            assert_eq!(frame(&h), Some(outcome));
        }
        assert_eq!(trace().matches("\"blade_asked\"").count(), asked);
        head(port, module);
        // Without the baseplate the material would lie out of reach.
        let support = |drawer: bool| {
            operator(
                port,
                json!({"action":"process_accessories","gap_closed":true,"drawer_closed":drawer,
                    "heighten_present":!drawer,"heighten_door_closed":!drawer,"smoking_fan_present":true}),
            );
        };
        support(false);
        send(&prepare(&h).unwrap().candidate.candidate_id);
        idle(&h);
        assert!(format!("{:?}", h.upload_status().unwrap()).contains("baseplate_required"));
        support(true);

        let ready = prepare(&h).unwrap();
        send(&ready.candidate.candidate_id);
        let processing = || edit(&h, "processing_status", json!({}))["state"].clone();
        wait("sent", || processing() == "prepared");
        let raw = std::fs::read(out.join("last-transfer.bin")).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
        let mut gcode = String::new();
        archive
            .by_name(entry)
            .unwrap()
            .read_to_string(&mut gcode)
            .unwrap();
        assert!(
            gcode.contains("M4010 S5\n") && gcode.contains(start),
            "{gcode}"
        );
        assert!(gcode.contains("G0 W92.000\n"), "{gcode}");
        operator(port, json!({"action":"start"}));
        wait("working", || processing() == "working");
        operator(port, json!({"action":"advance","ms":3_600_000}));
        wait("finished", || processing() == "finished");
        idle(&h);
    }

    // Laser work stays refused with a blade. The laser came off its holder, so
    // its Distance is asked again.
    tool("laser");
    assert_eq!(distance(&h)["value_mm"], Value::Null);
    edit(
        &h,
        "set_preparation_distance",
        json!({"value_mm":12.0,"expected_preparation_revision":distance(&h)["revision"]}),
    );
    assert_eq!(prepare(&h).err().unwrap().code, "laser_module_required");

    // The inkjet module: the machine connects and names it, and nothing runs.
    reconnect(&h, port, 31);
    assert_eq!(
        h.device_connection_snapshot().module,
        Some(lasercraft::identity::HeadModule::Inkjet)
    );
    let sent = trace().len();
    assert_eq!(prepare(&h).err().unwrap().code, "laser_module_required");
    for (name, refusal) in [
        ("cutting_blade", "cutting_blade_not_fitted"),
        ("rotary_blade", "rotary_blade_not_fitted"),
    ] {
        tool(name);
        assert_eq!(prepare(&h).err().unwrap().code, refusal);
    }
    tool("laser");
    assert!(!trace()[sent..].contains("/v1/filetransfer/"));

    reconnect(&h, port, 3);
    edit(
        &h,
        "set_preparation_distance",
        json!({"value_mm":12.0,"expected_preparation_revision":distance(&h)["revision"]}),
    );
    assert!(prepare(&h).is_ok());
    assert!(bridge.stats().tls_connections >= 6);
    drop(peer);
}

/// Whatever keeps the blade from being named, the connection holds, says why,
/// frames, and cuts nothing until the machine names the right blade.
#[test]
fn a_blade_that_is_not_read_is_not_an_empty_module_and_can_be_read_again() {
    use lasercraft::{
        device::PendingOperation,
        identity::{BladeUnread, HeadModule},
    };
    let (_peer, port, out) = simulator("blade-unread");
    operator(
        port,
        json!({"action":"calibration_point","type":"drivingCut","offset":"1","point":{"X":0.5,"Y":-0.2,"Z":0.0}}),
    );
    operator(
        port,
        json!({"action":"calibration_point","type":"drivingCut","offset":"3","point":{"X":0.0,"Y":0.0,"Z":23.8}}),
    );
    head(port, 24);
    blade_read(port, json!("refuse"), 100);
    let _bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    connect(&h);
    idle(&h);
    let known = || {
        let connection = h.device_connection_snapshot();
        assert_eq!(connection.state, ConnectionState::Connected);
        (connection.module.unwrap(), connection.blade_unread)
    };
    let refused = BladeUnread::Refused { device_code: -1 };
    assert_eq!(known(), (HeadModule::Carriage, Some(refused)));
    edit(
        &h,
        "add_rectangle",
        json!({"x":100.0,"y":100.0,"width":20.0,"height":20.0}),
    );
    edit(&h, "set_tool", json!({"tool":"rotary_blade"}));
    assert_eq!(frame(&h), None);
    assert_eq!(prepare(&h).err().unwrap().code, "blade_not_read");

    let epoch = h.device_connection_snapshot().epoch;
    for (answer, delay, unread) in [
        (json!("nothing"), 100, BladeUnread::UnusableAnswer),
        (json!("malformed"), 100, BladeUnread::UnusableAnswer),
        (json!(0), 100, BladeUnread::UnknownTool { code: 0 }),
        (json!(29), 100, BladeUnread::UnknownTool { code: 29 }),
        // Later than it is waited for: what comes then belongs to nothing.
        (json!("tool"), 10_500, BladeUnread::NoAnswer),
        (json!("silent"), 100, BladeUnread::NoAnswer),
    ] {
        blade_read(port, answer.clone(), delay);
        assert_eq!(h.read_blade_again(epoch).unwrap(), Err(unread), "{answer}");
        assert_eq!(known(), (HeadModule::Carriage, Some(unread)));
    }

    // As the real machine does it. Nothing else runs meanwhile.
    blade_read(port, json!("tool"), 3_700);
    let (reader, started) = (h.clone(), std::time::Instant::now());
    let reading = std::thread::spawn(move || reader.read_blade_again(epoch));
    wait("the read", || {
        h.device_connection_snapshot().pending_operation == Some(PendingOperation::Blade)
    });
    assert!(h.refresh_frame_position(epoch).is_err());
    assert!(h.read_blade_again(epoch).is_err());
    assert_eq!(
        reading.join().unwrap().unwrap(),
        Ok(HeadModule::RotaryBlade)
    );
    assert!(started.elapsed() >= std::time::Duration::from_millis(3_700));
    assert_eq!(known(), (HeadModule::RotaryBlade, None));

    // Named, so a cut is prepared. The machine is asked once more before it is
    // sent, and an odd answer then stops it.
    let send = || {
        let id = prepare(&h).unwrap().candidate.candidate_id;
        let meta = h.metadata();
        h.begin_ordinary_process(&id, &meta.document_id, meta.revision, epoch)
            .unwrap();
    };
    let transfers = || {
        let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
        trace.matches("/v1/filetransfer/").count()
    };
    let before = transfers();
    blade_read(port, json!("refuse"), 100);
    send();
    idle(&h);
    let status = format!("{:?}", h.upload_status().unwrap());
    assert!(status.contains("blade_not_read"), "{status}");
    assert_eq!(transfers(), before);
    blade_read(port, json!("tool"), 3_700);
    send();
    let processing = || edit(&h, "processing_status", json!({}))["state"].clone();
    wait("sent", || processing() == "prepared");
    // Not while a job waits for its button.
    assert!(h.read_blade_again(epoch).is_err());
}

/// The first job that ran on a real machine with a blade, on 1 January 2027,
/// from the connection to its end: the blade is named at the real pace, the
/// paper comes from the library and lies on the electrostatic mat.
#[test]
fn the_first_real_blade_job_runs_from_the_connection_to_its_end() {
    use lasercraft::{identity::HeadModule, output::OutputScope};
    const CARD: u64 = 900_003;
    let (_peer, port, out) = simulator("first-blade-job");
    for (offset, point) in [
        ("1", json!({"X":0.5,"Y":-0.2,"Z":0.0})),
        ("3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
    ] {
        operator(
            port,
            json!({"action":"calibration_point","type":"drivingCut","offset":offset,"point":point}),
        );
    }
    operator(port, json!({"action":"adsorption_mat","present":true}));
    head(port, 23);
    let _bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    let trace = || std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    let asked = || trace().matches("\"blade_asked\"").count();

    // The simulator takes its time, like the machine: 3.7 s to name the blade.
    let started = std::time::Instant::now();
    connect(&h);
    idle(&h);
    assert!(started.elapsed() >= std::time::Duration::from_millis(3_700));
    assert_eq!(
        h.device_connection_snapshot().module,
        Some(HeadModule::CuttingBlade)
    );
    assert_eq!(asked(), 1);

    edit(
        &h,
        "add_rectangle",
        json!({"x":100.0,"y":100.0,"width":51.0,"height":25.0}),
    );
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/model/assets/materials/starter-m1-ultra-20w.json");
    edit(&h, "load_material_catalogue", json!({"path":library}));
    let recipes = edit(
        &h,
        "material_recipes",
        json!({"material_id":CARD,"offset":0,"limit":20}),
    );
    let scope = OutputScope::PRIMARY;
    let state = edit(&h, "canvas_material_state", json!({"scope":scope}));
    edit(
        &h,
        "apply_canvas_material",
        json!({"scope":scope,"material_choice":{"kind":"catalogue","material_id":CARD},
            "explicit_variants":[],
            "expected_catalogue_sha256":recipes["snapshot_sha256"],
            "expected_selection_epoch":state["selection_epoch"],
            "expected_context_fingerprint":state["context_fingerprint"]}),
    );
    let document = h.document();
    let material = document.material_contexts[0].material.as_ref();
    assert_eq!(material.unwrap().category, "Paper");
    edit(
        &h,
        "set_tool",
        json!({"tool":"cutting_blade","electrostatic_mat":true}),
    );
    let target = json!({"kind":"shape","id":h.document().shapes[0].id()});
    edit(&h, "select_target", json!({"target":target}));
    let state = edit(&h, "canvas_material_state", json!({"scope":scope}));
    edit(
        &h,
        "patch_targets_blade_settings",
        json!({"targets":[target],"patch":{"pressure_g":45,"speed_mm_s":10.0,"passes":1},
            "expected_selection_epoch":state["selection_epoch"]}),
    );

    // The frame moves, and does not make the machine look for its blade again.
    assert_eq!(frame(&h), None);
    assert_eq!(asked(), 1);

    let ready = prepare(&h).unwrap();
    let meta = h.metadata();
    let epoch = h.device_connection_snapshot().epoch;
    h.begin_ordinary_process(
        &ready.candidate.candidate_id,
        &meta.document_id,
        meta.revision,
        epoch,
    )
    .unwrap();
    let processing = || edit(&h, "processing_status", json!({}))["state"].clone();
    wait("sent", || processing() == "prepared");
    // Once more before the job is sent, in case the blade was changed.
    assert_eq!(asked(), 2);
    let raw = std::fs::read(out.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let mut gcode = String::new();
    archive
        .by_name("1-active_cut_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    // Up 4 mm over the mat, down for 45 g on it, at 10 mm/s. One pass: the four
    // sides, then the overlap that closes the corner.
    for line in [
        "M4010 S5",
        "G1 S0 F600",
        "G0 X73.600 Y100.200 ",
        "G0 V4.000",
    ] {
        assert!(gcode.lines().any(|l| l == line), "{line}: {gcode}");
    }
    assert_eq!(gcode.matches("G0 V11.310\n").count(), 5, "{gcode}");

    operator(port, json!({"action":"start"}));
    wait("working", || processing() == "working");
    operator(port, json!({"action":"advance","ms":3_600_000}));
    wait("finished", || processing() == "finished");
    idle(&h);
    // Still connected, with the same blade, and ready for the next pressure.
    let connection = h.device_connection_snapshot();
    assert_eq!(connection.state, ConnectionState::Connected);
    assert_eq!(connection.module, Some(HeadModule::CuttingBlade));
    assert!(prepare(&h).is_ok());
}

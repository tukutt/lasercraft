//! A design with laser and blade layers against a simulator reached like a real
//! machine: the warning, the fitted-tool checks, one task with two programs, and
//! one job for each step when a tool has to be changed.
#[path = "support/peer.rs"]
mod peer;
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    automation::ActionError,
    device::ConnectionState,
    job::PlanarAccessories,
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::{OrdinaryProcessPrepared, SessionHandle},
};
use peer::{connect, idle, operator, simulator, unverified_device, wait};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;

fn head(port: u64, driving: u64, drived: u64) {
    operator(
        port,
        json!({"action":"head","value":{"driving":driving,"drived":drived,"drivingLock":1,"drivingError":0}}),
    );
}

/// How many jobs the simulator was sent.
fn transfers(out: &std::path::Path) -> usize {
    let trace = std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    trace.matches("/v1/filetransfer/upload").count()
}

/// What the machine knows of the places of its tools.
fn calibrate(port: u64) {
    for (kind, offset, point) in [
        ("Zcontrol", "1", json!({"X":-0.3,"Y":-0.2,"Z":0.0})),
        ("Zcontrol", "3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
        ("drivingCut", "1", json!({"X":0.5,"Y":-0.2,"Z":0.0})),
        ("drivingCut", "3", json!({"X":0.0,"Y":0.0,"Z":24.4})),
    ] {
        operator(
            port,
            json!({"action":"calibration_point","type":kind,"offset":offset,"point":point}),
        );
    }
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

/// A 20 mm square on its own layer for each of `tools`, worked in that order.
fn draw(h: &SessionHandle, tools: &[&str]) {
    edit(h, "set_run_order", json!({"mode":"manual"}));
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

/// A simulator behind the bridge, connected with `driving` and `drived` fitted.
struct Bench {
    h: SessionHandle,
    port: u64,
    out: std::path::PathBuf,
    // Dropped in this order.
    _owner: lasercraft::session::SessionOwner,
    _bridge: unverified_device::UnverifiedDevice,
    _peer: peer::Peer,
}

impl Bench {
    fn new(name: &str, driving: u64, drived: u64) -> Self {
        let (peer, port, out) = simulator(name);
        calibrate(port);
        head(port, driving, drived);
        let bridge = unverified_device::UnverifiedDevice::start().unwrap();
        let owner = lasercraft::session::SessionOwner::new().unwrap();
        let h = owner.client();
        connect(&h);
        idle(&h);
        Self {
            h,
            port,
            out,
            _owner: owner,
            _bridge: bridge,
            _peer: peer,
        }
    }
    fn measure(&self) {
        edit(
            &self.h,
            "set_preparation_distance",
            json!({"value_mm":12.0,"expected_preparation_revision":distance(&self.h)["revision"]}),
        );
    }
    fn steps(&self) -> Value {
        edit(&self.h, "process_steps", json!({}))["steps"].clone()
    }
    /// The phase and the step to do now.
    fn at(&self) -> (String, u64) {
        let steps = self.steps();
        (
            steps["phase"].as_str().unwrap().to_owned(),
            steps["current"].as_u64().unwrap(),
        )
    }
    fn confirm(&self, step: u64) -> Result<(), String> {
        let reply = self
            .h
            .action("confirm_process_step", json!({"step":step}), false);
        idle(&self.h);
        if reply.ok {
            Ok(())
        } else {
            Err(reply.code.unwrap())
        }
    }
    fn processing(&self) -> Value {
        edit(&self.h, "processing_status", json!({}))["state"].clone()
    }
    /// Prepare the current step and send it; the machine waits for its button.
    fn prepare_and_send(&self) {
        let ready = prepare(&self.h).unwrap().candidate.candidate_id;
        send(&self.h, &ready).unwrap();
        wait("sent", || self.processing() == "prepared");
    }
    fn press_start_and_finish(&self) {
        operator(self.port, json!({"action":"start"}));
        wait("working", || self.processing() == "working");
        if !self.steps().is_null() {
            assert_eq!(self.at().0, "running");
        }
        operator(self.port, json!({"action":"advance","ms":3_600_000}));
        wait("finished", || self.processing() == "finished");
        idle(&self.h);
    }
    /// The tools of the last task the machine received.
    fn sent_tools(&self) -> Vec<String> {
        let raw = std::fs::read(self.out.join("last-transfer.bin")).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
        let mut text = String::new();
        (archive.by_name("describe.json").unwrap())
            .read_to_string(&mut text)
            .unwrap();
        let description: Value = serde_json::from_str(&text).unwrap();
        (description["task_list"].as_array().unwrap().iter())
            .map(|entry| {
                let entry = &description[entry.as_str().unwrap()];
                entry["tool_type"].as_str().unwrap().to_owned()
            })
            .collect()
    }
    fn transfers(&self) -> usize {
        transfers(&self.out)
    }
    fn reconnect(&self) {
        assert!(self.h.action("disconnect_device", json!({}), false).ok);
        wait("disconnect", || {
            self.h.device_connection_snapshot().state == ConnectionState::Disconnected
        });
        connect(&self.h);
        idle(&self.h);
    }
}

#[test]
fn fine_blade_then_pen_stops_for_the_pen_and_makes_each_step_once() {
    let bench = Bench::new("steps-beside", 3, 43);
    bench.measure();
    draw(&bench.h, &["fine_blade", "pen"]);
    let steps = bench.steps();
    assert_eq!(
        (&steps["changes"], &steps["phase"]),
        (&json!(1), &json!("ready"))
    );
    assert_eq!(steps["steps"][1]["fit"], json!(["pen"]));
    assert_eq!(steps["steps"][1]["layers"], json!(["Layer 2"]));

    bench.prepare_and_send();
    // Not while the machine still has the first one.
    let early = (bench.h).action("confirm_process_step", json!({"step":2}), false);
    assert_eq!(early.code.as_deref(), Some("stale_step"));
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Knife_Drived"]);
    let sent = bench.transfers();

    // Nothing goes on by itself, and nothing before the pen is confirmed.
    assert_eq!(bench.at(), ("change_tool".into(), 2));
    assert_eq!(prepare(&bench.h).err().unwrap().code, "tool_change_needed");
    // Still the blade, then nothing at all.
    assert_eq!(bench.confirm(2), Err("wrong_tool".into()));
    head(bench.port, 3, 41);
    assert_eq!(bench.confirm(2), Err("wrong_tool".into()));
    assert_eq!(prepare(&bench.h).err().unwrap().code, "tool_change_needed");
    head(bench.port, 3, 42);
    bench.confirm(2).unwrap();
    assert_eq!(bench.at(), ("ready".into(), 2));
    assert_eq!(bench.transfers(), sent);

    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Brush"]);
    assert_eq!(bench.at(), ("finished".into(), 2));

    // A finished step is only made again when asked.
    assert_eq!(prepare(&bench.h).err().unwrap().code, "steps_finished");
    let again = |arguments| bench.h.action("choose_process_step", arguments, false);
    assert_eq!(again(json!({"step":2})).code.as_deref(), Some("step_done"));
    assert!(again(json!({"step":2,"repeat":true})).ok);
    assert_eq!(bench.at(), ("change_tool".into(), 2));
}

#[test]
fn laser_then_cutting_blade_needs_the_module_locked_and_a_new_connection() {
    let bench = Bench::new("steps-carriage", 3, 41);
    let blade_read = |answer| {
        operator(
            bench.port,
            json!({"action":"blade_read","answer":answer,"delay_ms":200}),
        );
    };
    blade_read("tool");
    bench.measure();
    draw(&bench.h, &["laser", "cutting_blade", "laser"]);
    edit(&bench.h, "confirm_laser_over_mat", json!({}));
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Laser"]);

    // The laser is still there, then the other blade, then a module the app
    // knows but does not use.
    let fit = |driving, lock, error| {
        operator(
            bench.port,
            json!({"action":"head","value":{"driving":driving,"drived":41,"drivingLock":lock,"drivingError":error}}),
        );
    };
    assert_eq!(bench.confirm(2), Err("wrong_tool".into()));
    for other in [24, 31] {
        fit(other, 1, 0);
        assert_eq!(bench.confirm(2), Err("wrong_tool".into()), "{other}");
    }
    fit(31, 1, 0);
    let reply = (bench.h).action("confirm_process_step", json!({"step":2}), false);
    assert!(reply.error.unwrap().contains("inkjet module"));
    idle(&bench.h);
    fit(23, 0, 0);
    assert_eq!(bench.confirm(2), Err("tool_not_locked".into()));
    fit(23, 1, 7);
    assert_eq!(bench.confirm(2), Err("tool_error".into()));
    // A blade the machine does not name is not taken for the right one.
    fit(23, 1, 0);
    blade_read("refuse");
    assert_eq!(bench.confirm(2), Err("blade_not_read".into()));
    blade_read("tool");
    // The state is read again at each confirmation, never remembered.
    fit(23, 1, 0);
    assert_eq!(bench.confirm(2), Err("reconnect_needed".into()));
    bench.reconnect();
    fit(23, 0, 0);
    assert_eq!(bench.confirm(2), Err("tool_not_locked".into()));
    fit(23, 1, 0);
    bench.confirm(2).unwrap();
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Knife_Driving"]);

    // The laser was taken out: its Distance is measured again.
    fit(3, 1, 0);
    bench.reconnect();
    bench.confirm(3).unwrap();
    assert_eq!(distance(&bench.h)["value_mm"], Value::Null);
    assert!(prepare(&bench.h).is_err());
    bench.measure();
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.at(), ("finished".into(), 3));
}

/// Run order needs no machine: it is the same before a connection, with one,
/// and after it is lost, and the jobs the machine gets follow it.
#[test]
fn run_order_is_the_same_with_the_machine_off_and_the_jobs_follow_it() {
    let (peer, port, out) = simulator("run-order");
    calibrate(port);
    head(port, 3, 43);
    let bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    let order = || edit(&h, "run_order", json!({"check":true}));
    assert_eq!(order()["lines"], json!([]));

    // Never connected, with no Distance and nothing prepared.
    draw(&h, &["fine_blade", "pen", "laser"]);
    edit(&h, "set_run_order", json!({"mode":"automatic"}));
    let offline = order();
    let tools = |order: &Value| -> Vec<(String, u64)> {
        (order["lines"].as_array().unwrap().iter())
            .map(|line| {
                assert_eq!(line["problem"], Value::Null, "{line}");
                let tool = line["tool"].as_str().unwrap().to_owned();
                (tool, line["step"].as_u64().unwrap())
            })
            .collect()
    };
    let line = |tool: &str, step| (tool.to_owned(), step);
    assert_eq!(
        tools(&offline),
        [line("pen", 1), line("laser", 1), line("fine_blade", 2)]
    );
    edit(&h, "move_run_order_line", json!({"line":1,"to":2}));
    let offline = order();
    assert_eq!(offline["mode"], "manual");
    assert_eq!(
        tools(&offline),
        [line("laser", 1), line("pen", 1), line("fine_blade", 2)]
    );

    head(port, 3, 42);
    connect(&h);
    idle(&h);
    assert_eq!(order(), offline);
    let bench = Bench {
        h: h.clone(),
        port,
        out,
        _owner: owner,
        _bridge: bridge,
        _peer: peer,
    };
    bench.measure();
    edit(&h, "confirm_laser_over_mat", json!({}));
    // Step by step, the machine gets the tools of the lines in their order.
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Laser", "Brush"]);
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || {
        h.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    assert_eq!(order(), offline);

    // A sequence that has begun does not go on in another order.
    edit(&h, "move_run_order_line", json!({"line":1,"to":2}));
    assert_eq!(bench.at().0, "design_changed");
    edit(&h, "undo", json!({}));
    assert_eq!(bench.at(), ("change_tool".into(), 2));
    head(port, 3, 43);
    connect(&h);
    idle(&h);
    bench.confirm(2).unwrap();
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Knife_Drived"]);
}

#[test]
fn a_cancel_a_lost_connection_or_another_design_stops_the_steps() {
    let bench = Bench::new("steps-stopped", 3, 43);
    bench.measure();
    draw(&bench.h, &["fine_blade", "pen"]);
    bench.prepare_and_send();
    bench.press_start_and_finish();

    // The connection is lost between the steps: step 1 stays done.
    assert!(bench.h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || {
        bench.h.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    assert_eq!(bench.at(), ("change_tool".into(), 2));
    head(bench.port, 3, 42);
    let reply = (bench.h).action("confirm_process_step", json!({"step":2}), false);
    assert_eq!(reply.code.as_deref(), Some("device_not_connected"));
    connect(&bench.h);
    idle(&bench.h);
    bench.confirm(2).unwrap();
    // Another connection after the confirmation asks for it again.
    bench.reconnect();
    assert_eq!(prepare(&bench.h).err().unwrap().code, "tool_change_needed");
    bench.confirm(2).unwrap();

    // Cancelled while the machine works.
    bench.prepare_and_send();
    operator(bench.port, json!({"action":"start"}));
    wait("working", || bench.processing() == "working");
    let running = bench.h.upload_status().unwrap();
    edit(
        &bench.h,
        "processing_command",
        json!({"attempt_id":running.attempt_id,"expected_connection_epoch":running.connection_epoch,"command":"stop"}),
    );
    wait("stopped", || bench.processing() == "stopped");
    idle(&bench.h);
    let steps = bench.steps();
    assert_eq!(steps["phase"], "stopped");
    assert_eq!(steps["stopped"], json!({"reason":"cancelled","begun":true}));
    assert_eq!(steps["steps"][0]["done"], true);
    assert_eq!(steps["steps"][1]["done"], false);
    assert_eq!(prepare(&bench.h).err().unwrap().code, "tool_change_needed");

    // Another design never goes on where this one stopped; undoing it does.
    let sent = bench.transfers();
    edit(
        &bench.h,
        "add_rectangle",
        json!({"x":10.0,"y":10.0,"width":5.0,"height":5.0}),
    );
    assert_eq!(bench.at().0, "design_changed");
    assert_eq!(bench.confirm(2), Err("steps_design_changed".into()));
    assert_eq!(
        prepare(&bench.h).err().unwrap().code,
        "steps_design_changed"
    );
    edit(&bench.h, "undo", json!({}));
    assert_eq!(bench.at(), ("stopped".into(), 2));
    assert_eq!(bench.transfers(), sent);
    bench.confirm(2).unwrap();
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.at(), ("finished".into(), 2));
}

#[test]
fn the_machine_says_whether_the_electrostatic_mat_suits_each_step() {
    let bench = Bench::new("mat-read", 3, 43);
    bench.measure();
    let mat = |present: Value| {
        operator(
            bench.port,
            json!({"action":"adsorption_mat","present":present}),
        );
    };
    let refused = |code: &str| {
        let ready = prepare(&bench.h).unwrap().candidate.candidate_id;
        let before = bench.transfers();
        send(&bench.h, &ready).unwrap();
        idle(&bench.h);
        let status = format!("{:?}", bench.h.upload_status().unwrap());
        assert!(status.contains(code), "{code}: {status}");
        assert_eq!(bench.transfers(), before);
    };
    let choose = |on: bool| edit(&bench.h, "set_tool", json!({"electrostatic_mat":on}));
    draw(&bench.h, &["laser"]);
    mat(json!(true));
    refused("electrostatic_mat_under_laser");

    edit(&bench.h, "set_tool", json!({"tool":"fine_blade"}));
    refused("electrostatic_mat_not_chosen");
    choose(true);
    mat(json!(false));
    refused("electrostatic_mat_not_fitted");

    // Switch and machine agree.
    mat(json!(true));
    bench.prepare_and_send();
    let unchecked = || edit(&bench.h, "processing_status", json!({}))["mat_unchecked"].clone();
    assert_eq!(unchecked(), Value::Null);
    bench.press_start_and_finish();

    // Firmware that does not know the question: said, never assumed.
    mat(Value::Null);
    bench.prepare_and_send();
    assert_eq!(unchecked(), true);
    bench.press_start_and_finish();

    mat(json!(true));
    head(bench.port, 3, 42);
    edit(&bench.h, "set_tool", json!({"tool":"pen"}));
    refused("electrostatic_mat_under_pen");

    // The mat put in between two steps stops the second one.
    mat(json!(false));
    head(bench.port, 3, 43);
    choose(false);
    edit(&bench.h, "set_tool", json!({"tool":"fine_blade"}));
    draw(&bench.h, &["fine_blade", "pen"]);
    bench.prepare_and_send();
    bench.press_start_and_finish();
    head(bench.port, 3, 42);
    mat(json!(true));
    bench.confirm(2).unwrap();
    refused("electrostatic_mat_under_pen");
    assert_eq!(bench.at(), ("stopped".into(), 2));
    assert_eq!(bench.steps()["stopped"]["begun"], false);
    // No step is on the mat, yet it has to come out before this one.
    assert_eq!(bench.steps()["mat"], "take_out");
    assert_eq!(bench.confirm(2), Err("electrostatic_mat_in_place".into()));
    mat(json!(false));
    bench.confirm(2).unwrap();
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.at(), ("finished".into(), 2));
}

/// The same blade without the mat and on it, then the laser: the layers' order
/// stays, each change of mat is a stop, and Distance is measured again for the
/// laser, whose material was lifted.
#[test]
fn a_change_of_mat_is_a_stop_even_with_the_same_tool() {
    let bench = Bench::new("mat-steps", 3, 43);
    let mat = |present: Value| {
        operator(
            bench.port,
            json!({"action":"adsorption_mat","present":present}),
        );
    };
    let gcode = || {
        let raw = std::fs::read(bench.out.join("last-transfer.bin")).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
        let mut text = String::new();
        (archive.by_name("1-passive_knife_gcode.txt").unwrap())
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    bench.measure();
    draw(&bench.h, &["fine_blade", "fine_blade", "laser"]);
    let on_mat = json!({"layer":2,"electrostatic_mat":true});
    edit(&bench.h, "set_tool", on_mat);
    edit(&bench.h, "confirm_laser_over_mat", json!({}));
    let steps = bench.steps();
    assert_eq!(steps["mat_changes"], 2);
    let layers: Vec<_> = (steps["steps"].as_array().unwrap().iter())
        .map(|step| (step["layers"].clone(), step["electrostatic_mat"].clone()))
        .collect();
    assert_eq!(
        layers,
        [
            (json!(["Layer 1"]), Value::Null),
            (json!(["Layer 2"]), json!(true)),
            (json!(["Layer 3"]), Value::Null),
        ]
    );
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert!(gcode().contains("G0 V20.000") && !gcode().contains("G0 V4.000"));

    // The blade stays, but the mat is not in yet.
    assert_eq!(bench.at(), ("change_tool".into(), 2));
    assert_eq!(bench.steps()["mat"], "put_in");
    let error = prepare(&bench.h).err().unwrap();
    assert_eq!(error.code, "tool_change_needed");
    assert!(error.message.contains("exactly the same place"));
    assert_eq!(bench.confirm(2), Err("electrostatic_mat_not_fitted".into()));
    mat(json!(true));
    bench.confirm(2).unwrap();
    // A blade's height does not come from Distance.
    assert_eq!(distance(&bench.h)["value_mm"], 12.0);
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert!(gcode().contains("G0 V4.000") && !gcode().contains("G0 V20.000"));

    assert_eq!(bench.at(), ("change_tool".into(), 3));
    assert_eq!(bench.steps()["mat"], "take_out");
    assert_eq!(bench.confirm(3), Err("electrostatic_mat_in_place".into()));
    mat(json!(false));
    bench.confirm(3).unwrap();
    assert_eq!(distance(&bench.h)["value_mm"], Value::Null);
    assert!(prepare(&bench.h).is_err());
    bench.measure();

    // Put back in after the confirmation: the last check still refuses it, and
    // the material was lifted once more.
    mat(json!(true));
    let ready = prepare(&bench.h).unwrap().candidate.candidate_id;
    let before = bench.transfers();
    send(&bench.h, &ready).unwrap();
    idle(&bench.h);
    let status = format!("{:?}", bench.h.upload_status().unwrap());
    assert!(status.contains("electrostatic_mat_under_laser"), "{status}");
    assert_eq!(bench.transfers(), before);
    assert_eq!(bench.at(), ("stopped".into(), 3));
    mat(json!(false));
    bench.confirm(3).unwrap();
    assert_eq!(distance(&bench.h)["value_mm"], Value::Null);
    bench.measure();
    bench.prepare_and_send();
    bench.press_start_and_finish();
    assert_eq!(bench.sent_tools(), ["Laser"]);
    assert_eq!(bench.at(), ("finished".into(), 3));

    // New material for the first step: nobody knows how it lies.
    let over = json!({"step":1,"start_over":true});
    assert!(bench.h.action("choose_process_step", over, false).ok);
    assert_eq!(distance(&bench.h)["value_mm"], Value::Null);
}

/// Firmware that can't say whether the mat is in: the person looks, and the
/// machine's button comes with the same warning as for any job.
#[test]
fn a_machine_that_cannot_see_the_mat_leaves_it_to_the_person() {
    let bench = Bench::new("mat-unknown", 3, 43);
    bench.measure();
    operator(
        bench.port,
        json!({"action":"adsorption_mat","present":null}),
    );
    draw(&bench.h, &["fine_blade", "fine_blade"]);
    edit(
        &bench.h,
        "set_tool",
        json!({"layer":2,"electrostatic_mat":true}),
    );
    bench.prepare_and_send();
    bench.press_start_and_finish();
    bench.confirm(2).unwrap();
    bench.prepare_and_send();
    let status = edit(&bench.h, "processing_status", json!({}));
    assert_eq!(status["mat_unchecked"], true);
    bench.press_start_and_finish();
    assert_eq!(bench.at(), ("finished".into(), 2));
}

#[test]
fn a_step_that_cannot_be_made_stops_the_first_one() {
    let bench = Bench::new("steps-checked", 3, 43);
    bench.measure();
    draw(&bench.h, &["fine_blade", "pen", "rotary_blade"]);
    // Partly off the bed, where the blade of step 2 can't go.
    let shape = json!({"x":-5.0,"y":100.0,"width":20.0,"height":20.0});
    let id = edit(&bench.h, "add_rectangle", shape)["id"].clone();
    edit(
        &bench.h,
        "set_targets_layer",
        json!({"targets":[{"kind":"shape","id":id}],"layer":3}),
    );
    let error = prepare(&bench.h).err().unwrap();
    assert!(error.message.starts_with("Step 2 "), "{}", error.message);
    assert_eq!(bench.transfers(), 0);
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

/// Every category the library has today.
const CATEGORIES: [&str; 17] = [
    "Wood",
    "Metal",
    "Plastic",
    "Vinyl",
    "Paper",
    "Silicone",
    "Rubber",
    "Leather",
    "Stone",
    "Glass",
    "Fabric",
    "Other",
    "Screen Printing",
    "DTF Film",
    "UV Crystal Label",
    "Clothes",
    "Fuse Beads",
];

/// Put a library material of `category` on the design of `h`.
fn set_material(h: &SessionHandle, category: &str) {
    let birch = lasercraft::model::Document::from_json(include_bytes!(
        "fixtures/documents/birch-transfer.json"
    ))
    .unwrap();
    let mut document = h.document();
    document.material_contexts = birch.material_contexts;
    let material = document.material_contexts[0].material.as_mut().unwrap();
    material.category = category.into();
    h.load_json(&document.to_json().unwrap(), true).unwrap();
}

#[test]
fn a_material_of_any_category_runs_with_the_laser_and_with_a_blade() {
    let bench = Bench::new("any-material", 3, 43);
    draw(&bench.h, &["laser", "fine_blade"]);
    for category in CATEGORIES {
        set_material(&bench.h, category);
        bench.measure();
        edit(&bench.h, "confirm_laser_over_mat", json!({}));
        let sent = bench.transfers();
        bench.prepare_and_send();
        assert_eq!(bench.transfers(), sent + 1, "{category}");
        assert_eq!(bench.sent_tools(), ["Laser", "Knife_Drived"], "{category}");
        bench.press_start_and_finish();
    }
}

#[test]
fn paper_is_cut_with_the_cutting_blade() {
    let bench = Bench::new("paper-blade", 23, 41);
    draw(&bench.h, &["cutting_blade"]);
    set_material(&bench.h, "Paper");
    bench.prepare_and_send();
    assert_eq!(bench.sent_tools(), ["Knife_Driving"]);
    bench.press_start_and_finish();
}

const APP: &str = "LASERCRAFT_STEPS_APP";

/// One start of the real app in a process of its own, on its own data folder.
/// `folder` also holds the project and the sign that step 2 is under way.
fn app(phase: &str, folder: &std::path::Path, port: u64) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "finished_steps_outlive_the_app_and_a_step_it_was_killed_in_is_unknown",
            "--nocapture",
        ])
        .env(APP, phase)
        .env("LASERCRAFT_STEPS_PORT", port.to_string())
        .env("HOME", folder)
        .env("XDG_DATA_HOME", folder)
        .env("XDG_CONFIG_HOME", folder)
        .spawn()
        .unwrap()
}

/// What the app does in each start.
fn run_app(phase: &str) {
    let folder = std::path::PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
    let port: u64 = (std::env::var("LASERCRAFT_STEPS_PORT").unwrap())
        .parse()
        .unwrap();
    let project = folder.join("box.lcraft");
    let owner = lasercraft::session::SessionOwner::new_application().unwrap();
    let h = owner.client();
    let steps = || edit(&h, "process_steps", json!({}))["steps"].clone();
    let states = || -> Vec<String> {
        (steps()["steps"].as_array().unwrap().iter())
            .map(|step| step["state"].as_str().unwrap().to_owned())
            .collect()
    };
    let processing = || edit(&h, "processing_status", json!({}))["state"].clone();
    let measure = || {
        edit(
            &h,
            "set_preparation_distance",
            json!({"value_mm":12.0,"expected_preparation_revision":distance(&h)["revision"]}),
        );
    };
    let confirm = |arguments: Value| {
        let reply = h.action("confirm_process_step", arguments, false);
        idle(&h);
        reply.code
    };
    let start_job = || {
        let ready = prepare(&h).unwrap().candidate.candidate_id;
        send(&h, &ready).unwrap();
        wait("sent", || processing() == "prepared");
        operator(port, json!({"action":"start"}));
        wait("working", || processing() == "working");
    };
    let finish_job = || {
        operator(port, json!({"action":"advance","ms":3_600_000}));
        wait("finished", || processing() == "finished");
        idle(&h);
    };
    // The remembered machine is connected at startup.
    let online = || {
        wait("connection", || {
            h.device_connection_snapshot().state == ConnectionState::Connected
        });
        idle(&h);
    };
    if phase != "first" {
        edit(&h, "open_project", json!({"path":project}));
    }
    match phase {
        "first" => {
            connect(&h);
            idle(&h);
            measure();
            draw(&h, &["fine_blade", "pen", "fine_blade"]);
            edit(&h, "save_file", json!({"path":project}));
            start_job();
            finish_job();
            assert_eq!(states(), ["done", "to_do", "to_do"]);
        }
        "elsewhere" => {
            assert_eq!(states(), ["done", "to_do", "to_do"]);
            online();
            let unmoved = json!({"step":2,"material_unmoved":true});
            assert_eq!(confirm(unmoved).as_deref(), Some("other_machine"));
        }
        "killed" => {
            assert_eq!(states(), ["done", "to_do", "to_do"]);
            assert_eq!(steps()["recalled"], true);
            assert_eq!(steps()["phase"], "change_tool");
            online();
            measure();
            assert_eq!(prepare(&h).err().unwrap().code, "tool_change_needed");
            let asked = confirm(json!({"step":2}));
            assert_eq!(asked.as_deref(), Some("material_not_confirmed"));
            // The usual checks still follow that word.
            let unmoved = json!({"step":2,"material_unmoved":true});
            assert_eq!(confirm(unmoved.clone()).as_deref(), Some("wrong_tool"));
            head(port, 3, 42);
            assert_eq!(confirm(unmoved), None);
            start_job();
            std::fs::write(folder.join("working"), b"").unwrap();
            // The test kills it here.
            std::thread::sleep(std::time::Duration::from_secs(60));
            unreachable!("not killed");
        }
        "unknown" => {
            assert_eq!(states(), ["done", "unknown", "to_do"]);
            assert_eq!(steps()["phase"], "stopped");
            online();
            // The machine still works on it.
            let unmoved = json!({"step":2,"material_unmoved":true});
            assert_eq!(confirm(unmoved).as_deref(), Some("job_not_confirmed"));
            operator(port, json!({"action":"advance","ms":3_600_000}));
            wait("idle report", || {
                h.action("refresh_device_runtime", json!({}), false);
                idle(&h);
                (h.device().lost_job.as_ref()).is_none_or(|job| job.settled())
            });
            // An idle machine does not say that the step was finished.
            assert_eq!(states(), ["done", "unknown", "to_do"]);
            edit(
                &h,
                "choose_process_step",
                json!({"step":2,"seen_done":true}),
            );
            assert_eq!(states(), ["done", "seen_done", "to_do"]);
            head(port, 3, 43);
            measure();
            assert_eq!(confirm(json!({"step":3,"material_unmoved":true})), None);
            start_job();
            finish_job();
            assert_eq!(steps()["phase"], "finished");
        }
        "over" => {
            assert_eq!(states(), ["to_do", "to_do", "to_do"]);
            assert_eq!(steps()["recalled"], Value::Null);
        }
        _ => unreachable!("{phase}"),
    }
}

/// The app is closed after a step, killed during the next one and started
/// again each time, while the machine stays on.
#[test]
fn finished_steps_outlive_the_app_and_a_step_it_was_killed_in_is_unknown() {
    if let Ok(phase) = std::env::var(APP) {
        return run_app(&phase);
    }
    let (_peer, port, out) = simulator("steps-restart");
    calibrate(port);
    head(port, 3, 43);
    let _bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let folder = out.join("app");
    std::fs::create_dir_all(&folder).unwrap();
    let transfers = || transfers(&out);
    assert!(app("first", &folder, port).wait().unwrap().success());
    assert_eq!(transfers(), 1);

    // The same record, as if another machine had made step 1.
    let database = rusqlite::Connection::open(folder.join("lasercraft/library.sqlite3")).unwrap();
    let write = |record: &[u8]| {
        let set = "UPDATE settings SET value=?1 WHERE key GLOB 'step_run:*'";
        assert_eq!(database.execute(set, [record]).unwrap(), 1);
    };
    let read = "SELECT value FROM settings WHERE key GLOB 'step_run:*'";
    let record: Vec<u8> = database.query_row(read, [], |row| row.get(0)).unwrap();
    let mut other: Value = serde_json::from_slice(&record[64..]).unwrap();
    other["machine"] = json!("ab".repeat(32));
    let other = other.to_string();
    write(format!("{:x}{other}", Sha256::digest(&other)).as_bytes());
    assert!(app("elsewhere", &folder, port).wait().unwrap().success());
    write(&record);
    drop(database);

    let mut killed = app("killed", &folder, port);
    wait("step 2 working", || {
        folder.join("working").exists() || killed.try_wait().unwrap().is_some()
    });
    assert_eq!(killed.try_wait().unwrap(), None, "the app ended by itself");
    killed.kill().unwrap();
    killed.wait().unwrap();
    assert_eq!(transfers(), 2);

    assert!(app("unknown", &folder, port).wait().unwrap().success());
    assert!(app("over", &folder, port).wait().unwrap().success());
    // Step 2 was never sent again, and nothing started by itself.
    assert_eq!(transfers(), 3);
}

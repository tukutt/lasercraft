//! A printed layer against a simulator reached like a real machine: the checks
//! of the module, the measured picture, the cap, the print, and the laser after
//! it.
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
    session::SessionHandle,
};
use peer::{connect, idle, operator, simulator, unverified_device, wait};
use serde_json::{Value, json};
use std::io::Read;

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
    /// The inkjet module, calibrated, 12 mm above the material.
    fn new(name: &str) -> Self {
        let (peer, port, out) = simulator(name);
        for (offset, point) in [
            ("1", json!({"X":35.5,"Y":-6.5,"Z":2.0})),
            ("2", json!({"X":36.5,"Y":-7.5,"Z":22.0})),
        ] {
            operator(
                port,
                json!({"action":"calibration_point","type":"inkPrinter","offset":offset,"point":point}),
            );
        }
        operator(port, json!({"action":"auto_probe","value":120,"error":0}));
        let bridge = unverified_device::UnverifiedDevice::start().unwrap();
        let owner = lasercraft::session::SessionOwner::new().unwrap();
        let bench = Self {
            h: owner.client(),
            port,
            out,
            _owner: owner,
            _bridge: bridge,
            _peer: peer,
        };
        bench.fit(31, 1, 0);
        connect(&bench.h);
        idle(&bench.h);
        bench
    }
    fn fit(&self, driving: u64, lock: u64, error: u64) {
        operator(
            self.port,
            json!({"action":"head","value":{"driving":driving,"drived":41,"drivingLock":lock,"drivingError":error}}),
        );
    }
    fn act(&self, action: &str, arguments: Value) -> Result<Value, (String, String)> {
        let reply = self.h.action(action, arguments, false);
        if reply.ok {
            Ok(reply.result.unwrap_or(Value::Null))
        } else {
            Err((reply.code.unwrap(), reply.error.unwrap()))
        }
    }
    fn edit(&self, action: &str, arguments: Value) -> Value {
        self.act(action, arguments)
            .unwrap_or_else(|error| panic!("{action}: {error:?}"))
    }
    /// A 20 mm square for each of `tools`, each on its own layer.
    fn draw(&self, tools: &[&str]) {
        for (index, tool) in tools.iter().enumerate() {
            let layer = index + 1;
            let x = 60.0 + 40.0 * index as f64;
            let shape = json!({"x":x,"y":100.0,"width":20.0,"height":20.0});
            let id = self.edit("add_rectangle", shape)["id"].clone();
            let targets = json!([{"kind":"shape","id":id}]);
            self.edit(
                "set_targets_layer",
                json!({"targets":targets,"layer":layer}),
            );
            self.edit("set_tool", json!({"tool":tool,"layer":layer}));
        }
    }
    fn distance(&self) -> Value {
        self.edit("preparation_distance_status", json!({}))["preparation"].clone()
    }
    /// Measure and wait for the end, which is not always a success.
    fn measure(&self) -> Value {
        let revision = self.distance()["revision"].clone();
        let epoch = self.h.device_connection_snapshot().epoch;
        self.edit(
            "automatic_distance_begin",
            json!({"expected_preparation_revision":revision,"expected_connection_epoch":epoch}),
        );
        wait("measured", || {
            matches!(
                self.distance()["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            )
        });
        idle(&self.h);
        self.distance()
    }
    fn prepare(&self) -> Result<String, ActionError> {
        let meta = self.h.metadata();
        let selected =
            self.h
                .set_ordinary_process_context(
                    &meta.document_id,
                    meta.revision,
                    OrdinaryProcessSelection {
                        routing_start: None,
                        accessory_policy: ProcessAccessoryPolicy::Explicit(
                            PlanarAccessories::neutral(),
                        ),
                        material: ProcessMaterialSelection::UnknownWithoutDetail {},
                        placement: ProcessPlacementSelection::DocumentCoordinates {},
                    },
                    self.h.ordinary_process_context_status().selection_revision,
                )
                .unwrap();
        self.h
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                self.distance()["revision"].as_u64().unwrap(),
            )
            .map(|prepared| prepared.candidate.candidate_id)
    }
    fn send(&self, id: &str) -> Result<(), ActionError> {
        let meta = self.h.metadata();
        let epoch = self.h.device_connection_snapshot().epoch;
        self.h
            .begin_ordinary_process(id, &meta.document_id, meta.revision, epoch)
            .map(|_| ())
    }
    fn prepare_and_send(&self) {
        let ready = self.prepare().unwrap();
        self.edit("confirm_cap_off", json!({}));
        self.send(&ready).unwrap();
        wait("sent", || self.processing() == "prepared");
    }
    fn processing(&self) -> Value {
        self.edit("processing_status", json!({}))["state"].clone()
    }
    fn start_and_finish(&self) {
        operator(self.port, json!({"action":"start"}));
        wait("working", || self.processing() == "working");
        operator(self.port, json!({"action":"advance","ms":3_600_000}));
        wait("finished", || self.processing() == "finished");
        idle(&self.h);
    }
    fn cap(&self) -> Value {
        self.edit("ink_cap_status", json!({}))["cap"].clone()
    }
    /// One file of the last task the machine received.
    fn sent(&self, name: &str) -> Vec<u8> {
        let raw = std::fs::read(self.out.join("last-transfer.bin")).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
        let mut bytes = Vec::new();
        (archive.by_name(name).unwrap())
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    }
    fn sent_tool(&self) -> String {
        let description: Value = serde_json::from_slice(&self.sent("describe.json")).unwrap();
        let tasks = description["task_list"].as_array().unwrap();
        assert_eq!(tasks.len(), 1);
        let task = &description[tasks[0].as_str().unwrap()];
        task["tool_type"].as_str().unwrap().to_owned()
    }
    /// The simulator's own state.
    fn machine(&self) -> Value {
        use std::io::{BufRead, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", self.port as u16)).unwrap();
        writeln!(stream, "{}", json!({"action":"advance","ms":0})).unwrap();
        let mut line = String::new();
        (std::io::BufReader::new(stream).read_line(&mut line)).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["state"].clone()
    }
    fn trace(&self) -> String {
        std::fs::read_to_string(self.out.join("trace.jsonl")).unwrap()
    }
    fn transfers(&self) -> usize {
        self.trace().matches("/v1/filetransfer/finish").count()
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
fn a_picture_is_measured_printed_and_then_cut_out_by_the_laser() {
    let bench = Bench::new("inkjet-journey");
    bench.draw(&["inkjet", "laser"]);
    assert_eq!(
        bench.edit("process_steps", json!({}))["steps"]["changes"],
        1
    );

    // Over the middle of the picture, not where the head stands, and without
    // the laser's correction.
    let measured = bench.measure();
    assert_eq!(measured["value_mm"], 12.0, "{measured}");
    let stands = &bench.machine()["position_mm"];
    assert_eq!(*stands, json!({"X":53.5,"Y":110.0}));

    let ready = bench.prepare().unwrap();
    // Nothing leaves before the cap is off.
    let refused = bench.send(&ready).unwrap_err();
    assert_eq!(refused.code, "ink_cap");
    assert!(refused.message.contains("magnetic cap"));
    assert_eq!(bench.transfers(), 0);
    bench.edit("confirm_cap_off", json!({}));
    bench.send(&ready).unwrap();
    wait("sent", || bench.processing() == "prepared");
    assert_eq!(bench.cap(), "in_use");

    assert_eq!(bench.sent_tool(), "Printer");
    let print = print_program(&bench.sent("ink_print.zip"));
    // 0.1 mm per mm between the two calibration points, at 12 mm.
    assert!(
        print.contains(r#"{"offset":{"x":36,"y":-7},"useOffset":true}"#),
        "{print}"
    );

    bench.start_and_finish();
    assert_eq!(bench.cap(), "put_back");
    let told = bench.edit("ink_cap_status", json!({}))["message"].clone();
    assert!(told.as_str().unwrap().contains("Ink dries"), "{told}");
    bench.edit("confirm_cap_back", json!({}));
    assert_eq!(bench.cap(), Value::Null);

    // The laser goes in the place of the module and is measured by itself.
    let confirm = || bench.act("confirm_process_step", json!({"step":2}));
    assert_eq!(confirm().unwrap_err().0, "wrong_tool");
    idle(&bench.h);
    bench.fit(3, 1, 0);
    assert_eq!(confirm().unwrap_err().0, "reconnect_needed");
    bench.reconnect();
    confirm().unwrap();
    idle(&bench.h);
    assert_eq!(bench.distance()["value_mm"], Value::Null);
    let revision = bench.distance()["revision"].clone();
    bench.edit(
        "set_preparation_distance",
        json!({"value_mm":5.0,"expected_preparation_revision":revision}),
    );
    let ready = bench.prepare().unwrap();
    bench.send(&ready).unwrap();
    wait("sent", || bench.processing() == "prepared");
    bench.start_and_finish();
    assert_eq!(bench.sent_tool(), "Laser");
    let phase = &bench.edit("process_steps", json!({}))["steps"]["phase"];
    assert_eq!(phase, "finished");
    assert_eq!(bench.cap(), Value::Null);
}

/// The program inside a print archive.
fn print_program(archive: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let mut text = String::new();
    (archive.by_name("print_gcode.txt").unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

#[test]
fn each_thing_wrong_with_the_module_has_its_own_message() {
    let bench = Bench::new("inkjet-refusals");
    bench.draw(&["inkjet"]);
    let failed = |code: &str| {
        let after = bench.measure();
        assert_eq!(after["attempt"]["error"], code, "{after}");
        assert_eq!(after["value_mm"], Value::Null);
    };
    bench.fit(31, 0, 0);
    failed("inkjet_not_locked");
    bench.fit(31, 1, 5);
    failed("inkjet_fault");
    bench.fit(31, 1, 0);
    operator(
        bench.port,
        json!({"action":"inkjet_cable","connected":false}),
    );
    failed("inkjet_cable");
    operator(
        bench.port,
        json!({"action":"inkjet_cable","connected":true}),
    );
    bench.fit(3, 1, 0);
    failed("inkjet_not_fitted");
    bench.fit(31, 1, 0);
    assert_eq!(bench.measure()["value_mm"], 12.0);

    // The same again right before the job goes to the machine.
    let texts: Vec<_> = [
        ("inkjet_not_locked", (31, 0, 0), true),
        ("inkjet_fault", (31, 1, 5), true),
        ("inkjet_cable", (31, 1, 0), false),
        ("inkjet_not_fitted", (3, 1, 0), true),
    ]
    .into_iter()
    .map(|(code, (driving, lock, error), cable)| {
        let ready = bench.prepare().unwrap();
        bench.edit("confirm_cap_off", json!({}));
        bench.fit(driving, lock, error);
        operator(
            bench.port,
            json!({"action":"inkjet_cable","connected":cable}),
        );
        bench.send(&ready).unwrap();
        wait("refused", || {
            let upload = bench.edit("upload_status", json!({}));
            upload.to_string().contains(code)
        });
        assert_eq!(bench.transfers(), 0, "{code}");
        // The head was opened for nothing: say so.
        assert_eq!(bench.cap(), "may_be_open");
        bench.edit("confirm_cap_back", json!({}));
        bench.fit(31, 1, 0);
        operator(
            bench.port,
            json!({"action":"inkjet_cable","connected":true}),
        );
        idle(&bench.h);
        lasercraft::session::module_refusal(code).unwrap()
    })
    .collect();
    let mut different = texts.clone();
    different.sort_unstable();
    different.dedup();
    assert_eq!(different.len(), texts.len());
}

#[test]
fn a_cancelled_print_says_that_the_head_may_be_open() {
    let bench = Bench::new("inkjet-cancelled");
    bench.draw(&["inkjet"]);
    bench.measure();
    bench.prepare_and_send();
    operator(bench.port, json!({"action":"start"}));
    wait("working", || bench.processing() == "working");
    operator(bench.port, json!({"action":"stop"}));
    wait("stopped", || bench.processing() == "stopped");
    assert_eq!(bench.cap(), "may_be_open");
    let told = bench.edit("ink_cap_status", json!({}))["message"].clone();
    assert!(told.as_str().unwrap().contains("may not have its cap"));
}

#[test]
fn a_lost_connection_says_that_the_head_may_be_open() {
    let bench = Bench::new("inkjet-lost");
    bench.draw(&["inkjet"]);
    bench.measure();
    bench.prepare_and_send();
    assert!(bench.h.action("disconnect_device", json!({}), false).ok);
    wait("lost", || bench.cap() == "may_be_open");
}

#[test]
fn the_riser_moves_the_test_papers_and_must_not_change_after_preparing() {
    let bench = Bench::new("inkjet-riser");
    bench.draw(&["inkjet"]);
    bench.measure();
    let ready = bench.prepare().unwrap();
    bench.edit("confirm_cap_off", json!({}));
    let support = |plate: bool| {
        operator(
            bench.port,
            json!({"action":"process_accessories","gap_closed":true,"drawer_closed":plate,"heighten_present":!plate,"heighten_door_closed":!plate,"smoking_fan_present":true}),
        );
    };
    support(false);
    bench.send(&ready).unwrap();
    wait("refused", || {
        let upload = bench.edit("upload_status", json!({}));
        upload.to_string().contains("print_support_changed")
    });
    idle(&bench.h);
    bench.edit("confirm_cap_back", json!({}));
    bench.prepare_and_send();
    let program = print_program(&bench.sent("ink_print.zip"));
    assert!(program.contains("G0X318.000Y236.000F14400"), "{program}");
}

impl Bench {
    /// Home or a jog step, with `more` arguments; its error, `null` at its end.
    fn motion(&self, action: &str, more: Value) -> Result<Value, (String, String)> {
        let mut arguments = more;
        arguments["expected_preparation_revision"] = self.distance()["revision"].clone();
        arguments["expected_connection_epoch"] = json!(self.h.device_connection_snapshot().epoch);
        self.act(action, arguments)?;
        wait(action, || {
            // The simulator homes on its own clock.
            operator(self.port, json!({"action":"advance","ms":500}));
            matches!(
                self.distance()["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            )
        });
        idle(&self.h);
        Ok(self.distance()["attempt"]["error"].clone())
    }
    fn home(&self) -> Value {
        self.motion("home_device", json!({"bed_is_clear":true}))
            .unwrap()
    }
    fn homing_interrupted(&self) -> Value {
        self.machine()["startup_homing"]["interrupted"].clone()
    }
}

#[test]
fn home_needs_a_persons_word_and_a_sound_module_and_moves_stay_refused() {
    let bench = Bench::new("inkjet-moves");
    for unconfirmed in [json!({}), json!({"bed_is_clear":false})] {
        let (code, text) = bench.motion("home_device", unconfirmed).unwrap_err();
        assert_eq!(code, "bed_not_confirmed");
        assert!(
            text.contains("clear the bed") && text.contains("cap"),
            "{text}"
        );
    }
    for (lock, error, code) in [(0, 0, "inkjet_not_locked"), (1, 5, "inkjet_fault")] {
        bench.fit(31, lock, error);
        assert_eq!(bench.home(), code);
    }
    // Taken out, or changed for one nobody knows, since the connection.
    for (driving, code) in [(0, "no_module"), (99, "unknown_module")] {
        bench.fit(driving, 1, 0);
        assert_eq!(bench.home(), code);
    }
    bench.fit(31, 1, 0);
    let support = |lid: bool, plate: bool| {
        operator(
            bench.port,
            json!({"action":"process_accessories","gap_closed":lid,"drawer_closed":plate,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}),
        );
    };
    support(false, true);
    assert_eq!(bench.home(), "gap_unavailable");
    support(true, false);
    assert_eq!(bench.home(), "support_unavailable");
    support(true, true);
    let step = json!({"dx_mm":1.0,"dy_mm":0.0});
    let jogged = bench.motion("jog_device", step).unwrap();
    assert_eq!(jogged, "head_incompatible");
    let stands = || bench.machine()["position_mm"].clone();
    assert_eq!(stands(), json!({"X":10.0,"Y":20.0}));

    assert_eq!(bench.home(), Value::Null);
    assert_eq!(stands(), json!({"X":0.0,"Y":0.0}));
    // The cap was taken off for it.
    assert_eq!(bench.cap(), "put_back");
}

#[test]
fn a_module_put_in_since_the_connection_does_not_home_without_a_word() {
    let bench = Bench::new("inkjet-swapped");
    bench.fit(29, 1, 0);
    bench.reconnect();
    bench.fit(31, 1, 0);
    let refused = bench.motion("home_device", json!({})).unwrap();
    assert_eq!(refused, "inkjet_since_connection");
    assert_eq!(bench.machine()["position_mm"], json!({"X":10.0,"Y":20.0}));
}

#[test]
fn after_an_interrupted_homing_home_opens_the_way_and_starts_nothing() {
    let bench = Bench::new("inkjet-interrupted");
    bench.draw(&["inkjet"]);
    let interrupt = || {
        operator(
            bench.port,
            json!({"action":"startup_homing","interrupted":true,"active":false}),
        );
    };
    interrupt();
    assert_eq!(bench.ink_test(), "inkjet_needs_home");
    assert_eq!(bench.measure()["attempt"]["error"], "inkjet_needs_home");
    // Neither of them homed by itself.
    assert_eq!(bench.homing_interrupted(), true);
    assert_eq!(bench.machine()["position_mm"], json!({"X":10.0,"Y":20.0}));

    assert_eq!(bench.home(), Value::Null);
    assert_eq!(bench.homing_interrupted(), false);
    assert_eq!(bench.machine()["ink_tests"], 0);
    assert_eq!(bench.distance()["value_mm"], Value::Null);
    assert_eq!(bench.ink_test(), Value::Null);
    assert_eq!(bench.measure()["value_mm"], 12.0);

    // The same for a print that was ready.
    let ready = bench.prepare().unwrap();
    bench.edit("confirm_cap_off", json!({}));
    interrupt();
    bench.send(&ready).unwrap();
    wait("refused", || {
        let upload = bench.edit("upload_status", json!({}));
        upload.to_string().contains("homing_interrupted")
    });
    idle(&bench.h);
    assert_eq!(bench.home(), Value::Null);
    assert_eq!(bench.transfers(), 0);
    assert_eq!(bench.measure()["value_mm"], 12.0);
    bench.prepare_and_send();
}

impl Bench {
    fn begin_ink_test(&self, cap_is_off: bool) -> Result<Value, (String, String)> {
        let revision = self.distance()["revision"].clone();
        let epoch = self.h.device_connection_snapshot().epoch;
        self.act(
            "ink_test",
            json!({"expected_preparation_revision":revision,"expected_connection_epoch":epoch,"cap_is_off":cap_is_off}),
        )
    }
    /// The error of the test, `null` when it went to its end.
    fn ink_test(&self) -> Value {
        self.begin_ink_test(true).unwrap();
        self.ink_test_ends()
    }
    fn ink_test_ends(&self) -> Value {
        wait("tested", || {
            matches!(
                self.distance()["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            )
        });
        idle(&self.h);
        self.distance()["attempt"]["error"].clone()
    }
}

#[test]
fn an_ink_test_sprays_on_the_papers_of_the_support_that_is_in() {
    let bench = Bench::new("ink-test");
    let (code, text) = bench.begin_ink_test(false).unwrap_err();
    assert_eq!(code, "ink_cap", "{text}");
    assert_eq!(bench.machine()["ink_tests"], 0);

    // The simulator refuses steps out of order and the papers of the other
    // support, and a test that is not left stays there.
    assert_eq!(bench.ink_test(), Value::Null);
    let after = bench.machine();
    assert_eq!(after["ink_tests"], 1);
    assert_eq!(after["ink_test"], Value::Null);
    assert_eq!(after["position_mm"], json!({"X":318,"Y":168}));
    // The cap is off until a person says otherwise, and nothing was measured.
    assert_eq!(bench.edit("ink_cap_status", json!({}))["cap"], "put_back");
    assert_eq!(bench.distance()["value_mm"], Value::Null);
    bench.edit("confirm_cap_back", json!({}));

    operator(
        bench.port,
        json!({"action":"process_accessories","gap_closed":true,"drawer_closed":false,"heighten_present":true,"heighten_door_closed":true,"smoking_fan_present":true}),
    );
    assert_eq!(bench.ink_test(), Value::Null);
    let after = bench.machine();
    assert_eq!(after["ink_tests"], 2);
    assert_eq!(after["position_mm"], json!({"X":318,"Y":186}));
}

#[test]
fn an_ink_test_is_refused_with_its_own_reason_before_anything_moves() {
    let bench = Bench::new("ink-test-refused");
    for (driving, lock, error, cable, code) in [
        (31, 0, 0, true, "inkjet_not_locked"),
        (31, 1, 3, true, "inkjet_fault"),
        (31, 1, 0, false, "inkjet_cable"),
    ] {
        bench.fit(driving, lock, error);
        operator(
            bench.port,
            json!({"action":"inkjet_cable","connected":cable}),
        );
        let refused = bench.ink_test();
        assert!(
            refused.as_str().is_some_and(|text| text.starts_with(code)),
            "{code}: {refused}"
        );
    }
    let state = bench.machine();
    assert_eq!(state["position_mm"], json!({"X":10.0,"Y":20.0}));
    assert_eq!(state["ink_tests"], 0);
}

#[test]
fn a_stopped_ink_test_raises_the_head_and_leaves_the_test() {
    let bench = Bench::new("ink-test-stopped");
    bench.begin_ink_test(true).unwrap();
    wait("down", || bench.machine()["ink_test"]["stage"] == "down");
    bench.edit(
        "add_rectangle",
        json!({"x":10.,"y":10.,"width":5.,"height":5.}),
    );
    assert_eq!(bench.ink_test_ends(), "ink_test_stopped");
    let after = bench.machine();
    assert_eq!(after["ink_test"], Value::Null);
    assert_eq!(after["position_mm"], json!({"X":318,"Y":168}));
    // The connection is still good, and the test can be done again.
    assert_eq!(bench.ink_test(), Value::Null);
}

/// A picture takes many seconds to send, while the machine keeps reporting
/// its state.
#[test]
fn a_large_print_is_sent_whole_while_the_machine_reports_its_state() {
    let bench = Bench::new("ink-large");
    let shape = json!({"x":50.0,"y":50.0,"width":130.0,"height":130.0});
    bench.edit("add_rectangle", shape);
    bench.edit("set_tool", json!({"tool":"inkjet"}));
    bench.measure();
    let ready = bench.prepare().unwrap();
    bench.edit("confirm_cap_off", json!({}));
    let start = std::time::Instant::now();
    bench.send(&ready).unwrap();
    let upload = loop {
        let upload = bench.edit("upload_status", json!({}));
        if !upload["outcome"].is_null() {
            break upload;
        }
        assert!(start.elapsed().as_secs() < 90, "{}", upload["sent_bytes"]);
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let told = ["error", "phase", "sent_bytes", "covered_bytes"].map(|key| &upload[key]);
    assert_eq!(
        upload["outcome"],
        "configured",
        "{told:?} {:?}",
        start.elapsed()
    );
    // Longer than the few seconds that 32 reports take.
    assert!(upload["sent_bytes"].as_u64().unwrap() > 16 * 1024 * 1024);
}

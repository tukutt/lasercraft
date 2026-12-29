//! A machine with nothing on the head, or with a module this app does not
//! know, connects and is named; every job, frame, mark, test, Distance, Home
//! and move is refused, and a module that comes off or is fitted while
//! connected is noticed. The simulator is reached like a real machine.
#[path = "support/peer.rs"]
mod peer;
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    automation::ActionError,
    device::{ConnectionState, IdentityCause},
    frame_position::FramePositionState,
    identity::HeadModule,
    job::PlanarAccessories,
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::{SessionHandle, SessionOwner},
    upload::FrameOutcome,
};
use peer::{Peer, connect, idle, operator, simulator, unverified_device, wait};
use serde_json::{Value, json};
use std::path::PathBuf;

struct Bench {
    h: SessionHandle,
    port: u64,
    out: PathBuf,
    _owner: SessionOwner,
    _bridge: unverified_device::UnverifiedDevice,
    _peer: Peer,
}
impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.out);
    }
}

impl Bench {
    /// Connected with `code` on the head, a square drawn and Distance set.
    fn new(name: &str, code: u64) -> Self {
        let (peer, port, out) = simulator(name);
        let bridge = unverified_device::UnverifiedDevice::start().unwrap();
        let owner = SessionOwner::new().unwrap();
        let bench = Self {
            h: owner.client(),
            port,
            out,
            _owner: owner,
            _bridge: bridge,
            _peer: peer,
        };
        bench.fit(code);
        connect(&bench.h);
        idle(&bench.h);
        let shape = json!({"x":100.0,"y":100.0,"width":20.0,"height":20.0});
        bench.act("add_rectangle", shape).unwrap();
        bench.set_distance();
        bench
    }
    /// What a real machine reports: no lock without a module.
    fn fit(&self, code: u64) {
        let lock = u64::from(code != 0);
        operator(
            self.port,
            json!({"action":"head","value":{"driving":code,"drived":41,"drivingLock":lock,"drivingError":0}}),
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
    fn epoch(&self) -> u64 {
        self.h.device_connection_snapshot().epoch
    }
    fn state(&self) -> ConnectionState {
        self.h.device_connection_snapshot().state
    }
    fn distance(&self) -> Value {
        self.act("preparation_distance_status", json!({})).unwrap()["preparation"].clone()
    }
    fn set_distance(&self) {
        let revision = self.distance()["revision"].clone();
        self.act(
            "set_preparation_distance",
            json!({"value_mm":12.0,"expected_preparation_revision":revision}),
        )
        .unwrap();
    }
    /// Home, one jog step or Distance: refused at once, or its end.
    fn motion(&self, action: &str) -> Result<Value, (String, String)> {
        let mut arguments = json!({"expected_connection_epoch":self.epoch(),
            "expected_preparation_revision":self.distance()["revision"]});
        if action == "jog_device" {
            arguments["dx_mm"] = json!(1.0);
            arguments["dy_mm"] = json!(0.0);
        } else if action == "ink_test" {
            arguments["cap_is_off"] = json!(true);
        }
        self.act(action, arguments)?;
        wait(action, || {
            matches!(
                self.distance()["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            )
        });
        idle(&self.h);
        Ok(self.distance()["attempt"].clone())
    }
    fn mark(&self) -> Result<Value, (String, String)> {
        let arguments = json!({"shape":"rectangle","expected_connection_epoch":self.epoch()});
        self.act("mark_area_open", arguments)
    }
    fn prepare(&self) -> Result<String, ActionError> {
        let meta = self.h.metadata();
        let selection = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: ProcessAccessoryPolicy::Explicit(PlanarAccessories::neutral()),
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            placement: ProcessPlacementSelection::DocumentCoordinates {},
        };
        let known = self.h.ordinary_process_context_status().selection_revision;
        let selected = self
            .h
            .set_ordinary_process_context(&meta.document_id, meta.revision, selection, known)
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
    /// Sends a prepared job; how it ended.
    fn send(&self, id: &str) -> Result<String, ActionError> {
        let meta = self.h.metadata();
        (self.h).begin_ordinary_process(id, &meta.document_id, meta.revision, self.epoch())?;
        wait("upload end", || {
            self.h
                .upload_status()
                .is_some_and(|status| status.outcome.is_some())
        });
        Ok(self.h.upload_status().unwrap().error.unwrap_or_default())
    }
    /// Reads the position and prepares a frame of the sheet.
    fn frame(&self) -> Result<String, ActionError> {
        let meta = self.h.metadata();
        self.h.refresh_frame_position(self.epoch()).unwrap();
        wait("position", || {
            self.h.frame_position_status().state == FramePositionState::Available
        });
        idle(&self.h);
        let observation = self.h.frame_position_status().observation.unwrap();
        self.h
            .prepare_observed_whole_design_frame_candidate(
                &meta.document_id,
                meta.revision,
                80,
                &observation.observation_id,
                self.epoch(),
            )
            .map(|candidate| candidate.candidate_id)
    }
    fn begin_frame(&self, id: &str) {
        let meta = self.h.metadata();
        self.h
            .begin_ordinary_frame(id, &meta.document_id, meta.revision, self.epoch())
            .unwrap();
        wait("frame end", || {
            self.h.frame_status().is_some_and(|status| {
                status.error.is_some() || status.progress.is_some_and(|p| p.outcome.is_some())
            })
        });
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
    /// The requests the machine received, without its own reports.
    fn asked_since(&self, start: usize) -> Vec<String> {
        self.trace()[start..]
            .lines()
            .filter(|line| !line.contains("studio_event_sent"))
            .map(str::to_owned)
            .collect()
    }
    fn reconnect(&self) {
        if self.state() == ConnectionState::Connected {
            assert!(self.h.action("disconnect_device", json!({}), false).ok);
        }
        wait("disconnect", || {
            matches!(
                self.state(),
                ConnectionState::Disconnected | ConnectionState::Failed
            )
        });
        connect(&self.h);
        idle(&self.h);
    }
}

const MOTIONS: [&str; 3] = ["home_device", "jog_device", "automatic_distance_begin"];

#[test]
fn an_empty_or_unknown_head_connects_and_refuses_everything_unsent() {
    for (code, module, refusal, words) in [
        (0, HeadModule::NoModule, "no_module", "No module detected"),
        (99, HeadModule::Unknown(99), "unknown_module", "(code 99)"),
    ] {
        let bench = Bench::new("no-module", code);
        let connection = bench.h.device_connection_snapshot();
        assert_eq!(connection.module, Some(module));
        assert_eq!(connection.last_error, None);
        let position = bench.machine()["position_mm"].clone();
        assert!(!position.is_null());
        let sent = bench.trace().len();
        assert!(sent > 0);
        let named = |(found, text): (String, String)| {
            assert_eq!(found, refusal, "{text}");
            assert!(text.contains(words), "{text}");
        };
        let refused = |error: ActionError| named((error.code.to_owned(), error.message));
        for action in MOTIONS {
            named(bench.motion(action).unwrap_err());
        }
        named(bench.mark().unwrap_err());
        // Whatever the design is made with, the head is what is wrong.
        for tool in ["laser", "cutting_blade", "rotary_blade", "inkjet", "pen"] {
            bench.act("set_tool", json!({"tool":tool})).unwrap();
            refused(bench.prepare().unwrap_err());
        }
        // The ink test and an inkjet Distance go the same way.
        bench.act("set_tool", json!({"tool":"inkjet"})).unwrap();
        named(bench.motion("automatic_distance_begin").unwrap_err());
        named(bench.motion("ink_test").unwrap_err());
        bench.act("set_tool", json!({"tool":"laser"})).unwrap();
        // Nothing was asked of the machine for any of these.
        assert_eq!(bench.asked_since(sent), Vec::<String>::new());

        // A frame first reads where the head is, and then goes no further.
        refused(bench.frame().unwrap_err());
        // The connection is healthy: reads go on, and nothing moved.
        bench.h.refresh_runtime_connected(bench.epoch()).unwrap();
        idle(&bench.h);
        assert_eq!(bench.state(), ConnectionState::Connected);
        assert_eq!(bench.machine()["position_mm"], position);
        assert!(!bench.trace()[sent..].contains("/v1/filetransfer/"));

        // A laser fitted meanwhile still needs a new connection, as the
        // refusal says; with it, work goes on.
        bench.fit(15);
        let (found, text) = bench.motion("home_device").unwrap_err();
        assert_eq!(found, refusal);
        assert!(text.contains("connect again"), "{text}");
        bench.reconnect();
        assert_eq!(
            bench.h.device_connection_snapshot().module,
            Some(HeadModule::Laser10W)
        );
        assert_eq!(bench.motion("home_device").unwrap()["phase"], "complete");
        bench.set_distance();
        bench.prepare().unwrap();
    }
}

/// The machine keeps giving 20 W with the unknown code, so the connection
/// holds and the head read before each action is what refuses it.
#[test]
fn an_unknown_module_fitted_while_connected_is_refused_by_each_head_read() {
    let bench = Bench::new("unknown-swap", 3);
    let job = bench.prepare().unwrap();
    bench.fit(99);
    let position = bench.machine()["position_mm"].clone();
    let sent = bench.trace().len();
    assert_eq!(
        bench.send(&job).unwrap(),
        r#"PreflightRefused("unknown_module")"#
    );
    idle(&bench.h);
    for action in MOTIONS {
        let ended = bench.motion(action).unwrap();
        assert_eq!(ended["phase"], "failed", "{action}: {ended}");
        assert_eq!(ended["error"], "unknown_module", "{action}");
    }
    let frame = bench.frame().unwrap();
    bench.begin_frame(&frame);
    let outcome = bench.h.frame_status().unwrap().progress.unwrap().outcome;
    assert_eq!(outcome, Some(FrameOutcome::UnknownModule));
    idle(&bench.h);
    bench.mark().unwrap();
    let wire = || bench.act("mark_area_status", json!({})).unwrap()["wire"].clone();
    wait("refused marking", || wire()["phase"] == "failed");
    assert_eq!(wire()["error"], "UnknownModule");
    idle(&bench.h);
    assert_eq!(bench.state(), ConnectionState::Connected);
    assert_eq!(bench.machine()["position_mm"], position);
    let after = &bench.trace()[sent..];
    assert!(!after.contains("/v1/filetransfer/") && !after.contains("calibrate_area"));

    // The same laser back in its place needs nothing more.
    bench.fit(3);
    assert_eq!(bench.motion("home_device").unwrap()["phase"], "complete");
}

/// A module taken off while connected: Home, jog, Distance and marking read
/// the head; a job, a frame and the plain status read see the power change.
#[test]
fn a_module_taken_off_while_connected_stops_everything_and_is_named() {
    let bench = Bench::new("module-off", 3);
    bench.fit(0);
    let position = bench.machine()["position_mm"].clone();
    let sent = bench.trace().len();
    for action in MOTIONS {
        let ended = bench.motion(action).unwrap();
        assert_eq!(ended["error"], "no_module", "{action}: {ended}");
    }
    bench.mark().unwrap();
    let wire = || bench.act("mark_area_status", json!({})).unwrap()["wire"].clone();
    wait("refused marking", || wire()["phase"] == "failed");
    assert_eq!(wire()["error"], "NoModule");
    idle(&bench.h);

    let end = |what: &str| {
        wait(what, || bench.state() != ConnectionState::Connected);
        assert_eq!(bench.machine()["position_mm"], position, "{what}");
        assert!(!bench.trace()[sent..].contains("/v1/filetransfer/"));
        bench.fit(3);
        bench.reconnect();
    };
    bench.h.refresh_runtime_connected(bench.epoch()).unwrap();
    wait("status read", || bench.state() == ConnectionState::Failed);
    let error = bench.h.device_connection_snapshot().last_error.unwrap();
    assert_eq!(error.kind, "module_changed");
    // The head was read once more to say what is on it.
    let refusal = error.identity.unwrap();
    assert_eq!(refusal.cause, IdentityCause::NoModule);
    assert_eq!(refusal.head_code, Some(0));
    assert_eq!(refusal.laser_power_w, Some(0.0));
    end("status read");

    let job = bench.prepare().unwrap();
    bench.fit(0);
    assert_eq!(
        bench.send(&job).unwrap(),
        r#"PreflightRefused("module_changed")"#
    );
    assert!(bench.h.device().lost_job.is_none());
    end("job");

    let frame = bench.frame().unwrap();
    bench.fit(0);
    bench.begin_frame(&frame);
    let outcome = bench.h.frame_status().unwrap().progress.unwrap().outcome;
    assert_eq!(outcome, Some(FrameOutcome::ModuleChanged));
    end("frame");
    assert_eq!(bench.motion("home_device").unwrap()["phase"], "complete");
}

/// A laser module the head read knows, while the identity gives no power or
/// one no module has: which laser it is can't be trusted, so the connection is
/// refused with both values, and nothing can start.
#[test]
fn a_laser_without_a_usable_power_is_refused_and_named() {
    let bench = Bench::new("laser-no-power", 15);
    let job = bench.prepare().unwrap();
    for (power, cause) in [
        (0, IdentityCause::LaserPowerMissing),
        (5, IdentityCause::LaserPowerUnsupported),
    ] {
        assert!(bench.h.action("disconnect_device", json!({}), false).ok || power != 0);
        wait("disconnect", || bench.state() != ConnectionState::Connected);
        wait("free", || {
            bench
                .h
                .device_connection_snapshot()
                .pending_operation
                .is_none()
                && bench.state() != ConnectionState::Disconnecting
        });
        operator(bench.port, json!({"action":"laser_power","value":power}));
        wait("reconnection", || {
            bench.h.action("connect_device", json!({}), false).ok
        });
        wait("refusal", || bench.state() == ConnectionState::Failed);
        let connection = bench.h.device_connection_snapshot();
        assert_eq!(connection.module, None);
        let error = connection.last_error.unwrap();
        assert_eq!(error.kind, "identity_mismatch");
        let refusal = error.identity.unwrap();
        assert_eq!(refusal.cause, cause);
        assert_eq!(refusal.head_code, Some(15));
        assert_eq!(refusal.laser_power_w, Some(power as f64));

        let sent = bench.trace().len();
        for action in MOTIONS {
            bench.motion(action).unwrap_err();
        }
        bench.mark().unwrap_err();
        bench.send(&job).unwrap_err();
        assert_eq!(bench.asked_since(sent), Vec::<String>::new());
    }
    operator(bench.port, json!({"action":"laser_power","value":null}));
    bench.reconnect();
    assert_eq!(bench.motion("home_device").unwrap()["phase"], "complete");
}

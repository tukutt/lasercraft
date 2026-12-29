//! An enrolled M1 Ultra with the 10 W module connects, reads, jogs, homes and
//! measures Distance and changes settings; swapping modules needs no new
//! enrollment, and with the multi-function carriage only Home and movement
//! remain. Marking, frames and jobs are in `device_enrollment.rs`.
#[path = "../verification/src/support/unverified_device.rs"]
mod unverified_device;
use lasercraft::{
    device::ConnectionState, device_discovery::DiscoveryPhase, device_settings::DeviceSettingEdit,
    identity::HeadModule, material_context::LaserModule, session::SessionHandle,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

struct Peer(std::process::Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

fn operator(port: u64, value: Value) {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port as u16)).unwrap();
    writeln!(stream, "{value}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
}

/// Search, select and, on first use, trust the device behind the bridge.
fn connect(h: &SessionHandle) {
    let epoch = h.device_connection_snapshot().epoch;
    let search = json!({"address":"127.0.0.2","expected_connection_epoch":epoch});
    assert!(h.action("discover_devices", search, false).ok);
    wait("discovery", || {
        h.device_discovery_snapshot().phase == DiscoveryPhase::Complete
    });
    let found = h.device_discovery_snapshot();
    let guards =
        json!({"expected_discovery_generation":found.generation,"expected_connection_epoch":epoch});
    let mut select = guards.clone();
    select["candidate_id"] = json!(found.candidates[0].id);
    let reply = h.action("select_discovered_device", select, false);
    assert!(reply.ok, "{reply:?}");
    if let Some(review) = reply.result.unwrap().get("connection_review") {
        let mut trust = guards;
        trust["review_id"] = review["review_id"].clone();
        let reply = h.action("trust_discovered_device", trust, false);
        assert!(reply.ok, "{reply:?}");
    }
    wait("connection", || {
        h.device_connection_snapshot().state == ConnectionState::Connected
    });
}

fn idle(h: &SessionHandle) {
    wait("idle connection", || {
        h.device_connection_snapshot().pending_operation.is_none()
    });
}

fn power(h: &SessionHandle) -> Option<f64> {
    h.device_identity_snapshot()
        .last_success
        .unwrap()
        .identity
        .laser_power
}

#[test]
fn ten_watt_module_moves_measures_and_swaps() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = root.join(format!("target/ten-watt-module-{}", rand::random::<u32>()));
    let binary = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("lasercraft-simulator"))
        .find(|candidate| candidate.is_file())
        .expect("lasercraft-simulator is built next to the tests");
    let mut peer = Peer(
        Command::new(binary)
            .args(["--cli", "--loopback", "--no-discovery", "--lifetime", "120"])
            .arg("--output-dir")
            .arg(&out)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait("simulator", || {
        out.join("ready.json").exists() || peer.0.try_wait().unwrap().is_some()
    });
    let ready: Value =
        serde_json::from_slice(&std::fs::read(out.join("ready.json")).unwrap()).unwrap();
    let port = ready["operator_port"].as_u64().unwrap();
    let head = |driving: u64| {
        operator(
            port,
            json!({"action":"head","value":{"driving":driving,"drived":41,"drivingLock":1,"drivingError":0}}),
        );
    };
    head(15);
    let bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    connect(&h);
    assert_eq!(power(&h), Some(10.0));
    let epoch = h.device_connection_snapshot().epoch;

    // A material takes the connected module's recipe, whatever the request says.
    let load = json!({"path":root.join("crates/model/assets/materials/starter-m1-ultra-20w.json")});
    assert!(h.action("load_material_catalogue", load, false).ok);
    let page = h.action(
        "material_recipes",
        json!({"material_id":1137,"offset":0,"limit":20}),
        false,
    );
    let digest = page.result.unwrap()["snapshot_sha256"].clone();
    let state = h
        .action(
            "canvas_material_state",
            json!({"scope":lasercraft::output::OutputScope::PRIMARY}),
            false,
        )
        .result
        .unwrap();
    let reply = h.action(
        "apply_canvas_material",
        json!({"scope":lasercraft::output::OutputScope::PRIMARY,"material_choice":{"kind":"catalogue","material_id":1137},
            "explicit_variants":[],"laser_power_code":"20","expected_catalogue_sha256":digest,
            "expected_selection_epoch":state["selection_epoch"],
            "expected_context_fingerprint":state["context_fingerprint"]}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    let cut = &reply.result.unwrap()["contexts"][0]["defaults"]["cut"];
    assert_eq!(cut["settings"]["speed_mm_s"], 4.0);
    assert_eq!(cut["settings"]["passes"], 2);

    // Reads work on the retained connection.
    h.refresh_runtime_connected(epoch).unwrap();
    idle(&h);
    let runtime = h.device_runtime_snapshot().last_success.unwrap();
    assert_eq!(runtime.runtime.mode.as_deref(), Some("P_IDLE"));
    h.refresh_device_settings_connected(epoch).unwrap();
    idle(&h);
    assert!(h.device_settings_snapshot().last_success.is_some());
    h.refresh_hardware_position(epoch).unwrap();
    idle(&h);
    assert!(h.hardware_position_status().is_some());

    // Jog, Distance and Home run exactly as with the 20 W module.
    operator(port, json!({"action":"move","units":"mm","x":100,"y":80}));
    let status = || {
        h.action("preparation_distance_status", json!({}), false)
            .result
            .unwrap()["preparation"]
            .clone()
    };
    let run = |action: &str, extra: Value| {
        let mut arguments = json!({"expected_connection_epoch":epoch,
            "expected_preparation_revision":status()["revision"]});
        for (key, value) in extra.as_object().unwrap() {
            arguments[key] = value.clone();
        }
        let reply = h.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
        wait(action, || {
            matches!(
                status()["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            )
        });
        idle(&h);
        assert_eq!(status()["attempt"]["phase"], "complete", "{}", status());
    };
    run("jog_device", json!({"dx_mm":1.0,"dy_mm":0.0}));
    run("automatic_distance_begin", json!({}));
    // The simulated probe reads 298.3 by default: 298.3 / 10 - 6.83.
    assert_eq!(status()["value_mm"], 23.0);
    let trace = || std::fs::read_to_string(out.join("trace.jsonl")).unwrap();
    // The simulator accepts the touch move only 16.5 mm left of the head.
    for action in ["touch_move", "probe", "return_absolute"] {
        assert!(
            trace().contains(&format!("\"action\":\"{action}\"")),
            "{action}"
        );
    }
    run("home_device", json!({}));

    h.set_device_setting_connected(epoch, DeviceSettingEdit::PurifierTimeout(20))
        .unwrap();
    idle(&h);
    let settings = h.device_settings_snapshot().last_success.unwrap().settings;
    assert!(DeviceSettingEdit::PurifierTimeout(20).confirmed_by(&settings));

    // Swapping in the 20 W module needs no new enrollment.
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || {
        h.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    head(3);
    connect(&h);
    assert_eq!(power(&h), Some(20.0));

    // A carriage swapped in while connected is noticed before anything is sent.
    head(24);
    let epoch = h.device_connection_snapshot().epoch;
    let sent = trace().len();
    let marking = |epoch: u64| {
        h.action(
            "mark_area_open",
            json!({"shape":"rectangle","expected_connection_epoch":epoch}),
            false,
        )
    };
    assert!(marking(epoch).ok);
    let wire = || {
        h.action("mark_area_status", json!({}), false)
            .result
            .unwrap()["wire"]
            .clone()
    };
    wait("refused marking", || wire()["phase"] == "failed");
    assert_eq!(wire()["error"], "LaserModuleRequired");
    assert!(!trace()[sent..].contains("calibrate_area"));
    idle(&h);

    // Connected with it, the app names the blade and refuses laser work itself.
    for (code, module) in [
        (24, HeadModule::RotaryBlade),
        (23, HeadModule::CuttingBlade),
        (29, HeadModule::Carriage),
    ] {
        assert!(h.action("disconnect_device", json!({}), false).ok);
        wait("disconnect", || {
            h.device_connection_snapshot().state == ConnectionState::Disconnected
        });
        head(code);
        connect(&h);
        assert_eq!(h.device_connection_snapshot().module, Some(module));
        // The recipes stay those of the last laser.
        assert_eq!(h.laser_module(), LaserModule::W20);
    }
    let epoch = h.device_connection_snapshot().epoch;
    let sent = trace().len();
    let refused = |reply: lasercraft::session::LiveReply| {
        assert_eq!(reply.code.as_deref(), Some("laser_module_required"));
    };
    refused(marking(epoch));
    let revision = || status()["revision"].clone();
    refused(h.action(
        "automatic_distance_begin",
        json!({"expected_connection_epoch":epoch,"expected_preparation_revision":revision()}),
        false,
    ));
    assert_eq!(trace().len(), sent);
    for (action, extra) in [
        ("home_device", json!({})),
        ("jog_device", json!({"dx_mm":1.0,"dy_mm":0.0})),
    ] {
        let mut arguments = json!({"expected_connection_epoch":epoch,
            "expected_preparation_revision":revision()});
        for (key, value) in extra.as_object().unwrap() {
            arguments[key] = value.clone();
        }
        let reply = h.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
        wait(action, || {
            matches!(
                status()["attempt"]["phase"].as_str(),
                Some("complete" | "failed")
            )
        });
        idle(&h);
        assert_eq!(status()["attempt"]["phase"], "complete", "{}", status());
    }

    // The remembered machine takes the laser back without a new review.
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || {
        h.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    assert_eq!(h.device_connection_snapshot().module, None);
    head(3);
    connect(&h);
    assert_eq!(
        h.device_connection_snapshot().module,
        Some(HeadModule::Laser20W)
    );
    assert!(bridge.stats().tls_connections >= 3);
    drop(peer);
    let _ = std::fs::remove_dir_all(out);
}

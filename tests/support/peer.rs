//! A simulator process reached through a bridge without simulator authority, so
//! the app treats it like a real machine.
#[path = "../../verification/src/support/unverified_device.rs"]
#[allow(dead_code)] // Not every test reads its counters.
pub(crate) mod unverified_device;
use lasercraft::{
    device::ConnectionState, device_discovery::DiscoveryPhase, session::SessionHandle,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct Peer(std::process::Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

pub(crate) fn operator(port: u64, value: Value) {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port as u16)).unwrap();
    writeln!(stream, "{value}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
}

/// Search, select and, on first use, trust the device behind the bridge.
pub(crate) fn connect(h: &SessionHandle) {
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

pub(crate) fn idle(h: &SessionHandle) {
    wait("idle connection", || {
        h.device_connection_snapshot().pending_operation.is_none()
    });
}

/// A simulator of its own: the process, its operator port and its files.
pub(crate) fn simulator(name: &str) -> (Peer, u64, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = root.join(format!("target/{name}-{}", rand::random::<u32>()));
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
    (peer, port, out)
}

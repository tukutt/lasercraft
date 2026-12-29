//! What is connected to the machine is read again on the live connection: an
//! accessory plugged in or out shows without reconnecting, and one the machine
//! refuses, answers unclearly or leaves without an answer is unknown, never
//! absent, and costs no connection. The simulator is reached like a real machine.
#[path = "support/peer.rs"]
mod peer;
use lasercraft::{
    device::ConnectionState,
    session::{SessionHandle, SessionOwner},
};
use peer::{connect, idle, operator, simulator, unverified_device, wait};
use serde_json::json;
use std::time::{Duration, Instant};

/// A fresh list, as names and what the machine said.
fn read(h: &SessionHandle) -> Vec<(&'static str, Option<bool>)> {
    let epoch = h.device_connection_snapshot().epoch;
    wait("a free machine", || h.refresh_accessories(epoch).is_ok());
    idle(h);
    let device = h.device();
    assert_eq!(device.connection.state, ConnectionState::Connected);
    assert_eq!(device.connection.epoch, epoch);
    device.accessories.as_ref().unwrap().accessories.clone()
}

#[test]
fn the_list_follows_the_machine_and_silence_is_not_absence() {
    let (_peer, port, out) = simulator("accessories");
    operator(
        port,
        json!({"action":"accessories","purifier":false,"firmware":{"airassist_app":"40.208 B1",
            "adsorption_mat_app":"","new_thing_app":"1"}}),
    );
    let _bridge = unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    let h = owner.client();
    assert!(h.refresh_accessories(0).is_err());
    connect(&h);
    idle(&h);
    let expected = |mat, purifier| {
        [
            ("Air assist pump (first model)", Some(true)),
            ("Electrostatic mat", mat),
            ("Air purifier", purifier),
            ("Exhaust fan", Some(true)),
            ("Riser base", Some(false)),
            ("Unknown accessory", Some(true)),
        ]
    };
    assert_eq!(read(&h), expected(Some(false), Some(false)));
    let mat = |present| operator(port, json!({"action":"adsorption_mat","present":present}));
    mat(json!(true));
    assert_eq!(read(&h), expected(Some(true), Some(false)));
    mat(json!(false));
    assert_eq!(read(&h), expected(Some(false), Some(false)));
    // Firmware that does not know the question.
    mat(json!(null));
    assert_eq!(read(&h), expected(None, Some(false)));

    // No answer at all: unknown, asked once, and the connection holds.
    operator(
        port,
        json!({"action":"accessories","purifier":"silent",
            "firmware":{"airassist_app":"40.208 B1","new_thing_app":"1"}}),
    );
    assert_eq!(read(&h), expected(None, None));
    let started = Instant::now();
    assert_eq!(read(&h), expected(None, None));
    assert!(started.elapsed() < Duration::from_millis(1400));

    // Nothing that names the machine is in the list.
    let shown = format!("{:?}", h.device().accessories);
    assert!(!shown.contains("SIMULATOR"), "{shown}");
    let _ = std::fs::remove_dir_all(out);
}

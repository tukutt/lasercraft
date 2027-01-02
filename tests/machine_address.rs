//! The remembered machine at another address: the same certificate is the same
//! machine, another one is never taken for it, and the old address stays until
//! the machine has answered at the new one.
#[path = "support/peer.rs"]
mod peer;
use lasercraft::{
    device::{AddressChange, ConnectionState},
    device_discovery::DiscoveryPhase,
    identity::HeadModule,
    material_context::LaserModule,
    session::{SessionHandle, SessionOwner},
};
use peer::{connect, idle, operator, simulator, unverified_device::UnverifiedDevice, wait};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use std::{
    io::Read,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const HOME: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const NEXT: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 3);

/// Another machine: a TLS server with a certificate of its own. Counts the
/// bytes it could read once its connections were secure.
fn other_machine(read: Arc<AtomicUsize>) -> SocketAddr {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(
            include_bytes!("fixtures/other-machine-cert.der").to_vec(),
        )],
        PrivatePkcs8KeyDer::from(include_bytes!("fixtures/other-machine-key.der").to_vec()).into(),
    )
    .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut stream = rustls::StreamOwned::new(connection, client);
            let count = stream.read(&mut [0; 256]).unwrap_or(0);
            read.fetch_add(count, Ordering::SeqCst);
        }
    });
    address
}

fn stored() -> Vec<Value> {
    let database = lasercraft::application_storage::application_path().unwrap();
    let read = "SELECT value FROM settings WHERE key='trusted_devices_v1'";
    let bytes: Vec<u8> =
        match (rusqlite::Connection::open(database).unwrap()).query_row(read, [], |row| row.get(0))
        {
            Ok(bytes) => bytes,
            Err(rusqlite::Error::QueryReturnedNoRows) => return vec![],
            Err(error) => panic!("{error}"),
        };
    let stored: Value = serde_json::from_slice(&bytes).unwrap();
    stored["profiles"].as_array().unwrap().clone()
}

/// The records once the machine is saved at `address`: the connection is
/// published just before its record is written.
fn saved_at(address: &str) -> Vec<Value> {
    wait("the saved machine", || {
        (stored().first()).is_some_and(|machine| machine["address"] == address)
    });
    stored()
}

fn state(h: &SessionHandle) -> ConnectionState {
    h.device_connection_snapshot().state
}

fn disconnect(h: &SessionHandle) {
    assert!(h.action("disconnect_device", json!({}), false).ok);
    wait("disconnect", || state(h) == ConnectionState::Disconnected);
    idle(h);
}

fn reconnect(h: &SessionHandle) {
    let reply = h.action("connect_device", json!({}), false);
    assert!(reply.ok, "{reply:?}");
    wait("connection", || state(h) == ConnectionState::Connected);
    idle(h);
}

#[test]
fn the_machine_keeps_its_record_when_its_address_changes() {
    const NAME: &str = "the_machine_keeps_its_record_when_its_address_changes";
    // The application's own files, so in a process with its own folders.
    if std::env::var_os("LASERCRAFT_ADDRESS_TEST_CHILD").is_none() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/address-home-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&home).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("LASERCRAFT_ADDRESS_TEST_CHILD", "1")
            .env("HOME", &home)
            .env("XDG_DATA_HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .status()
            .unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.success());
        return;
    }
    let machine = SocketAddr::from((Ipv4Addr::LOCALHOST, 28900));
    let at = |now: Ipv4Addr, next: Option<Ipv4Addr>| Some((IpAddr::V4(now), next.map(IpAddr::V4)));
    let (peer, port, out) = simulator("machine-address");
    let fit = |driving: u64| {
        let head = json!({"driving":driving,"drived":41,"drivingLock":1,"drivingError":0});
        operator(port, json!({"action":"head","value":head}));
    };
    fit(15);
    let home = UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new_application().unwrap();
    let h = owner.client();
    assert_eq!(h.remembered_address(), None);
    assert!(h.change_machine_address(NEXT).is_err(), "no machine yet");
    connect(&h);
    assert_eq!(h.remembered_address(), at(HOME, None));
    let pin = saved_at("127.0.0.2:28900")[0]["leaf_sha256"].clone();

    // Connected, so perhaps at work: refused.
    let refused = h.change_machine_address(NEXT).unwrap_err();
    assert_eq!(refused.code, "device_busy");
    disconnect(&h);

    // Nobody there: the address waits, across a restart, and the machine is
    // still reached at the old one.
    assert_eq!(
        h.change_machine_address(NEXT).unwrap(),
        AddressChange::NoAnswer
    );
    assert_eq!(h.remembered_address(), at(HOME, Some(NEXT)));
    assert_eq!(stored()[0]["address"], "127.0.0.2:28900");
    drop(h);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    drop(owner);
    let owner = SessionOwner::new_application().unwrap();
    let h = owner.client();
    wait("restart", || state(&h) == ConnectionState::Connected);
    idle(&h);
    assert_eq!(h.remembered_address(), at(HOME, Some(NEXT)));
    disconnect(&h);

    // Another machine there: nothing is sent to it and nothing changes, when
    // asked and when connecting.
    let read = Arc::new(AtomicUsize::new(0));
    let other = UnverifiedDevice::start_at(NEXT, other_machine(read.clone())).unwrap();
    assert_eq!(
        h.change_machine_address(NEXT).unwrap(),
        AddressChange::OtherMachine
    );
    reconnect(&h);
    assert_eq!(h.remembered_address(), at(HOME, Some(NEXT)));
    assert!(other.stats().tls_connections >= 2);
    assert_eq!(read.load(Ordering::SeqCst), 0);
    disconnect(&h);
    // Chosen on purpose, it goes through the usual confirmation.
    let epoch = h.device_connection_snapshot().epoch;
    let search = json!({"address":NEXT,"expected_connection_epoch":epoch});
    assert!(h.action("discover_devices", search, false).ok);
    wait("search", || {
        h.device_discovery_snapshot().phase == DiscoveryPhase::Complete
    });
    let found = h.device_discovery_snapshot();
    let select = json!({"candidate_id":found.candidates[0].id,
        "expected_discovery_generation":found.generation,"expected_connection_epoch":epoch});
    let reply = h.action("select_discovered_device", select, false);
    let review = reply.result.unwrap()["connection_review"].clone();
    assert_ne!(review["certificate_sha256"], pin);
    assert!(review["certificate_sha256"].is_string());
    assert_eq!(stored().len(), 1);
    assert_eq!(stored()[0]["leaf_sha256"], pin);
    drop(other);

    // The machine itself comes up there, with the inkjet module: it moves,
    // with its laser, and leaves nothing under the old address.
    drop(home);
    let next = UnverifiedDevice::start_at(NEXT, machine).unwrap();
    fit(31);
    reconnect(&h);
    assert_eq!(
        h.device_connection_snapshot().module,
        Some(HeadModule::Inkjet)
    );
    assert_eq!(h.remembered_address(), at(NEXT, None));
    assert_eq!(h.known_laser(), Some(LaserModule::W10));
    let moved = saved_at("127.0.0.3:28900");
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0]["leaf_sha256"], pin);
    assert_eq!(moved[0]["expected_identity"]["laser_power"], 10.0);
    assert!(moved[0].get("pending_address").is_none());
    disconnect(&h);

    // Its own address again: nothing to do.
    assert_eq!(
        h.change_machine_address(NEXT).unwrap(),
        AddressChange::Unchanged
    );
    // Typed while it already answers there: found at once.
    drop(next);
    let _home = UnverifiedDevice::start().unwrap();
    assert_eq!(
        h.change_machine_address(HOME).unwrap(),
        AddressChange::SameMachine
    );
    assert_eq!(stored()[0]["address"], "127.0.0.3:28900", "until connected");
    // The ordinary search finds it as well, without a new confirmation.
    connect(&h);
    assert_eq!(h.remembered_address(), at(HOME, None));
    assert_eq!(saved_at("127.0.0.2:28900").len(), 1);
    assert_eq!(h.known_laser(), Some(LaserModule::W10));
    drop(h);
    drop(owner);
    drop(peer);
    let _ = std::fs::remove_dir_all(out);
}

/// The device library: a machine is listed on or off, connected from there with
/// the usual checks, and forgotten; then it needs to be trusted again.
#[test]
fn a_known_machine_is_listed_connected_and_forgotten() {
    const NAME: &str = "a_known_machine_is_listed_connected_and_forgotten";
    if std::env::var_os("LASERCRAFT_ADDRESS_TEST_CHILD").is_none() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/library-home-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&home).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("LASERCRAFT_ADDRESS_TEST_CHILD", "1")
            .env("HOME", &home)
            .env("XDG_DATA_HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .status()
            .unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.success());
        return;
    }
    let (peer, _port, out) = simulator("machine-library");
    let home = UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new_application().unwrap();
    let h = owner.client();
    assert!(h.known_machines().unwrap().is_empty());
    connect(&h);
    idle(&h);
    let pin = saved_at("127.0.0.2:28900")[0]["leaf_sha256"].clone();
    let listed = || h.known_machines().unwrap();
    let machine = listed().remove(0);
    assert_eq!(listed().len(), 1);
    assert!(machine.mine && machine.name.is_some());
    assert_eq!(machine.address, IpAddr::V4(HOME));
    let epoch = || h.device_connection_snapshot().epoch;

    // Not while it is connected.
    assert_eq!(
        h.forget_machine(&machine.key).unwrap_err().code,
        "device_busy"
    );
    assert_eq!(
        h.change_known_address(&machine.key, NEXT).unwrap_err().code,
        "device_busy"
    );
    disconnect(&h);
    h.connect_known_machine(&machine.key, epoch()).unwrap();
    wait("connection", || state(&h) == ConnectionState::Connected);
    idle(&h);
    disconnect(&h);
    assert_eq!(
        h.change_known_address(&machine.key, NEXT).unwrap(),
        AddressChange::NoAnswer
    );
    assert_eq!(listed()[0].next_address, Some(IpAddr::V4(NEXT)));
    assert_eq!(
        h.change_known_address(&machine.key, HOME).unwrap(),
        AddressChange::Unchanged
    );
    assert_eq!(listed()[0].next_address, None);

    // No command says what the library knows.
    for action in ["device_connection", "device_identity", "preferences"] {
        let text = format!("{:?}", h.action(action, json!({}), false));
        assert!(!text.contains(pin.as_str().unwrap()), "{action}");
    }

    h.forget_machine(&machine.key).unwrap();
    assert!(listed().is_empty() && stored().is_empty());
    assert_eq!(h.remembered_address(), None);
    assert!(!h.device_connection_snapshot().configured);
    let gone = h.connect_known_machine(&machine.key, epoch()).unwrap_err();
    assert_eq!(gone.code, "machine_not_known");
    // Trust is asked for again, as for a new machine.
    let before = epoch();
    let search = json!({"address":"127.0.0.2","expected_connection_epoch":before});
    assert!(h.action("discover_devices", search, false).ok);
    wait("discovery", || {
        h.device_discovery_snapshot().phase == DiscoveryPhase::Complete
    });
    let found = h.device_discovery_snapshot();
    let reply = h.action(
        "select_discovered_device",
        json!({"candidate_id":found.candidates[0].id,
            "expected_discovery_generation":found.generation,
            "expected_connection_epoch":before}),
        false,
    );
    assert!(
        reply.ok && reply.result.as_ref().unwrap()["connection_review"].is_object(),
        "{reply:?}"
    );
    drop(h);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    drop((home, peer));
    let _ = std::fs::remove_dir_all(out);
}

//! Device connection service: discovery, guest configuration and the device
//! snapshots the Session republishes from `DeviceService`.
use super::job::short_read_deadline;
use super::*;
use lasercraft_xtool::identity::{BladeUnread, HeadModule};

/// Device-side state the Session keeps next to the `DeviceService`.
pub(super) struct DeviceState {
    pub(super) discovery: crate::device_discovery::DiscoveryController,
    pub(super) firmware: firmware::FirmwareCatalogue,
}

impl SessionHandle {
    /// The published repeat epoch; never waits for a lock.
    pub fn repeat_connection_epoch(
        &self,
        attempt_id: u64,
        original_epoch: u64,
    ) -> Result<u64, DeviceError> {
        self.device
            .published_repeat_connection_epoch(attempt_id, original_epoch)
    }

    pub fn upload_admission_readiness(&self) -> crate::device::UploadAdmissionReadiness {
        self.device.upload_admission_readiness()
    }

    /// The latest published device and job snapshot; never waits for a lock.
    pub fn device(&self) -> Arc<crate::device::DeviceSnapshot> {
        self.device.published()
    }
    /// Receives each device snapshot as it is published.
    pub fn subscribe_device(
        &self,
    ) -> tokio::sync::watch::Receiver<Arc<crate::device::DeviceSnapshot>> {
        self.device.subscribe()
    }

    pub fn device_connection_snapshot(&self) -> ConnectionSnapshot {
        self.device.connection_snapshot()
    }

    pub fn device_identity_snapshot(&self) -> IdentitySnapshot {
        self.device.snapshot()
    }

    /// Local-only review of the published retained runtime admission; never waits for a lock.
    pub fn runtime_admission_review(
        &self,
    ) -> Result<crate::device::RuntimeAdmissionSummary, DeviceError> {
        self.device.runtime_admission_review()
    }

    pub fn device_runtime_snapshot(&self) -> RuntimeSnapshot {
        self.device.runtime_snapshot()
    }

    pub fn device_settings_snapshot(&self) -> crate::device::DeviceSettingsSnapshot {
        self.device.settings_snapshot()
    }

    /// Read settings only through the exact currently connected socket owner.
    pub fn refresh_device_settings_connected(
        &self,
        expected_epoch: u64,
    ) -> Result<crate::device::DeviceSettingsSnapshot, ActionError> {
        self.device
            .refresh_settings_connected(expected_epoch)
            .map_err(|code| ActionError::new(code.code(), "Device settings read was not admitted"))
    }

    /// The address of the configured device.
    pub fn device_address(&self) -> Option<std::net::IpAddr> {
        self.device.address()
    }

    /// The remembered machine's address and the one waiting to replace it, for
    /// the app window only.
    pub fn remembered_address(&self) -> Option<(std::net::IpAddr, Option<std::net::IpAddr>)> {
        self.device.remembered_address()
    }

    /// Change the remembered machine's address, for the app window only. Waits
    /// for an answer there: never call it on the UI thread.
    pub fn change_machine_address(
        &self,
        ip: std::net::Ipv4Addr,
    ) -> Result<crate::device::AddressChange, ActionError> {
        self.device.change_address(ip).map_err(|error| {
            super::admission_error(
                error,
                match error.code() {
                    "device_busy" => {
                        "Disconnect the machine first; its address can't change during a connection or a job"
                    }
                    "trusted_device_storage_failed" => "The address could not be saved",
                    _ => "The address was not changed",
                },
            )
        })
    }

    /// The machines this application trusts, for the device library of the app
    /// window only. Reads the application storage: not for the UI thread.
    pub fn known_machines(&self) -> Result<Vec<crate::device::KnownMachine>, ActionError> {
        self.device.known_machines().map_err(library_error)
    }

    /// Connect a machine of the device library, with the same identity checks
    /// as any connection.
    pub fn connect_known_machine(
        &self,
        key: &str,
        expected_epoch: u64,
    ) -> Result<ConnectionSnapshot, ActionError> {
        self.require_network_services()?;
        self.device
            .connect_known(key, expected_epoch)
            .map_err(library_error)
    }

    /// Change the address of a machine of the device library. Waits for an
    /// answer there: never call it on the UI thread.
    pub fn change_known_address(
        &self,
        key: &str,
        ip: std::net::Ipv4Addr,
    ) -> Result<crate::device::AddressChange, ActionError> {
        self.device
            .change_known_address(key, ip)
            .map_err(library_error)
    }

    /// Take a machine out of the device library.
    pub fn forget_machine(&self, key: &str) -> Result<(), ActionError> {
        self.device.forget_machine(key).map_err(library_error)
    }

    /// The laser recipes are chosen for: the known one, 20 W until then.
    pub fn laser_module(&self) -> crate::material_context::LaserModule {
        self.device.laser_choice().or_default()
    }

    /// The laser on the machine, else the one ticked in My machine, else the
    /// last one read; `None` when none of them says.
    pub fn known_laser(&self) -> Option<crate::material_context::LaserModule> {
        self.device.laser_choice().known().map(|(laser, _)| laser)
    }

    /// How [`Self::known_laser`] is known.
    pub fn laser_source(&self) -> Option<crate::machine::LaserSource> {
        self.device.laser_choice().known().map(|(_, source)| source)
    }

    /// The power of the connected laser module; 20 W before a connection and
    /// zero while another module is on the head.
    pub fn module_power_w(&self) -> f64 {
        self.device.module_power_w()
    }

    /// Read serial numbers, usage, calibration and accessories through the
    /// connected owner, for the app window only.
    pub fn refresh_device_details_connected(&self, expected_epoch: u64) -> Result<(), ActionError> {
        self.device
            .begin_device_details_read(expected_epoch)
            .map(|_| ())
            .map_err(|code| ActionError::new(code.code(), "Device details read was not admitted"))
    }

    /// Read what is connected to the machine; it arrives in the device snapshot.
    pub fn refresh_accessories(&self, expected_epoch: u64) -> Result<(), DeviceError> {
        self.device.begin_accessories_read(expected_epoch)
    }

    /// Ask the machine again which blade it holds, and wait for its answer. The
    /// machine moves for a few seconds, so only a person's click comes here.
    /// What it says is kept with the connection.
    pub fn read_blade_again(
        &self,
        expected_epoch: u64,
    ) -> Result<Result<HeadModule, BladeUnread>, ActionError> {
        let attempt = self.after_short_reads(short_read_deadline(), &|| Ok(()), || {
            self.device.begin_blade_read(expected_epoch)
        })?;
        // The read itself gives up well before this.
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match (self.device.blade_status())
                .filter(|read| read.attempt_id == attempt)
                .and_then(|read| read.result)
            {
                Some(Ok(blade)) => return Ok(blade),
                None if Instant::now() < deadline
                    && self.device.connection_snapshot().epoch == expected_epoch =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    return Err(ActionError::new(
                        "connection_lost",
                        "The connection was lost while the machine read its blade. Connect again.",
                    ));
                }
            }
        }
    }

    /// The latest details read. Identifies this machine: never automation output.
    pub fn device_details_status(&self) -> Option<crate::device::DeviceDetailsRead> {
        self.device.device_details_status()
    }

    /// Submit one reviewed setting edit on the exact current connected owner.
    pub fn set_device_setting_connected(
        &self,
        expected_epoch: u64,
        edit: DeviceSettingEdit,
    ) -> Result<crate::device::DeviceSettingsSnapshot, ActionError> {
        edit.validate()
            .map_err(|_| ActionError::new("invalid_arguments", "Invalid device setting edit"))?;
        self.device
            .set_device_setting_connected(expected_epoch, edit)
            .map_err(|code| ActionError::new(code.code(), "Device setting write was not admitted"))
    }

    /// Trusted local qualification read on this exact retained connection.
    /// A changed/disconnected owner is refused; this never falls back to a
    /// separate one-shot connection. Completion remains asynchronous and cached.
    pub fn refresh_runtime_connected(
        &self,
        expected_epoch: u64,
    ) -> Result<RuntimeSnapshot, ActionError> {
        self.device
            .refresh_runtime_connected(expected_epoch)
            .map_err(|code| {
                ActionError::new(code.code(), "Connected runtime read was not admitted")
            })
    }

    /// The latest published discovery snapshot; never waits for a lock.
    pub fn device_discovery_snapshot(&self) -> crate::device_discovery::DiscoverySnapshot {
        self.discoveries.borrow().clone()
    }
    /// Receives each discovery snapshot as it is published.
    pub fn subscribe_discovery(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::device_discovery::DiscoverySnapshot> {
        self.discoveries.clone()
    }
    pub fn simulator_authorized(&self) -> bool {
        self.device.simulator_authorized()
    }
    pub fn configured_simulator_address(&self) -> Option<std::net::SocketAddr> {
        self.device.configured_simulator_address()
    }
    pub(super) fn require_network_services(&self) -> Result<(), ActionError> {
        let state = self.state.lock();
        if state.library.network_services == NetworkServices::Disabled {
            return Err(ActionError::new(
                "network_service_disabled",
                "This session has no ancillary network services",
            ));
        }
        Ok(())
    }

    pub(super) fn discovery_action(&self, command: &Command) -> Result<Value, ActionError> {
        if !matches!(command, Command::DeviceDiscovery(_)) {
            self.require_network_services()?;
        }
        let failure = |error: DeviceError| {
            let code = error.code();
            ActionError::new(
                code,
                match code {
                    "stale_discovery" => "Device search changed; select the device again",
                    "stale_connection_review" => {
                        "Connection review expired or changed. Select the device again."
                    }
                    "trusted_device_storage_failed" => {
                        "Saved device trust could not be read; connection was not changed"
                    }
                    "certificate_observation_failed" => {
                        "Could not reach the device securely. Check that it is on and on this network, then retry."
                    }
                    "unsupported_device" => {
                        "This device model is not supported; choose an M1 Ultra"
                    }
                    "connection_changed" => "Device connection changed; search again",
                    "device_trust_required" => "This device needs a verified connection setup",
                    "invalid_arguments" => "Invalid device search arguments",
                    "invalid_address" => "Enter a valid IPv4 address",
                    "discovery_busy" => "Device search is already running; wait a moment and retry",
                    "device_busy" => {
                        "A connection or device operation is still finishing; wait and retry"
                    }
                    "invalid_simulator_endpoint" => "This device address is not supported",
                    _ => "Device connection request could not complete",
                },
            )
        };
        if matches!(command, Command::DeviceDiscovery(_)) {
            return Ok(json!(self.device_discovery_snapshot()));
        }
        let discovery = self.state.lock().device.discovery.clone();
        // One discovery pipeline at a time; each stage checks admission first
        // and runs without the claim's lock.
        let ticket = self
            .work
            .discovery
            .claim()
            .map_err(|refusal| failure(discovery_refusal(refusal)))?;
        let ticket = Stages(ticket);
        if let Command::DiscoverDevices(args) = command {
            let service = ticket.0.service();
            return ticket
                .stage(|| {
                    discovery.start_owned(
                        args.expected_connection_epoch,
                        self.device.connection_snapshot().epoch,
                        args.address,
                        service.token().clone(),
                        |body| {
                            service
                                .spawn(body)
                                .then_some(())
                                .ok_or(Refused("session_work_closed"))
                        },
                    )
                })
                .map(|s| json!(s))
                .map_err(failure);
        }
        if let Command::TrustDiscoveredDevice(args) = command {
            if args.review_id.len() != 32 {
                return Err(failure(Refused("invalid_arguments")));
            }
            if self.device.connection_snapshot().epoch != args.expected_connection_epoch {
                return Err(failure(Refused("connection_changed")));
            }
            let (review, candidate) = ticket
                .stage(|| {
                    discovery.accept_review(
                        &args.review_id,
                        args.expected_discovery_generation,
                        args.expected_connection_epoch,
                    )
                })
                .map_err(failure)?;
            self.device.note_name(
                std::net::SocketAddr::from((candidate.address, 28900)),
                &candidate.name,
            );
            // The module is not known before the connection: the power only
            // fills the setup, and no laser is remembered until one is read.
            let machine = self.device.capabilities();
            let configured = ticket
                .stage(|| {
                    self.device.configure_enrolled(
                        crate::device::GuestProfileSetup {
                            ip: candidate.address.into(),
                            port: 28900,
                            leaf_sha256: review.certificate_sha256,
                            timezone: "UTC".into(),
                            expected_identity: crate::identity::ExpectedIdentity {
                                machine_type: machine.machine_type.into(),
                                laser_power: machine.laser_power_w,
                                firmware: Some(candidate.firmware),
                            },
                        },
                        None,
                        None,
                        args.expected_connection_epoch,
                    )
                })
                .map_err(failure)?;
            return ticket
                .stage(|| self.device.connect_expected(configured.epoch))
                .map(|s| json!(s))
                .map_err(failure);
        }
        let Command::SelectDiscoveredDevice(args) = command else {
            return Err(failure(Refused("invalid_arguments")));
        };
        if args.candidate_id.len() > 128 {
            return Err(failure(Refused("invalid_arguments")));
        }
        let candidate = discovery
            .resolve(
                &args.candidate_id,
                args.expected_discovery_generation,
                args.expected_connection_epoch,
            )
            .map_err(failure)?;
        if candidate.trust != crate::device_discovery::DeviceTrust::KnownSimulator {
            if candidate.device_code != "ZH009" {
                return Err(failure(Refused("unsupported_device")));
            }
            let address = std::net::SocketAddr::from((candidate.address, 28900));
            self.device.note_name(address, &candidate.name);
            if let Some(connected) = self
                .device
                .connect_discovered_configured_with_admission(
                    address,
                    args.expected_connection_epoch,
                    || ticket.stage(|| Ok(())),
                )
                .map_err(failure)?
            {
                return Ok(json!(connected));
            }
            let pin = ticket
                .stage(|| {
                    self.device
                        .observe_certificate(address)
                        .map_err(|_| Refused("certificate_observation_failed"))
                })
                .map_err(failure)?;
            if self.device.connection_snapshot().epoch != args.expected_connection_epoch {
                return Err(failure(Refused("connection_changed")));
            }
            // A machine already trusted, at an address the network gave it since.
            if let Some(connected) = ticket
                .stage(|| (self.device).connect_moved(address, pin, args.expected_connection_epoch))
                .map_err(failure)?
            {
                return Ok(json!(connected));
            }
            let review = ticket
                .stage(|| {
                    discovery.review_certificate(
                        candidate,
                        args.expected_discovery_generation,
                        args.expected_connection_epoch,
                        pin,
                    )
                })
                .map_err(failure)?;
            return Ok(json!({"connection_review": review}));
        }
        let configured = ticket
            .stage(|| {
                self.device.configure_discovered_simulator(
                    std::net::SocketAddr::from((candidate.address, 28900)),
                    args.expected_connection_epoch,
                )
            })
            .map_err(failure)?;
        ticket
            .stage(|| self.device.connect_expected(configured.epoch))
            .map(|s| json!(s))
            .map_err(failure)
    }

    pub(super) fn configure_guest(
        &self,
        args: ConfigureGuestDeviceArgs,
    ) -> Result<Value, ActionError> {
        self.device
            .configure_guest(args.setup, args.expected_connection_epoch)
            .map(|snapshot| json!(snapshot))
            .map_err(|code| {
                let message = match code.code() {
                    "invalid_guest_profile" => "Invalid guest device configuration",
                    "device_shutting_down" => "Device controller is shutting down",
                    "device_busy" => "A device operation is already pending",
                    "connection_changed" => "Device connection changed; read its current epoch",
                    "epoch_limit" | "generation_limit" => "Device configuration limit reached",
                    _ => "Device configuration failed",
                };
                ActionError::new(code.code(), message)
            })
    }
}

fn library_error(error: DeviceError) -> ActionError {
    let message = match error.code() {
        "device_busy" => "Disconnect the machine first, then try again",
        "trusted_device_storage_failed" => "The list of machines could not be read or saved",
        "machine_not_known" => "This machine is no longer in the list",
        "connection_changed" => "The connection changed meanwhile. Try again.",
        _ => "The list of machines was not changed",
    };
    super::admission_error(error, message)
}

fn discovery_refusal(refusal: work::Refusal) -> DeviceError {
    Refused(match refusal {
        work::Refusal::Busy => "discovery_busy",
        work::Refusal::Closed | work::Refusal::Cancelled => "session_work_closed",
    })
}

struct Stages(work::Claim);
impl Stages {
    /// Admission is observed before `work`; admitted effects finish without rollback.
    fn stage<T>(&self, work: impl FnOnce() -> Result<T, DeviceError>) -> Result<T, DeviceError> {
        self.0.check().map_err(discovery_refusal)?;
        work()
    }
}

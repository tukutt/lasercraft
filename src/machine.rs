//! The engine's contract with a laser machine.
//!
//! Session services reach the device through this trait: what the machine is,
//! the connection and its status snapshots, framing, job submission and
//! processing control, and settings. [`crate::device::DeviceService`] is the
//! xTool M1 Ultra implementation over `lasercraft-xtool`; engine tests drive
//! that same implementation against the simulator through an in-memory
//! connector, so there is no second, test-only machine.
//!
//! Every call carries the guards the caller observed (connection epoch,
//! attempt id, document revision); the implementation refuses when they no
//! longer match. Status is read as snapshots; a pushed status stream arrives
//! with the engine actor (docs/architecture/engine.md).

use crate::device::{ConnectionSnapshot, DeviceSettingsSnapshot, RuntimeSnapshot};
use crate::device_error::DeviceError;
use crate::device_settings::DeviceSettingEdit;
use crate::frame_attempt::{FrameAttemptSnapshot, PreparedFrameCandidate};
use crate::material_context::LaserModule;
use crate::transport::upload_session::CompletionPolicy;
use crate::upload_attempt::{PreparedUpload, UploadAttemptSnapshot};
use std::sync::Arc;

/// Fixed facts about the machine model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capabilities {
    /// Model name the machine reports in its identity.
    pub machine_type: &'static str,
    /// Laser module power in watts.
    pub laser_power_w: f64,
}

pub trait Machine {
    fn capabilities(&self) -> Capabilities;

    /// Connect to the configured machine.
    fn connect(&self) -> Result<ConnectionSnapshot, DeviceError>;
    fn disconnect(&self) -> Result<ConnectionSnapshot, DeviceError>;
    fn connection_snapshot(&self) -> ConnectionSnapshot;
    fn runtime_snapshot(&self) -> RuntimeSnapshot;

    /// Trace the prepared frame outline with the laser off.
    fn begin_frame(
        &self,
        candidate: Arc<PreparedFrameCandidate>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError>;
    fn stop_frame(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<FrameAttemptSnapshot, DeviceError>;

    /// Send a prepared job; `policy` decides whether it may start processing.
    fn begin_upload(
        &self,
        candidate: Arc<PreparedUpload>,
        candidate_id: &str,
        document_id: &str,
        revision: u64,
        expected_connection_epoch: u64,
        policy: CompletionPolicy,
    ) -> Result<UploadAttemptSnapshot, DeviceError>;
    fn cancel_upload(
        &self,
        attempt_id: u64,
        expected_connection_epoch: u64,
    ) -> Result<UploadAttemptSnapshot, DeviceError>;
    /// Pause, resume or stop the running job: `"pause"`, `"resume"` or `"stop"`.
    fn processing_command(
        &self,
        attempt: u64,
        epoch: u64,
        command: &str,
    ) -> Result<(), DeviceError>;

    fn settings_snapshot(&self) -> DeviceSettingsSnapshot;
    fn refresh_settings_connected(
        &self,
        expected_epoch: u64,
    ) -> Result<DeviceSettingsSnapshot, DeviceError>;
    fn set_device_setting_connected(
        &self,
        expected_epoch: u64,
        edit: DeviceSettingEdit,
    ) -> Result<DeviceSettingsSnapshot, DeviceError>;
}

/// How the laser that settings are proposed for is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaserSource {
    /// On the head of the connected machine.
    Fitted,
    /// The only laser ticked in My machine.
    Ticked,
    /// Read the last time the machine was connected with a laser.
    LastRead,
}

/// The laser settings are proposed for, readable without the device lock. It
/// admits nothing: every job reads the module from the machine again.
#[derive(Clone, Debug, Default)]
pub struct LaserChoice(Arc<parking_lot::RwLock<LaserFacts>>);

#[derive(Clone, Copy, Debug, Default)]
struct LaserFacts {
    ticked: Option<LaserModule>,
    read: Option<LaserModule>,
    fitted: bool,
}

impl LaserChoice {
    /// `None` until a laser was ticked or read.
    pub fn known(&self) -> Option<(LaserModule, LaserSource)> {
        let facts = *self.0.read();
        let read = |source| facts.read.map(|laser| (laser, source));
        (read(LaserSource::Fitted).filter(|_| facts.fitted))
            .or(facts.ticked.map(|laser| (laser, LaserSource::Ticked)))
            .or(read(LaserSource::LastRead))
    }
    /// 20 W until one is known.
    pub fn or_default(&self) -> LaserModule {
        self.known().map(|(laser, _)| laser).unwrap_or_default()
    }
    /// The laser last read on the machine, and whether it is on it now.
    pub(crate) fn read(&self, laser: Option<LaserModule>, fitted: bool) {
        let mut facts = self.0.write();
        (facts.read, facts.fitted) = (laser, fitted);
    }
    /// The only laser ticked in My machine; none when it does not decide.
    pub(crate) fn tick(&self, laser: Option<LaserModule>) {
        self.0.write().ticked = laser;
    }
}

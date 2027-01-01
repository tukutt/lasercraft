//! What the device owner publishes about its connection, for every front end.
use crate::identity::{BladeUnread, HeadModule, PublicIdentity};
use crate::runtime::PublicRuntime;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMode {
    Unconfigured,
    #[default]
    Private,
    Guest,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PublicFailure {
    pub phase: &'static str,
    pub kind: &'static str,
    pub device_code: Option<i64>,
    /// What was wrong with the machine or its head, when that was the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<IdentityRefusal>,
}

/// Why a machine that answered was refused, with the two values that decide
/// it. Nothing that names one machine belongs here.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct IdentityRefusal {
    pub cause: IdentityCause,
    /// The head code the machine gave, if it was read.
    pub head_code: Option<i64>,
    /// The laser power its identity gave.
    pub laser_power_w: Option<f64>,
}
// The power comes from a projection that only lets finite numbers through.
impl Eq for IdentityRefusal {}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityCause {
    OtherModel,
    OtherFirmware,
    /// The machine did not say what is on its head, nor give a known power.
    HeadNotRead,
    NoModule,
    UnknownModule,
    /// A laser module is on the head, but the identity gives no power for it.
    LaserPowerMissing,
    LaserPowerUnsupported,
    /// The connected machine now has another module.
    ModuleChanged,
}

impl PublicFailure {
    pub fn internal(kind: &'static str) -> Self {
        Self {
            phase: "transport",
            kind,
            device_code: None,
            identity: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PendingOperation {
    Identity,
    Runtime,
    Settings,
    Upload,
    Frame,
    FramePosition,
    HardwarePosition,
    /// Hot foil pen calibration reads before a foil Process.
    HotPenCalibration,
    /// Serial numbers, counters, calibration and accessories, for display.
    DeviceDetails,
    /// What is connected to the machine, repeated while the list shows.
    Accessories,
    /// Which blade is in the multi-function module; the machine moves for it.
    Blade,
    Connect,
    Disconnect,
    Marking,
    AutomaticDistance,
    Firmware,
}

impl PendingOperation {
    /// The app's own short exchanges: they move nothing, end by themselves
    /// within seconds, and are waited for instead of refused as busy.
    pub fn is_short_read(self) -> bool {
        matches!(
            self,
            Self::Identity
                | Self::Runtime
                | Self::Settings
                | Self::FramePosition
                | Self::HardwarePosition
                | Self::HotPenCalibration
                | Self::DeviceDetails
                | Self::Accessories
        )
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Unconfigured,
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Failed,
}

/// Presentation-only availability; Ready never replaces upload admission guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadAdmissionReadiness {
    Ready,
    ReadingPosition,
    Busy,
    Disconnected,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ConnectionSnapshot {
    pub configured: bool,
    pub profile_mode: ProfileMode,
    pub state: ConnectionState,
    pub epoch: u64,
    pub attempt_id: Option<u64>,
    pub connected_at_ms: Option<u64>,
    /// The module on the head when this connection was made, with the blade
    /// read last in the multi-function carriage; `None` while there is no
    /// connection, or when the machine did not say.
    pub module: Option<HeadModule>,
    /// Why the blade is not known, while `module` is the bare carriage.
    pub blade_unread: Option<BladeUnread>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}

impl ConnectionSnapshot {
    /// Upload admission readiness as this published connection shows it.
    pub fn admission_readiness(&self) -> UploadAdmissionReadiness {
        match self.pending_operation {
            _ if self.state != ConnectionState::Connected => UploadAdmissionReadiness::Disconnected,
            Some(PendingOperation::HardwarePosition | PendingOperation::Accessories) => {
                UploadAdmissionReadiness::ReadingPosition
            }
            Some(_) => UploadAdmissionReadiness::Busy,
            None => UploadAdmissionReadiness::Ready,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityState {
    Unconfigured,
    Idle,
    Pending,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct IdentityObservation {
    pub observed_at_ms: u64,
    pub identity: PublicIdentity,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct IdentitySnapshot {
    pub configured: bool,
    pub state: IdentityState,
    pub attempt_id: Option<u64>,
    pub last_success: Option<IdentityObservation>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RuntimeObservation {
    pub observed_at_ms: u64,
    pub identity: PublicIdentity,
    pub runtime: PublicRuntime,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SettingsEditObservation {
    pub edit: crate::device_settings::DeviceSettingEdit,
    pub outcome: crate::device_settings::SettingsWriteOutcome,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DeviceSettingsObservation {
    pub observed_at_ms: u64,
    pub settings: crate::device_settings::DeviceSettings,
    pub accessories: Option<crate::accessory_settings::AccessorySettings>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DeviceSettingsSnapshot {
    pub configured: bool,
    pub state: IdentityState,
    pub attempt_id: Option<u64>,
    pub connection_epoch: u64,
    pub last_success: Option<DeviceSettingsObservation>,
    pub last_edit: Option<SettingsEditObservation>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}
impl DeviceSettingsSnapshot {
    /// Nothing read yet on connection `connection_epoch`.
    pub fn empty(configured: bool, connection_epoch: u64) -> Self {
        Self {
            configured,
            connection_epoch,
            state: if configured {
                IdentityState::Idle
            } else {
                IdentityState::Unconfigured
            },
            attempt_id: None,
            last_success: None,
            last_edit: None,
            last_error: None,
            pending_operation: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RuntimeSnapshot {
    pub configured: bool,
    pub state: IdentityState,
    pub attempt_id: Option<u64>,
    pub last_success: Option<RuntimeObservation>,
    pub last_error: Option<PublicFailure>,
    pub pending_operation: Option<PendingOperation>,
}

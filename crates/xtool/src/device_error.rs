//! Device-layer refusals, named by their stable wire codes.

/// A device request that the engine refused before anything reached the
/// device, or a device worker that stopped. Refusal is terminal: inspect the
/// current state before another action. An unknown remote outcome is never
/// this error; it is an attempt phase (for example
/// `UploadAttemptPhase::RemoteOutcomeUnknown`) and is never retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceError {
    /// Admission failed and nothing was queued.
    #[error("device_busy")]
    Busy,
    #[error("device_not_configured")]
    NotConfigured,
    #[error("firmware_attempt_missing")]
    FirmwareAttemptMissing,
    /// The module on the head has a code this app does not know.
    #[error("unknown_module")]
    UnknownModule(i64),
    /// Any other refusal; the code is the message adapters show.
    #[error("{0}")]
    Refused(&'static str),
}
impl crate::ErrorCode for DeviceError {
    fn code(&self) -> &'static str {
        match self {
            Self::Busy => "device_busy",
            Self::NotConfigured => "device_not_configured",
            Self::FirmwareAttemptMissing => "firmware_attempt_missing",
            Self::UnknownModule(_) => UNKNOWN_MODULE,
            Self::Refused(code) => code,
        }
    }
}

/// The refusal of new work after a connection was lost during a job.
pub const JOB_NOT_CONFIRMED: &str = "job_not_confirmed";

/// The refusal of laser work while another module is on the head.
pub const LASER_MODULE_REQUIRED: &str = "laser_module_required";

/// The refusals of all work and movement with nothing on the head, or with a
/// module this app does not know.
pub const NO_MODULE: &str = "no_module";
pub const UNKNOWN_MODULE: &str = "unknown_module";

/// The refusal of a job when the laser is not the one of the connection.
pub const MODULE_CHANGED: &str = "module_changed";

/// Why nothing may run or move with `module` on the head, if so.
pub fn unusable_module(module: crate::identity::HeadModule) -> Option<DeviceError> {
    use crate::identity::HeadModule;
    match module {
        HeadModule::NoModule => Some(DeviceError::Refused(NO_MODULE)),
        HeadModule::Unknown(code) => Some(DeviceError::UnknownModule(code)),
        _ => None,
    }
}

/// The refusals of a blade's frame and job, one for each thing to put right.
pub const CARRIAGE_NOT_FITTED: &str = "carriage_not_fitted";
pub const CARRIAGE_NOT_LOCKED: &str = "carriage_not_locked";
pub const CARRIAGE_FAULT: &str = "carriage_fault";
/// The refusal of a cut while the machine has not named the blade.
pub const BLADE_NOT_READ: &str = "blade_not_read";
/// The refusal of a job while its blade is not in the carriage.
pub const CUTTING_BLADE_NOT_FITTED: &str = "cutting_blade_not_fitted";
pub const ROTARY_BLADE_NOT_FITTED: &str = "rotary_blade_not_fitted";
/// The refusals of a print and of the ink test, one for each thing to put right.
pub const INKJET_NOT_FITTED: &str = "inkjet_not_fitted";
pub const INKJET_NOT_LOCKED: &str = "inkjet_not_locked";
pub const INKJET_FAULT: &str = "inkjet_fault";
pub const INKJET_CABLE: &str = "inkjet_cable";
/// What to say when the head does not hold what a job needs.
pub fn not_fitted(place: lasercraft_plan::job_archive::LaserPlace) -> &'static str {
    use lasercraft_plan::job_archive::LaserPlace;
    match place {
        LaserPlace::Laser => LASER_MODULE_REQUIRED,
        LaserPlace::Blade(blade) => blade_not_fitted(blade),
        LaserPlace::Inkjet => INKJET_NOT_FITTED,
    }
}
pub fn blade_not_fitted(blade: lasercraft_plan::carriage_blade::CarriageBlade) -> &'static str {
    use lasercraft_plan::carriage_blade::CarriageBlade;
    match blade {
        CarriageBlade::Cutting => CUTTING_BLADE_NOT_FITTED,
        CarriageBlade::Rotary => ROTARY_BLADE_NOT_FITTED,
    }
}

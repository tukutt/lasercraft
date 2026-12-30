//! The magnetic cap of the print head. The machine does not say whether it is
//! on, so the person at the machine does; nothing is printed before, and the
//! app keeps saying that it is off until it is back.
use super::*;
use crate::job_archive::LaserPlace;

/// What to do before the head prints.
pub const CAP_OFF_TEXT: &str = "Take the magnetic cap off the print head by hand and put it in its place on the support. Then confirm.";
/// What to do before Home with the inkjet module.
pub const CLEAR_BED_TEXT: &str = "The head will move across the bed to its zero point. How high it goes with the inkjet module is not known, so clear the bed: nothing may stand higher than the support. Take the magnetic cap off the print head by hand and put it in its place on the support. Nothing may touch the print head. Then confirm.";
/// What to do after it.
pub const CAP_BACK_TEXT: &str =
    "Put the cap back on the print head by hand now. Ink dries in an open head.";
pub const CAP_STOPPED_TEXT: &str = "The print did not reach its end, so the print head may not have its cap. Once the machine stands still, put the cap back by hand: ink dries in an open head.";

#[derive(Default)]
pub(super) struct InkCap {
    /// The prepared job the cap was taken off for.
    confirmed: Option<String>,
    /// Since when the cap is off.
    off: Option<CapOff>,
}

enum CapOff {
    Print {
        attempt: u64,
        epoch: u64,
    },
    /// The attempt of an ink test or of Home.
    Move(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapStatus {
    /// The head prints or is about to.
    InUse,
    /// The print ended: the cap goes back on.
    PutBack,
    /// It was cancelled, failed or was lost, and may have stopped anywhere.
    MayBeOpen,
}
impl CapStatus {
    /// What to tell the person at the machine.
    pub fn text(self) -> Option<&'static str> {
        match self {
            Self::InUse => None,
            Self::PutBack => Some(CAP_BACK_TEXT),
            Self::MayBeOpen => Some(CAP_STOPPED_TEXT),
        }
    }
}

impl SessionState {
    /// Refuses a print until the cap was taken off for it.
    pub(super) fn check_ink_cap(&self, candidate: &PreparedUpload) -> Result<(), ActionError> {
        let id = &candidate.summary().candidate_id;
        if candidate.place() == LaserPlace::Inkjet
            && self.job.ink_cap.confirmed.as_ref() != Some(id)
        {
            return Err(ActionError::new("ink_cap", CAP_OFF_TEXT));
        }
        Ok(())
    }

    pub(super) fn ink_sent(&mut self, place: LaserPlace, attempt: u64, epoch: u64) {
        if place == LaserPlace::Inkjet {
            self.job.ink_cap = InkCap {
                confirmed: None,
                off: Some(CapOff::Print { attempt, epoch }),
            };
        }
    }

    pub(super) fn cap_taken_off(&mut self, id: String) {
        self.job.ink_cap = InkCap {
            confirmed: None,
            off: Some(CapOff::Move(id)),
        };
    }

    fn cap_status(&self, device: &DeviceService) -> Option<CapStatus> {
        let (attempt, epoch) = match self.job.ink_cap.off.as_ref()? {
            CapOff::Print { attempt, epoch } => (*attempt, *epoch),
            CapOff::Move(id) => {
                let distance = &self.job.preparation_distance;
                let moving = distance.attempt_running()
                    && (distance.attempt.as_ref()).is_some_and(|attempt| attempt.id == *id);
                return Some(if moving {
                    CapStatus::InUse
                } else {
                    CapStatus::PutBack
                });
            }
        };
        let processing = (device.processing_status())
            .filter(|status| (status.attempt_id, status.connection_epoch) == (attempt, epoch));
        let upload = (device.upload_status()).filter(|status| status.attempt_id == attempt);
        let connection = device.connection_snapshot();
        let connected = connection.state == ConnectionState::Connected && connection.epoch == epoch;
        Some(
            match processing.as_ref().map(|status| status.state.as_str()) {
                Some("finished") => CapStatus::PutBack,
                Some("stopped" | "unknown" | "interrupted") => CapStatus::MayBeOpen,
                _ if !connected => CapStatus::MayBeOpen,
                Some(_) => CapStatus::InUse,
                None => {
                    use crate::upload_attempt::UploadAttemptOutcome as O;
                    match upload.map(|upload| upload.outcome) {
                        Some(None | Some(O::Transferred | O::Configured)) => CapStatus::InUse,
                        _ => CapStatus::MayBeOpen,
                    }
                }
            },
        )
    }
}

impl SessionHandle {
    /// The person at the machine took the cap off for the prepared print.
    pub fn confirm_cap_off(&self, document_id: &str, revision: u64) -> Result<(), ActionError> {
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let candidate = (state.job.upload_candidate.as_ref())
            .filter(|candidate| candidate.place() == LaserPlace::Inkjet)
            .map(|candidate| candidate.summary().candidate_id)
            .ok_or_else(|| ActionError::new("stale_upload_candidate", "Prepare the print first"))?;
        state.job.ink_cap.confirmed = Some(candidate);
        Ok(())
    }

    /// The person at the machine put the cap back on.
    pub fn confirm_cap_back(&self) -> Result<(), ActionError> {
        let mut state = self.state();
        if state.cap_status(&self.device) == Some(CapStatus::InUse) {
            return Err(ActionError::new(
                "device_busy",
                "The print head is still in use. Put the cap back once it has finished.",
            ));
        }
        state.job.ink_cap.off = None;
        Ok(())
    }

    pub fn ink_cap_status(&self) -> Option<CapStatus> {
        self.state().cap_status(&self.device)
    }

    /// The same for the window, which never waits: `None` while the session is
    /// busy.
    pub fn try_ink_cap_status(&self) -> Option<Option<CapStatus>> {
        Some(self.state.try_lock()?.cap_status(&self.device))
    }

    /// Whether the prepared job `id` prints and waits for the cap.
    pub fn ink_cap_needed(&self, id: &str) -> bool {
        let state = self.state();
        (state.job.upload_candidate.as_ref())
            .filter(|candidate| candidate.summary().candidate_id == id)
            .is_some_and(|candidate| state.check_ink_cap(candidate).is_err())
    }
}

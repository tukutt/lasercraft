//! Jobs whose connection was lost before their end was known. The machine may
//! still be running one, so it gets no new work until it has reported, on a
//! later connection, that it is idle. This outlives the app: the machine's
//! certificate pin is stored from the moment a job is sent until its end.
use super::*;
use crate::device_error::JOB_NOT_CONFIRMED;
use crate::transport::upload_session::processing_state;

/// What the app knows about a job it can no longer follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostJob {
    /// The upload attempt; absent for a job sent before the app was restarted.
    pub attempt_id: Option<u64>,
    /// The machine's last report on the current connection: `prepared`,
    /// `working`, `paused`, `finished`, `idle` or `unknown`.
    pub report: Option<&'static str>,
    /// The machine's own word for that state.
    pub mode: Option<String>,
}

impl LostJob {
    fn new(attempt_id: Option<u64>) -> Self {
        Self {
            attempt_id,
            report: None,
            mode: None,
        }
    }
    /// The machine has said that it is idle, so it may get new work.
    pub fn settled(&self) -> bool {
        self.report == Some("idle")
    }
}

/// The lost jobs of each machine, by certificate pin. The latest one counts.
#[derive(Default)]
pub(super) struct LostJobs(Vec<(String, LostJob)>);

impl State {
    fn pin(&self) -> Option<&str> {
        self.profile.as_ref().map(|p| p.leaf_sha256.as_str())
    }

    /// The lost job of the machine now chosen.
    pub(super) fn lost_job(&self) -> Option<&LostJob> {
        let pin = self.pin()?;
        let mut jobs = self.lost_jobs.0.iter();
        jobs.find(|(of, _)| of == pin).map(|(_, job)| job)
    }

    /// Refuses anything that would move the machine or fire its laser.
    pub(super) fn require_no_lost_job(&self) -> Result<(), DeviceError> {
        match self.lost_job() {
            Some(job) if !job.settled() => Err(Refused(JOB_NOT_CONFIRMED)),
            _ => Ok(()),
        }
    }

    /// Whether the shown upload is a job recorded as lost: nothing here still
    /// waits for its end.
    pub(super) fn upload_lost(&self) -> bool {
        self.upload.as_ref().is_some_and(|upload| {
            let jobs = &self.lost_jobs.0;
            (jobs.iter()).any(|(_, job)| job.attempt_id == Some(upload.attempt_id))
        })
    }

    /// Call before the upload's phase is overwritten. A job can only run once
    /// its configuration may have reached the machine. A configure-only upload
    /// is over at that point: nothing follows it, so nothing is lost.
    pub(super) fn job_may_run(&self) -> bool {
        use crate::transport::upload_session::CompletionPolicy as Policy;
        self.upload
            .as_ref()
            .is_some_and(|upload| match upload.phase {
                UploadAttemptPhase::Configuring => true,
                UploadAttemptPhase::Configured => upload.completion_policy != Policy::Configure,
                _ => false,
            })
            || self
                .upload_control
                .as_ref()
                .is_some_and(|control| control.processing_snapshot().is_some())
    }

    pub(super) fn lose_job(&mut self) {
        let attempt = self.upload.as_ref().map(|upload| upload.attempt_id);
        if let Some(pin) = self.pin().map(str::to_owned) {
            self.lost_jobs.0.retain(|(of, _)| *of != pin);
            self.lost_jobs.0.push((pin, LostJob::new(attempt)));
        }
    }

    /// New work was admitted, so the earlier job is history.
    pub(super) fn forget_lost_job(&mut self) {
        if let Some(pin) = self.pin().map(str::to_owned) {
            self.lost_jobs.0.retain(|(of, _)| *of != pin);
        }
    }

    /// What the machine said before a connection ended says nothing now.
    pub(super) fn expire_machine_report(&mut self) {
        for (_, job) in &mut self.lost_jobs.0 {
            if !job.settled() {
                *job = LostJob::new(job.attempt_id);
            }
        }
    }

    pub(super) fn machine_reported(&mut self, runtime: &PublicRuntime) {
        let Some(pin) = self.pin().map(str::to_owned) else {
            return;
        };
        for (_, job) in self.lost_jobs.0.iter_mut().filter(|(of, _)| *of == pin) {
            if !job.settled() {
                let state = processing_state(runtime.mode.as_deref(), runtime.sub_mode.as_deref());
                job.report = Some(state);
                job.mode = runtime.mode.clone();
            }
        }
    }

    /// The machines a restart must still be careful with.
    pub(super) fn unconfirmed_machines(&self) -> Vec<String> {
        let mut pins: Vec<String> = (self.lost_jobs.0.iter())
            .filter(|(_, job)| !job.settled())
            .map(|(pin, _)| pin.clone())
            .collect();
        let sending = self
            .in_flight
            .is_some_and(|flight| flight.kind == PendingOperation::Upload);
        if sending && let Some(pin) = self.pin().map(str::to_owned) {
            pins.push(pin);
        }
        pins.sort();
        pins.dedup();
        pins
    }
}

impl DeviceService {
    /// Brings the stored list in line. Never call it with the state locked.
    pub(super) fn store_unconfirmed_jobs(&self) {
        // Held over the write, so that an older list never replaces a newer.
        let mut stored = self.unconfirmed_jobs.lock();
        let (database, pins) = {
            let state = self.lock_state();
            (
                state.remembered_database.clone(),
                state.unconfirmed_machines(),
            )
        };
        let Some(database) = database else { return };
        if *stored == pins {
            return;
        }
        match crate::application_storage::save_unconfirmed_jobs(&database, &pins) {
            Ok(()) => *stored = pins,
            Err(error) => eprintln!("Could not store the unconfirmed job: {error}"),
        }
    }

    /// Application startup: jobs that had no known end when the app closed.
    pub(super) fn restore_unconfirmed_jobs(&self, database: &Path) -> anyhow::Result<()> {
        let pins = crate::application_storage::unconfirmed_jobs(database)?;
        *self.unconfirmed_jobs.lock() = pins.clone();
        let mut state = self.lock_state();
        for pin in pins {
            if state.lost_jobs.0.iter().all(|(of, _)| *of != pin) {
                state.lost_jobs.0.push((pin, LostJob::new(None)));
            }
        }
        Ok(())
    }

    /// The certificate pin of the chosen machine: which one it is, without its
    /// serial number or address.
    pub(crate) fn machine_pin(&self) -> Option<String> {
        self.lock_state().pin().map(str::to_owned)
    }

    /// Whether the machine must first report that it is idle.
    pub fn awaits_idle_report(&self) -> bool {
        self.lock_state().require_no_lost_job().is_err()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::guest_setup;
    use super::*;

    fn review_checks() -> crate::session::LocalPhysicalUploadChecks {
        crate::session::LocalPhysicalUploadChecks {
            unchanged_setup: true,
            attended: true,
            cover_and_key: true,
            baseplate_and_riser: true,
            extraction: true,
            stop_access: true,
        }
    }

    fn runtime(mode: &str, sub_mode: &str) -> PublicRuntime {
        PublicRuntime {
            mode: Some(mode.into()),
            sub_mode: Some(sub_mode.into()),
            cpu_temperature_raw: None,
        }
    }

    /// A job sent and never seen to end holds the machine back after a
    /// restart, a crash included, until that machine reports that it is idle.
    #[test]
    fn a_job_without_a_known_end_outlives_the_app() {
        let directory =
            std::path::PathBuf::from("target").join(format!("lost-job-{}", rand::random::<u64>()));
        let database = directory.join("library.sqlite3");
        // The app as started on that database, with `pin`'s machine chosen.
        let start = |pin: &str| {
            let owner = DeviceOwner::new(None);
            let device = owner.client();
            device.lock_state().remembered_database = Some(database.clone());
            device.restore_unconfirmed_jobs(&database).unwrap();
            let mut setup = guest_setup();
            setup.leaf_sha256 = pin.to_owned();
            device.configure_guest(setup, 0).unwrap();
            (owner, device)
        };
        let pin = guest_setup().leaf_sha256;
        let other = "cd".repeat(32);

        let (owner, device) = start(&pin);
        assert!(!device.awaits_idle_report());
        // What the owner stores just before it sends a job; then it is killed.
        device.lock_state().in_flight = Some(InFlight {
            kind: PendingOperation::Upload,
            generation: 1,
            attempt_id: 1,
            owner_token: None,
            epoch: 1,
        });
        device.store_unconfirmed_jobs();
        drop(owner);

        // Another machine is not concerned, and its reports settle nothing.
        let (owner, device) = start(&other);
        assert!(!device.awaits_idle_report());
        device.lock_state().machine_reported(&runtime("P_IDLE", ""));
        device.store_unconfirmed_jobs();
        drop(owner);

        let (owner, device) = start(&pin);
        assert!(device.awaits_idle_report());
        for (mode, sub_mode, report) in [
            ("Work", "workReady", "prepared"),
            ("Work", "working", "working"),
            ("Work", "workPause", "paused"),
            ("P_WORK_DONE", "", "finished"),
            ("P_ERROR", "", "unknown"),
            ("P_SLEEP", "", "unknown"),
        ] {
            let mut state = device.lock_state();
            state.machine_reported(&runtime(mode, sub_mode));
            assert_eq!(state.lost_job().unwrap().report, Some(report));
            assert_eq!(
                state.require_no_lost_job(),
                Err(Refused(JOB_NOT_CONFIRMED)),
                "{mode}"
            );
            // A connection that ends takes its report along.
            state.expire_machine_report();
            assert_eq!(state.lost_job().unwrap().report, None);
        }
        device.store_unconfirmed_jobs();
        drop(owner);

        let (owner, device) = start(&pin);
        assert!(device.awaits_idle_report());
        device.lock_state().machine_reported(&runtime("P_IDLE", ""));
        assert!(!device.awaits_idle_report());
        // It said so: a connection lost later does not take that back.
        device.lock_state().expire_machine_report();
        assert!(!device.awaits_idle_report());
        device.store_unconfirmed_jobs();
        drop(owner);
        let (owner, device) = start(&pin);
        assert!(!device.awaits_idle_report());
        drop(owner);
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// A frame and a job already prepared, with the attended review given
    /// before the loss, are refused too, until the machine is idle.
    #[test]
    fn a_prepared_frame_or_job_waits_for_the_idle_report() {
        let refused = Some(JOB_NOT_CONFIRMED.to_owned());
        let (owner, device, candidate, _receiver) =
            crate::session::SessionHandle::physical_frame_fixture_for_test();
        let handle = owner.client();
        let summary = candidate.summary();
        let begin = || {
            let reply = handle.begin_frame("frame", &summary.document_id, summary.revision, 1);
            reply.err().map(|error| error.code.to_string())
        };
        device.lock_state().lose_job();
        assert_eq!(begin(), refused);
        device
            .lock_state()
            .machine_reported(&runtime("Work", "working"));
        assert_eq!(begin(), refused);
        device.lock_state().machine_reported(&runtime("P_IDLE", ""));
        assert_ne!(begin(), refused);

        let (owner, device, _candidate, _receiver) =
            crate::session::SessionHandle::physical_upload_fixture_for_test();
        let handle = owner.client();
        let checks = review_checks();
        let accessories = crate::job::PlanarAccessories::neutral();
        let review = handle
            .review_upload_accessories_now("candidate", 1, accessories, checks)
            .unwrap();
        let _token = review.withdrawal_token();
        handle
            .arm_reviewed_upload(review, std::time::Duration::from_secs(30))
            .unwrap();
        let begin = || {
            let policy = crate::transport::upload_session::CompletionPolicy::Configure;
            let reply = handle.begin_upload("candidate", "document", 7, 1, policy);
            reply.err().map(|error| error.code.to_string())
        };
        device.lock_state().lose_job();
        assert_eq!(begin(), refused);
        device.lock_state().machine_reported(&runtime("P_IDLE", ""));
        assert_ne!(begin(), refused);
    }

    /// Only a job that may have reached the machine, and whose end is still
    /// awaited, is lost with its connection.
    #[test]
    fn a_job_is_lost_once_it_may_run_and_is_followed() {
        use crate::transport::upload_session::CompletionPolicy as Policy;
        use UploadAttemptPhase as Phase;
        let (owner, device, _candidate, _receiver) =
            crate::session::SessionHandle::physical_upload_fixture_for_test();
        let handle = owner.client();
        let checks = review_checks();
        let accessories = crate::job::PlanarAccessories::neutral();
        let review = handle
            .review_upload_accessories_now("candidate", 1, accessories, checks)
            .unwrap();
        let _token = review.withdrawal_token();
        handle
            .arm_reviewed_upload(review, std::time::Duration::from_secs(30))
            .unwrap();
        handle
            .begin_upload("candidate", "document", 7, 1, Policy::Configure)
            .unwrap();
        for (phase, policy, may_run) in [
            (Phase::Opening, Policy::PhysicalProcess, false),
            (Phase::Configuring, Policy::Configure, true),
            (Phase::Configuring, Policy::PhysicalProcess, true),
            (Phase::Configured, Policy::PhysicalProcess, true),
            (Phase::Configured, Policy::Configure, false),
        ] {
            let mut state = device.lock_state();
            let upload = state.upload.as_mut().unwrap();
            (upload.phase, upload.completion_policy) = (phase, policy);
            assert_eq!(state.job_may_run(), may_run, "{phase:?} {policy:?}");
        }
    }
}

//! A design that needs a change of tool, done as one ordinary job for each
//! step. The person at the machine starts every job with its own button;
//! nothing here starts one, and nothing waits inside a running program.
use super::*;
use crate::carriage_blade::CarriageBlade;
use crate::tool::{Tool, ToolRun, ToolStep};
use crate::upload_attempt::UploadAttemptOutcome;
use lasercraft_xtool::device_details::DeviceDetails;
use lasercraft_xtool::identity::HeadModule;

/// The steps of one design, from the first one prepared to the last one done.
pub(super) struct StepSequence {
    document_id: String,
    /// What every step is made from. Another design never continues it.
    design: Arc<Document>,
    steps: Vec<ToolStep>,
    done: Vec<bool>,
    current: usize,
    /// The connection on which the tools for `current` were confirmed. The
    /// first step needs none: its job reads the tools before it is sent.
    confirmed: Option<u64>,
    candidate: Option<String>,
    attempt: Option<(u64, u64)>,
    stopped: Option<StepStop>,
}

/// Why a step did not finish.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct StepStop {
    /// `not_sent`, `cancelled` or `unknown`.
    pub reason: &'static str,
    /// The machine may have done a part of it.
    pub begun: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepsPhase {
    /// The current step can be prepared and sent.
    Ready,
    /// Its job is with the machine.
    Running,
    /// Its tools must be confirmed first.
    ChangeTool,
    /// It was refused, cancelled or lost; confirming goes on with it.
    Stopped,
    /// The design is not the one the first steps were made from.
    DesignChanged,
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct StepStatus {
    /// Its place, 1 first.
    pub number: usize,
    pub tools: Vec<Tool>,
    /// The tools to fit before it.
    pub fit: Vec<Tool>,
    pub images: bool,
    /// The names of its layers, in the order they run.
    pub layers: Vec<String>,
    pub done: bool,
}

/// The steps of the active design, for every client.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ProcessSteps {
    pub phase: StepsPhase,
    /// The step to do now, 1 first; the last one once all are done.
    pub current: usize,
    pub steps: Vec<StepStatus>,
    /// How many times the machine needs another tool, after the first step.
    pub changes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<StepStop>,
}

impl ProcessSteps {
    pub fn step(&self) -> &StepStatus {
        &self.steps[self.current - 1]
    }
}

pub const STEPS_DESIGN_CHANGED_TEXT: &str = "The design changed after its first steps were made. Undo the change to go on, or start again from step 1 with new material.";
pub const STEPS_CONFIRM_TEXT: &str =
    "Fit the tools for this step and confirm them before going on. Do not move the material.";
pub const STEPS_FINISHED_TEXT: &str =
    "Every step of this design is done. Choose a step to do it again.";

fn status_of(design: &Document, steps: &[ToolStep], done: &[bool]) -> Vec<StepStatus> {
    (steps.iter().zip(done).enumerate())
        .map(|(index, (step, done))| StepStatus {
            number: index + 1,
            tools: step.runs.iter().map(|run| run.tool).collect(),
            fit: step.fit.clone(),
            images: step.runs.iter().any(|run| run.images),
            layers: (step.runs.iter())
                .flat_map(|run| &run.layers)
                .map(|layer| design.layer_title(*layer))
                .collect(),
            done: *done,
        })
        .collect()
}

/// Refuses the head as it was just read unless it holds the step's tools. The
/// machine reports a lock only for what is in the carriage's place; whether a
/// pen or the fine-point blade is pushed home is not known.
fn check_head(step: &ToolStep, head: &DeviceDetails) -> Result<(), ActionError> {
    let refuse = |code: &'static str, text: String| Err(ActionError::new(code, text));
    let wanted = step.carriage_tool().unwrap_or(Tool::Laser);
    let name = wanted.label().to_lowercase();
    let code = head.head_module.and_then(HeadModule::from_code);
    let found = match code {
        Some(HeadModule::Carriage) => {
            (head.carriage_tool.and_then(HeadModule::from_code)).or(Some(HeadModule::Carriage))
        }
        found => found,
    };
    let right = match (found, wanted) {
        (Some(HeadModule::CuttingBlade), Tool::CuttingBlade)
        | (Some(HeadModule::RotaryBlade), Tool::RotaryBlade) => true,
        (Some(found), Tool::Laser) => found.is_laser(),
        _ => false,
    };
    if !right {
        return match found {
            Some(found) => refuse(
                "wrong_tool",
                format!(
                    "The {} is fitted. Fit the {name} in its place, then confirm again.",
                    module_name(found)
                ),
            ),
            None => refuse(
                "wrong_tool",
                format!("The machine does not report the {name}. Fit it, then confirm again."),
            ),
        };
    }
    match (head.head_locked, head.head_error) {
        (Some(false), _) => {
            return refuse(
                "tool_not_locked",
                format!(
                    "The {name} is not locked in place. Push it in until it clicks, then confirm again."
                ),
            );
        }
        (Some(true), Some(0)) => {}
        (Some(true), Some(_)) => {
            return refuse(
                "tool_error",
                format!(
                    "The machine reports a fault with the {name}. Take it out and put it back, then confirm again."
                ),
            );
        }
        _ => {
            return refuse(
                "tool_lock_unknown",
                format!(
                    "The machine did not say whether the {name} is locked in place. Take it out and put it back, then confirm again."
                ),
            );
        }
    }
    let Some(beside) = (step.runs.iter())
        .map(|run| run.tool)
        .find(|tool| tool.beside_carriage())
    else {
        return Ok(());
    };
    let fitted = match head.head_tool {
        Some(42) => Some(Tool::Pen),
        Some(43) => Some(Tool::FineBlade),
        Some(44) => Some(Tool::HotFoilPen),
        _ => None,
    };
    let name = beside.label().to_lowercase();
    match fitted {
        Some(tool) if tool == beside => Ok(()),
        Some(tool) => refuse(
            "wrong_tool",
            format!(
                "The {} is fitted. Fit the {name} in its place, then confirm again.",
                tool.label().to_lowercase()
            ),
        ),
        None => refuse(
            "wrong_tool",
            format!("The machine does not report the {name}. Fit it, then confirm again."),
        ),
    }
}

fn module_name(module: HeadModule) -> &'static str {
    match module {
        HeadModule::Laser10W | HeadModule::Laser20W => "laser",
        HeadModule::FoilTransferTip => "foil transfer tip",
        HeadModule::CuttingBlade => "cutting blade",
        HeadModule::RotaryBlade => "rotary blade",
        HeadModule::Carriage => "empty multi-function module",
        HeadModule::Inkjet => "inkjet module",
    }
}

impl SessionState {
    /// The sequence of the design as it is now, if it was started.
    fn sequence(&self) -> Option<&StepSequence> {
        (self.job.steps.as_ref())
            .filter(|steps| steps.document_id == self.document.document_id)
            .filter(|steps| {
                // The same allocation until the first edit: nothing to compare.
                let design = self.document.controller.shared_document();
                Arc::ptr_eq(&steps.design, design) || *steps.design == **design
            })
    }

    /// The step to do now: the first one until a sequence says otherwise.
    pub(super) fn current_step(&self) -> Option<ToolStep> {
        match self.sequence() {
            Some(steps) => steps.steps.get(steps.current).cloned(),
            None => (self.document.controller.document().tool_steps().into_iter()).next(),
        }
    }

    /// The runs of the step to prepare, once nothing stands in its way. The
    /// first call for a design with several steps starts its sequence.
    pub(super) fn step_to_prepare(
        &mut self,
        epoch: u64,
        repeat: bool,
    ) -> Result<Option<Vec<ToolRun>>, ActionError> {
        let design = self.document.controller.prepared_source_arc();
        let id = &self.document.document_id;
        let begun = (self.job.steps.as_ref()).is_some_and(|steps| {
            steps.document_id == *id && (steps.done.contains(&true) || steps.stopped.is_some())
        });
        let same = self.sequence().is_some();
        if begun && !same {
            return Err(ActionError::new(
                "steps_design_changed",
                STEPS_DESIGN_CHANGED_TEXT,
            ));
        }
        if !same {
            let steps = design.tool_steps();
            self.job.steps = (steps.len() > 1).then(|| StepSequence {
                document_id: id.clone(),
                done: vec![false; steps.len()],
                steps,
                design,
                current: 0,
                confirmed: None,
                candidate: None,
                attempt: None,
                stopped: None,
            });
        }
        let Some(steps) = self.job.steps.as_ref() else {
            return Ok(None);
        };
        if steps.attempt.is_some() {
            return Err(ActionError::new(
                "step_running",
                "The job of this step is still with the machine",
            ));
        }
        if steps.done.iter().all(|done| *done) || repeat {
            return Err(ActionError::new("steps_finished", STEPS_FINISHED_TEXT));
        }
        let first = steps.current == 0 && !steps.done.contains(&true) && steps.stopped.is_none();
        if !first && steps.confirmed != Some(epoch) {
            return Err(ActionError::new("tool_change_needed", STEPS_CONFIRM_TEXT));
        }
        Ok(Some(steps.steps[steps.current].runs.clone()))
    }

    pub(super) fn step_prepared(&mut self, candidate: &str) {
        if let Some(steps) = self.job.steps.as_mut() {
            steps.candidate = Some(candidate.to_owned());
        }
    }

    /// Refuses a job that is not the prepared one of the current step.
    pub(super) fn check_step_candidate(
        &self,
        candidate: &str,
        epoch: u64,
    ) -> Result<(), ActionError> {
        if self.document.controller.document().tool_steps().len() < 2 {
            return Ok(());
        }
        let current = self.sequence().is_some_and(|steps| {
            steps.attempt.is_none()
                && steps.candidate.as_deref() == Some(candidate)
                && steps.confirmed.is_none_or(|confirmed| confirmed == epoch)
        });
        if current {
            Ok(())
        } else {
            Err(ActionError::new("tool_change_needed", STEPS_CONFIRM_TEXT))
        }
    }

    pub(super) fn step_sent(&mut self, attempt: u64, epoch: u64) {
        if let Some(steps) = self.job.steps.as_mut() {
            steps.attempt = Some((attempt, epoch));
            steps.candidate = None;
            steps.confirmed = None;
            steps.stopped = None;
        }
    }

    /// Take over what became of the job of the current step. Only the
    /// machine's own report of a finished job finishes a step.
    pub(super) fn settle_steps(&mut self, device: &DeviceService) {
        let Some((attempt, epoch)) = (self.job.steps.as_ref()).and_then(|steps| steps.attempt)
        else {
            return;
        };
        let processing = (device.processing_status())
            .filter(|status| (status.attempt_id, status.connection_epoch) == (attempt, epoch));
        let upload = (device.upload_status()).filter(|status| status.attempt_id == attempt);
        let connection = device.connection_snapshot();
        let connected = connection.state == ConnectionState::Connected && connection.epoch == epoch;
        let begun = processing.is_some();
        let state = processing.as_ref().map(|status| status.state.as_str());
        let stop = |reason| Some(StepStop { reason, begun });
        let stopped = match state {
            Some("finished") => None,
            Some("stopped") => stop("cancelled"),
            // Idle without a report of the end does not prove completion.
            Some("unknown" | "interrupted") => stop("unknown"),
            Some(_) if connected => return,
            Some(_) => stop("unknown"),
            None => match upload.as_ref() {
                // Sent, and the machine has not said more yet.
                Some(upload)
                    if connected
                        && matches!(
                            upload.outcome,
                            None | Some(
                                UploadAttemptOutcome::Transferred
                                    | UploadAttemptOutcome::Configured
                            )
                        ) =>
                {
                    return;
                }
                Some(upload)
                    if matches!(
                        upload.outcome,
                        Some(
                            UploadAttemptOutcome::CancelledBeforeSend
                                | UploadAttemptOutcome::AbortAcknowledged
                                | UploadAttemptOutcome::PeerRejected
                                | UploadAttemptOutcome::Failed
                        )
                    ) =>
                {
                    stop("not_sent")
                }
                _ => Some(StepStop {
                    reason: "unknown",
                    begun: true,
                }),
            },
        };
        let steps = self.job.steps.as_mut().expect("attempt of a sequence");
        steps.attempt = None;
        if stopped.is_none() {
            steps.done[steps.current] = true;
            if let Some(next) = steps.done.iter().position(|done| !done) {
                steps.current = next;
            }
        }
        steps.stopped = stopped;
        self.settle_tool_distance();
    }

    fn steps_status(&self) -> Option<ProcessSteps> {
        let document = self.document.controller.document();
        let changes = |steps: &[ToolStep]| {
            (steps.iter().skip(1))
                .filter(|step| !step.fit.is_empty())
                .count()
        };
        let started = (self.job.steps.as_ref())
            .filter(|steps| steps.document_id == self.document.document_id);
        let touched = started.filter(|steps| {
            steps.attempt.is_some() || steps.stopped.is_some() || steps.done.contains(&true)
        });
        let Some(steps) = self.sequence().or(touched) else {
            let steps = document.tool_steps();
            return (steps.len() > 1).then(|| ProcessSteps {
                phase: StepsPhase::Ready,
                current: 1,
                steps: status_of(document, &steps, &vec![false; steps.len()]),
                changes: changes(&steps),
                stopped: None,
            });
        };
        let phase = if steps.attempt.is_some() {
            StepsPhase::Running
        } else if steps.done.iter().all(|done| *done) {
            StepsPhase::Finished
        } else if self.sequence().is_none() {
            StepsPhase::DesignChanged
        } else if steps.confirmed.is_some() {
            StepsPhase::Ready
        } else if steps.stopped.is_some() {
            StepsPhase::Stopped
        } else if steps.done.contains(&true) {
            StepsPhase::ChangeTool
        } else {
            StepsPhase::Ready
        };
        Some(ProcessSteps {
            phase,
            current: steps.current + 1,
            steps: status_of(&steps.design, &steps.steps, &steps.done),
            changes: changes(&steps.steps),
            stopped: steps.stopped.clone(),
        })
    }
}

impl SessionHandle {
    /// The steps of the active design, or `None` when one job does all of it.
    pub fn process_steps(&self) -> Option<ProcessSteps> {
        let mut state = self.state();
        state.settle_steps(&self.device);
        state.steps_status()
    }

    /// The same for the window, which never waits: `None` while the session is
    /// busy.
    pub fn try_process_steps(&self) -> Option<Option<ProcessSteps>> {
        let mut state = self.state.try_lock()?;
        state.settle_steps(&self.device);
        Some(state.steps_status())
    }

    /// The person at the machine says the tools for `number` are fitted. The
    /// machine is read again now, and only a head that holds them, locked and
    /// without a fault, lets the step be prepared. Nothing is started.
    pub fn confirm_process_step(
        &self,
        document_id: &str,
        revision: u64,
        number: usize,
    ) -> Result<ProcessSteps, ActionError> {
        let step = {
            let mut state = self.state();
            Self::check_upload_source(&state, document_id, revision)?;
            state.settle_steps(&self.device);
            let status = state.steps_status();
            let phase = status.as_ref().map(|status| status.phase);
            if phase == Some(StepsPhase::DesignChanged) {
                return Err(ActionError::new(
                    "steps_design_changed",
                    STEPS_DESIGN_CHANGED_TEXT,
                ));
            }
            (state.sequence())
                .filter(|steps| {
                    steps.current + 1 == number
                        && steps.attempt.is_none()
                        && phase != Some(StepsPhase::Finished)
                })
                .map(|steps| steps.steps[steps.current].clone())
                .ok_or_else(|| ActionError::new("stale_step", "This is not the step to do now"))?
        };
        let connection = self.device.connection_snapshot();
        if connection.state != ConnectionState::Connected {
            return Err(ActionError::new(
                "device_not_connected",
                "The machine is not connected. Connect it, then confirm again.",
            ));
        }
        let head = self.read_fitted_tools(connection.epoch)?;
        check_head(&step, &head)?;
        // The connection knows the module it was made with: its power, its
        // calibration and its limits. Another one needs a new connection.
        self.device
            .require_module(step.carriage_tool().and_then(CarriageBlade::of))
            .map_err(|_| {
                ActionError::new(
                    "reconnect_needed",
                    "The right tool is fitted. Connect the machine again so that Lasercraft reads its calibration, then confirm again.",
                )
            })?;
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        let same = (state.sequence())
            .is_some_and(|steps| steps.current + 1 == number && steps.attempt.is_none());
        if !same || self.device.connection_snapshot().epoch != connection.epoch {
            return Err(ActionError::new(
                "stale_step",
                "This is not the step to do now",
            ));
        }
        // A laser taken out and put back does not sit where it was measured.
        if number > 1 && step.fit.contains(&Tool::Laser) {
            state.forget_laser_distance();
        }
        if let Some(steps) = state.job.steps.as_mut() {
            steps.confirmed = Some(connection.epoch);
        }
        state
            .steps_status()
            .ok_or_else(|| ActionError::new("stale_step", "This is not the step to do now"))
    }

    /// Go to a step by hand. A step already done, or begun and stopped, is
    /// only done again when `repeat` says so. Its tools are confirmed next.
    pub fn choose_process_step(
        &self,
        document_id: &str,
        revision: u64,
        number: usize,
        repeat: bool,
    ) -> Result<ProcessSteps, ActionError> {
        let stale = || ActionError::new("stale_step", "This is not the step to do now");
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        state.settle_steps(&self.device);
        let status = state.steps_status().ok_or_else(stale)?;
        if status.phase == StepsPhase::Running {
            return Err(ActionError::new(
                "step_running",
                "The job of this step is still with the machine",
            ));
        }
        let index = (number.checked_sub(1))
            .filter(|index| *index < status.steps.len())
            .ok_or_else(stale)?;
        let changed = status.phase == StepsPhase::DesignChanged;
        if changed && number != 1 {
            return Err(ActionError::new(
                "steps_design_changed",
                STEPS_DESIGN_CHANGED_TEXT,
            ));
        }
        // Starting again from step 1 does every finished step again.
        let again = status.steps[index].done
            || changed
            || (status.current == number && status.stopped.is_some_and(|stop| stop.begun));
        if again && !repeat {
            return Err(ActionError::new(
                "step_done",
                "This step was already done or begun. Say that it should be done again.",
            ));
        }
        state.job.upload_candidate = None;
        if changed || (status.phase == StepsPhase::Finished && number == 1) {
            state.job.steps = None;
        } else if let Some(steps) = state.job.steps.as_mut() {
            steps.done[index] = false;
            steps.current = index;
            steps.confirmed = None;
            steps.candidate = None;
        }
        state.settle_tool_distance();
        state.steps_status().ok_or_else(stale)
    }

    /// A fresh read of what is on the head.
    fn read_fitted_tools(&self, epoch: u64) -> Result<Arc<DeviceDetails>, ActionError> {
        let failed = || {
            ActionError::new(
                "tool_read_failed",
                "The machine did not say which tool is fitted. Check the connection, then confirm again.",
            )
        };
        let deadline = Instant::now() + Duration::from_secs(12);
        let attempt = loop {
            match self.device.begin_device_details_read(epoch) {
                Ok(attempt) => break attempt,
                Err(DeviceError::Busy) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return Err(failed()),
            }
        };
        loop {
            let read = (self.device.device_details_status())
                .filter(|read| read.attempt_id == attempt)
                .ok_or_else(failed)?;
            match read.result {
                Some(Ok(details)) => return Ok(details),
                Some(Err(_)) => return Err(failed()),
                None if Instant::now() >= deadline => return Err(failed()),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

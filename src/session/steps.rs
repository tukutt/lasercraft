//! A design that needs a change of tool, or the electrostatic mat put in or
//! taken out, done as one ordinary job for each
//! step. The person at the machine starts every job with its own button;
//! nothing here starts one, and nothing waits inside a running program.
use super::*;
use crate::application_storage::{move_step_runs, save_step_run, step_run, step_run_key};
use crate::job_archive::LaserPlace;
use crate::tool::{Tool, ToolRun, ToolStep};
use crate::upload_attempt::UploadAttemptOutcome;
use lasercraft_xtool::device_details::DeviceDetails;
use lasercraft_xtool::identity::{BladeUnread, HeadModule};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// A sheet of an open project.
type RunKey = (String, u64);

/// The sequences of the open projects, and where they are kept.
#[derive(Default)]
pub(super) struct StepRuns {
    /// The application's database; without one, closing forgets the steps.
    pub(super) database: Option<PathBuf>,
    /// `None` for a sheet that was looked up and has no sequence.
    runs: HashMap<RunKey, Option<StepSequence>>,
}

/// The steps of one design, from the first one prepared to the last one done.
struct StepSequence {
    /// What every step is made from. Another design never continues it.
    /// `None` for a design that is only known by its digest.
    design: Option<Arc<Document>>,
    digest: Option<String>,
    /// The revision found not to be the recorded design.
    other_revision: Option<u64>,
    steps: Vec<ToolStep>,
    list: Vec<StepStatus>,
    current: usize,
    /// The current step is made once more, although it was done.
    again: bool,
    /// The connection on which the tools for `current` were confirmed. The
    /// first step needs none: its job reads the tools before it is sent.
    confirmed: Option<u64>,
    candidate: Option<String>,
    attempt: Option<(u64, u64)>,
    /// The step as it was before its job was sent.
    before: Option<(StepState, bool)>,
    stopped: Option<StepStop>,
    /// Whether the electrostatic mat is in, by the step last confirmed or sent
    /// or by the machine's own word since; `None` while nobody has said.
    mat: Option<bool>,
    /// The material was lifted for the mat since its Distance was measured.
    lifted: bool,
    /// The certificate pin of the machine that makes it.
    machine: Option<String>,
    /// It was begun before the project was opened.
    recalled: bool,
    unreadable: bool,
    /// The stored record is behind.
    unsaved: bool,
    store_failed: bool,
}

/// What is known of a step. Only the machine's own report makes it `Done`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    ToDo,
    /// Cancelled at the machine, so a part of it may be made.
    Cancelled,
    /// Sent, and its end was never reported.
    Unknown,
    Done,
    /// Its end was not reported; a person saw on the piece that it is made.
    SeenDone,
}

impl StepState {
    /// Nothing is left to make.
    pub fn complete(self) -> bool {
        matches!(self, Self::Done | Self::SeenDone)
    }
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
    /// Its tools, and the electrostatic mat, must be confirmed first.
    ChangeTool,
    /// It was refused, cancelled or lost; confirming goes on with it.
    Stopped,
    /// The design is not the one the first steps were made from.
    DesignChanged,
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepStatus {
    /// Its place, 1 first.
    pub number: usize,
    pub tools: Vec<Tool>,
    /// The tools to fit before it.
    pub fit: Vec<Tool>,
    pub images: bool,
    /// The names of its layers, in the order they run.
    pub layers: Vec<String>,
    /// The material lies on the electrostatic mat for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub electrostatic_mat: bool,
    pub state: StepState,
    /// The machine reported its end.
    pub done: bool,
}

impl StepStatus {
    fn set(&mut self, state: StepState) {
        self.state = state;
        self.done = state == StepState::Done;
    }
}

/// What a person has to do about the electrostatic mat before a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatMove {
    PutIn,
    TakeOut,
    /// Nobody knows whether it is in now.
    MustBeIn,
    MustBeOut,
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
    /// How many times the electrostatic mat is put in or taken out.
    pub mat_changes: usize,
    /// What to do about the mat before the current step, when it waits for a
    /// person. The material has to be lifted for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mat: Option<MatMove>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<StepStop>,
    /// The steps were begun before the project was opened. Going on needs the
    /// word of a person that the material has not moved.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recalled: bool,
    /// What was recorded about the steps can't be read, so none is known.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreadable: bool,
    /// The last change could not be stored; closing the app would lose it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub not_stored: bool,
}

impl ProcessSteps {
    pub fn step(&self) -> &StepStatus {
        &self.steps[self.current - 1]
    }
}

pub const STEPS_DESIGN_CHANGED_TEXT: &str = "The design changed after its first steps were made. Undo the change to go on, or start again from step 1 with new material.";
pub const STEPS_CONFIRM_TEXT: &str =
    "Fit the tools for this step and confirm them before going on. Do not move the material.";
const STEPS_CONFIRM_MAT_TEXT: &str = "Put the electrostatic mat in or take it out as this step needs, fit its tools, and confirm before going on. Put the material back in exactly the same place.";
const MAT_IN_TEXT: &str = "The electrostatic mat is still in the machine. Take it out, put the material back in exactly the same place, then confirm again.";
const MAT_MISSING_TEXT: &str = "The machine does not report the electrostatic mat. Put it in, put the material back in exactly the same place, then confirm again.";
pub const STEPS_FINISHED_TEXT: &str =
    "Every step of this design is done. Choose a step to do it again.";

const MATERIAL_TEXT: &str = "Check the material first: these steps were begun before the project was opened. If it is in exactly the same place, say so and confirm again. If it is not, start again from step 1 with new material.";
const OTHER_MACHINE_TEXT: &str = "The first steps were made on another machine. Connect that one to go on, or start again from step 1 with new material.";
const NOT_STORED_TEXT: &str = "Lasercraft could not note that this step begins, so nothing was sent. Check the free disk space, then try again.";

fn status_of(design: &Document, steps: &[ToolStep], state: StepState) -> Vec<StepStatus> {
    (steps.iter().enumerate())
        .map(|(index, step)| StepStatus {
            number: index + 1,
            tools: step.runs.iter().map(|run| run.tool).collect(),
            fit: step.fit.clone(),
            images: step.runs.iter().any(|run| run.images),
            layers: (step.runs.iter())
                .flat_map(|run| &run.layers)
                .map(|layer| design.layer_title(*layer))
                .collect(),
            electrostatic_mat: step.on_mat(),
            state,
            done: state == StepState::Done,
        })
        .collect()
}

/// What the steps are made from: the artwork with its settings, and the way it
/// is split. The project's name is not part of it.
fn design_digest(design: &Document) -> String {
    let mut design = design.clone();
    design.name = None;
    let bytes = serde_json::to_vec(&(&design, design.tool_steps()))
        .expect("a document always has a JSON form");
    format!("{:x}", Sha256::digest(bytes))
}

/// A sequence as it is stored. A step is written as unknown before its job is
/// sent, and as done only after the machine has reported its end, so an app
/// that is killed at any moment never leaves an unfinished step as done.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StepRecord {
    version: u32,
    design: String,
    machine: Option<String>,
    current: usize,
    again: bool,
    steps: Vec<StepStatus>,
}

impl StepRecord {
    fn read(bytes: &[u8]) -> Option<Self> {
        let record: Self = serde_json::from_slice(bytes).ok()?;
        let steps = record.steps.iter().enumerate();
        (record.version == 1
            && record.current < record.steps.len()
            && steps.into_iter().all(|(index, step)| {
                step.number == index + 1 && step.done == (step.state == StepState::Done)
            }))
        .then_some(record)
    }
}

impl StepSequence {
    fn new(design: Arc<Document>, state: StepState) -> Self {
        let steps = design.tool_steps();
        let list = status_of(&design, &steps, state);
        let mut sequence = Self {
            design: Some(design),
            steps,
            ..Self::listed(list)
        };
        sequence.go_to(0);
        sequence
    }

    fn listed(list: Vec<StepStatus>) -> Self {
        Self {
            design: None,
            digest: None,
            other_revision: None,
            steps: Vec::new(),
            list,
            current: 0,
            again: false,
            confirmed: None,
            candidate: None,
            attempt: None,
            before: None,
            stopped: None,
            mat: None,
            lifted: false,
            machine: None,
            recalled: false,
            unreadable: false,
            unsaved: false,
            store_failed: false,
        }
    }

    fn recall(record: StepRecord) -> Self {
        let mut sequence = Self::listed(record.steps);
        sequence.digest = Some(record.design);
        sequence.machine = record.machine;
        sequence.recalled = true;
        sequence.go_to(record.current);
        sequence.again = record.again;
        sequence
    }

    fn record(&mut self) -> Vec<u8> {
        let design = self.design.as_ref();
        let digest = (self.digest)
            .get_or_insert_with(|| design_digest(design.expect("a design or its digest")));
        serde_json::to_vec(&StepRecord {
            version: 1,
            design: digest.clone(),
            machine: self.machine.clone(),
            current: self.current,
            again: self.again,
            steps: self.list.clone(),
        })
        .expect("a step record always has a JSON form")
    }

    fn state(&self) -> StepState {
        self.list[self.current].state
    }

    /// The material may already bear a part of the design.
    fn begun(&self) -> bool {
        self.list.iter().any(|step| step.state != StepState::ToDo)
    }

    fn touched(&self) -> bool {
        self.stopped.is_some() || self.begun()
    }

    fn finished(&self) -> bool {
        !self.again && self.list.iter().all(|step| step.state.complete())
    }

    /// Make `index` the step to do next, with what is known of it.
    fn go_to(&mut self, index: usize) {
        self.current = index;
        self.again = false;
        self.confirmed = None;
        self.candidate = None;
        let stop = |reason| {
            Some(StepStop {
                reason,
                begun: true,
            })
        };
        self.stopped = match self.state() {
            StepState::Cancelled => stop("cancelled"),
            StepState::Unknown => stop("unknown"),
            _ => None,
        };
    }

    /// The current step needs nothing more; go on to the first one that does.
    fn complete(&mut self, state: StepState) {
        self.list[self.current].set(state);
        self.again = false;
        self.stopped = None;
        if let Some(next) = (self.list.iter()).position(|step| !step.state.complete()) {
            self.go_to(next);
        }
    }

    /// Whether the electrostatic mat matters to this sequence: a step is made
    /// on it, or the machine reported one that has to come out.
    fn uses_mat(&self) -> bool {
        self.mat == Some(true) || self.list.iter().any(|step| step.electrostatic_mat)
    }

    /// What the current step asks of the mat; nothing when it stays as it is.
    fn mat_move(&self) -> Option<MatMove> {
        let wanted = self.list[self.current].electrostatic_mat;
        match (self.mat, wanted) {
            _ if !self.uses_mat() => None,
            (Some(now), _) if now == wanted => None,
            (Some(_), true) => Some(MatMove::PutIn),
            (Some(_), false) => Some(MatMove::TakeOut),
            (None, true) => Some(MatMove::MustBeIn),
            (None, false) => Some(MatMove::MustBeOut),
        }
    }

    fn confirm_first(&self) -> ActionError {
        let text = match self.mat_move() {
            Some(_) => STEPS_CONFIRM_MAT_TEXT,
            None => STEPS_CONFIRM_TEXT,
        };
        ActionError::new("tool_change_needed", text)
    }

    /// Whether every step is made from `design`.
    fn made_from(&self, design: &Arc<Document>) -> bool {
        // The same allocation until the first edit: nothing to compare.
        (self.design.as_ref()).is_some_and(|own| Arc::ptr_eq(own, design) || **own == **design)
    }
}

/// Refuses the head as it was just read unless it holds the step's tools. The
/// machine reports a lock only for what is in the carriage's place; whether a
/// pen or the fine-point blade is pushed home is not known.
/// `blade` is what the machine named in the multi-function module; it is only
/// asked when that is locked and without a fault.
fn check_head(
    step: &ToolStep,
    head: &DeviceDetails,
    blade: Option<Result<HeadModule, BladeUnread>>,
) -> Result<(), ActionError> {
    let refuse = |code: &'static str, text: String| Err(ActionError::new(code, text));
    let wanted = step.main_tool();
    let name = wanted.label().to_lowercase();
    let code = head.head_module.map(HeadModule::from_code);
    let found = match code {
        Some(HeadModule::Carriage) => {
            Some(blade.and_then(Result::ok).unwrap_or(HeadModule::Carriage))
        }
        found => found.filter(|module| crate::device_error::unusable_module(*module).is_none()),
    };
    let right = match (found, wanted) {
        (Some(HeadModule::CuttingBlade), Tool::CuttingBlade)
        | (Some(HeadModule::RotaryBlade), Tool::RotaryBlade)
        | (Some(HeadModule::Inkjet), Tool::Inkjet) => true,
        (Some(HeadModule::Carriage), wanted) if wanted.in_carriage() => true,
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
    if found == Some(HeadModule::Carriage) {
        return refuse(
            crate::device_error::BLADE_NOT_READ,
            format!(
                "The machine did not say which blade is in the multi-function module. Check that the {name} is pushed in, then confirm again."
            ),
        );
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
        HeadModule::Carriage => "multi-function module",
        HeadModule::Inkjet => "inkjet module",
        HeadModule::NoModule | HeadModule::Unknown(_) => "unknown module",
    }
}

impl SessionState {
    fn run_key(&self) -> RunKey {
        (
            self.document.document_id.clone(),
            self.document.controller.active_sheet_id(),
        )
    }

    fn run(&self) -> Option<&StepSequence> {
        self.job.steps.runs.get(&self.run_key())?.as_ref()
    }

    fn run_mut(&mut self) -> Option<&mut StepSequence> {
        let key = self.run_key();
        self.job.steps.runs.get_mut(&key)?.as_mut()
    }

    /// The sequence of the design as it is now, if it was started.
    fn sequence(&self) -> Option<&StepSequence> {
        let design = self.document.controller.shared_document();
        self.run().filter(|run| run.made_from(design))
    }

    /// What the stored record is filed under.
    fn stored_key(&self, sheet: u64) -> String {
        step_run_key(
            self.document.path.as_deref(),
            &self.document.document_id,
            sheet,
        )
    }

    /// Whether `load_steps` has something to read, compare or write.
    fn steps_need_loading(&self) -> bool {
        match self.job.steps.runs.get(&self.run_key()) {
            None => self.job.steps.database.is_some(),
            Some(None) => false,
            Some(Some(run)) => {
                (run.unsaved && !run.store_failed)
                    || (run.design.is_none() && run.other_revision != Some(self.document.revision))
            }
        }
    }

    /// Bring the sequence of the open sheet and its stored record together.
    /// This reads and writes the disk, so the window never calls it itself.
    pub(super) fn load_steps(&mut self) {
        let key = self.run_key();
        let open: Vec<&String> = (self.document.projects.iter())
            .map(|project| &project.document_id)
            .chain([&key.0])
            .collect();
        (self.job.steps.runs).retain(|(id, _), _| open.contains(&id));
        if !self.job.steps.runs.contains_key(&key) {
            let run = self.recorded_run(key.1);
            let found = run.is_some();
            self.job.steps.runs.insert(key, run);
            if found {
                self.match_recorded_design();
                self.settle_tool_distance();
            }
        } else if self.run().is_some_and(|run| {
            run.design.is_none() && run.other_revision != Some(self.document.revision)
        }) {
            self.match_recorded_design();
            self.settle_tool_distance();
        }
        if self.run().is_some_and(|run| run.unsaved) {
            self.store_steps();
        }
    }

    /// Whether the open design is the one the recorded steps were made from.
    fn match_recorded_design(&mut self) {
        let design = self.document.controller.prepared_source_arc();
        let revision = self.document.revision;
        let Some(run) = self.run_mut().filter(|run| run.design.is_none()) else {
            return;
        };
        if run.digest.as_deref() == Some(design_digest(&design).as_str()) {
            run.steps = design.tool_steps();
            run.design = Some(design);
        } else {
            run.other_revision = Some(revision);
        }
    }

    fn recorded_run(&self, sheet: u64) -> Option<StepSequence> {
        let database = self.job.steps.database.as_ref()?;
        let record = step_run(database, &self.stored_key(sheet))
            .map(|bytes| bytes.map(|bytes| StepRecord::read(&bytes)));
        match record {
            Ok(None) => None,
            Ok(Some(Some(record))) => Some(StepSequence::recall(record)),
            Ok(Some(None)) | Err(_) => {
                // Nothing is known, which is not the same as nothing done.
                let design = self.document.controller.prepared_source_arc();
                let mut run = StepSequence::new(design, StepState::Unknown);
                run.recalled = true;
                run.unreadable = true;
                (run.steps.len() > 1).then_some(run)
            }
        }
    }

    /// Write what is known of the open sheet's steps; a sequence that is over,
    /// or was never begun, leaves no record. A failure is kept for the window.
    fn store_steps(&mut self) -> bool {
        let Some(database) = self.job.steps.database.clone() else {
            return true;
        };
        let key = self.stored_key(self.document.controller.active_sheet_id());
        let bytes = (self.run_mut())
            .filter(|run| run.begun() && !run.finished())
            .map(StepSequence::record);
        let stored = save_step_run(&database, &key, bytes.as_deref())
            .inspect_err(|error| eprintln!("Could not store the finished steps: {error}"))
            .is_ok();
        if let Some(run) = self.run_mut() {
            run.unsaved = !stored;
            run.store_failed = !stored;
        }
        stored
    }

    /// The open project was known as `path`, or by `document_id` while it was
    /// unsaved. Its records follow it to its present name.
    pub(super) fn steps_follow(&mut self, path: Option<&str>, document_id: &str) {
        let Some(database) = self.job.steps.database.as_ref() else {
            return;
        };
        let keys: Vec<_> = (self.document.controller.sheets().iter())
            .map(|sheet| {
                let before = step_run_key(path, document_id, sheet.id);
                (before, self.stored_key(sheet.id))
            })
            .collect();
        if let Err(error) = move_step_runs(database, &keys) {
            eprintln!("Could not keep the finished steps with their project: {error}");
        }
    }

    /// The step to do now: the first one until a sequence says otherwise.
    pub(super) fn current_step(&self) -> Option<ToolStep> {
        match self.sequence() {
            Some(run) => run.steps.get(run.current).cloned(),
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
        self.load_steps();
        let same = self.sequence().is_some();
        if !same {
            if self.run().is_some_and(StepSequence::touched) {
                return Err(ActionError::new(
                    "steps_design_changed",
                    STEPS_DESIGN_CHANGED_TEXT,
                ));
            }
            let design = self.document.controller.prepared_source_arc();
            let run = StepSequence::new(design, StepState::ToDo);
            let key = self.run_key();
            (self.job.steps.runs).insert(key, (run.steps.len() > 1).then_some(run));
        }
        let Some(run) = self.run() else {
            return Ok(None);
        };
        if run.attempt.is_some() {
            return Err(ActionError::new(
                "step_running",
                "The job of this step is still with the machine",
            ));
        }
        if run.finished() || repeat {
            return Err(ActionError::new("steps_finished", STEPS_FINISHED_TEXT));
        }
        let first = run.current == 0 && !run.touched();
        if !first && run.confirmed != Some(epoch) {
            return Err(run.confirm_first());
        }
        Ok(Some(run.steps[run.current].runs.clone()))
    }

    pub(super) fn step_prepared(&mut self, candidate: &str) {
        if let Some(run) = self.run_mut() {
            run.candidate = Some(candidate.to_owned());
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
        let run = self.sequence();
        let current = run.is_some_and(|run| {
            run.attempt.is_none()
                && run.candidate.as_deref() == Some(candidate)
                && run.confirmed.is_none_or(|confirmed| confirmed == epoch)
        });
        if current {
            Ok(())
        } else {
            Err(run.map_or_else(
                || ActionError::new("tool_change_needed", STEPS_CONFIRM_TEXT),
                StepSequence::confirm_first,
            ))
        }
    }

    /// The job of the current step is about to be sent. From here on nobody can
    /// say that it was not begun, so that is stored first.
    pub(super) fn step_begins(&mut self, machine: Option<String>) -> Result<(), ActionError> {
        if self.sequence().is_none() {
            return Ok(());
        }
        let run = self.run_mut().expect("just seen");
        run.before = Some((run.state(), run.again));
        run.machine = machine;
        let current = run.current;
        run.list[current].set(StepState::Unknown);
        run.again = false;
        if !self.store_steps() {
            self.step_not_begun();
            return Err(ActionError::new("steps_not_stored", NOT_STORED_TEXT));
        }
        self.copy_for_recovery();
        Ok(())
    }

    /// Nothing of the current step's job reached the machine.
    pub(super) fn step_not_begun(&mut self) {
        let Some(run) = self.run_mut() else { return };
        if let Some((state, again)) = run.before.take() {
            let current = run.current;
            run.list[current].set(state);
            run.again = again;
            self.store_steps();
        }
    }

    pub(super) fn step_sent(&mut self, attempt: u64, epoch: u64) {
        if let Some(run) = self.run_mut() {
            run.attempt = Some((attempt, epoch));
            run.candidate = None;
            run.confirmed = None;
            run.stopped = None;
            run.recalled = false;
            run.unreadable = false;
            run.mat = Some(run.list[run.current].electrostatic_mat);
        }
    }

    /// Take over what became of the job of the current step. Only the
    /// machine's own report of a finished job finishes a step.
    pub(super) fn settle_steps(&mut self, device: &DeviceService) {
        let Some((key, (attempt, epoch))) = (self.job.steps.runs.iter())
            .find_map(|(key, run)| Some((key.clone(), run.as_ref()?.attempt?)))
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
        let run = (self.job.steps.runs.get_mut(&key))
            .and_then(Option::as_mut)
            .expect("attempt of a sequence");
        // Refused for the mat: the machine said that it is not as the step
        // needs, so it is moved before the next try.
        if upload
            .and_then(|upload| upload.error)
            .is_some_and(|error| error.contains("electrostatic_mat"))
        {
            run.mat = Some(!run.list[run.current].electrostatic_mat);
        }
        run.attempt = None;
        let before = run.before.take();
        let current = run.current;
        match stopped {
            None => run.complete(StepState::Done),
            Some(stop) => {
                match (stop.reason, before) {
                    ("not_sent", Some((state, again))) => {
                        run.list[current].set(state);
                        run.again = again;
                    }
                    ("cancelled", _) => run.list[current].set(StepState::Cancelled),
                    _ => run.list[current].set(StepState::Unknown),
                }
                run.stopped = Some(stop);
            }
        }
        // Written by `load_steps`: this also runs in the window's own thread.
        run.unsaved = true;
        self.settle_tool_distance();
    }

    fn steps_status(&self) -> Option<ProcessSteps> {
        let changes = |list: &[StepStatus]| {
            (list.iter().skip(1))
                .filter(|step| !step.fit.is_empty())
                .count()
        };
        let mat_changes = |list: &[StepStatus]| {
            (list.windows(2))
                .filter(|pair| pair[0].electrostatic_mat != pair[1].electrostatic_mat)
                .count()
        };
        let same = self.sequence();
        let touched = (self.run()).filter(|run| run.attempt.is_some() || run.touched());
        let Some(run) = same.or(touched) else {
            let document = self.document.controller.document();
            let steps = document.tool_steps();
            let steps = status_of(document, &steps, StepState::ToDo);
            return (steps.len() > 1).then(|| ProcessSteps {
                phase: StepsPhase::Ready,
                current: 1,
                changes: changes(&steps),
                mat_changes: mat_changes(&steps),
                mat: None,
                steps,
                stopped: None,
                recalled: false,
                unreadable: false,
                not_stored: false,
            });
        };
        let phase = if run.attempt.is_some() {
            StepsPhase::Running
        } else if run.finished() {
            StepsPhase::Finished
        } else if same.is_none() {
            StepsPhase::DesignChanged
        } else if run.confirmed.is_some() {
            StepsPhase::Ready
        } else if run.stopped.is_some() {
            StepsPhase::Stopped
        } else if run.touched() || run.current > 0 {
            StepsPhase::ChangeTool
        } else {
            StepsPhase::Ready
        };
        Some(ProcessSteps {
            phase,
            current: run.current + 1,
            steps: run.list.clone(),
            changes: changes(&run.list),
            mat_changes: mat_changes(&run.list),
            mat: matches!(phase, StepsPhase::ChangeTool | StepsPhase::Stopped)
                .then(|| run.mat_move())
                .flatten(),
            stopped: run.stopped.clone(),
            recalled: run.recalled,
            unreadable: run.unreadable,
            not_stored: run.store_failed,
        })
    }
}

impl SessionHandle {
    /// The steps of the active design, or `None` when one job does all of it.
    pub fn process_steps(&self) -> Option<ProcessSteps> {
        let mut state = self.state();
        state.settle_steps(&self.device);
        state.load_steps();
        state.steps_status()
    }

    /// The same for the window, which never waits: `None` while the session is
    /// busy or the stored steps are being read.
    pub fn try_process_steps(&self) -> Option<Option<ProcessSteps>> {
        let mut state = self.state.try_lock()?;
        state.settle_steps(&self.device);
        if state.steps_need_loading() {
            let known = state.run().is_some_and(|run| run.design.is_some());
            if !self.work.steps.busy() {
                let handle = self.clone();
                self.work.steps.spawn(move || {
                    handle.process_steps();
                });
            }
            if !known {
                return None;
            }
        }
        Some(state.steps_status())
    }

    /// The person at the machine says the tools for `number` are fitted. The
    /// machine is read again now, and only a head that holds them, locked and
    /// without a fault, lets the step be prepared. Nothing is started.
    /// A design with the electrostatic mat in some steps needs it in or out as
    /// this step says; a machine that can't tell leaves it to the person.
    /// `material_unmoved` is their word for steps begun before the project was
    /// opened: nobody was asked in between to leave the material alone.
    pub fn confirm_process_step(
        &self,
        document_id: &str,
        revision: u64,
        number: usize,
        material_unmoved: bool,
    ) -> Result<ProcessSteps, ActionError> {
        let (step, recalled, machine, uses_mat) = {
            let mut state = self.state();
            Self::check_upload_source(&state, document_id, revision)?;
            state.settle_steps(&self.device);
            state.load_steps();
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
                .map(|steps| {
                    let step = steps.steps[steps.current].clone();
                    (
                        step,
                        steps.recalled,
                        steps.machine.clone().filter(|_| steps.begun()),
                        steps.uses_mat(),
                    )
                })
                .ok_or_else(|| ActionError::new("stale_step", "This is not the step to do now"))?
        };
        if recalled && !material_unmoved {
            return Err(ActionError::new("material_not_confirmed", MATERIAL_TEXT));
        }
        let connection = self.device.connection_snapshot();
        if connection.state != ConnectionState::Connected {
            return Err(ActionError::new(
                "device_not_connected",
                "The machine is not connected. Connect it, then confirm again.",
            ));
        }
        if machine.is_some() && machine != self.device.machine_pin() {
            return Err(ActionError::new("other_machine", OTHER_MACHINE_TEXT));
        }
        if self.device.awaits_idle_report() {
            return Err(ActionError::new(
                crate::device_error::JOB_NOT_CONFIRMED,
                JOB_NOT_CONFIRMED_TEXT,
            ));
        }
        let head = self.read_fitted_tools(connection.epoch)?;
        // Before the blade, which the machine moves to read.
        if uses_mat && self.read_mat(connection.epoch)? == Some(!step.on_mat()) {
            if let Some(run) = self.state().run_mut() {
                run.mat = Some(!step.on_mat());
            }
            return Err(if step.on_mat() {
                ActionError::new("electrostatic_mat_not_fitted", MAT_MISSING_TEXT)
            } else {
                ActionError::new("electrostatic_mat_in_place", MAT_IN_TEXT)
            });
        }
        let ask_blade = step.main_tool().in_carriage()
            && head.head_module.map(HeadModule::from_code) == Some(HeadModule::Carriage)
            && (head.head_locked, head.head_error) == (Some(true), Some(0));
        let blade = (ask_blade.then(|| self.read_blade_again(connection.epoch))).transpose()?;
        check_head(&step, &head, blade)?;
        // The connection knows the module it was made with: its power, its
        // calibration and its limits. Another one needs a new connection.
        self.device
            .require_module(LaserPlace::of(step.main_tool()))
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
        let measured = |tool: &Tool| matches!(tool, Tool::Laser | Tool::Inkjet);
        // A laser taken out and put back does not sit where it was measured.
        let mut forget = number > 1 && step.fit.iter().any(measured);
        if let Some(run) = state.run_mut() {
            run.confirmed = Some(connection.epoch);
            if uses_mat {
                // Neither does the material, once it was lifted for the mat. It
                // is measured for the next step whose height depends on it.
                run.lifted |= run.mat.replace(step.on_mat()) != Some(step.on_mat());
                if step.runs.iter().any(|run| measured(&run.tool)) {
                    forget |= std::mem::take(&mut run.lifted);
                }
            }
        }
        if forget {
            state.forget_measured_distance();
        }
        state
            .steps_status()
            .ok_or_else(|| ActionError::new("stale_step", "This is not the step to do now"))
    }

    /// Go to a step by hand. A step already done, or begun and stopped, is
    /// only done again when `choice` says so. Its tools are confirmed next.
    pub fn choose_process_step(
        &self,
        document_id: &str,
        revision: u64,
        choice: ChooseProcessStepArgs,
    ) -> Result<ProcessSteps, ActionError> {
        let stale = || ActionError::new("stale_step", "This is not the step to do now");
        let ChooseProcessStepArgs {
            step: number,
            repeat,
            seen_done,
            start_over,
        } = choice;
        if u8::from(repeat) + u8::from(seen_done) + u8::from(start_over) > 1
            || start_over && number != 1
        {
            return Err(ActionError::new(
                "invalid_arguments",
                "Choose one of repeat, seen_done and start_over; start_over goes to step 1",
            ));
        }
        let mut state = self.state();
        Self::check_upload_source(&state, document_id, revision)?;
        state.settle_steps(&self.device);
        state.load_steps();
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
        let known = status.steps[index].state;
        if seen_done && (changed || status.current != number || known != StepState::Unknown) {
            return Err(ActionError::new(
                "step_end_known",
                "Only the current step can be marked as seen, and only while its end is not known.",
            ));
        }
        // Starting again from step 1 does every finished step again.
        let again = known != StepState::ToDo || changed;
        if again && !(repeat || seen_done || start_over) {
            return Err(ActionError::new(
                "step_done",
                "This step was already done or begun. Say that it should be done again.",
            ));
        }
        state.job.upload_candidate = None;
        if start_over || changed || (status.phase == StepsPhase::Finished && number == 1) {
            // The new piece may lie with the mat in or out.
            if state.run().is_some_and(StepSequence::uses_mat) {
                state.forget_measured_distance();
            }
            let key = state.run_key();
            state.job.steps.runs.insert(key, None);
        } else if let Some(run) = state.run_mut() {
            if seen_done {
                run.complete(StepState::SeenDone);
            } else {
                run.go_to(index);
                run.again = known.complete();
            }
        }
        // A failure leaves the earlier record, which never says less was done.
        state.store_steps();
        state.settle_tool_distance();
        state.steps_status().ok_or_else(stale)
    }

    /// A fresh answer to whether the electrostatic mat is in; `None` when the
    /// machine can't say.
    fn read_mat(&self, epoch: u64) -> Result<Option<bool>, ActionError> {
        let failed = || {
            ActionError::new(
                "mat_read_failed",
                "The machine did not answer about the electrostatic mat. Check the connection, then confirm again.",
            )
        };
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            match self.device.begin_accessories_read(epoch) {
                Ok(()) => break,
                Err(DeviceError::Busy) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return Err(failed()),
            }
        }
        loop {
            let device = self.device();
            let connection = &device.connection;
            if connection.epoch != epoch || connection.state != ConnectionState::Connected {
                return Err(failed());
            }
            if connection.pending_operation != Some(crate::device::PendingOperation::Accessories) {
                let list = device.accessories.as_ref().ok_or_else(failed)?;
                return Ok(list.electrostatic_mat);
            }
            if Instant::now() >= deadline {
                return Err(failed());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::{AutosaveTiming, RecoveryStore};

    fn folder() -> PathBuf {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/session-steps-tests")
            .join(random_id().unwrap());
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// The app as started on `folder`'s database.
    fn start(folder: &Path) -> (SessionOwner, SessionHandle) {
        let owner = SessionOwner::new().unwrap();
        owner.remember_steps(folder.join("library.sqlite3"));
        let handle = owner.client();
        (owner, handle)
    }

    fn act(handle: &SessionHandle, action: &str, arguments: Value) -> Value {
        let reply = handle.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
        reply.result.unwrap_or(Value::Null)
    }

    fn open(handle: &SessionHandle, path: &Path) {
        act(handle, "open_project", json!({"path":path}));
    }

    /// Fine blade, pen, fine blade: three steps. The first square is turned, so
    /// that its numbers are not round.
    fn draw(handle: &SessionHandle) {
        act(handle, "set_run_order", json!({"mode":"manual"}));
        for (layer, tool) in [(1, "fine_blade"), (2, "pen"), (3, "fine_blade")] {
            let id = handle
                .add_rectangle(20.1 + 30.7 * f64::from(layer), 20.3, 20. / 3., 20.)
                .unwrap();
            let targets = json!([{"kind":"shape","id":id}]);
            act(
                handle,
                "set_targets_layer",
                json!({"targets":targets,"layer":layer}),
            );
            act(handle, "set_tool", json!({"tool":tool,"layer":layer}));
        }
    }

    const MACHINE: &str = "a certificate pin";

    /// The current step's job goes out, as `begin_upload` does it.
    fn begin(handle: &SessionHandle) {
        let mut state = handle.state();
        state.load_steps();
        if let Some(run) = state.run_mut() {
            run.confirmed = Some(1);
        }
        state.step_to_prepare(1, false).unwrap();
        state.step_begins(Some(MACHINE.into())).unwrap();
        state.step_sent(1, 1);
    }

    /// The machine reports its end.
    fn finish(handle: &SessionHandle) {
        let mut state = handle.state();
        let run = state.run_mut().unwrap();
        run.attempt = None;
        run.complete(StepState::Done);
        run.unsaved = true;
        state.load_steps();
    }

    fn states(handle: &SessionHandle) -> Vec<StepState> {
        (handle.process_steps().unwrap().steps.iter())
            .map(|step| step.state)
            .collect()
    }

    fn choose(handle: &SessionHandle, arguments: Value) -> Result<ProcessSteps, &'static str> {
        let metadata = handle.metadata();
        handle
            .choose_process_step(
                &metadata.document_id,
                metadata.revision,
                serde_json::from_value(arguments).unwrap(),
            )
            .map_err(|error| error.code)
    }

    fn confirm(handle: &SessionHandle, unmoved: bool) -> &'static str {
        let metadata = handle.metadata();
        let step = handle.process_steps().unwrap().current;
        handle
            .confirm_process_step(&metadata.document_id, metadata.revision, step, unmoved)
            .unwrap_err()
            .code
    }

    use StepState::{Done, SeenDone, ToDo, Unknown};

    #[test]
    fn finished_steps_come_back_with_the_saved_project_until_the_run_is_over() {
        let folder = folder();
        let path = folder.join("box.lcraft");
        let (owner, handle) = start(&folder);
        draw(&handle);
        act(&handle, "save_file", json!({"path":path}));
        // Nothing begun, nothing to remember.
        handle.process_steps();
        drop(owner);
        let (owner, handle) = start(&folder);
        open(&handle, &path);
        assert!(!handle.process_steps().unwrap().recalled);
        begin(&handle);
        finish(&handle);
        drop(owner);

        let (owner, handle) = start(&folder);
        open(&handle, &path);
        // The window's own way never waits and gets there too.
        let deadline = Instant::now() + Duration::from_secs(10);
        let steps = loop {
            if let Some(steps) = handle.try_process_steps() {
                break steps.unwrap();
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert!(steps.recalled && !steps.unreadable);
        assert_eq!((steps.phase, steps.current), (StepsPhase::ChangeTool, 2));
        assert_eq!(states(&handle), [Done, ToDo, ToDo]);
        // Nothing is prepared before the confirmation, which needs the word
        // about the material first.
        let refused = handle.state().step_to_prepare(1, false).unwrap_err();
        assert_eq!(refused.code, "tool_change_needed");
        assert_eq!(confirm(&handle, false), "material_not_confirmed");
        assert_eq!(confirm(&handle, true), "device_not_connected");

        // The app is killed while the machine makes step 2.
        begin(&handle);
        assert_eq!(
            handle.process_steps().unwrap().phase,
            StepsPhase::Stopped,
            "an attempt the device does not know is lost"
        );
        drop(owner);
        let (owner, handle) = start(&folder);
        open(&handle, &path);
        let steps = handle.process_steps().unwrap();
        assert_eq!((steps.phase, steps.current), (StepsPhase::Stopped, 2));
        assert_eq!(states(&handle), [Done, Unknown, ToDo]);
        assert_eq!(steps.stopped.unwrap().reason, "unknown");
        // Its end is a person's to tell, for this step only.
        assert_eq!(choose(&handle, json!({"step":2})), Err("step_done"));
        for step in [1, 3] {
            let seen = json!({"step":step,"seen_done":true});
            assert_eq!(choose(&handle, seen), Err("step_end_known"));
        }
        let steps = choose(&handle, json!({"step":2,"seen_done":true})).unwrap();
        assert_eq!((steps.phase, steps.current), (StepsPhase::ChangeTool, 3));
        assert_eq!(states(&handle), [Done, SeenDone, ToDo]);
        assert!(!steps.steps[1].done, "the machine never said so");
        drop(owner);

        // Asking for a finished step again does not unmake it.
        let (owner, handle) = start(&folder);
        open(&handle, &path);
        assert_eq!(states(&handle), [Done, SeenDone, ToDo]);
        choose(&handle, json!({"step":1,"repeat":true})).unwrap();
        drop(owner);
        let (owner, handle) = start(&folder);
        open(&handle, &path);
        let steps = handle.process_steps().unwrap();
        assert_eq!((steps.phase, steps.current), (StepsPhase::ChangeTool, 1));
        assert_eq!(states(&handle), [Done, SeenDone, ToDo]);
        begin(&handle);
        finish(&handle);
        assert_eq!(handle.process_steps().unwrap().current, 3);
        begin(&handle);
        finish(&handle);
        assert_eq!(handle.process_steps().unwrap().phase, StepsPhase::Finished);
        drop(owner);

        let (_owner, handle) = start(&folder);
        open(&handle, &path);
        let steps = handle.process_steps().unwrap();
        assert!(!steps.recalled);
        assert_eq!(states(&handle), [ToDo, ToDo, ToDo]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn another_design_is_refused_and_starting_over_forgets() {
        let folder = folder();
        let path = folder.join("box.lcraft");
        let (owner, handle) = start(&folder);
        draw(&handle);
        act(&handle, "save_file", json!({"path":path}));
        begin(&handle);
        finish(&handle);
        // A setting alone is another design, saved or not.
        act(
            &handle,
            "set_tool",
            json!({"tool":"cutting_blade","layer":3}),
        );
        act(&handle, "save_file", json!({"path":path}));
        drop(owner);

        let (owner, handle) = start(&folder);
        open(&handle, &path);
        let steps = handle.process_steps().unwrap();
        assert_eq!(steps.phase, StepsPhase::DesignChanged);
        assert!(steps.recalled && steps.steps[0].done);
        // The steps shown are those that were begun.
        assert_eq!(steps.steps[2].tools, [Tool::FineBlade]);
        assert_eq!(confirm(&handle, true), "steps_design_changed");
        let refused = handle.state().step_to_prepare(1, false).unwrap_err();
        assert_eq!(refused.code, "steps_design_changed");
        // Back to the design of the first steps, they go on.
        act(&handle, "set_tool", json!({"tool":"fine_blade","layer":3}));
        assert_eq!(
            handle.process_steps().unwrap().phase,
            StepsPhase::ChangeTool
        );
        act(&handle, "undo", json!({}));
        // Known by now, so it is compared like any other edit.
        assert_eq!(
            handle.process_steps().unwrap().phase,
            StepsPhase::DesignChanged
        );
        assert_eq!(
            choose(&handle, json!({"step":2,"start_over":true})),
            Err("invalid_arguments")
        );
        let steps = choose(&handle, json!({"step":1,"start_over":true})).unwrap();
        assert_eq!((steps.phase, steps.current), (StepsPhase::Ready, 1));
        assert!(!steps.recalled);
        assert!(handle.state().step_to_prepare(1, false).is_ok());
        drop(owner);
        let (_owner, handle) = start(&folder);
        open(&handle, &path);
        assert!(!handle.process_steps().unwrap().recalled);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_copy_and_another_sheet_have_steps_of_their_own() {
        let folder = folder();
        let [path, copy, renamed] =
            ["box", "copy", "renamed"].map(|name| folder.join(format!("{name}.lcraft")));
        let (owner, handle) = start(&folder);
        draw(&handle);
        begin(&handle);
        finish(&handle);
        // Saved after its first step: the steps go with the file.
        act(&handle, "save_file", json!({"path":path}));
        fs::copy(&path, &copy).unwrap();
        open(&handle, &copy);
        assert_eq!(states(&handle), [ToDo; 3]);
        begin(&handle);
        drop(owner);

        let (owner, handle) = start(&folder);
        open(&handle, &copy);
        assert_eq!(states(&handle), [Unknown, ToDo, ToDo]);
        open(&handle, &path);
        assert_eq!(states(&handle), [Done, ToDo, ToDo]);
        act(&handle, "duplicate_sheet", json!({"sheet_id":1}));
        assert_eq!(states(&handle), [ToDo; 3]);
        act(&handle, "switch_sheet", json!({"sheet_id":1}));
        assert_eq!(states(&handle), [Done, ToDo, ToDo]);
        act(&handle, "switch_sheet", json!({"sheet_id":2}));
        begin(&handle);
        // Saved under another name, both sheets keep theirs.
        act(&handle, "save_file", json!({"path":renamed}));
        drop(owner);
        let (_owner, handle) = start(&folder);
        open(&handle, &path);
        assert_eq!(states(&handle), [ToDo; 3]);
        open(&handle, &renamed);
        act(&handle, "switch_sheet", json!({"sheet_id":1}));
        assert_eq!(states(&handle), [Done, ToDo, ToDo]);
        act(&handle, "switch_sheet", json!({"sheet_id":2}));
        assert_eq!(states(&handle), [Unknown, ToDo, ToDo]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_unsaved_project_recovered_after_a_crash_keeps_its_steps() {
        let folder = folder();
        // Autosave itself never gets to look: the copy is taken with the step.
        let timing = AutosaveTiming {
            quiet: Duration::from_secs(3600),
            tick: Duration::from_secs(3600),
        };
        let start = || {
            let (mut owner, handle) = start(&folder);
            owner
                .enable_recovery(
                    RecoveryStore::open(folder.join("recovery")).unwrap(),
                    timing,
                )
                .unwrap();
            (owner, handle)
        };
        let (owner, handle) = start();
        draw(&handle);
        begin(&handle);
        finish(&handle);
        begin(&handle);
        drop(owner);
        for _ in 0..2 {
            let (owner, handle) = start();
            let copies = handle.recovery_prompt();
            assert_eq!(copies.len(), 1);
            act(&handle, "recover_snapshot", json!({"id":copies[0].id}));
            assert_eq!(states(&handle), [Done, Unknown, ToDo]);
            assert_eq!(handle.process_steps().unwrap().phase, StepsPhase::Stopped);
            drop(owner);
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_damaged_record_opens_with_every_step_unknown() {
        let folder = folder();
        let path = folder.join("box.lcraft");
        let database = folder.join("library.sqlite3");
        let (owner, handle) = start(&folder);
        draw(&handle);
        act(&handle, "save_file", json!({"path":path}));
        begin(&handle);
        finish(&handle);
        drop(owner);
        let key = step_run_key(path.to_str(), "", 1);
        let good = step_run(&database, &key).unwrap().unwrap();
        let text = String::from_utf8(good).unwrap();
        for private in [path.to_str().unwrap(), "box.lcraft"] {
            assert!(!text.contains(private), "{text}");
        }
        // Without the mat, a record is what earlier versions wrote.
        assert!(!text.contains("electrostatic_mat"), "{text}");
        // Another version's record, a tool this one does not know, and a
        // finish that does not agree with itself.
        for (from, to) in [
            ("\"version\":1", "\"version\":2"),
            ("\"pen\"", "\"tool_of_tomorrow\""),
            ("\"done\":true", "\"done\":false"),
            ("\"current\":1", "\"current\":9"),
        ] {
            assert!(text.contains(from), "{text}");
            let bad = text.replacen(from, to, 1);
            save_step_run(&database, &key, Some(bad.as_bytes())).unwrap();
            let (_owner, handle) = start(&folder);
            open(&handle, &path);
            let steps = handle.process_steps().unwrap();
            assert!(steps.unreadable && steps.recalled, "{to}");
            assert_eq!(states(&handle), [Unknown; 3], "{to}");
            let refused = handle.state().step_to_prepare(1, false).unwrap_err();
            assert_eq!(refused.code, "tool_change_needed", "{to}");
        }
        // The person tells the first two from the piece; that is kept.
        let (owner, handle) = start(&folder);
        open(&handle, &path);
        for step in [1, 2] {
            choose(&handle, json!({"step":step,"seen_done":true})).unwrap();
        }
        drop(owner);
        let (owner, handle) = start(&folder);
        open(&handle, &path);
        assert!(!handle.process_steps().unwrap().unreadable);
        assert_eq!(states(&handle), [SeenDone, SeenDone, Unknown]);
        drop(owner);

        // The whole database is damaged: the project still opens, and no step
        // begins that could not be remembered.
        fs::write(&database, b"not a database").unwrap();
        let (_owner, handle) = start(&folder);
        open(&handle, &path);
        assert!(handle.process_steps().unwrap().unreadable);
        choose(&handle, json!({"step":1,"start_over":true})).unwrap();
        let mut state = handle.state();
        state.step_to_prepare(1, false).unwrap();
        let refused = state.step_begins(Some(MACHINE.into())).unwrap_err();
        assert_eq!(refused.code, "steps_not_stored");
        drop(state);
        assert_eq!(states(&handle), [ToDo; 3]);
        assert!(handle.process_steps().unwrap().not_stored);
        fs::remove_dir_all(folder).unwrap();
    }

    /// Which steps lie on the mat comes back with the project; where the mat is
    /// by then does not.
    #[test]
    fn the_mat_of_each_step_is_remembered() {
        let folder = folder();
        let path = folder.join("box.lcraft");
        let (owner, handle) = start(&folder);
        draw(&handle);
        let on_mat = json!({"layer":3,"electrostatic_mat":true});
        act(&handle, "set_tool", on_mat);
        act(&handle, "save_file", json!({"path":path}));
        begin(&handle);
        finish(&handle);
        // The pen's step leaves the mat out, as the first one did.
        assert_eq!(handle.process_steps().unwrap().mat, None);
        begin(&handle);
        finish(&handle);
        let steps = handle.process_steps().unwrap();
        assert_eq!((steps.mat, steps.mat_changes), (Some(MatMove::PutIn), 1));
        drop(owner);

        let (owner, handle) = start(&folder);
        open(&handle, &path);
        let steps = handle.process_steps().unwrap();
        assert!(steps.recalled && steps.step().electrostatic_mat);
        assert_eq!(steps.mat, Some(MatMove::MustBeIn));
        // Without its mat it is another design.
        let off = json!({"layer":3,"electrostatic_mat":false});
        act(&handle, "set_tool", off);
        let steps = handle.process_steps().unwrap();
        assert_eq!(steps.phase, StepsPhase::DesignChanged);
        act(&handle, "undo", json!({}));
        let steps = choose(&handle, json!({"step":1,"repeat":true})).unwrap();
        assert_eq!(steps.mat, Some(MatMove::MustBeOut));
        drop(owner);
        fs::remove_dir_all(folder).unwrap();
    }

    /// What is on the disk between the moments a job goes through.
    #[test]
    fn the_record_is_written_before_a_step_begins_and_after_its_end() {
        let folder = folder();
        let database = folder.join("library.sqlite3");
        let (_owner, handle) = start(&folder);
        draw(&handle);
        let stored = || {
            let key = step_run_key(None, &handle.metadata().document_id, 1);
            step_run(&database, &key).unwrap().map(|bytes| {
                let record = StepRecord::read(&bytes).unwrap();
                assert_eq!(record.machine.as_deref(), Some(MACHINE));
                record.steps[0].state
            })
        };
        let mut state = handle.state();
        state.step_to_prepare(1, false).unwrap();
        drop(state);
        assert_eq!(stored(), None);
        handle.state().step_begins(Some(MACHINE.into())).unwrap();
        assert_eq!(stored(), Some(Unknown));
        // The device refused to send it.
        handle.state().step_not_begun();
        assert_eq!((stored(), states(&handle)[0]), (None, ToDo));
        begin(&handle);
        assert_eq!(stored(), Some(Unknown));
        finish(&handle);
        assert_eq!(stored(), Some(Done));
        fs::remove_dir_all(folder).unwrap();
    }
}

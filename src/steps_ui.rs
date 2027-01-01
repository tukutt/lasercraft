//! The steps of a design that needs a change of tool, on the Process pages:
//! what is done, what to fit now, and the confirmation that reads the machine.
use super::*;
use lasercraft::session::{MatMove, ProcessSteps, StepState, StepStatus, StepsPhase};

/// What a second click must confirm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepAsk {
    /// Make this step, again if it was made.
    Repeat(usize),
    /// Forget the finished steps.
    StartOver,
}

/// "Laser + Fine blade", in the order they work.
fn tools(names: &[SheetTool]) -> String {
    (names.iter())
        .map(|tool| tr(tool.short_label()).to_string())
        .collect::<Vec<_>>()
        .join(" + ")
}

/// The tools of a step, and the electrostatic mat when it is made on it.
fn step_tools(step: &StepStatus) -> String {
    let tools = tools(&step.tools);
    if step.electrostatic_mat {
        t!("{tools}, on the electrostatic mat", tools = tools)
    } else {
        tools
    }
}

fn step_title(step: &StepStatus) -> String {
    let mut layers: Vec<String> = Vec::new();
    if step.images {
        layers.push(tr("Images").to_string());
    }
    layers.extend(step.layers.iter().map(|name| tr_name(name).to_string()));
    format!("{} · {}", step_tools(step), layers.join(", "))
}

/// A refused confirmation as shown: the sentence and the tools it names.
fn refusal(message: &str) -> String {
    let mut text = tr_text(message);
    let names = [
        "Multi-function module",
        "Foil transfer tip",
        "Fine-point blade",
        "Inkjet module",
        "Cutting blade",
        "Rotary blade",
        "Hot foil pen",
        "Drawing pen",
    ];
    for name in names {
        text = text.replace(&name.to_lowercase(), &tr(name).to_lowercase());
    }
    text
}

impl Studio {
    /// Keep the shown steps up to date without waiting for the session.
    pub(super) fn refresh_steps(&mut self) -> bool {
        let Some(steps) = self.handle.try_process_steps() else {
            return false;
        };
        if self.process_steps == steps {
            return false;
        }
        self.process_steps = steps;
        self.tell_recalled_steps();
        true
    }

    /// Say once, when a project is opened, that a part of it is already made.
    fn tell_recalled_steps(&mut self) {
        let sheet = (
            self.metadata.document_id.clone(),
            self.metadata.active_sheet_id,
        );
        let Some(steps) = self.process_steps.as_ref().filter(|steps| steps.recalled) else {
            return;
        };
        if self.steps_told.as_ref() == Some(&sheet) {
            return;
        }
        let begun = (steps.steps.iter()).find(|step| step.state == StepState::Unknown);
        self.message = if steps.unreadable {
            Notice::warning(
                "The record of the finished steps of this design can't be read. Look at the piece before you press Process.",
            )
        } else if let Some(step) = begun {
            Notice::warning(message!(
                "Step {number} of this design was begun before the app closed, and its end is not known. Look at the piece before you press Process.",
                number = step.number
            ))
        } else {
            Notice::warning(message!(
                "Steps already made on this design: {done} of {total}. Press Process to go on or to start over.",
                done = (steps.steps.iter())
                    .filter(|step| step.state.complete())
                    .count(),
                total = steps.steps.len()
            ))
        };
        self.steps_told = Some(sheet);
    }

    /// Whether a person has said that the material has not moved, for the step
    /// that is shown.
    fn material_unmoved(&self) -> bool {
        (self.process_steps.as_ref()).is_some_and(|steps| {
            self.step_unmoved.as_ref() == Some(&(self.metadata.document_id.clone(), steps.current))
        })
    }

    /// Process on a design that waits between two steps shows the steps: there
    /// is nothing to prepare before they are settled.
    pub(super) fn open_waiting_steps(&mut self) -> bool {
        if self.steps_waiting().is_none() {
            return false;
        }
        self.step_message = None;
        self.step_ask = None;
        self.scene = Scene::Process;
        self.upload.message.clear();
        self.message.clear();
        self.process_preview = None;
        self.offline_process_preview = None;
        true
    }

    /// The steps still to do after the job that just ended, if any.
    pub(super) fn steps_waiting(&self) -> Option<&ProcessSteps> {
        self.process_steps.as_ref().filter(|steps| {
            matches!(
                steps.phase,
                StepsPhase::ChangeTool | StepsPhase::Stopped | StepsPhase::DesignChanged
            )
        })
    }

    /// One line for Preview: how many steps, changes of tool and of the mat.
    pub(super) fn steps_line(&self) -> Option<String> {
        let steps = self.process_steps.as_ref()?;
        let list = (steps.steps.iter())
            .map(|step| format!("{}. {}", step.number, step_tools(step)))
            .collect::<Vec<_>>()
            .join("   ");
        if steps.mat_changes > 0 {
            return Some(t!(
                "{a} steps, tool changes: {b}, electrostatic mat put in or taken out: {m} — {c}",
                a = steps.steps.len(),
                b = steps.changes,
                m = steps.mat_changes,
                c = list
            ));
        }
        Some(t!(
            "{a} steps, tool changes: {b} — {c}",
            a = steps.steps.len(),
            b = steps.changes,
            c = list
        ))
    }

    /// Read the machine again and, if it holds the step's tools, prepare it.
    /// The job still waits for Start and for the machine's own button.
    pub(super) fn confirm_step(&mut self, number: usize, cx: &mut Context<Self>) {
        if self.step_pending || self.upload.busy {
            return;
        }
        self.step_pending = true;
        self.step_message = None;
        let handle = self.handle.clone();
        let (id, revision) = (self.metadata.document_id.clone(), self.metadata.revision);
        let unmoved = self.material_unmoved();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.confirm_process_step(&id, revision, number, unmoved) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.step_pending = false;
                studio.refresh_steps();
                match result {
                    Ok(steps) => {
                        studio.process_steps = Some(steps);
                        // What still misses, a Distance or a warning to read,
                        // is asked in the editor.
                        studio.scene = Scene::Editor;
                        if studio.mat_warning_required() {
                            studio.start_process(cx);
                        } else {
                            studio.continue_process(cx);
                        }
                    }
                    Err(error) => {
                        studio.step_message = Some((error.code.to_string(), error.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_step(&mut self, choice: cmd::ChooseProcessStepArgs) {
        let result = self.handle.choose_process_step(
            &self.metadata.document_id,
            self.metadata.revision,
            choice,
        );
        self.step_message = None;
        self.step_ask = None;
        self.step_unmoved = None;
        match result {
            Ok(_) => self.invalidate_upload_candidate(),
            Err(error) => self.step_message = Some((error.code.to_string(), error.message)),
        }
        self.refresh_steps();
    }

    /// The steps, and what to do between them. `None` for a one-job design.
    pub(super) fn steps_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let steps = self.process_steps.as_ref()?;
        let connected =
            self.handle.device().connection.state == lasercraft::device::ConnectionState::Connected;
        let mut card = div()
            .debug_selector(|| "process-steps".into())
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Steps")),
            );
        for step in &steps.steps {
            let number = step.number;
            let current = number == steps.current && steps.phase != StepsPhase::Finished;
            let choosable = !matches!(steps.phase, StepsPhase::Running | StepsPhase::DesignChanged)
                && (!current || step.state.complete());
            let mark = match step.state {
                StepState::Done | StepState::SeenDone => "✓".to_owned(),
                StepState::Unknown if steps.phase != StepsPhase::Running => "?".to_owned(),
                _ => number.to_string(),
            };
            let note = match step.state {
                StepState::SeenDone => Some("Made, as seen on the piece"),
                StepState::Unknown if steps.phase != StepsPhase::Running => {
                    Some("Begun, end not known")
                }
                StepState::Cancelled if !current => Some("Cancelled before its end"),
                _ => None,
            };
            let id = format!("process-step-{number}");
            let title = div().flex_1().min_w_0().child(step_title(step));
            let title = title.children(note.map(|note| {
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr(note))
            }));
            card = card.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .p(px(8.))
                    .rounded(px(4.))
                    .bg(rgb(if current {
                        palette().accent_soft
                    } else {
                        palette().window
                    }))
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_shrink_0().child(mark))
                    .child(title)
                    .when(choosable, |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.step_ask = Some(StepAsk::Repeat(number));
                                this.step_message = None;
                                cx.notify();
                            }))
                    }),
            );
        }
        let button = |id: &'static str, label: String, enabled: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .min_h(px(34.))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .text_center()
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .bg(rgb(palette().primary))
                        .text_color(rgb(palette().on_accent))
                })
                .when(!enabled, |button| {
                    button.text_color(rgb(palette().text_muted))
                })
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.border_color(rgb(palette().accent)))
                .child(label)
        };
        let restart = |cx: &mut Context<Self>| {
            button(
                "process-steps-restart",
                tr("Start again from step 1").to_string(),
                true,
            )
            // Going on is the expected answer; this one stands back.
            .bg(rgb(palette().panel))
            .text_color(rgb(palette().text))
            .on_click(cx.listener(|this, _, _, cx| {
                this.step_ask = Some(StepAsk::StartOver);
                cx.notify();
            }))
        };
        if let Some(ask) = self.step_ask {
            let (question, answer, choice) = match ask {
                StepAsk::Repeat(number) => (
                    t!(
                        "Do step {number} next? If it was already done, it is done again on the same material.",
                        number = number
                    ),
                    t!("Do step {number}", number = number),
                    cmd::ChooseProcessStepArgs {
                        step: number,
                        repeat: true,
                        seen_done: false,
                        start_over: false,
                    },
                ),
                StepAsk::StartOver => (
                    tr("Start again from step 1? The app forgets the finished steps. Put new material in first.")
                        .to_string(),
                    tr("Forget the finished steps").to_string(),
                    cmd::ChooseProcessStepArgs {
                        step: 1,
                        repeat: false,
                        seen_done: false,
                        start_over: true,
                    },
                ),
            };
            return Some(
                card.child(question)
                    .child(
                        button("process-step-repeat", answer, true).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.choose_step(choice.clone());
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("process-step-keep", tr("Not now").to_string(), true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.step_ask = None;
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        let step = steps.step();
        if steps.not_stored {
            card = card.child(
                div()
                    .debug_selector(|| "process-steps-not-stored".into())
                    .text_color(rgb(palette().danger))
                    .child(tr("The finished steps could not be stored. Do not close the app before the last step.")),
            );
        }
        match steps.phase {
            StepsPhase::Ready | StepsPhase::Running | StepsPhase::Finished => return Some(card),
            StepsPhase::DesignChanged => {
                return Some(
                    card.child(
                        div()
                            .text_color(rgb(palette().danger))
                            .child(tr(if steps.recalled {
                                "The design or its settings changed since its first steps were made, so they can't be continued. Open the earlier version, or start again from step 1 with new material."
                            } else {
                                lasercraft::session::STEPS_DESIGN_CHANGED_TEXT
                            })),
                    )
                    .child(restart(cx)),
                );
            }
            StepsPhase::ChangeTool | StepsPhase::Stopped => {}
        }
        if let Some(stopped) = &steps.stopped {
            card = card.child(
                div()
                    .debug_selector(|| "process-step-stopped".into())
                    .text_color(rgb(palette().danger))
                    .child(tr(match (stopped.reason, stopped.begun) {
                        ("cancelled", _) => {
                            "This step was cancelled. Going on does it again from its start."
                        }
                        ("not_sent", _) => "This step was not sent to the machine.",
                        _ => {
                            "What became of this step is not known. Look at the material and the machine. Going on does it again from its start."
                        }
                    })),
            );
        }
        let number = step.number;
        // Nobody knows what was taken out while the project was closed.
        let fit = if steps.recalled {
            &step.tools
        } else {
            &step.fit
        };
        if steps.unreadable {
            card = card.child(tr(
                "The record of the finished steps can't be read, so nothing is known about them. For each step, say whether the piece shows it.",
            ));
        }
        if step.state == StepState::Unknown {
            card = card.child(
                button(
                    "process-step-seen",
                    t!("Step {number} is made: do not do it again", number = number),
                    !self.step_pending,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_step(cmd::ChooseProcessStepArgs {
                        step: number,
                        repeat: false,
                        seen_done: true,
                        start_over: false,
                    });
                    cx.notify();
                })),
            );
        }
        card = card.child(
            div()
                .debug_selector(|| "process-step-fit".into())
                .p(px(10.))
                .rounded(px(4.))
                .bg(rgb(palette().warning_soft))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(if fit.is_empty() {
                    t!("Step {number}: the tools stay as they are.", number = number)
                } else {
                    t!(
                        "Step {number}, to fit: {a}",
                        number = number,
                        a = tools(fit)
                    )
                })
                .children(steps.mat.map(|mat| {
                    div().debug_selector(|| "process-step-mat".into()).child(tr(match mat {
                        MatMove::PutIn => "Put the electrostatic mat in.",
                        MatMove::TakeOut => "Take the electrostatic mat out.",
                        MatMove::MustBeIn => {
                            "The electrostatic mat must be in the machine for this step."
                        }
                        MatMove::MustBeOut => {
                            "The electrostatic mat must not be in the machine for this step."
                        }
                    }))
                }))
                .child(tr(if steps.mat.is_some() && number == 1 {
                    "The material has to be lifted to move the mat. Check where it lies before you go on."
                } else if steps.mat.is_some() {
                    "The material has to be lifted to move the mat. Put it back in exactly the same place, or this step will not line up with the ones before."
                } else {
                    "Do not move the material."
                }))
                .when(steps.mat.is_some() && self.mat_not_reported(), |panel| {
                    panel.child(tr(
                        "The machine can't say whether the electrostatic mat is in. Look before you confirm.",
                    ))
                })
                .when(
                    step.tools.iter().any(|tool| tool.beside_carriage()),
                    |panel| {
                        panel.child(tr(
                            "The machine can't tell whether the tool beside the laser is pushed in fully. Check it by hand.",
                        ))
                    },
                ),
        );
        let unmoved = !steps.recalled || self.material_unmoved();
        if steps.recalled {
            card = card.child(
                div()
                    .id("process-step-unmoved")
                    .debug_selector(|| "process-step-unmoved".into())
                    .flex()
                    .gap(px(8.))
                    .cursor_pointer()
                    .child(if unmoved { "☑" } else { "☐" })
                    .child(div().flex_1().min_w_0().child(tr(
                        "I have checked: the material is in exactly the same place as for the last step.",
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.step_unmoved =
                            (!unmoved).then(|| (this.metadata.document_id.clone(), number));
                        cx.notify();
                    })),
            );
        }
        if let Some((_, message)) = &self.step_message {
            card = card.child(
                div()
                    .debug_selector(|| "process-step-message".into())
                    .text_color(rgb(palette().danger))
                    .child(refusal(message)),
            );
        }
        let reconnect =
            (self.step_message.as_ref()).is_some_and(|(code, _)| code == "reconnect_needed");
        if connected && reconnect {
            return Some(
                card.child(
                    button(
                        "process-step-disconnect",
                        tr("Disconnect").to_string(),
                        !self.upload.busy,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_message = None;
                        this.connection_action(false, cx);
                        cx.notify();
                    })),
                ),
            );
        }
        if !connected {
            return Some(
                card.child(
                    button(
                        "process-step-connect",
                        tr("Connect").to_string(),
                        !self.upload.busy,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_message = None;
                        this.connection_action(true, cx);
                        cx.notify();
                    })),
                ),
            );
        }
        let label = if self.step_pending {
            tr("Reading the machine…").to_string()
        } else if steps.mat.is_some() && step.state != StepState::ToDo {
            t!("Ready: do step {number} again", number = number)
        } else if steps.mat.is_some() {
            t!("Ready: go on with step {number}", number = number)
        } else if step.state != StepState::ToDo {
            t!("Fitted: do step {number} again", number = number)
        } else {
            t!("Fitted: go on with step {number}", number = number)
        };
        if step.tools.iter().any(|tool| tool.in_carriage()) {
            card = card.child(
                div()
                    .debug_selector(|| "process-step-blade-moves".into())
                    .text_color(rgb(palette().text_muted))
                    .child(tr(accessories_ui::BLADE_MOVES_TEXT)),
            );
        }
        Some(
            card.child(
                button(
                    "process-step-confirm",
                    label,
                    unmoved && !self.step_pending && !self.upload.busy,
                )
                .when(unmoved, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_step(number, cx);
                        cx.notify();
                    }))
                }),
            )
            .child(restart(cx)),
        )
    }
}

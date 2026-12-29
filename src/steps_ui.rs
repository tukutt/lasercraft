//! The steps of a design that needs a change of tool, on the Process pages:
//! what is done, what to fit now, and the confirmation that reads the machine.
use super::*;
use lasercraft::session::{ProcessSteps, StepStatus, StepsPhase};

/// "Laser + Fine blade", in the order they work.
fn tools(names: &[SheetTool]) -> String {
    (names.iter())
        .map(|tool| tr(tool.short_label()).to_string())
        .collect::<Vec<_>>()
        .join(" + ")
}

fn step_title(step: &StepStatus) -> String {
    let mut layers: Vec<String> = Vec::new();
    if step.images {
        layers.push(tr("Images").to_string());
    }
    layers.extend(step.layers.iter().map(|name| tr_name(name).to_string()));
    format!("{} · {}", tools(&step.tools), layers.join(", "))
}

/// A refused confirmation as shown: the sentence and the tools it names.
fn refusal(message: &str) -> String {
    let mut text = tr_text(message);
    let names = [
        "Empty multi-function module",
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

    /// One line for Preview: how many steps and changes of tool.
    pub(super) fn steps_line(&self) -> Option<String> {
        let steps = self.process_steps.as_ref()?;
        let list = (steps.steps.iter())
            .map(|step| format!("{}. {}", step.number, tools(&step.tools)))
            .collect::<Vec<_>>()
            .join("   ");
        Some(t!(
            "{a} steps, tool changes: {b} — {c}",
            a = steps.steps.len(),
            b = steps.changes,
            c = list
        ))
    }

    /// Read the machine again and, if it holds the step's tools, prepare it.
    /// The job still waits for Start and for the machine's own button.
    fn confirm_step(&mut self, number: usize, cx: &mut Context<Self>) {
        if self.step_pending || self.upload.busy {
            return;
        }
        self.step_pending = true;
        self.step_message = None;
        let handle = self.handle.clone();
        let (id, revision) = (self.metadata.document_id.clone(), self.metadata.revision);
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.confirm_process_step(&id, revision, number) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.step_pending = false;
                studio.refresh_steps();
                match result {
                    Ok(steps) => {
                        studio.process_steps = Some(steps);
                        studio.continue_process(cx);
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

    fn choose_step(&mut self, number: usize, repeat: bool) {
        let result = self.handle.choose_process_step(
            &self.metadata.document_id,
            self.metadata.revision,
            number,
            repeat,
        );
        self.step_message = None;
        self.step_repeat = None;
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
                && (!current || step.done);
            let id = format!("process-step-{number}");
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
                    .child(div().flex_shrink_0().child(if step.done {
                        "✓".to_owned()
                    } else {
                        number.to_string()
                    }))
                    .child(div().flex_1().min_w_0().child(step_title(step)))
                    .when(choosable, |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.step_repeat = Some(number);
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
        if let Some(number) = self.step_repeat {
            return Some(
                card.child(t!(
                    "Do step {number} next? If it was already done, it is done again on the same material.",
                    number = number
                ))
                .child(
                    button(
                        "process-step-repeat",
                        t!("Do step {number}", number = number),
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_step(number, true);
                        cx.notify();
                    })),
                )
                .child(
                    button("process-step-keep", tr("Not now").to_string(), true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.step_repeat = None;
                            cx.notify();
                        }),
                    ),
                ),
            );
        }
        let step = steps.step();
        match steps.phase {
            StepsPhase::Ready | StepsPhase::Running | StepsPhase::Finished => return Some(card),
            StepsPhase::DesignChanged => {
                return Some(
                    card.child(
                        div()
                            .text_color(rgb(palette().danger))
                            .child(tr(lasercraft::session::STEPS_DESIGN_CHANGED_TEXT)),
                    )
                    .child(
                        button(
                            "process-steps-restart",
                            tr("Start again from step 1").to_string(),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_repeat = Some(1);
                            cx.notify();
                        })),
                    ),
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
        card = card.child(
            div()
                .debug_selector(|| "process-step-fit".into())
                .p(px(10.))
                .rounded(px(4.))
                .bg(rgb(palette().warning_soft))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(if step.fit.is_empty() {
                    t!("Step {number}: the tools stay as they are.", number = number)
                } else {
                    t!(
                        "Step {number}, to fit: {a}",
                        number = number,
                        a = tools(&step.fit)
                    )
                })
                .child(tr("Do not move the material."))
                .when(
                    step.tools.iter().any(|tool| tool.beside_carriage()),
                    |panel| {
                        panel.child(tr(
                            "The machine can't tell whether the tool beside the laser is pushed in fully. Check it by hand.",
                        ))
                    },
                ),
        );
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
        } else {
            t!("Fitted: go on with step {number}", number = number)
        };
        Some(
            card.child(
                button(
                    "process-step-confirm",
                    label,
                    !self.step_pending && !self.upload.busy,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm_step(number, cx);
                    cx.notify();
                })),
            ),
        )
    }
}

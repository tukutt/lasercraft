//! The inkjet module in the window: the settings of a print layer, and the
//! magnetic cap that comes off before a print and goes back on after it.
use super::*;
use lasercraft::ink::{InkSettings, InkSettingsPatch};
use lasercraft::session::CapStatus;

/// How a missing colour is brought back, in order.
const CLEANING_STEPS: [&str; 6] = [
    "1. Take the cartridge out.",
    "2. Press the nozzle plate gently several times on a paper towel damp with a little warm water, until all three colours leave a mark.",
    "3. If the ink has dried hard, stand only the nozzle plate in a little warm water for 2 to 3 minutes.",
    "4. Dry it well.",
    "5. Put the cartridge back and close both side latches, then test again.",
    "Never let water touch the chip or the contacts.",
];

/// Where the window of the ink test stands.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum InkTestStep {
    /// The cap has to come off first.
    TakeCapOff,
    Running,
    /// Are all the colours on the paper?
    Look,
    /// One is not: how to clean, and again.
    Missing,
    /// Home needs a clear bed and the cap off.
    ClearBed,
    Homing,
    HomeDone,
    Failed(String),
}

impl Studio {
    /// The layer of the selection and how it prints, when it prints.
    pub(super) fn active_ink(&self) -> Option<(u8, InkSettings)> {
        let layer = self.selection_layer()?;
        (self.document.layer_tool(layer).prints()).then(|| (layer, self.document.layer_ink(layer)))
    }

    fn patch_ink(&mut self, patch: InkSettingsPatch) {
        if let Some((layer, _)) = self.active_ink() {
            self.edit_layer(json!({"layer":layer,"ink":patch}));
        }
    }

    pub(super) fn ink_controls(&self, ink: InkSettings, cx: &mut Context<Self>) -> Div {
        let intensity = |delta: i8| {
            (ink.intensity_percent.checked_add_signed(delta))
                .filter(|percent| (10..=100).contains(percent))
                .map(|percent| InkSettingsPatch {
                    intensity_percent: Some(percent),
                    ..Default::default()
                })
        };
        let passes = |delta: i8| {
            (ink.passes.checked_add_signed(delta))
                .filter(|passes| (1..=10).contains(passes))
                .map(|passes| InkSettingsPatch {
                    passes: Some(passes),
                    ..Default::default()
                })
        };
        let note = |text: &'static str| div().text_color(rgb(palette().text_muted)).child(tr(text));
        div()
            .debug_selector(|| "ink-settings".into())
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.tool_stepper(
                "ink-intensity",
                "Ink intensity (%)",
                ink.intensity_percent.to_string(),
                intensity(-10),
                intensity(10),
                Self::patch_ink,
                cx,
            ))
            .child(self.tool_stepper(
                "ink-passes",
                "Passes",
                ink.passes.to_string(),
                passes(-1),
                passes(1),
                Self::patch_ink,
                cx,
            ))
            .child(note("There is no white and no black ink. White stays the colour of the material, and black is mixed from the three colours."))
            .child(note("Print area: from 4 to 300 mm across and from 13 to 299 mm down."))
            .child(Self::ink_test_button("ink-test", cx))
    }

    fn ink_test_button(id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        Self::cap_button(id, "Ink test", false).on_click(cx.listener(|this, _, _, cx| {
            this.open_ink_test();
            cx.notify();
        }))
    }

    /// The ink test beside the machine, while its inkjet module is connected.
    /// The settings of a print layer can be on screen at the same time.
    pub(super) fn machine_ink_test(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.inkjet_connected().then(|| {
            div()
                .px(px(16.))
                .py(px(8.))
                .text_size(px(11.))
                .child(Self::ink_test_button("machine-ink-test", cx))
        })
    }

    pub(super) fn inkjet_connected(&self) -> bool {
        use lasercraft::{device::ConnectionState, identity::HeadModule};
        let connection = &self.handle.device().connection;
        connection.state == ConnectionState::Connected
            && connection.module == Some(HeadModule::Inkjet)
    }

    fn open_ink_test(&mut self) {
        self.open_ink_window(InkTestStep::TakeCapOff);
    }

    pub(super) fn ask_before_home(&mut self) {
        self.open_ink_window(InkTestStep::ClearBed);
    }

    fn open_ink_window(&mut self, step: InkTestStep) {
        match self.automatic_distance_blocker() {
            Some(reason) => self.message = Notice::info(reason),
            None => self.ink_test = Some(step),
        }
    }

    /// Home, right where the ink test, Distance or a print was refused because
    /// the machine's own homing was interrupted.
    pub(super) fn home_offer(&self, id: &'static str, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let refused = (self.automatic_distance.current.as_ref()).is_some_and(|current| {
            current.attempt_phase.as_deref() == Some("failed")
                && current.attempt_error.as_deref() == Some("inkjet_needs_home")
        }) || self.upload.message == HOMING_REFUSED_TEXT;
        (refused && self.inkjet_connected()).then(|| {
            Self::cap_button(id, "Home the laser head", false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.ask_before_home();
                    cx.stop_propagation();
                    cx.notify();
                },
            ))
        })
    }

    fn run_ink_action(&mut self, action: HeadAction, cx: &mut Context<Self>) {
        if let Some(reason) = self.automatic_distance_blocker() {
            self.ink_test = Some(InkTestStep::Failed(reason.into()));
            return;
        }
        self.ink_test = Some(if action == HeadAction::InkTest {
            InkTestStep::Running
        } else {
            InkTestStep::Homing
        });
        self.begin_head_action(action, cx);
        if self.automatic_distance.pending.is_none() {
            self.ink_test = Some(InkTestStep::Failed(self.message.text.clone()));
        }
    }

    pub(super) fn ink_test_refused(&mut self, error: Option<String>) {
        self.ink_test = Some(InkTestStep::Failed(error.unwrap_or_default()));
    }

    /// Follow the running test to its question.
    pub(super) fn observe_ink_test(&mut self) {
        let homing = self.ink_test == Some(InkTestStep::Homing);
        if !homing && self.ink_test != Some(InkTestStep::Running)
            || self.automatic_distance.pending.is_some()
        {
            return;
        }
        let Some(current) = (self.automatic_distance.current.as_ref())
            .filter(|v| if homing { v.home_only } else { v.ink_test })
        else {
            return;
        };
        self.ink_test = match current.attempt_phase.as_deref() {
            Some("complete") if homing => {
                if self.upload.message == HOMING_REFUSED_TEXT {
                    self.upload.message.clear();
                }
                Some(InkTestStep::HomeDone)
            }
            Some("complete") => Some(InkTestStep::Look),
            Some("failed") => Some(InkTestStep::Failed(
                (self.automatic_distance.failure_label())
                    .unwrap_or_default()
                    .into(),
            )),
            _ => return,
        };
    }

    pub(super) fn ink_test_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        let step = self.ink_test.as_ref()?;
        let close = |label, main| {
            Self::cap_button("ink-test-close", label, main).on_click(cx.listener(
                |this, _, _, cx| {
                    this.ink_test = None;
                    cx.notify();
                },
            ))
        };
        let run = |label, action| {
            Self::cap_button("ink-test-run", label, true).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.run_ink_action(action, cx);
                    cx.notify();
                },
            ))
        };
        let homing = matches!(
            step,
            InkTestStep::ClearBed | InkTestStep::Homing | InkTestStep::HomeDone
        ) || (self.automatic_distance.current.as_ref()).is_some_and(|v| v.home_only)
            && matches!(step, InkTestStep::Failed(_));
        let (text, more, buttons): (String, _, _) = match step {
            InkTestStep::TakeCapOff => (
                tr(lasercraft::session::CAP_OFF_TEXT).into(),
                vec![tr(
                    "The print head then goes to the pad of test papers, right of the work area, and sprays a little of each colour. If the top sheet is full, peel it off first.",
                )],
                vec![
                    close("Not now", false),
                    run("The cap is off, start the test", HeadAction::InkTest),
                ],
            ),
            InkTestStep::Running => (
                tr("Testing the ink. Keep the cover closed.").into(),
                vec![],
                vec![],
            ),
            InkTestStep::Look => (
                tr("Look at the test paper. Are cyan (blue), magenta (pink) and yellow all there?")
                    .into(),
                vec![],
                vec![
                    Self::cap_button("ink-test-missing", "A colour is missing", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.ink_test = Some(InkTestStep::Missing);
                            cx.notify();
                        }),
                    ),
                    close("All three are there", true),
                ],
            ),
            InkTestStep::Missing => (
                tr("Clean the nozzle plate of the cartridge, where the ink comes out:").into(),
                CLEANING_STEPS.map(tr).to_vec(),
                vec![close("Stop here", false), run("Test again", HeadAction::InkTest)],
            ),
            InkTestStep::ClearBed => (
                tr(lasercraft::session::CLEAR_BED_TEXT).into(),
                vec![],
                vec![
                    close("Not now", false),
                    run(
                        "Bed clear and cap off, start Home",
                        HeadAction::HomeOverClearBed,
                    ),
                ],
            ),
            InkTestStep::Homing => (
                tr("The head is going to its zero point. Keep the cover closed.").into(),
                vec![],
                vec![],
            ),
            InkTestStep::HomeDone => (
                tr("The machine has found its zero point. Nothing else was started: you can now start again what was refused.").into(),
                vec![],
                vec![close("Close", true)],
            ),
            InkTestStep::Failed(error) => (
                tr_text(error),
                vec![],
                (self.home_offer("ink-test-home", cx).into_iter())
                    .chain([close("Close", true)])
                    .collect(),
            ),
        };
        let moving = MovingWindow::new("ink-test-window");
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x11182766))
                .child(
                    div()
                        .debug_selector(|| "ink-test-window".into())
                        .w(px(560.))
                        .p(px(24.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .bg(rgb(palette().panel))
                        .text_color(rgb(palette().text))
                        .text_size(px(13.))
                        .rounded(px(11.))
                        .child(
                            div()
                                .text_size(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr(if homing {
                                    "Home the laser head"
                                } else {
                                    "Ink test"
                                }))
                                .map(|title| moving.title(24., title)),
                        )
                        .child(SharedString::from(text))
                        .children(more.into_iter().enumerate().map(|(index, text)| {
                            div()
                                .debug_selector(move || format!("ink-test-step-{index}"))
                                .child(text)
                        }))
                        .child(div().flex().justify_end().gap(px(12.)).children(buttons))
                        .map(|window| moving.window(window)),
                ),
        )
    }

    /// Whether a print layer goes out, for what Preview has to say about it.
    pub(super) fn prints_something(&self) -> bool {
        (self.document.tool_runs().iter()).any(|run| run.tool.prints())
    }

    /// Whether the job, or its current step, is a print.
    pub(super) fn step_prints(&self) -> bool {
        match self.process_steps.as_ref() {
            Some(steps) => steps.step().tools.iter().any(|tool| tool.prints()),
            None => {
                (self.document.tool_steps().first()).is_some_and(|step| step.main_tool().prints())
            }
        }
    }

    /// Keep the reminder up to date without waiting for the session.
    pub(super) fn refresh_ink_cap(&mut self) -> bool {
        self.ink_cap_question &= self.scene == Scene::Process;
        let Some(cap) = self.handle.try_ink_cap_status() else {
            return false;
        };
        let changed = self.ink_cap != cap;
        self.ink_cap = cap;
        changed
    }

    /// Ask for the cap before the prepared print `id` goes out. `true` when
    /// the question is open and nothing may be sent yet.
    pub(super) fn ask_for_cap(&mut self, id: &str) -> bool {
        self.ink_cap_question = self.handle.ink_cap_needed(id);
        self.ink_cap_question
    }

    fn cap_is_off(&mut self, cx: &mut Context<Self>) {
        self.ink_cap_question = false;
        match (self.handle).confirm_cap_off(&self.metadata.document_id, self.metadata.revision) {
            Ok(()) => self.begin_upload(cx),
            Err(error) => self.upload.message = error.message,
        }
    }

    pub(super) fn cap_button(id: &'static str, label: &'static str, main: bool) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .min_h(px(34.))
            .px(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .text_center()
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(palette().border))
            .cursor_pointer()
            .when(main, |button| {
                button
                    .bg(rgb(palette().primary))
                    .text_color(rgb(palette().on_accent))
            })
            .focusable()
            .tab_stop(true)
            .focus_visible(|s| s.border_color(rgb(palette().accent)))
            .child(tr(label))
    }

    pub(super) fn cap_question_overlay(&self, cx: &mut Context<Self>) -> Div {
        let moving = MovingWindow::new("ink-cap-question");
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x11182766))
            .child(
                div()
                    .debug_selector(|| "ink-cap-question".into())
                    .w(px(560.))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .bg(rgb(palette().panel))
                    .text_color(rgb(palette().text))
                    .text_size(px(13.))
                    .rounded(px(11.))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Take the cap off the print head"))
                            .map(|title| moving.title(24., title)),
                    )
                    .child(tr(lasercraft::session::CAP_OFF_TEXT))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(12.))
                            .child(
                                Self::cap_button("ink-cap-test", "Test the ink first", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ink_cap_question = false;
                                        this.request_upload_back(cx);
                                        this.open_ink_test();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Self::cap_button("ink-cap-later", "Not now", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.ink_cap_question = false;
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                Self::cap_button("ink-cap-off", "The cap is off", true).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.cap_is_off(cx);
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .map(|window| moving.window(window)),
            )
    }

    /// What to do with the cap now that the head is done, until it is done.
    pub(super) fn cap_reminder(&self, cx: &mut Context<Self>) -> Option<Div> {
        let cap = self.ink_cap?;
        let text = cap.text()?;
        Some(
            div()
                .debug_selector(|| "ink-cap-reminder".into())
                .p(px(12.))
                .rounded(px(5.))
                .text_size(px(12.))
                .text_color(rgb(palette().text))
                .bg(rgb(if cap == CapStatus::MayBeOpen {
                    palette().danger_soft
                } else {
                    palette().warning_soft
                }))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(tr(text))
                .child(
                    Self::cap_button("ink-cap-back", "The cap is back on", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Err(error) = this.handle.confirm_cap_back() {
                                this.message = Notice::error(error.message);
                            }
                            this.refresh_ink_cap();
                            cx.notify();
                        }),
                    ),
                ),
        )
    }
}

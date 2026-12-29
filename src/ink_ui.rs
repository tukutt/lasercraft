//! The inkjet module in the window: the settings of a print layer, and the
//! magnetic cap that comes off before a print and goes back on after it.
use super::*;
use lasercraft::ink::{InkSettings, InkSettingsPatch};
use lasercraft::session::CapStatus;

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

    fn cap_button(id: &'static str, label: &'static str, main: bool) -> Stateful<Div> {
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
                    .w(px(480.))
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
                            .child(tr("Take the cap off the print head")),
                    )
                    .child(tr(lasercraft::session::CAP_OFF_TEXT))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(12.))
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
                    ),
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

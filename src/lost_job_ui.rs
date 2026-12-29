//! The page of a job whose connection was lost: what the machine reports now,
//! Reconnect and Back to editor. It never says that the job has stopped, and
//! offers no command, since none can reach that job from a new connection.
use super::*;
use lasercraft::device::{ConnectionState, LostJob};
use lasercraft::session::JOB_NOT_CONFIRMED_TEXT;

/// Heading and guidance for the machine's report on a live connection.
fn reported(job: &LostJob) -> (String, &'static str) {
    const OWN_BUTTONS: &str = "This connection cannot pause or stop that job. Use the machine's own buttons, and do not leave it unattended.";
    match job.report {
        None => (
            tr("Connected. Reading the machine's state…").to_owned(),
            "The laser may still be running. Check the machine itself.",
        ),
        Some("prepared") => (
            tr("The machine reports that a job is ready to start").to_owned(),
            "Its button would start that job. This connection cannot cancel it: use the machine's own buttons.",
        ),
        Some("working") => (
            tr("The machine reports that it is working").to_owned(),
            OWN_BUTTONS,
        ),
        Some("paused") => (
            tr("The machine reports that the job is paused").to_owned(),
            OWN_BUTTONS,
        ),
        Some("finished") => (
            tr("The machine reports that the job is complete").to_owned(),
            "Check the part and the machine. It is not idle yet.",
        ),
        Some("idle") => (
            tr("The machine reports that it is idle").to_owned(),
            "New work can start. Lasercraft did not see how the job ended, so check the part first.",
        ),
        Some(_) if job.mode.as_deref() == Some("P_SLEEP") => (
            tr("The machine reports that it is asleep").to_owned(),
            "Check the machine itself and wake it, so that it can report that it is idle.",
        ),
        Some(_) => (
            t!(
                "The machine reports another state ({mode})",
                mode = job.mode.clone().unwrap_or_else(|| "?".into())
            ),
            "The laser may still be running. Check the machine itself.",
        ),
    }
}

impl Studio {
    /// Whether the machine still has to report that it is idle.
    pub(super) fn job_unconfirmed(&self) -> bool {
        let device = self.handle.device();
        device.lost_job.as_ref().is_some_and(|job| !job.settled())
    }

    /// The lost job this page shows. It stays to say that the machine is idle.
    pub(super) fn shown_lost_job(&self) -> Option<LostJob> {
        (self.scene == Scene::Process && self.lost_job_open)
            .then(|| self.handle.device().lost_job.clone())
            .flatten()
    }

    /// Process, framing, head movement and marking show the lost job instead.
    pub(super) fn open_lost_job(&mut self) -> bool {
        if !self.job_unconfirmed() {
            return false;
        }
        self.cancel_process_intent();
        self.process_tip_open = None;
        self.lost_job_open = true;
        self.scene = Scene::Process;
        true
    }

    /// The job page turns into this one when its connection is lost.
    pub(super) fn observe_lost_job(&mut self) {
        if self.scene == Scene::Process && self.job_unconfirmed() {
            self.lost_job_open = true;
            self.processing_cancel = None;
            self.processing_close = None;
            self.close_after_process = false;
        }
    }

    pub(super) fn leave_lost_job(&mut self) {
        self.lost_job_open = false;
        // Its page must not return for this drawing once the machine is idle.
        self.upload.attempt = None;
        self.upload.message.clear();
        self.scene = Scene::Editor;
        self.message = if self.job_unconfirmed() {
            Notice::warning(JOB_NOT_CONFIRMED_TEXT)
        } else {
            Notice::default()
        };
    }

    fn can_reconnect(&self) -> bool {
        let device = self.handle.device();
        !self.upload.busy
            && device.connection.pending_operation.is_none()
            && matches!(
                device.connection.state,
                ConnectionState::Disconnected | ConnectionState::Failed
            )
    }

    pub(super) fn lost_job_page(&self, job: &LostJob, cx: &mut Context<Self>) -> Div {
        let connection = &self.handle.device().connection;
        let connected = connection.state == ConnectionState::Connected;
        let settled = job.settled();
        let (heading, guidance) = if connected || settled {
            reported(job)
        } else {
            (
                tr("Connection lost during the job").to_owned(),
                "The laser may still be running. Check the machine itself before you leave it, and use its own buttons to pause or stop it.",
            )
        };
        let problem = (!settled && connection.state == ConnectionState::Failed)
            .then_some(connection.last_error.as_ref())
            .flatten()
            .map(|error| device_connection_ui::connection_problem(error.kind));
        let can_reconnect = self.can_reconnect();
        let (ground, mark) = if settled {
            (palette().success_soft, palette().success)
        } else {
            (palette().warning_soft, palette().warning)
        };
        let focus = self
            .process_action_focus
            .as_ref()
            .expect("Process focus initialized");
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_1()
                .h(px(40.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .focus_visible(|s| s.border_2().border_color(rgb(palette().accent)))
                .when(primary, |button| {
                    button
                        .bg(rgb(palette().primary))
                        .text_color(rgb(palette().on_accent))
                })
                .flex()
                .items_center()
                .justify_center()
                .child(tr(label))
        };
        let text = |text: String| div().w_full().text_center().whitespace_normal().child(text);
        div()
            .track_focus(
                self.process_focus
                    .as_ref()
                    .expect("Process focus initialized"),
            )
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .text_color(rgb(palette().text))
            .bg(rgb(palette().window))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.leave_lost_job();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .debug_selector(|| "lost-job".into())
                    .w(px(520.))
                    .p(px(28.))
                    .rounded(px(10.))
                    .bg(rgb(palette().panel))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .size(px(72.))
                            .rounded_full()
                            .bg(rgb(ground))
                            .text_color(rgb(mark))
                            .text_size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if settled { "✓" } else { "!" }),
                    )
                    .child(
                        text(heading)
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(text(tr(guidance).to_owned()))
                    .when(!settled, |panel| {
                        panel.child(
                            text(tr("New work stays refused until the machine reports that it is idle.").to_owned())
                            .text_color(rgb(palette().text_muted)),
                        )
                    })
                    .children(problem.map(|problem| {
                        text(tr(problem).to_owned())
                            .debug_selector(|| "lost-job-problem".into())
                            .text_color(rgb(palette().danger))
                    }))
                    .child(
                        div()
                            .w_full()
                            .pt(px(8.))
                            .flex()
                            .gap(px(12.))
                            .child(
                                button("lost-job-back", "Back to editor", settled)
                                    .track_focus(&focus[0])
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.leave_lost_job();
                                        cx.notify();
                                    })),
                            )
                            .when(!connected && !settled, |row| {
                                let label = if can_reconnect {
                                    "Reconnect"
                                } else {
                                    "Connecting to device…"
                                };
                                row.child(
                                    button("lost-job-reconnect", label, can_reconnect)
                                        .when(!can_reconnect, |button| {
                                            button.text_color(rgb(palette().text_muted))
                                        })
                                        .when(can_reconnect, |button| {
                                            button.track_focus(&focus[1]).cursor_pointer().on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    if this.can_reconnect() {
                                                        this.connection_action(true, cx);
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                        }),
                                )
                            }),
                    ),
            )
    }
}

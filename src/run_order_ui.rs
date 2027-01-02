//! Run order: every line of the work as the job does it, the stops between
//! them, and the arrows that change it. It is made from the design alone, so
//! it is the same with the machine off. The Process page shows it too.
use super::*;
use lasercraft::{
    device::ConnectionState,
    job::{LineCheck, check_lines},
    panels::Panel,
    run_order::{PlaceReason, RunOrderMode, WorkLine, WorkPlan},
    session::{StepState, StepsPhase},
    tool::ToolStep,
};

/// Which document, sheet and revision an order was read for.
type OrderKey = (String, u64, u64);

/// What the view keeps between frames.
#[derive(Default)]
pub(super) struct RunOrderView {
    pub(super) plan: Option<(OrderKey, WorkPlan)>,
    /// What stands in the way of each line; compiling them takes a while.
    checks: Option<(OrderKey, Vec<LineCheck>)>,
    checking: bool,
}

impl RunOrderView {
    fn is_for(&self, key: &OrderKey) -> bool {
        self.plan.as_ref().is_some_and(|(read, _)| read == key)
    }
    fn check(&self, index: usize) -> Option<&LineCheck> {
        let (key, checks) = self.checks.as_ref()?;
        self.is_for(key).then(|| checks.get(index)).flatten()
    }
}

fn reason_text(reason: PlaceReason) -> &'static str {
    match reason {
        PlaceReason::CutsLast => "Cuts last",
        PlaceReason::BeforeCuts => "Before the cuts",
        PlaceReason::SavesStop => "Here to save a stop",
        PlaceReason::LayerOrder => "As in the layer list",
    }
}

fn note(text: String, colour: u32) -> Div {
    div()
        .text_size(px(11.))
        .whitespace_normal()
        .text_color(rgb(colour))
        .child(text)
}

impl Studio {
    /// Read the order again when the design has changed, and check its lines
    /// while they are shown.
    pub(super) fn refresh_run_order(&mut self, cx: &mut Context<Self>) {
        let key = (
            self.metadata.document_id.clone(),
            self.metadata.active_sheet_id,
            self.metadata.revision,
        );
        if !self.run_order.is_for(&key) {
            self.run_order.plan = Some((key.clone(), self.document.work_plan()));
        }
        if !self.panels.is_visible(Panel::RunOrder) && self.scene != Scene::Process {
            return;
        }
        let checked = (self.run_order.checks.as_ref()).is_some_and(|(read, _)| *read == key);
        if checked || self.run_order.checking {
            return;
        }
        self.run_order.checking = true;
        let document = self.document.clone();
        cx.spawn(async move |view, cx| {
            let checks = cx
                .background_executor()
                .spawn(async move { check_lines(&document) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.run_order.checking = false;
                studio.run_order.checks = Some((key, checks));
                // The design may have changed meanwhile.
                studio.refresh_run_order(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// What the arrows of the layer list did to the job.
    pub(super) fn layer_moved_text(&self) -> &'static str {
        match self.document.run_order_mode() {
            RunOrderMode::Automatic => {
                "Layer moved. In Run order, cuts last and fewer stops still come first."
            }
            RunOrderMode::Manual => "Layer moved. The manual Run order stays as it is.",
            RunOrderMode::Earlier => "Layers updated",
        }
    }

    fn move_run_order_line(&mut self, line: usize, to: usize) {
        self.layer_command_with(
            "move_run_order_line",
            json!({"line":line,"to":to}),
            "Line moved. The run order is manual.",
        );
    }

    pub(super) fn run_order_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut page = div()
            .id("run-order")
            .size_full()
            .overflow_y_scroll()
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(12.));
        let Some((_, plan)) = &self.run_order.plan else {
            return div().size_full().child(page);
        };
        let (title, text) = match plan.mode {
            RunOrderMode::Automatic => (
                "Automatic order",
                "Cuts last, then as few stops as possible, then the order of the layer list. Its arrows only decide between lines that are equal. Moving a line here makes the order manual.",
            ),
            RunOrderMode::Manual => (
                "Manual order",
                "Your order, kept exactly. The arrows of the layer list do not change it.",
            ),
            RunOrderMode::Earlier => (
                "Original order",
                "This project keeps the order it had when it was opened. It only changes if you choose the automatic order or move a line.",
            ),
        };
        page = page
            .child(
                div()
                    .debug_selector(|| "run-order-mode".into())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(title)),
            )
            .child(note(tr(text).to_string(), palette().text_muted));
        if plan.mode != RunOrderMode::Automatic {
            page = page.child(
                div()
                    .id("run-order-automatic")
                    .debug_selector(|| "run-order-automatic".into())
                    .min_h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.border_color(rgb(palette().accent)))
                    .hover(|s| s.bg(rgb(palette().accent_soft)))
                    .child(tr("Use the automatic order"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.layer_command_with(
                            "set_run_order",
                            json!({"mode":"automatic"}),
                            "The run order is automatic",
                        );
                        cx.notify();
                    })),
            );
        }
        let begun = self.process_steps.as_ref().is_some_and(|steps| {
            steps.phase != StepsPhase::DesignChanged
                && steps.steps.iter().any(|step| step.state != StepState::ToDo)
        });
        if begun {
            page = page.child(
                note(
                    tr("The steps of this design have begun and keep their order. If you change it, they start again from step 1.").to_string(),
                    palette().warning_text,
                )
                .debug_selector(|| "run-order-begun".into())
                .p(px(6.))
                .rounded(px(4.))
                .bg(rgb(palette().warning_soft)),
            );
        }
        page = page.child(self.run_order_lines(plan, true, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h(px(0.)).child(page))
            .child(self.run_buttons(cx))
    }

    /// The way to the panel from above Process, with the number of stops.
    pub(super) fn run_order_link(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (_, plan) = self.run_order.plan.as_ref()?;
        if plan.lines.is_empty() || self.panels.is_visible(Panel::RunOrder) {
            return None;
        }
        let early = plan.lines.iter().any(|line| line.cuts_before.is_some());
        let text = if plan.steps.len() > 1 {
            t!(
                "Run order · {lines} lines, stops: {stops}",
                lines = plan.lines.len(),
                stops = plan.steps.len() - 1
            )
        } else {
            tr("Run order").to_string()
        };
        Some(
            div()
                .id("run-order-open")
                .debug_selector(|| "run-order-open".into())
                .pb(px(7.))
                .flex()
                .justify_between()
                .text_size(px(11.))
                .text_color(rgb(if early {
                    palette().warning_text
                } else {
                    palette().accent
                }))
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                .child(if early { format!("⚠ {text}") } else { text })
                .child("›")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_panel(Panel::RunOrder, window, cx);
                    cx.notify();
                })),
        )
    }

    /// The order on the Process page, where it is only shown.
    pub(super) fn run_order_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (_, plan) = self.run_order.plan.as_ref()?;
        (!plan.lines.is_empty()).then(|| {
            div()
                .debug_selector(|| "process-run-order".into())
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child(tr("Run order")),
                )
                .child(self.run_order_lines(plan, false, cx))
        })
    }

    fn run_order_lines(&self, plan: &WorkPlan, editable: bool, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap(px(4.)).text_size(px(12.));
        if plan.lines.is_empty() {
            return list.child(
                div()
                    .debug_selector(|| "run-order-empty".into())
                    .whitespace_normal()
                    .child(tr("There is nothing to process. Draw or import something, or turn on Output for a layer.")),
            );
        }
        let mut step = 0;
        for (index, line) in plan.lines.iter().enumerate() {
            if line.step != step {
                step = line.step;
                list = list.child(self.run_order_stop(plan, step));
            }
            list = list.child(self.run_order_line(line, index, plan.lines.len(), editable, cx));
        }
        if self.handle.device().connection.state != ConnectionState::Connected {
            list = list.child(
                note(
                    tr("The machine is not connected, so the tools and the mat in it are not known. They are checked when it is.").to_string(),
                    palette().text_muted,
                )
                .debug_selector(|| "run-order-offline".into()),
            );
        }
        list
    }

    /// What a person does before step `number`, 1 first.
    fn run_order_stop(&self, plan: &WorkPlan, number: usize) -> Div {
        let step = &plan.steps[number - 1];
        let before = number.checked_sub(2).map(|index| &plan.steps[index]);
        let tools = (step.fit.iter())
            .map(|tool| match self.handle.known_laser() {
                Some(laser) if tool.is_laser() => {
                    format!("{} {} W", tr(tool.label()), laser.code())
                }
                _ => tr(tool.label()).to_string(),
            })
            .collect::<Vec<_>>()
            .join(" + ");
        let mut text = match (before, tools.is_empty()) {
            (None, _) => t!("Before the start, fit: {tools}.", tools = tools),
            (Some(_), false) => t!("Stop. Fit: {tools}.", tools = tools),
            (Some(_), true) => tr("Stop. The tools stay as they are.").to_string(),
        };
        let mat = match (before.is_some_and(ToolStep::on_mat), step.on_mat()) {
            (false, true) => Some("Put the electrostatic mat in."),
            (true, false) => Some("Take the electrostatic mat out."),
            _ => None,
        };
        if let Some(mat) = mat {
            text = format!("{text} {}", tr(mat));
        }
        let missing = step
            .fit
            .iter()
            .filter_map(|tool| self.tool_not_ticked(*tool));
        div()
            .debug_selector(move || format!("run-order-stop-{number}"))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(4.))
            .whitespace_normal()
            .bg(rgb(if before.is_some() {
                palette().warning_soft
            } else {
                palette().window
            }))
            .child(text)
            .children(missing.map(|text| note(text, palette().text_muted)))
    }

    fn run_order_line(
        &self,
        line: &WorkLine,
        index: usize,
        count: usize,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let number = index + 1;
        let arrow = |up: bool| {
            let to = if up { index } else { number + 1 };
            let possible = (1..=count).contains(&to);
            let id = format!("run-order-{}-{number}", if up { "up" } else { "down" });
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .w(px(20.))
                .h(px(22.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .text_size(px(10.))
                .text_color(rgb(palette().text_muted))
                .child(if up { "▲" } else { "▼" })
                .when(!possible, |arrow| arrow.opacity(0.25))
                .when(possible, |arrow| {
                    arrow
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .hover(|s| s.bg(rgb(palette().accent_soft)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_run_order_line(number, to);
                            cx.notify();
                        }))
                })
        };
        let name = if line.key.is_images() {
            tr("Images").to_string()
        } else {
            tr_name(&self.document.layer_title(line.key.layer)).to_string()
        };
        let work = format!(
            "{} · {}",
            tr(line.tool.short_label()),
            tr(line.tool.operation_label(line.key.operation))
        );
        let row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(16.)).flex_shrink_0().child(number.to_string()))
            .when(!line.key.is_images(), |row| {
                row.child(layers_ui::swatch(line.key.layer))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(name))
                    .child(note(work, palette().text_muted)),
            )
            .when(editable, |row| row.child(arrow(true)).child(arrow(false)));
        let mut notes = Vec::new();
        if line.own_settings > 0 {
            notes.push(note(
                t!(
                    "{n} of {total} objects with their own settings",
                    n = line.own_settings,
                    total = line.objects
                ),
                palette().text_muted,
            ));
        }
        if let Some(reason) = line.reason {
            notes.push(note(
                tr(reason_text(reason)).to_string(),
                palette().text_muted,
            ));
        }
        if let Some((air, off)) = self.line_air_text(line) {
            let colour = if off {
                palette().warning_text
            } else {
                palette().text_muted
            };
            notes.push(note(air, colour).debug_selector(move || format!("run-order-air-{number}")));
            if off {
                notes.push(note(
                    tr("Cutting with the air off: flames are more likely. Stay beside the machine.")
                        .to_string(),
                    palette().warning_text,
                ));
            }
        }
        if let Some(later) = line.cuts_before {
            notes.push(
                note(
                    t!(
                        "Cuts before line {n}: the piece could move before that work.",
                        n = later
                    ),
                    palette().warning_text,
                )
                .debug_selector(move || format!("run-order-early-cut-{number}")),
            );
        }
        if let Some(check) = self.run_order.check(index) {
            if let Some(problem) = &check.problem {
                notes.push(
                    note(
                        t!("Can't be processed: {reason}", reason = tr_text(problem)),
                        palette().danger,
                    )
                    .debug_selector(move || format!("run-order-problem-{number}")),
                );
            }
            if check.past_edge > 0 {
                notes.push(
                    note(
                        t!("Objects over the edge of the bed: {n}", n = check.past_edge),
                        palette().warning_text,
                    )
                    .debug_selector(move || format!("run-order-edge-{number}")),
                );
            }
        }
        div()
            .debug_selector(move || format!("run-order-line-{number}"))
            .px(px(6.))
            .py(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(palette().divider))
            .when(line.cuts_before.is_some(), |el| {
                el.bg(rgb(palette().warning_soft))
            })
            .child(row)
            .children(notes.into_iter().map(|note| note.pl(px(22.))))
    }
}

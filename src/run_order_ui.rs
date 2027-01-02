//! Run order: every line of the work as the job does it, the stops between
//! them, and the arrows that change it. It is made from the design alone, so
//! it is the same with the machine off. The Process page shows it too.
use super::*;
use crate::text_options_ui::text_button;
use lasercraft::{
    device::ConnectionState,
    job::{LineCheck, check_lines},
    panels::Panel,
    run_order::{PlaceReason, RunOrderMode, WorkKey, WorkLine, WorkPlan},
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
    /// The lines opened to show their objects.
    open: std::collections::HashSet<WorkKey>,
}

impl RunOrderView {
    fn is_for(&self, key: &OrderKey) -> bool {
        self.plan.as_ref().is_some_and(|(read, _)| read == key)
    }
    /// The objects of a line, 0 first, as its job does them.
    #[cfg(test)]
    pub(super) fn objects(&self, index: usize) -> Vec<u64> {
        self.check(index)
            .map_or(Vec::new(), |check| check.objects.clone())
    }
    fn check(&self, index: usize) -> Option<&LineCheck> {
        let (key, checks) = self.checks.as_ref()?;
        self.is_for(key).then(|| checks.get(index)).flatten()
    }
}

const STAYS_IN_LINE: &str = "An object stays in its line: its layer and its operation decide it. Change those to move it to another.";

/// The most objects a line lists; the order of the rest is left to automation.
const LISTED: usize = 200;

/// A line, or an object of one, held by the pointer. The places are 1 first.
#[derive(Clone)]
struct RunOrderDrag {
    line: usize,
    /// The line, and the object in it, when it is an object.
    object: Option<(WorkKey, u64)>,
    title: String,
}

impl Render for RunOrderDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .bg(rgb(palette().raised))
            .border_1()
            .border_color(rgb(palette().accent))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .child(self.title.clone())
    }
}

fn reason_text(reason: PlaceReason) -> &'static str {
    match reason {
        PlaceReason::InnerCut => "Inner cuts first",
        PlaceReason::CutsLast => "Cuts last",
        PlaceReason::BeforeCuts => "Before the cuts",
        PlaceReason::SavesStop => "Here to save a stop",
        PlaceReason::LayerOrder => "As in the layer list",
    }
}

/// A button as wide as the panel.
fn wide_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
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
        .child(tr(label))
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

    fn move_run_order_object(&mut self, line: usize, object: u64, to: usize) {
        self.layer_command_with(
            "move_run_order_line",
            json!({"line":line,"object":object,"to":to}),
            "Object moved. The order inside this line is yours.",
        );
    }

    /// Something was dropped on line `line`, or on the place `to` inside it.
    fn drop_on_run_order(&mut self, drag: &RunOrderDrag, line: usize, to: Option<usize>) {
        let Some((key, object)) = drag.object else {
            if drag.line != line {
                self.move_run_order_line(drag.line, line);
            }
            return;
        };
        let here = (self.run_order.plan.as_ref())
            .and_then(|(_, plan)| plan.lines.get(line - 1))
            .is_some_and(|line| line.key == key);
        if !here {
            self.message = Notice::info(tr(STAYS_IN_LINE));
        } else if let Some(to) = to {
            self.move_run_order_object(line, object, to);
        }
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
                "Cuts last, then as few stops as possible, then inner cuts before the cuts around them, then the order of the layer list. Its arrows only decide between lines that are equal. Moving a line here makes the order manual.",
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
                wide_button("run-order-automatic", "Use the automatic order").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.layer_command_with(
                            "set_run_order",
                            json!({"mode":"automatic"}),
                            "The run order is automatic",
                        );
                        cx.notify();
                    }),
                ),
            );
        }
        // Lines that each cut inside the other can't be helped.
        let late = (plan.lines.iter().enumerate()).any(|(index, line)| {
            line.late.iter().any(|cut| !cut.both)
                || (self.run_order.check(index)).is_some_and(|check| check.cut_loose.is_some())
        });
        if late {
            page = page.child(
                wide_button("run-order-inner-first", "Put the inner cuts first").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.layer_command_with(
                            "set_run_order",
                            json!({"mode":"inner_cuts_first"}),
                            "Inner cuts go first. The run order is manual.",
                        );
                        cx.notify();
                    }),
                ),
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
        let early = (plan.lines.iter()).any(|l| l.cuts_before.is_some() || !l.late.is_empty());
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
    ) -> Stateful<Div> {
        let number = index + 1;
        let layer = if line.key.is_images() {
            tr("Images").to_string()
        } else {
            tr_name(&self.document.layer_title(line.key.layer)).to_string()
        };
        let title = format!(
            "{} · {layer}",
            tr(line.tool.operation_label(line.key.operation))
        );
        let objects = match line.objects {
            1 => tr("1 object").to_string(),
            n => t!("{n} objects", n = n),
        };
        let work = format!("{} · {objects}", tr(line.tool.short_label()));
        let open = editable && self.run_order.open.contains(&line.key);
        let key = line.key;
        let drag = RunOrderDrag {
            line: number,
            object: None,
            title: title.clone(),
        };
        let heading = div()
            .id(("run-order-title", number))
            .debug_selector(move || format!("run-order-title-{number}"))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .whitespace_normal()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(note(work, palette().text_muted))
            .when(editable, |heading| {
                heading
                    .cursor_grab()
                    .on_drag(drag, |drag, _, _, cx| {
                        let drag = drag.clone();
                        cx.new(|_| drag)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_run_order_line(key);
                        cx.notify();
                    }))
            });
        let row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(editable, |row| {
                row.child(
                    div()
                        .id(("run-order-open", number))
                        .debug_selector(move || format!("run-order-open-{number}"))
                        .w(px(16.))
                        .h(px(22.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .text_size(px(10.))
                        .text_color(rgb(palette().text_muted))
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .hover(|s| s.bg(rgb(palette().accent_soft)))
                        .child(if open { "▾" } else { "▸" })
                        .on_hover(Studio::hint("Show the objects of this line", cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_run_order_line(key);
                            cx.notify();
                        })),
                )
            })
            .child(div().w(px(16.)).flex_shrink_0().child(number.to_string()))
            .when(!line.key.is_images(), |row| {
                row.child(layers_ui::swatch(line.key.layer))
            })
            .child(heading)
            .when(editable, |row| {
                row.child(self.order_arrow(number, None, index, count, cx))
                    .child(self.order_arrow(number, None, number + 1, count, cx))
            });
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
            let text = match line.inside {
                Some(layer) => t!(
                    "Inside {layer}, so cut before it",
                    layer = tr_name(&self.document.layer_title(layer))
                ),
                None => tr(reason_text(reason)).to_string(),
            };
            notes.push(
                note(text, palette().text_muted)
                    .debug_selector(move || format!("run-order-reason-{number}")),
            );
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
        for cut in &line.late {
            let (object, around) = (
                self.run_order_object_title(cut.object),
                self.run_order_object_title(cut.around),
            );
            let text = match cut.both {
                true => t!(
                    "{object} is cut after {around}, which is around it, in line {n}. Each of the two lines cuts inside the other: put these objects on one layer.",
                    object = object,
                    around = around,
                    n = cut.line
                ),
                false => t!(
                    "{object} is cut after {around}, which is around it, in line {n}: the part could have moved by then.",
                    object = object,
                    around = around,
                    n = cut.line
                ),
            };
            notes.push(
                note(text, palette().warning_text)
                    .debug_selector(move || format!("run-order-late-{number}")),
            );
        }
        if line.reason.is_some() && line.late.iter().any(|cut| !cut.both) {
            notes.push(note(
                tr("Cutting it first would add a stop.").to_string(),
                palette().text_muted,
            ));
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
            .id(("run-order-line", number))
            .debug_selector(move || format!("run-order-line-{number}"))
            .px(px(6.))
            .py(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(palette().divider))
            .when(line.cuts_before.is_some() || !line.late.is_empty(), |el| {
                el.bg(rgb(palette().warning_soft))
            })
            .when(editable, |el| {
                el.drag_over::<RunOrderDrag>(|style, _, _, _| {
                    style.border_color(rgb(palette().accent))
                })
                .on_drop(cx.listener(move |this, drag: &RunOrderDrag, _, cx| {
                    this.drop_on_run_order(drag, number, None);
                    cx.notify();
                }))
            })
            .child(row)
            .children(notes.into_iter().map(|note| note.pl(px(22.))))
            .when(open, |el| {
                el.child(self.run_order_objects(line, number, cx))
            })
    }

    fn toggle_run_order_line(&mut self, key: WorkKey) {
        if !self.run_order.open.remove(&key) {
            self.run_order.open.insert(key);
        }
    }

    /// Moves line `line`, or an object of it, to place `to` of `count`.
    fn order_arrow(
        &self,
        line: usize,
        object: Option<(u64, usize)>,
        to: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let possible = (1..=count).contains(&to);
        let up = to < object.map_or(line, |(_, place)| place);
        let way = if up { "up" } else { "down" };
        let id = match object {
            Some((_, place)) => format!("run-order-object-{way}-{line}-{place}"),
            None => format!("run-order-{way}-{line}"),
        };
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
                        match object {
                            Some((object, _)) => this.move_run_order_object(line, object, to),
                            None => this.move_run_order_line(line, to),
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
            })
    }

    /// The objects of an open line as its job does them, read from the line
    /// compiled on its own.
    fn run_order_objects(&self, line: &WorkLine, number: usize, cx: &mut Context<Self>) -> Div {
        let list = div()
            .debug_selector(move || format!("run-order-objects-{number}"))
            .mt(px(4.))
            .pl(px(16.))
            .flex()
            .flex_col()
            .gap(px(2.));
        let muted = |text: &'static str| note(tr(text).to_string(), palette().text_muted);
        if !line.orders_objects() {
            return list.child(
                muted("Printed as one picture, so its objects have no order.")
                    .debug_selector(move || format!("run-order-print-{number}")),
            );
        }
        let Some(check) = self.run_order.check(number - 1) else {
            return list.child(muted("Working out the order…"));
        };
        if check.problem.is_some() {
            return list.child(muted(
                "The order of the objects is known once this line can be made.",
            ));
        }
        let mut list = if line.objects_by_hand {
            list.child(muted(
                "Your order. Inside one object, inner cuts still go first.",
            ))
            .child(
                text_button(
                    format!("run-order-objects-automatic-{number}"),
                    "Automatic order for this line",
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.layer_command_with(
                        "set_run_order",
                        json!({"mode":"automatic","line":number}),
                        "The order inside this line is automatic",
                    );
                    cx.notify();
                })),
            )
        } else {
            list.child(muted(match line.cuts() {
                true if !line.tool.is_blade() => {
                    "Automatic order: inner cuts first, then the nearest."
                }
                true if self.document.blades_go_inside_first() => {
                    "Automatic order: as in the project, inner cuts first."
                }
                true => "As in the project.",
                false => "Automatic order.",
            }))
        };
        if check.mixed {
            list = list.child(muted(
                "Some objects are made in several parts, with others in between. They are listed where they begin.",
            ));
        }
        if let Some(id) = check.cut_loose {
            list = list.child(
                note(
                    t!(
                        "{name} is cut after the object around it, which could have moved by then.",
                        name = self.run_order_object_title(id)
                    ),
                    palette().warning_text,
                )
                .debug_selector(move || format!("run-order-loose-{number}")),
            );
        }
        let count = check.objects.len();
        for (index, &id) in check.objects.iter().take(LISTED).enumerate() {
            let place = index + 1;
            let title = self.run_order_object_title(id);
            let chosen = self
                .selection
                .observed
                .targets
                .contains(&SelectionTarget::Shape { id });
            let drag = RunOrderDrag {
                line: number,
                object: Some((line.key, id)),
                title: title.clone(),
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!(
                        "run-order-object-{number}-{place}"
                    )))
                    .debug_selector(move || format!("run-order-object-{number}-{place}"))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .pl(px(4.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgba(0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(palette().accent_soft)))
                    .when(chosen, |row| row.bg(rgb(palette().accent_soft)))
                    .child(
                        div()
                            .min_w(px(18.))
                            .text_color(rgb(palette().text_muted))
                            .child(place.to_string()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(self.order_arrow(number, Some((id, place)), index, count, cx))
                    .child(self.order_arrow(number, Some((id, place)), place + 1, count, cx))
                    .on_drag(drag, |drag, _, _, cx| {
                        let drag = drag.clone();
                        cx.new(|_| drag)
                    })
                    .drag_over::<RunOrderDrag>(|style, _, _, _| {
                        style.border_color(rgb(palette().accent))
                    })
                    .on_drop(cx.listener(move |this, drag: &RunOrderDrag, _, cx| {
                        this.drop_on_run_order(drag, number, Some(place));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_objects(vec![SelectionTarget::Shape { id }]);
                        cx.notify();
                    })),
            );
        }
        if count > LISTED {
            list = list.child(note(
                t!("And {n} more objects.", n = count - LISTED),
                palette().text_muted,
            ));
        }
        if !check.left_out.is_empty() {
            let names = (check.left_out.iter().take(5))
                .map(|id| self.run_order_object_title(*id))
                .collect::<Vec<_>>()
                .join(", ");
            let more = if check.left_out.len() > 5 { "…" } else { "" };
            list = list.child(note(
                t!(
                    "Nothing of their own to do, off the bed or cut with a neighbour: {names}",
                    names = format!("{names}{more}")
                ),
                palette().text_muted,
            ));
        }
        list.child(muted(STAYS_IN_LINE))
    }

    fn run_order_object_title(&self, id: u64) -> String {
        let target = SelectionTarget::Shape { id };
        tr_name(&lasercraft_ui_model::objects::title(&self.document, target)).to_string()
    }
}

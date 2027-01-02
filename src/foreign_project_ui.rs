//! What to check in a project saved for another machine: a window after
//! opening it, and the note before processing on objects over the bed's edge.
use super::*;
use lasercraft::controller::ImportReport;
use lasercraft::xs_machine::{OtherMachine, SheetOverEdge};

/// The status line of such a project; its link opens the window again.
pub(super) const CHECK: &str =
    "This project was made for another machine: check it before processing";

pub(super) struct ForeignProject {
    machine: OtherMachine,
    warnings: Vec<String>,
    pub open: bool,
    focus: Option<FocusHandle>,
}

impl ForeignProject {
    /// From the reply to Open; `None` for a project made for this machine.
    pub fn read(result: Option<&serde_json::Value>) -> Option<Self> {
        let report: ImportReport = serde_json::from_value(result?.clone()).ok()?;
        Some(Self {
            machine: report.other_machine?,
            warnings: report.warnings,
            open: true,
            focus: None,
        })
    }
}

fn paragraph(text: String) -> Div {
    div().whitespace_normal().child(text)
}

fn section(title: &'static str, about: Option<String>, lines: Vec<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(title)),
        )
        .children(about.map(|about| paragraph(about).text_color(rgb(palette().text_muted))))
        .children(lines.into_iter().map(|line| {
            div()
                .flex()
                .gap(px(6.))
                .child("•")
                .child(paragraph(line).flex_1().min_w_0())
        }))
}

impl Studio {
    fn length(&self, mm: f64) -> String {
        let units = self.display_units;
        format!("{} {}", units.format_length(mm), units.label())
    }

    fn sheet_line(&self, sheet: &SheetOverEdge) -> String {
        let mut text = match sheet.moved_mm {
            Some((right, down)) => {
                let mut moves = Vec::new();
                for (by, forward, back) in [
                    (right, "{a} to the right", "{a} to the left"),
                    (down, "{a} down", "{a} up"),
                ] {
                    if by != 0. {
                        let text = tr(if by > 0. { forward } else { back });
                        moves.push(text.replace("{a}", &self.length(by.abs())));
                    }
                }
                t!(
                    "{sheet}: moved onto the bed as one block, {moves}. Size and spacing are unchanged.",
                    sheet = sheet.name,
                    moves = moves.join(", ")
                )
            }
            None => {
                let size = format!(
                    "{} × {}",
                    self.length(sheet.width_mm),
                    self.length(sheet.height_mm)
                );
                match sheet.over_edge {
                    1 => t!(
                        "{sheet}: left as it is. Its artwork is {size}, and 1 object is over the edge of the bed.",
                        sheet = sheet.name,
                        size = size
                    ),
                    n => t!(
                        "{sheet}: left as it is. Its artwork is {size}, and {n} objects are over the edge of the bed.",
                        sheet = sheet.name,
                        size = size,
                        n = n
                    ),
                }
            }
        };
        if sheet.left_out > 0 {
            text.push(' ');
            text += &t!(
                "Missing because they were wholly off the bed: {n}.",
                n = sheet.left_out
            );
        }
        text
    }

    fn close_foreign_project(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.foreign_project {
            project.open = false;
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn foreign_project_open(&self) -> bool {
        self.scene == Scene::Editor && self.foreign_project.as_ref().is_some_and(|p| p.open)
    }

    /// Takes the keyboard when the window opens, so that Escape closes it.
    pub(super) fn focus_foreign_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.foreign_project_open()
            && let Some(project) = &mut self.foreign_project
            && project.focus.is_none()
        {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            project.focus = Some(focus);
        }
    }

    /// The link on the status line that opens the window again.
    pub(super) fn foreign_project_link(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        (self.foreign_project.is_some() && self.message == CHECK).then(|| {
            div()
                .id("foreign-project-link")
                .debug_selector(|| "foreign-project-link".into())
                .flex_shrink_0()
                .cursor_pointer()
                .underline()
                .child(tr("What to check"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(project) = &mut this.foreign_project {
                        project.open = true;
                        project.focus = None;
                    }
                    cx.notify();
                }))
        })
    }

    pub(super) fn foreign_project_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        let project = self.foreign_project.as_ref()?;
        let machine = &project.machine;
        let (title, about) = if machine.known {
            (
                t!("Project made for the {machine}", machine = machine.name),
                t!(
                    "It opened for your M1 Ultra, whose bed is {a} × {b}. Check these points before processing.",
                    a = self.length(self.document.width_mm),
                    b = self.length(self.document.height_mm)
                ),
            )
        } else {
            (
                t!("Project saved for “{machine}”", machine = machine.name),
                tr("Lasercraft does not know this machine and can't tell whether it is an M1 Ultra. Check these points before processing.").to_owned(),
            )
        };
        let mut body = div()
            .id("foreign-project-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(paragraph(about));
        if !machine.sheets.is_empty() {
            let mut lines: Vec<_> = machine.sheets.iter().map(|s| self.sheet_line(s)).collect();
            if machine.sheets.iter().any(|sheet| sheet.over_edge > 0) {
                lines.push(
                    tr("A part over the edge would be cut only up to the edge. Move it onto the bed or to another sheet first.").to_owned(),
                );
            }
            body = body.child(section("Place on the bed", None, lines));
        }
        if machine.settings_left {
            // A laser learned since the file was opened may be the file's own.
            let other = (self.handle.known_laser().map(|own| own.code()))
                .filter(|own| machine.laser != Some(format!("{own} W laser")));
            let about = match (&machine.laser, other) {
                (Some(laser), Some(power)) => t!(
                    "They were chosen for a {laser}, and yours is {power} W: they were not imported.",
                    laser = laser,
                    power = power
                ),
                (Some(laser), None) => t!(
                    "They were chosen for a {laser}. Lasercraft did not know which laser you have when it opened this file: they were not imported.",
                    laser = laser
                ),
                (None, _) => tr("The file does not say which laser they were chosen for: they were not imported.")
                    .to_owned(),
            };
            let lines = [
                "Every operation starts at 1 % power. Choose your material or your own settings, and test them on scrap first.",
                "If your machine was never connected with its laser, connect it and open the file again: Lasercraft then knows which laser you have.",
            ];
            body = body.child(section(
                "Power and speed to choose",
                Some(about),
                lines.map(|line| tr(line).to_owned()).into(),
            ));
        }
        if !machine.to_test.is_empty() {
            let about = match &machine.laser {
                Some(laser) => t!(
                    "Chosen for a {laser} on that machine, and kept as they are. Test them on scrap first.",
                    laser = laser
                ),
                None => {
                    tr("Chosen for that machine, and kept as they are. Test them on scrap first.")
                        .to_owned()
                }
            };
            let lines = (machine.to_test.iter())
                .map(|chosen| {
                    format!(
                        "{} · {}% · {} mm/s · {}",
                        tr(chosen.operation.to_owned()),
                        chosen.power_percent,
                        chosen.speed_mm_s,
                        match chosen.passes {
                            1 => tr("1 pass").to_owned(),
                            n => t!("{n} passes", n = n),
                        }
                    )
                })
                .collect();
            body = body.child(section("Power and speed to test again", Some(about), lines));
        }
        let left = |settings: &[lasercraft::xs_machine::LeftSetting]| {
            (settings.iter())
                .map(|setting| {
                    let values: Vec<_> = setting.values.iter().cloned().map(tr).collect();
                    format!("{} · {}", tr(setting.label.clone()), values.join(", "))
                })
                .collect::<Vec<_>>()
        };
        if !machine.unused.is_empty() {
            body = body.child(section(
                "Settings the M1 Ultra does not use",
                Some(
                    tr("Nothing to do: Lasercraft sets the air itself when it prepares the job.")
                        .to_owned(),
                ),
                left(&machine.unused),
            ));
        }
        if !machine.not_imported.is_empty() {
            body = body.child(section(
                "Settings not imported",
                Some(tr("Lasercraft does not support these settings yet.").to_owned()),
                left(&machine.not_imported),
            ));
        }
        if !project.warnings.is_empty() {
            let lines = project.warnings.iter().cloned().map(tr).collect();
            body = body.child(section("Other notes", None, lines));
        }
        let moving = MovingWindow::new("foreign-project");
        let panel = div()
            .id("foreign-project")
            .debug_selector(|| "foreign-project".into())
            .when_some(project.focus.as_ref(), |panel, focus| {
                panel.track_focus(focus)
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_foreign_project(cx);
                }
            }))
            .w(px(560.))
            .max_h(relative(0.88))
            .p(px(22.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .text_size(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .map(|title| moving.title(22., title)),
            )
            .child(body)
            .child(
                div().flex().justify_end().child(
                    div()
                        .id("foreign-project-close")
                        .debug_selector(|| "foreign-project-close".into())
                        .px(px(16.))
                        .py(px(7.))
                        .rounded(px(5.))
                        .bg(rgb(palette().primary))
                        .text_color(rgb(palette().on_accent))
                        .cursor_pointer()
                        .child(tr("Close"))
                        .on_click(cx.listener(|this, _, _, cx| this.close_foreign_project(cx))),
                ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x11182766))
                .child(moving.window(panel)),
        )
    }

    /// Objects the job cuts off at the edge of the bed, before Start.
    pub(super) fn past_edge_note(&self) -> Option<Div> {
        let text = match self.geometry.past_edge {
            0 => return None,
            1 => tr("1 object is over the edge of the bed. It will be processed only up to the edge, so the part will be incomplete.").to_owned(),
            n => t!(
                "{n} objects are over the edge of the bed. They will be processed only up to the edge, so the parts will be incomplete.",
                n = n
            ),
        };
        Some(
            div()
                .debug_selector(|| "past-edge-note".into())
                .p(px(8.))
                .rounded(px(4.))
                .bg(rgb(palette().warning_soft))
                .text_color(rgb(palette().warning_text))
                .text_size(px(12.))
                .whitespace_normal()
                .child(text),
        )
    }
}

//! Object ▸ Resize slots…: a dialog over the canvas that lights up the slots,
//! tabs and finger joints of the material width typed, and resizes them to
//! another with `resize_slots`.
use super::*;
use crate::length_field_ui::LengthField;
use lasercraft::slots::{MovingSide, SlotKind, SlotMatch, SlotSearch, find_slots, resize_slots};

pub(super) struct SlotsDialog {
    kinds: Vec<SlotKind>,
    side: MovingSide,
    /// Drawn width, tolerance and new width: the lengths typed, in mm.
    values: [Option<f64>; 3],
    fields: [LengthField; 3],
}

const FIELDS: [(&str, &str); 3] = [
    ("Drawn for", "slots-width"),
    ("Tolerance", "slots-tolerance"),
    ("New width", "slots-new-width"),
];
const KINDS: [(SlotKind, &str, &str); 3] = [
    (SlotKind::Slot, "slots-kind-slot", "Slots"),
    (SlotKind::Tab, "slots-kind-tab", "Tabs"),
    (SlotKind::Depth, "slots-kind-depth", "Finger depth"),
];
const SIDES: [(MovingSide, &str, &str); 3] = [
    (MovingSide::Both, "slots-side-both", "Both sides"),
    (MovingSide::LeftOrTop, "slots-side-left", "Left or top"),
    (
        MovingSide::RightOrBottom,
        "slots-side-right",
        "Right or bottom",
    ),
];

impl Studio {
    pub(super) fn open_slots_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.offset_enabled() {
            self.message = Notice::info("Select the parts whose slots should change");
            return;
        }
        let mut field =
            |set: fn(&mut Studio, Option<f64>, &str)| LengthField::new(true, set, window, cx);
        self.close_canvas_panel();
        self.slots_dialog = Some(SlotsDialog {
            kinds: vec![SlotKind::Slot, SlotKind::Depth],
            side: MovingSide::Both,
            values: [Some(3.), Some(0.1), Some(3.2)],
            fields: [
                field(|this, mm, _| this.type_slot_value(0, mm)),
                field(|this, mm, _| this.type_slot_value(1, mm)),
                field(|this, mm, _| this.type_slot_value(2, mm)),
            ],
        });
    }

    fn type_slot_value(&mut self, index: usize, mm: Option<f64>) {
        let units = self.display_units;
        if let Some(dialog) = self.slots_dialog.as_mut() {
            dialog.values[index] = mm;
            if let Some(mm) = mm {
                dialog.fields[index].typed(mm, units);
            }
        }
    }

    pub(super) fn ensure_slot_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let units = self.display_units;
        if let Some(dialog) = self.slots_dialog.as_mut() {
            for (field, value) in dialog.fields.iter_mut().zip(dialog.values) {
                // Text that is no length stays as typed.
                if value.is_some() {
                    field.show(value, units, window, cx);
                }
            }
        }
    }

    fn slot_search(&self) -> Option<SlotSearch> {
        let dialog = self.slots_dialog.as_ref()?;
        Some(SlotSearch {
            width_mm: dialog.values[0]?,
            tolerance_mm: dialog.values[1]?,
            kinds: dialog.kinds.clone(),
        })
    }

    /// What the open dialog matches in the selection, or why it can't look.
    pub(super) fn slot_matches(&self) -> Result<Vec<SlotMatch>, String> {
        let search = self.slot_search().ok_or("Enter the widths as numbers")?;
        find_slots(&self.document, &self.selection.observed.targets, &search)
            .map_err(|error| error.to_string())
    }

    fn confirm_slots(&mut self) {
        let (Some(search), Some(dialog)) = (self.slot_search(), self.slots_dialog.as_ref()) else {
            self.message = Notice::info("Enter the widths as numbers");
            return;
        };
        let Some(width_mm) = dialog.values[2] else {
            self.message = Notice::info("Enter the new width as a number");
            return;
        };
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let side = dialog.side;
        self.dispatch_selection(
            "resize_slots",
            json!({
                "targets": self.selection.observed.targets,
                "search": search,
                "new_width_mm": width_mm,
                "side": side,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Composed,
        );
        self.slots_dialog = None;
    }

    /// Why the matches can't take the new width, if they can't.
    fn slots_refusal(&self) -> Option<String> {
        let dialog = self.slots_dialog.as_ref()?;
        let Some(width_mm) = dialog.values[2] else {
            return Some("Enter the new width as a number".into());
        };
        resize_slots(
            &self.document,
            &self.selection.observed.targets,
            &self.slot_search()?,
            width_mm,
            dialog.side,
        )
        .err()
        .map(|error| error.to_string())
    }

    /// The edges that would move, over the bed.
    pub(super) fn slots_overlay(&self) -> Option<impl IntoElement + use<>> {
        self.slots_dialog.as_ref()?;
        let layout = current_layout(&self.drawing_layout)?;
        let matches = self.slot_matches().ok().filter(|m| !m.is_empty())?;
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut lines = PathBuilder::stroke(px(4.));
                    for (a, b) in matches.iter().flat_map(|m| &m.edges) {
                        for (i, p) in [a, b].into_iter().enumerate() {
                            let (x, y) = pen_ui::to_px(layout, *p);
                            let at = point(px(x), px(y));
                            if i == 0 {
                                lines.move_to(at);
                            } else {
                                lines.line_to(at);
                            }
                        }
                    }
                    if let Ok(lines) = lines.build() {
                        window.paint_path(lines, rgb(palette().accent));
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    pub(super) fn slots_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let dialog = self.slots_dialog.as_ref()?;
        let matches = self.slot_matches();
        let found = matches.as_ref().is_ok_and(|m| !m.is_empty());
        let refusal = found.then(|| self.slots_refusal()).flatten();
        let ready = found && refusal.is_none();
        let chip = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(if on {
                    palette().accent
                } else {
                    palette().border
                }))
                .when(on, |el| el.bg(rgb(palette().accent_soft)))
                .rounded(px(4.))
                .cursor_pointer()
                .child(tr_in("slot", label))
        };
        let moving = MovingWindow::new("slots-panel");
        let mut panel = div()
            .id("slots-panel")
            .debug_selector(|| "slots-panel".into())
            .absolute()
            .top(px(30.))
            .left(px(40.))
            .w(px(270.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(7.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(moving.title(8., div().child(tr("Resize slots"))));
        for ((label, name), field) in FIELDS.into_iter().zip(&dialog.fields) {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(format!("{} ({})", tr(label), self.display_units.label()))
                    .child(
                        div()
                            .id(name)
                            .debug_selector(move || name.into())
                            .w(px(80.))
                            .child(Input::new(&field.input)),
                    ),
            );
        }
        let mut kinds = div().flex().flex_wrap().gap(px(4.));
        for (kind, id, label) in KINDS {
            kinds = kinds.child(chip(id, label, dialog.kinds.contains(&kind)).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = this.slots_dialog.as_mut() {
                        match dialog.kinds.iter().position(|k| *k == kind) {
                            Some(at) => {
                                dialog.kinds.remove(at);
                            }
                            None => dialog.kinds.push(kind),
                        }
                    }
                    cx.notify();
                }),
            ));
        }
        let mut sides = div().flex().flex_wrap().gap(px(4.));
        for (side, id, label) in SIDES {
            sides = sides.child(chip(id, label, dialog.side == side).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(dialog) = this.slots_dialog.as_mut() {
                        dialog.side = side;
                    }
                    cx.notify();
                },
            )));
        }
        let note = match &matches {
            Err(reason) => reason.clone(),
            Ok(found) if found.is_empty() => "No match in the selection".into(),
            Ok(found) => {
                let count = |kind| found.iter().filter(|m| m.kind == kind).count();
                t!(
                    "Lit on the canvas: {a} slots, {b} tabs, {c} finger depths",
                    a = count(SlotKind::Slot),
                    b = count(SlotKind::Tab),
                    c = count(SlotKind::Depth)
                )
            }
        };
        Some(
            panel
                .child(tr("Look for"))
                .child(kinds)
                .child(tr("Side of slots and tabs that moves"))
                .child(sides)
                .child(div().text_color(rgb(palette().text_muted)).child(tr(note)))
                .child(tr(refusal.unwrap_or_else(|| {
                    "The outside of each part stays the same size".into()
                })))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(4.))
                        .child(chip("slots-cancel", "Cancel", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.slots_dialog = None;
                                cx.notify();
                            },
                        )))
                        .child(chip("slots-confirm", "Resize", ready).when(ready, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_slots();
                                cx.notify();
                            }))
                        })),
                )
                .map(|window| moving.window(window)),
        )
    }
}

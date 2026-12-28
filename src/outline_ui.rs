//! Object ▸ Stencil bridges… and Bolden or thin…: a panel on the selection
//! toolbar, dispatched as `bridge_targets` and `bolden_targets`.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::path_ops::{Corner, MAX_OFFSET_MM};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum OutlineKind {
    /// Bridges at this many degrees.
    Bridge(f64),
    /// Thinner rather than bolder, with this corner.
    Bolden(bool, Corner),
}

pub(super) struct OutlinePanel {
    kind: OutlineKind,
    /// The bridge width or the distance, in mm.
    size_mm: f64,
    field: LengthField,
}

const DIRECTIONS: [(f64, &str, &str); 4] = [
    (90., "outline-vertical", "Vertical"),
    (0., "outline-horizontal", "Horizontal"),
    (45., "outline-falling", "Falling"),
    (-45., "outline-rising", "Rising"),
];
const CORNERS: [(Corner, &str, &str); 3] = [
    (Corner::Miter, "outline-miter", "Miter"),
    (Corner::Round, "outline-round", "Round"),
    (Corner::Bevel, "outline-bevel", "Bevel"),
];

impl Studio {
    pub(super) fn open_outline_panel(
        &mut self,
        bridge: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.offset_enabled() {
            self.message = Notice::info("Select text or closed shapes first");
            return;
        }
        self.close_canvas_panel();
        let (kind, size_mm) = if bridge {
            (OutlineKind::Bridge(90.), 1.)
        } else {
            (OutlineKind::Bolden(false, Corner::Miter), 0.2)
        };
        self.outline_panel = Some(OutlinePanel {
            kind,
            size_mm,
            field: LengthField::new(true, Self::type_outline_size, window, cx),
        });
    }

    fn type_outline_size(&mut self, mm: Option<f64>, _: &str) {
        let units = self.display_units;
        if let (Some(panel), Some(mm)) = (
            self.outline_panel.as_mut(),
            mm.filter(|mm| *mm > 0. && *mm <= MAX_OFFSET_MM),
        ) {
            panel.size_mm = mm;
            panel.field.typed(mm, units);
        }
    }

    pub(super) fn ensure_outline_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let units = self.display_units;
        if let Some(panel) = self.outline_panel.as_mut() {
            panel.field.show(Some(panel.size_mm), units, window, cx);
        }
    }

    fn confirm_outline(&mut self) {
        if !self.offset_enabled() {
            self.message = Notice::info("Select text or closed shapes first");
            return;
        }
        let Some(panel) = self.outline_panel.take() else {
            return;
        };
        let mut arguments = json!({
            "targets": self.selection.observed.targets,
            "expected_selection_epoch": self.selection.observed.epoch,
        });
        let action = match panel.kind {
            OutlineKind::Bridge(degrees) => {
                arguments["width_mm"] = json!(panel.size_mm);
                arguments["angle_degrees"] = json!(degrees);
                "bridge_targets"
            }
            OutlineKind::Bolden(thin, corner) => {
                let sign = if thin { -1. } else { 1. };
                arguments["distance_mm"] = json!(panel.size_mm * sign);
                arguments["corner"] = json!(corner);
                "bolden_targets"
            }
        };
        if self.outline_converts_text() {
            // Shown once the edit applies; a refusal shows its reason instead.
            self.dropped_draft_notice = Some((
                self.selection.observed.clone(),
                "The text is now an outline and can't be edited as text; Undo brings it back"
                    .into(),
            ));
        }
        self.dispatch_selection(action, arguments, Transition::Composed);
    }

    /// Whether the selection holds text or a code, which becomes an outline.
    fn outline_converts_text(&self) -> bool {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .is_ok_and(|ids| {
            self.document.shapes.iter().any(|shape| {
                ids.contains(&shape.id())
                    && matches!(shape, Shape::Text { .. } | Shape::Code { .. })
            })
        })
    }

    pub(super) fn outline_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let panel = self.outline_panel.as_ref()?;
        let chip = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if on {
                    palette().accent
                } else {
                    palette().border
                }))
                .bg(rgb(if on {
                    palette().accent_soft
                } else {
                    palette().panel
                }))
                .cursor_pointer()
                .child(tr(label))
        };
        let choices: Vec<(&str, &str, OutlineKind)> = match panel.kind {
            OutlineKind::Bridge(_) => DIRECTIONS
                .map(|(degrees, id, label)| (id, label, OutlineKind::Bridge(degrees)))
                .to_vec(),
            OutlineKind::Bolden(thin, corner) => [
                (
                    "outline-bolder",
                    "Bolder",
                    OutlineKind::Bolden(false, corner),
                ),
                (
                    "outline-thinner",
                    "Thinner",
                    OutlineKind::Bolden(true, corner),
                ),
            ]
            .into_iter()
            .chain(CORNERS.map(|(c, id, label)| (id, label, OutlineKind::Bolden(thin, c))))
            .collect(),
        };
        let bridge = matches!(panel.kind, OutlineKind::Bridge(_));
        let mut row = div()
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .text_color(rgb(palette().text))
            .child(tr(if bridge {
                "Stencil bridges"
            } else {
                "Bolden or thin"
            }));
        for (id, label, kind) in choices {
            // The current choice of each pair or set is lit.
            let on = match (kind, panel.kind) {
                (OutlineKind::Bolden(thin, corner), OutlineKind::Bolden(now, now_corner)) => {
                    if CORNERS.iter().any(|c| c.1 == id) {
                        corner == now_corner
                    } else {
                        thin == now
                    }
                }
                (a, b) => a == b,
            };
            row = row.child(
                chip(id, label, on).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(panel) = this.outline_panel.as_mut() {
                        panel.kind = kind;
                    }
                    cx.notify();
                })),
            );
        }
        Some(
            row.child(tr(if bridge { "Width" } else { "Distance" }))
                .child(
                    div()
                        .id("outline-size")
                        .debug_selector(|| "outline-size".into())
                        .w(px(70.))
                        .child(stepped_input(
                            "outline-step",
                            &panel.field.input,
                            NumberStep::length(self.display_units, 0.05, MAX_OFFSET_MM).live(),
                            cx,
                        )),
                )
                .child(tr(self.display_units.label()))
                .when(self.outline_converts_text(), |row| {
                    row.child(
                        div()
                            .id("outline-text-notice")
                            .debug_selector(|| "outline-text-notice".into())
                            .text_color(rgb(palette().text_muted))
                            .child(tr("Text becomes an outline")),
                    )
                })
                .child(
                    chip("outline-cancel", "Cancel", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.outline_panel = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    chip("outline-confirm", "Confirm", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.confirm_outline();
                            cx.notify();
                        },
                    )),
                ),
        )
    }
}

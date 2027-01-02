//! Object ▸ Warp…: a panel over the canvas that bends the selected shapes
//! with a preset or a custom envelope, or puts shapes and images in
//! perspective by their four corners. The canvas shows the result while it is
//! chosen; Confirm sends `warp_targets` and Release sends `release_warp`.
use super::*;
use crate::number_step_ui::{NumberStep, stepped_input};
use crate::text_options_ui::text_button;
use lasercraft::app_preferences::decimal;
use lasercraft::shape_warp::{Frame, Perspective, ShapeWarp};

/// Pixels a previewed image is made of.
const PREVIEW_PIXELS: f64 = 1e6;

pub(super) struct ShapeWarpPanel {
    warp: ShapeWarp,
    frame: Frame,
    /// Where the originals' box lies on the bed now.
    moved: kurbo::Affine,
    ids: Vec<u64>,
    /// Images take the perspective only.
    image: bool,
    /// Already warped, so it can be released.
    release: bool,
    epoch: u64,
    revision: u64,
    /// Warp value, horizontal and vertical perspective, in percent.
    fields: [Entity<InputState>; 3],
    _redraw: Vec<Subscription>,
    /// The warp being worked out and the last one done.
    working: bool,
    shown: Option<ShapeWarp>,
    preview: Result<Vec<geometry::Outline>, String>,
}

const FIELDS: [(&str, &str); 3] = [
    ("Warp value %", "warp-value"),
    ("Horizontal perspective %", "warp-h"),
    ("Vertical perspective %", "warp-v"),
];

impl Studio {
    pub(super) fn open_warp_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = &self.selection.observed.targets;
        let ids = lasercraft::controller::resolve_target_leaf_ids(&self.document, targets)
            .unwrap_or_default();
        if !self.composition_enabled(CompositionAction::Duplicate) || ids.is_empty() {
            self.message = Notice::info("Select the shapes or the image to warp");
            return;
        }
        let (frame, current) = match self.document.warp_start(&ids) {
            Ok(start) => start,
            Err(reason) => {
                self.message = Notice::info(reason.to_string());
                return;
            }
        };
        let image = (self.document.shapes.iter())
            .any(|s| ids.contains(&s.id()) && matches!(s, Shape::Bitmap { .. }));
        let warp = current.unwrap_or(if image {
            ShapeWarp::Perspective(Perspective::default())
        } else {
            ShapeWarp::Bend(Warp::default())
        });
        let values = match warp {
            ShapeWarp::Bend(w) => [w.value, w.horizontal, w.vertical],
            ShapeWarp::Perspective(_) => [50., 0., 0.],
        };
        let fields = values.map(|value| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .validate(|value, _| accept_native_draft(value))
                    .default_value(value.to_string())
            })
        });
        let redraw = (fields.iter())
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        self.text_warp = None;
        self.close_canvas_panel();
        self.shape_warp = Some(ShapeWarpPanel {
            warp,
            frame,
            moved: self.document.warp_moved(ids[0]),
            ids,
            image,
            release: current.is_some(),
            epoch: self.selection.observed.epoch,
            revision: self.metadata.revision,
            fields,
            _redraw: redraw,
            working: false,
            shown: None,
            preview: Ok(Vec::new()),
        });
    }

    /// The warp the open panel describes.
    fn chosen_warp(&self, cx: &App) -> Option<ShapeWarp> {
        let panel = self.shape_warp.as_ref()?;
        Some(match panel.warp {
            ShapeWarp::Bend(warp) if warp.style != WarpStyle::Custom => {
                let [value, horizontal, vertical] = panel.fields.each_ref().map(|field| {
                    decimal(field.read(cx).value().trim())
                        .parse::<f64>()
                        .unwrap_or(0.)
                });
                ShapeWarp::Bend(
                    Warp {
                        value,
                        horizontal,
                        vertical,
                        ..warp
                    }
                    .clamped(),
                )
            }
            warp => warp,
        })
    }

    /// Close the panel when what it warps changed, and work out the preview
    /// of the warp chosen away from the interface, one at a time.
    pub(super) fn ensure_warp_preview(&mut self, cx: &mut Context<Self>) {
        let warp = self.chosen_warp(cx);
        let stale = self.shape_warp.as_ref().is_some_and(|panel| {
            panel.epoch != self.selection.observed.epoch || panel.revision != self.metadata.revision
        });
        if stale {
            self.shape_warp = None;
        }
        let (Some(panel), Some(warp)) = (self.shape_warp.as_mut(), warp) else {
            return;
        };
        if panel.working || panel.shown == Some(warp) {
            return;
        }
        panel.working = true;
        let ids = panel.ids.clone();
        let (epoch, revision) = (panel.epoch, panel.revision);
        let mut document = lasercraft::model::Document {
            shapes: self.document.shapes.clone(),
            warped_shapes: self.document.warped_shapes.clone(),
            processing_settings: self.document.processing_settings.clone(),
            ..Default::default()
        };
        document.shapes.retain(|s| ids.contains(&s.id()));
        (document.processing_settings).retain(|a| ids.contains(&a.shape_id));
        cx.spawn(async move |view, cx| {
            let preview = cx
                .background_executor()
                .spawn(async move {
                    document
                        .warp_shapes(&ids, warp, PREVIEW_PIXELS)
                        .map(|()| geometry::Geometry::document(&document).outlines)
                        .map_err(|error| error.to_string())
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let panel = studio.shape_warp.as_mut();
                if let Some(panel) =
                    panel.filter(|panel| (panel.epoch, panel.revision) == (epoch, revision))
                {
                    panel.working = false;
                    panel.shown = Some(warp);
                    panel.preview = preview;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The warped outlines, in the place of the objects they come from.
    pub(super) fn warp_preview(&self) -> &[geometry::Outline] {
        (self.shape_warp.as_ref())
            .and_then(|panel| panel.preview.as_deref().ok())
            .unwrap_or_default()
    }

    /// The panel's handles on the bed, in mm.
    pub(super) fn shape_warp_handles(&self) -> Option<Vec<(f64, f64)>> {
        let panel = self.shape_warp.as_ref()?;
        let handles = panel.warp.handles(&panel.frame);
        (!handles.is_empty()).then(|| {
            (handles.into_iter())
                .map(|p| panel.moved * kurbo::Point::new(p.x, p.y))
                .map(|p| (p.x, p.y))
                .collect()
        })
    }

    /// Move handle `index` to a point of the bed.
    pub(super) fn drag_shape_warp(&mut self, index: usize, (x, y): (f64, f64)) {
        if let Some(panel) = self.shape_warp.as_mut() {
            let at = panel.moved.inverse() * kurbo::Point::new(x, y);
            let at = lasercraft::model::Point { x: at.x, y: at.y };
            panel.warp = panel.warp.with_handle_at(&panel.frame, index, at);
        }
    }

    fn send_warp(&mut self, warp: Option<ShapeWarp>) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if self.shape_warp.take().is_none() {
            return;
        }
        let mut arguments = json!({
            "targets": self.selection.observed.targets,
            "expected_selection_epoch": self.selection.observed.epoch,
        });
        let action = match warp {
            Some(warp) => {
                arguments["warp"] = json!(warp);
                "warp_targets"
            }
            None => "release_warp",
        };
        self.dispatch_selection(action, arguments, Transition::Composed);
    }

    pub(super) fn shape_warp_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let panel = self.shape_warp.as_ref()?;
        let warp = panel.warp;
        let choose = |name: String, label: &'static str, on: bool, choice: ShapeWarp| {
            text_button(name, label, on).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(panel) = this.shape_warp.as_mut() {
                    panel.warp = choice;
                }
                cx.notify();
            }))
        };
        let row = || div().flex().flex_wrap().items_center().gap(px(4.));
        let custom = Warp {
            style: WarpStyle::Custom,
            value: 0.,
            ..Warp::default()
        };
        let preset = matches!(warp, ShapeWarp::Bend(w) if w.style != WarpStyle::Custom);
        let moving = MovingWindow::new("warp-panel");
        let mut body = div()
            .id("warp-panel")
            .debug_selector(|| "warp-panel".into())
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
            .child(moving.title(8., div().child(tr("Warp"))));
        let perspective = matches!(warp, ShapeWarp::Perspective(_));
        body = body.child(
            row()
                .when(!panel.image, |row| {
                    let envelope = matches!(warp, ShapeWarp::Bend(_)) && !preset;
                    row.child(choose(
                        "warp-tab-preset".into(),
                        "Preset Shape",
                        preset,
                        if preset {
                            warp
                        } else {
                            ShapeWarp::Bend(Warp::default())
                        },
                    ))
                    .child(choose(
                        "warp-tab-custom".into(),
                        "Custom",
                        envelope,
                        if envelope {
                            warp
                        } else {
                            ShapeWarp::Bend(custom)
                        },
                    ))
                })
                .child(choose(
                    "warp-tab-perspective".into(),
                    "Perspective",
                    perspective,
                    if perspective {
                        warp
                    } else {
                        ShapeWarp::Perspective(Perspective::default())
                    },
                )),
        );
        if let (true, ShapeWarp::Bend(warp)) = (preset, warp) {
            let mut styles = row();
            for (index, (style, label)) in WarpStyle::ALL.into_iter().enumerate() {
                styles = styles.child(choose(
                    format!("warp-style-{index}"),
                    label,
                    warp.style == style,
                    ShapeWarp::Bend(Warp { style, ..warp }),
                ));
            }
            let mut directions = row().child(tr("Direction"));
            for (direction, label, name) in [
                (WarpDirection::Horizontal, "Horizontal", "warp-horizontal"),
                (WarpDirection::Vertical, "Vertical", "warp-vertical"),
            ] {
                directions = directions.child(choose(
                    name.into(),
                    label,
                    warp.direction == direction,
                    ShapeWarp::Bend(Warp { direction, ..warp }),
                ));
            }
            body = body.child(styles).child(directions);
            for ((label, name), field) in FIELDS.into_iter().zip(&panel.fields) {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(tr(label))
                        .child(
                            div()
                                .id(name)
                                .debug_selector(move || name.into())
                                .w(px(70.))
                                .child(stepped_input(
                                    format!("{name}-step"),
                                    field,
                                    NumberStep::number(-100., 100.).live(),
                                    cx,
                                )),
                        ),
                );
            }
        } else {
            body = body.child(tr(if perspective {
                "Drag the four corners on the canvas."
            } else {
                "Drag the corner and edge handles on the canvas."
            }));
        }
        let ready = panel.preview.is_ok();
        Some(
            body.when_some(panel.preview.as_ref().err().cloned(), |body, reason| {
                body.child(div().text_color(rgb(palette().danger)).child(tr(reason)))
            })
            .child(
                row()
                    .justify_end()
                    .when(panel.release, |row| {
                        row.child(text_button("warp-release", "Release", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.send_warp(None);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(
                        text_button("warp-cancel", "Cancel", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.shape_warp = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        text_button("warp-confirm", "Confirm", ready).when(ready, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| {
                                let warp = this.chosen_warp(cx);
                                this.send_warp(warp);
                                cx.notify();
                            }))
                        }),
                    ),
            )
            .map(|window| moving.window(window)),
        )
    }
}

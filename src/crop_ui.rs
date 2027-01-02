//! Crop image (Studio's Crop) and Make / Release clipping mask (Studio's
//! Mask). Crop is a small panel over the canvas with the crop rectangle in
//! the image's pixels and a ratio; the canvas outlines what will be kept.
//! Confirm sends `crop_bitmap` under the panel's selection guard.
use super::*;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::raster::{CropRatio, PixelRect};

pub(super) struct CropDialog {
    pub bitmap: u64,
    selection_epoch: u64,
    ratio: CropRatio,
    /// Left, top, width and height in the image's pixels.
    fields: Vec<Entity<InputState>>,
    _redraw: Vec<Subscription>,
}

const CROP_FIELDS: [(&str, &str); 4] = [
    ("Left px", "crop-x"),
    ("Top px", "crop-y"),
    ("Width px", "crop-width"),
    ("Height px", "crop-height"),
];

impl Studio {
    pub(super) fn open_crop_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Bitmap { id, asset, .. } if *id == self.selected => {
                Some([asset.info.pixel_width, asset.info.pixel_height])
            }
            _ => None,
        });
        let (Some([width, height]), true) = (size, self.trace_enabled()) else {
            self.message = Notice::info("Select one image first");
            return;
        };
        let fields: Vec<_> = [0, 0, width, height]
            .into_iter()
            .map(|value| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .validate(|value, _| value.chars().all(|c| c.is_ascii_digit()))
                        .default_value(value.to_string())
                })
            })
            .collect();
        let redraw = fields
            .iter()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        self.crop_dialog = Some(CropDialog {
            bitmap: self.selected,
            selection_epoch: self.selection.observed.epoch,
            ratio: CropRatio::Free,
            fields,
            _redraw: redraw,
        });
    }

    /// Whether keys go to one of the panel's fields rather than the canvas.
    pub(super) fn typing_crop_size(&self, window: &Window, cx: &App) -> bool {
        self.crop_dialog.as_ref().is_some_and(|dialog| {
            (dialog.fields.iter()).any(|field| field.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    /// The rectangle the open panel keeps, ratio applied, if every field reads.
    pub(super) fn crop_rect(&self, cx: &App) -> Option<PixelRect> {
        let dialog = self.crop_dialog.as_ref()?;
        let [x, y, width, height] = <[u32; 4]>::try_from(
            dialog
                .fields
                .iter()
                .map(|field| field.read(cx).value().trim().parse().ok())
                .collect::<Option<Vec<u32>>>()?,
        )
        .ok()?;
        (width > 0 && height > 0).then(|| {
            dialog.ratio.fit(PixelRect {
                x,
                y,
                width,
                height,
            })
        })
    }

    /// The kept rectangle's outline on the canvas.
    pub(super) fn crop_preview(&self, cx: &App) -> Option<geometry::Outline> {
        let dialog = self.crop_dialog.as_ref()?;
        let rect = self.crop_rect(cx)?;
        let transform = self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Bitmap { id, transform, .. } if *id == dialog.bitmap => Some(*transform),
            _ => None,
        })?;
        let (x0, y0) = (f64::from(rect.x), f64::from(rect.y));
        let (x1, y1) = (x0 + f64::from(rect.width), y0 + f64::from(rect.height));
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
            .into_iter()
            .map(|(x, y)| transform.apply(lasercraft::model::Point { x, y }).ok())
            .collect::<Option<Vec<_>>>()?;
        let (mut min, mut max) = (
            (f64::INFINITY, f64::INFINITY),
            (f64::NEG_INFINITY, f64::NEG_INFINITY),
        );
        for p in &corners {
            (min.0, min.1) = (min.0.min(p.x), min.1.min(p.y));
            (max.0, max.1) = (max.0.max(p.x), max.1.max(p.y));
        }
        Some(geometry::Outline {
            image: None,
            // Id 0 is never a shape, so the outline draws unselected.
            id: 0,
            filled: false,
            contours: vec![corners],
            bounds: (min.0, min.1, max.0 - min.0, max.1 - min.1),
        })
    }

    fn confirm_crop(&mut self, cx: &App) {
        let Some(rect) = self.crop_rect(cx) else {
            self.message =
                Notice::info("Enter whole numbers of pixels, with a width and height above 0");
            return;
        };
        let Some(dialog) = self.crop_dialog.take() else {
            return;
        };
        self.dispatch_selection(
            "crop_bitmap",
            json!({
                "id": dialog.bitmap,
                "rect": rect,
                "expected_selection_epoch": dialog.selection_epoch,
            }),
            Transition::Composed,
        );
        if self.message.is_empty() {
            self.message = Notice::done("Image cropped");
        }
    }

    /// The selected shapes and whether any of them is in a clipping mask.
    fn clip_selection(&self) -> Option<(Vec<u64>, bool)> {
        if self.scene != Scene::Editor || self.composition_blocker().is_some() {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let masked = ids
            .iter()
            .any(|id| self.document.clip_mask_of(*id).is_some());
        Some((ids, masked))
    }
    pub(super) fn make_clip_mask_enabled(&self) -> bool {
        self.clip_selection().is_some_and(|(ids, masked)| {
            ids.len() >= 2
                && !masked
                && self
                    .document
                    .shapes
                    .iter()
                    .any(|s| ids.contains(&s.id()) && !matches!(s, Shape::Bitmap { .. }))
        })
    }
    pub(super) fn release_clip_mask_enabled(&self) -> bool {
        self.clip_selection().is_some_and(|(_, masked)| masked)
    }
    /// Let the front-most selected shape clip the rest to its inside or
    /// `outside`.
    pub(super) fn make_clip_mask(&mut self, outside: bool) {
        if self.make_clip_mask_enabled() {
            self.dispatch_clip_mask("make_clipping_mask", json!({"outside": outside}));
        } else {
            self.message = Notice::info(
                "Select a closed shape in front of the images or shapes it should clip",
            );
        }
    }

    pub(super) fn release_clip_mask(&mut self) {
        if self.release_clip_mask_enabled() {
            self.dispatch_clip_mask("release_clipping_mask", json!({}));
        } else {
            self.message = Notice::info("Select a clipping mask or an object it clips");
        }
    }

    fn dispatch_clip_mask(&mut self, action: &str, mut arguments: serde_json::Value) {
        arguments["targets"] = json!(self.selection.observed.targets);
        arguments["expected_selection_epoch"] = json!(self.selection.observed.epoch);
        self.dispatch_selection(action, arguments, Transition::Composed);
    }

    /// The Object tab's row for a selected clipping mask or what it clips:
    /// the side it keeps, and Release.
    pub(super) fn clip_mask_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (ids, _) = self.clip_selection()?;
        let clip = self.document.clip_mask_of(*ids.first()?)?;
        let one = ids
            .iter()
            .all(|id| *id == clip.mask || clip.members.contains(id));
        if !one {
            return None;
        }
        let mask = clip.mask;
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(tr("Mask keeps"));
        for (outside, id, label) in [
            (false, "mask-keep-inside", "Inside"),
            (true, "mask-keep-outside", "Outside"),
        ] {
            let on = clip.outside == outside;
            row = row.child(
                shape_options_ui::option_button(id, label)
                    .when(on, |button| button.bg(rgb(palette().accent_soft)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !on {
                            this.dispatch_clip_mask(
                                "make_clipping_mask",
                                json!({"mask": mask, "outside": outside}),
                            );
                        }
                        cx.notify();
                    })),
            );
        }
        Some(row.child(
            shape_options_ui::option_button("mask-release", "Release").on_click(cx.listener(
                |this, _, _, cx| {
                    this.release_clip_mask();
                    cx.notify();
                },
            )),
        ))
    }

    pub(super) fn crop_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.crop_dialog.as_ref().expect("open crop dialog");
        let button = |name: SharedString, label: &'static str, chosen: bool| {
            div()
                .id(name.clone())
                .debug_selector(move || name.to_string())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_pointer()
                .when(chosen, |button| {
                    button
                        .bg(rgb(palette().accent_soft))
                        .border_color(rgb(palette().accent))
                })
                .child(tr(label))
        };
        let moving = MovingWindow::new("crop-panel");
        let mut panel = div()
            .id("crop-panel")
            .debug_selector(|| "crop-panel".into())
            .absolute()
            .top(px(30.))
            .left(px(40.))
            .w(px(250.))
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
            .child(moving.title(8., div().child(tr("Crop image"))))
            .child(div().text_color(rgb(palette().text_muted)).child(tr(
                "Keeps the outlined part of the image. Undo brings back the rest.",
            )));
        for ((label, name), field) in CROP_FIELDS.iter().zip(&dialog.fields) {
            let name = *name;
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr(*label))
                    .child(
                        div()
                            .id(name)
                            .debug_selector(move || name.into())
                            .w(px(80.))
                            .child(stepped_input(
                                format!("{name}-step"),
                                field,
                                NumberStep::whole(0., 1e5).live(),
                                cx,
                            )),
                    ),
            );
        }
        let mut ratios = div().flex().gap(px(4.));
        for ratio in CropRatio::ALL {
            ratios = ratios.child(
                button(
                    format!("crop-ratio-{}", ratio.label()).into(),
                    ratio.label(),
                    dialog.ratio == ratio,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = &mut this.crop_dialog {
                        dialog.ratio = ratio;
                    }
                    cx.notify();
                })),
            );
        }
        let kept = self.crop_rect(cx);
        panel
            .child(ratios)
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(tr(kept.map_or_else(
                        || "Enter whole numbers of pixels".to_owned(),
                        |r| t!("Keeps {a} × {b} px", a = r.width, b = r.height),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .child(
                        button("crop-cancel".into(), "Cancel", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.crop_dialog = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("crop-confirm".into(), "Crop", kept.is_some()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm_crop(cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .map(|window| moving.window(window))
    }
}

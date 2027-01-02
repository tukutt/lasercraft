//! Options of one selected picture in the Object tab: its detail at the
//! current size, mode, adjustments, Crop and Trace.
use super::*;
use crate::shape_options_ui::option_button;
use lasercraft::raster::{BitmapMode, RasterAssetRef};

/// A picture pixel over more than this many engraved lines shows as a block.
const COARSE_LINES_PER_PIXEL: f64 = 2.;

/// What the picture holds at its size, beside what the engraving uses.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PictureDetail {
    pixels: (u32, u32),
    /// The coarser of its two directions.
    pixels_per_cm: f64,
    lines_per_cm: f64,
}

impl PictureDetail {
    fn new(
        asset: &RasterAssetRef,
        transform: lasercraft::curves::CurveTransform,
        lines_per_cm: f64,
    ) -> Self {
        let (across, down) = asset.pixels_per_cm(transform);
        Self {
            pixels: (asset.info.pixel_width, asset.info.pixel_height),
            pixels_per_cm: across.min(down),
            lines_per_cm,
        }
    }

    fn lines_per_pixel(self) -> f64 {
        self.lines_per_cm / self.pixels_per_cm
    }

    /// The part of its present size at which the picture is fine enough, when
    /// it is too coarse now.
    fn shrink_to(self) -> Option<f64> {
        let lines = self.lines_per_pixel();
        // Rounding must not flag a picture exactly at the limit.
        (lines > COARSE_LINES_PER_PIXEL * (1. + 1e-9)).then(|| COARSE_LINES_PER_PIXEL / lines)
    }
}

/// "28.3 per cm (72 dpi)"
fn per_cm(value: f64) -> String {
    t!(
        "{a} per cm ({b} dpi)",
        a = (value * 10.).round() / 10.,
        b = format!("{:.0}", value * 2.54)
    )
}

impl Studio {
    fn picture_detail(&self) -> Option<PictureDetail> {
        self.active_bitmap()?;
        let shapes = &self.document.shapes;
        let shape = shapes.iter().find(|s| s.id() == self.selected)?;
        let Shape::Bitmap {
            asset,
            transform,
            engrave,
            ..
        } = shape
        else {
            return None;
        };
        // A picture Pass-through refuses is measured against its density.
        let lines = self
            .pass_through_lines()
            .unwrap_or(f64::from(engrave.density_lines_cm));
        Some(PictureDetail::new(asset, *transform, lines))
    }

    pub(super) fn picture_options(&self, cx: &mut Context<Self>) -> Option<Div> {
        let detail = self.picture_detail()?;
        let muted = || div().text_color(rgb(palette().text_muted));
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .justify_between()
                .gap(px(8.))
                .child(muted().child(tr(label)))
                .child(value)
        };
        let mut facts = div()
            .debug_selector(|| "picture-detail".into())
            .px(px(18.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(row(
                "Picture",
                t!("{a} × {b} pixels", a = detail.pixels.0, b = detail.pixels.1),
            ))
            .child(row("Pixels at this size", per_cm(detail.pixels_per_cm)));
        // A printed picture keeps its own colours: nothing below is for it.
        let engraved = self.document.image_print_layer(self.selected).is_none();
        if engraved {
            facts = facts.child(row("Engraved lines", per_cm(detail.lines_per_cm)));
        }
        if let Some(part) = detail.shrink_to().filter(|_| engraved) {
            facts = facts.child(
                div()
                    .debug_selector(|| "picture-too-coarse".into())
                    .whitespace_normal()
                    .text_color(rgb(palette().danger))
                    .child(t!(
                        "Too coarse for this size: each pixel covers {a} lines and will show as a \
                         block. Use a more detailed picture, or make it at most {b}% of this size.",
                        a = format!("{:.1}", detail.lines_per_pixel()),
                        b = format!("{:.0}", (part * 100.).floor())
                    )),
            );
        }
        let resampled = self
            .bitmap_draft
            .as_ref()
            .is_none_or(|draft| draft.mode != BitmapMode::PassThrough);
        Some(
            div()
                .child(facts)
                .child(
                    div()
                        .px(px(18.))
                        .py(px(4.))
                        .flex()
                        .gap(px(6.))
                        .child(option_button("picture-crop", "Crop…").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_crop_dialog(window, cx);
                                cx.notify();
                            },
                        )))
                        .child(
                            option_button("picture-trace", "Trace…").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.open_trace_dialog();
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .when(engraved, |panel| {
                    panel
                        .child(self.bitmap_mode_controls(cx))
                        .child(self.bitmap_line_controls(cx))
                })
                .when(engraved && resampled, |panel| {
                    panel.child(self.bitmap_adjust_controls(cx))
                })
                .when_some(self.bitmap_settings_feedback(), |panel, feedback| {
                    panel.child(
                        div()
                            .debug_selector(|| "picture-feedback".into())
                            .px(px(18.))
                            .py(px(6.))
                            .text_color(rgb(notice_ui::colours(self.message.kind).2))
                            .child(tr_text(feedback)),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::PictureDetail;

    #[test]
    fn a_picture_is_too_coarse_when_a_pixel_covers_more_than_two_lines() {
        let detail = |pixels_per_cm: f64| PictureDetail {
            pixels: (300, 200),
            pixels_per_cm,
            lines_per_cm: 60.,
        };
        assert_eq!(detail(60.).shrink_to(), None);
        assert_eq!(detail(30.).shrink_to(), None);
        let part = detail(20.).shrink_to().unwrap();
        assert!((part - 2. / 3.).abs() < 1e-9);
        // At the size it asks for, the warning goes.
        assert_eq!(detail(20. / part).shrink_to(), None);
        assert_eq!(super::per_cm(28.3464), "28.3 per cm (72 dpi)");
    }
}

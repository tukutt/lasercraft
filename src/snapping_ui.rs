//! Snapping in the editor: the drag hooks that snap moves, resizes and new
//! shapes, the smart guides drawn on the bed, and the toggle. The snap itself is
//! `lasercraft::snapping`; `construction_ui` has the construction lines.
use super::*;
use lasercraft::snapping::{Orientation, SNAP_PIXELS, SnapLine, Targets};

const SMART_GUIDE: u32 = 0xe0409b;

#[derive(Clone, Debug, Default)]
pub struct SnapAids {
    pub snapping: lasercraft::app_preferences::Snapping,
    /// Smart guides of the shape being drawn.
    pub drawing: Vec<SnapLine>,
}

impl Studio {
    /// What a drag snaps to, or `None` while snapping is off. Holding Ctrl
    /// during the drag turns it the other way.
    fn snap_targets(&self, moving: &[u64], ctrl: bool) -> Option<Targets> {
        let aids = &self.snap_aids;
        (aids.snapping.objects != ctrl).then(|| {
            Targets::new(
                &self.document,
                moving,
                aids.snapping.grid.then_some(self.display_units.grid_mm()),
            )
        })
    }
    /// Snap the move or resize in progress after the pointer moved.
    pub(super) fn snap_gesture(&mut self) {
        let Some(drag) = self.canvas_gesture.as_ref() else {
            return;
        };
        let moving =
            lasercraft::controller::resolve_target_leaf_ids(&self.document, &drag.origin.targets)
                .unwrap_or_default();
        let targets = self.snap_targets(&moving, drag.ctrl);
        if let Some(drag) = self.canvas_gesture.as_mut() {
            drag.snap_to(targets.as_ref());
        }
    }
    /// Where a drawing pointer lands with snapping, in window pixels.
    pub(super) fn snap_pointer(&mut self, position: (f32, f32), ctrl: bool) -> (f32, f32) {
        self.snap_aids.drawing.clear();
        let (Some(layout), Some(targets)) = (
            current_layout(&self.drawing_layout),
            self.snap_targets(&[], ctrl),
        ) else {
            return position;
        };
        let scale = f64::from(layout.scale);
        let mm = |p: f32, origin: f32| f64::from(p - origin) / scale;
        let snap = targets.snap(
            &[mm(position.0, layout.origin.0)],
            &[mm(position.1, layout.origin.1)],
            SNAP_PIXELS / scale,
        );
        self.snap_aids.drawing = snap.lines;
        (
            position.0 + (snap.dx * scale) as f32,
            position.1 + (snap.dy * scale) as f32,
        )
    }

    pub(super) fn toggle_snapping(&mut self, cx: &mut Context<Self>) {
        let on = !self.snap_aids.snapping.objects;
        self.save_preference(
            "set_snapping",
            json!({"objects": on}),
            if on { "Snapping on" } else { "Snapping off" },
            cx,
        );
    }
    pub(super) fn toggle_grid_snapping(&mut self, cx: &mut Context<Self>) {
        let on = !self.snap_aids.snapping.grid;
        self.save_preference(
            "set_snapping",
            json!({"grid": on}),
            if on {
                "Snapping to the grid"
            } else {
                "Not snapping to the grid"
            },
            cx,
        );
    }
    /// The smart guides of the drag or drawing in progress, in bed pixels.
    pub(super) fn snap_overlay(&self, viewport: Viewport) -> Vec<Div> {
        let line = |l: &SnapLine| {
            let at = viewport.x(l.position);
            let from = viewport.x(l.from);
            let length = viewport.x(l.to) - from;
            let el = div().absolute().bg(rgb(SMART_GUIDE));
            match l.orientation {
                Orientation::Horizontal => el.top(px(at)).left(px(from)).w(px(length)).h(px(1.)),
                Orientation::Vertical => el.left(px(at)).top(px(from)).h(px(length)).w(px(1.)),
            }
        };
        let smart = if let Some(drag) = self.canvas_gesture.as_ref().filter(|d| d.moved()) {
            drag.snap.lines.as_slice()
        } else if self.drawing.dragging.is_some() {
            self.snap_aids.drawing.as_slice()
        } else {
            &[]
        };
        smart.iter().map(line).collect()
    }

    /// The Snap tick box beside the canvas readout.
    pub(super) fn snap_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.snap_aids.snapping.objects;
        div()
            .id("snap-toggle")
            .debug_selector(|| "snap-toggle".into())
            .h(px(32.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .text_color(rgb(palette().text))
            .cursor_pointer()
            .child(
                div()
                    .size(px(12.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().accent
                    } else {
                        palette().text_muted
                    }))
                    .when(on, |b| b.bg(rgb(palette().accent))),
            )
            .child(tr("Snap"))
            .on_hover(Studio::hint(
                "Snap to objects and construction lines · Ctrl+R · hold Ctrl to override",
                cx,
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_snapping(cx);
                cx.notify();
            }))
    }
}

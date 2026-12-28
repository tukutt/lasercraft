//! The selection's width and height written beside it on the bed. A click on one
//! turns it into a field; Enter resizes the selection from its top left corner.
use super::*;
use lasercraft::composition::TargetBounds;

/// The size being typed.
pub(super) struct SizeField {
    width: bool,
    /// The selection it was opened on.
    epoch: u64,
    pub input: Entity<InputState>,
    focus: bool,
    _events: Subscription,
}

/// Below this many pixels a label would cover the object.
const ROOM: f32 = 24.;
/// Room for a label or its field, which the edge of the bed would cut off.
const LABEL: (f32, f32) = (88., 24.);

impl Studio {
    fn open_size_field(
        &mut self,
        width: bool,
        size_mm: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let text = self.display_units.format_length(size_mm);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let events = cx.subscribe(&input, |this, _, event, cx| {
            match event {
                InputEvent::PressEnter { .. } => this.apply_size_field(cx),
                InputEvent::Blur => this.size_field = None,
                _ => return,
            }
            cx.notify();
        });
        self.size_field = Some(SizeField {
            width,
            epoch: self.selection.observed.epoch,
            input,
            focus: true,
            _events: events,
        });
    }
    /// Focuses a field just opened, once it is drawn.
    pub(super) fn focus_size_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.size_field.as_mut()
            && std::mem::take(&mut field.focus)
        {
            field.input.update(cx, |input, cx| {
                input.select_all(window, cx);
                input.focus(window, cx);
            });
        }
    }
    fn apply_size_field(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.size_field.take() else {
            return;
        };
        if field.epoch != self.selection.observed.epoch {
            return;
        }
        let text = field.input.read(cx).value().trim().to_string();
        let Some(size) = self
            .display_units
            .parse_length(&text)
            .filter(|size| *size > 0.)
        else {
            self.message = Notice::error("Enter a size above 0");
            return;
        };
        let mut arguments = json!({
            "targets": self.selection.observed.targets,
            "expected_selection_epoch": self.selection.observed.epoch,
            "lock_aspect": self.transform_aspect,
        });
        arguments[if field.width { "width" } else { "height" }] = json!(size);
        self.dispatch_selection("resize_targets", arguments, Transition::Transformed);
    }
    pub(super) fn typing_size(&self, window: &Window, cx: &App) -> bool {
        (self.size_field.as_ref())
            .is_some_and(|field| field.input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// The two sizes of the selection's box `b`, below it and to its left, or
    /// on the other side, then inside it, where the bed ends.
    pub(super) fn dimension_labels(
        &self,
        b: TargetBounds,
        viewport: Viewport,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.panels.toolbars.hide_dimensions {
            return Vec::new();
        }
        let epoch = self.selection.observed.epoch;
        // `x` is its right end, or its left one with `after`.
        let label = |width: bool, size: f64, x: f32, after: bool, top: f32| {
            let place = div();
            let left = if after { x } else { x - 100. };
            let at = (div().absolute().top(px(top)).left(px(left)))
                .w(px(100.))
                .flex()
                .when(!after, |at| at.justify_end());
            let field = (self.size_field.as_ref())
                .filter(|field| field.width == width && field.epoch == epoch);
            if let Some(field) = field {
                let field = place
                    .debug_selector(move || {
                        if width {
                            "size-field-width"
                        } else {
                            "size-field-height"
                        }
                        .into()
                    })
                    .w(px(84.))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .px(px(4.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(palette().accent))
                    .bg(rgb(palette().panel))
                    .text_color(rgb(palette().text))
                    .text_size(px(11.))
                    .child(Input::new(&field.input));
                return at.child(field).into_any_element();
            }
            let text = format!(
                "{} {}",
                self.display_units
                    .format_length((size * 1000.).round() / 1000.),
                self.display_units.label()
            );
            let name = if width { "size-width" } else { "size-height" };
            let label = place
                .id(name)
                .debug_selector(move || name.into())
                .px(px(4.))
                .py(px(1.))
                .rounded(px(3.))
                .bg(rgb(palette().panel))
                .border_1()
                .border_color(rgb(palette().accent))
                .text_color(rgb(palette().text))
                .text_size(px(11.))
                .whitespace_nowrap()
                .cursor(CursorStyle::PointingHand)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_size_field(width, size, window, cx);
                    cx.notify();
                }))
                .child(text);
            at.child(label).into_any_element()
        };
        let (x, y) = (viewport.x(b.x), viewport.y(b.y));
        let (w, h) = (viewport.x(b.width), viewport.y(b.height));
        let mut labels = Vec::new();
        if b.width > 0. && (w >= ROOM || h < ROOM) {
            // It ends before the middle, where the rotate handle may be.
            let right = (x + w / 2. - 10.).max(LABEL.0);
            let top = if y + h + 10. + LABEL.1 <= viewport.height {
                y + h + 10.
            } else if y >= 10. + LABEL.1 {
                y - 10. - LABEL.1
            } else {
                y + h - 10. - LABEL.1
            };
            labels.push(label(true, b.width, right, false, top));
        }
        if b.height > 0. && (h >= ROOM || w < ROOM) {
            let middle = y + h / 2.;
            labels.push(if x >= 10. + LABEL.0 {
                label(false, b.height, x - 10., false, middle - 9.)
            } else {
                // Under the handle that bends a text, on the right.
                let beside = x + w + 10. + LABEL.0 <= viewport.width;
                let left = if beside { x + w + 10. } else { x + 10. };
                label(false, b.height, left, true, middle + 10.)
            });
        }
        labels
    }
}

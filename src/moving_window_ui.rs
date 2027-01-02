//! Windows drawn inside the app that their title moves. Every window over the
//! drawing goes through [`MovingWindow`], so they all move alike:
//!
//! ```ignore
//! let moving = MovingWindow::new("trace-dialog");
//! moving.window(div().p(px(22.)).child(moving.title(22., div().child("Trace image"))))
//! ```
//!
//! The place is kept with the drawn element, so it lasts while the window is
//! open and is forgotten once it is no longer drawn.
use super::*;
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

/// How much of a window's top stays in view, wherever it is dragged: enough
/// of the title to take hold of it again.
pub(super) const KEPT_IN_VIEW: Size<Pixels> = Size {
    width: px(160.),
    height: px(64.),
};

/// Where one open window has been moved to.
#[derive(Default)]
pub(super) struct Place {
    /// Asked for, from the window's usual place.
    offset: Cell<Point<Pixels>>,
    /// The same, as last drawn inside the space there is.
    drawn: Cell<Point<Pixels>>,
    /// While the title is held: the pointer, less the window's offset.
    held: Cell<Option<Point<Pixels>>>,
    dragged: Cell<bool>,
}

#[derive(Clone)]
pub(super) struct MovingWindow {
    id: &'static str,
    place: Rc<OnceCell<Rc<Place>>>,
}

impl MovingWindow {
    pub(super) fn new(id: &'static str) -> Self {
        Self {
            id,
            place: Rc::default(),
        }
    }

    /// The title row, which moves the window. It takes in the window's own
    /// `padding` above and beside it. A control in the row that takes the
    /// focus or stops the press keeps its clicks.
    pub(super) fn title(&self, padding: f32, title: Div) -> Div {
        let (id, place) = (self.id, self.place.clone());
        div()
            .debug_selector(move || format!("{id}-title"))
            .flex_shrink_0()
            .mx(px(-padding))
            .mt(px(-padding))
            .px(px(padding))
            .pt(px(padding))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if window.default_prevented() {
                    return;
                }
                if let Some(place) = place.get() {
                    place.held.set(Some(event.position - place.drawn.get()));
                    place.dragged.set(false);
                }
                // The field being typed in keeps the focus.
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(title)
    }

    /// `window` at the place it was moved to.
    pub(super) fn window(&self, window: impl IntoElement) -> MovedWindow {
        MovedWindow {
            moving: self.clone(),
            window: window.into_any_element(),
        }
    }
}

pub(super) struct MovedWindow {
    moving: MovingWindow,
    window: AnyElement,
}

/// A part of the page drawn over the shade of an open window, in its own place
/// and cut off where it always is. Draw the window itself with [`over_raised`].
pub(super) struct Raised(Option<AnyElement>);

impl Raised {
    pub(super) fn new(part: impl IntoElement) -> Self {
        Self(Some(part.into_any_element()))
    }
}

/// `window`, over every [`Raised`] part.
pub(super) fn over_raised(window: impl IntoElement) -> impl IntoElement {
    deferred(window).with_priority(1)
}

impl Element for Raised {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let part = self.0.as_mut().expect("drawn once");
        (part.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let part = self.0.take().expect("drawn once");
        window.defer_draw(
            part,
            window.element_offset(),
            0,
            Some(window.content_mask()),
        );
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// `offset` changed as little as needed to keep the top of `window` in `space`.
fn kept_in_view(
    offset: Point<Pixels>,
    window: Bounds<Pixels>,
    space: Bounds<Pixels>,
) -> Point<Pixels> {
    let kept = KEPT_IN_VIEW.min(&window.size).min(&space.size);
    point(
        offset
            .x
            .min(space.right() - kept.width - window.left())
            .max(space.left() + kept.width - window.right()),
        offset
            .y
            .min(space.bottom() - kept.height - window.top())
            .max(space.top() - window.top()),
    )
}

impl Element for MovedWindow {
    type RequestLayoutState = ();
    type PrepaintState = Rc<Place>;

    fn id(&self) -> Option<ElementId> {
        Some(SharedString::from(format!("{}-place", self.moving.id)).into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.window.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Rc<Place> {
        let id = id.expect("a moving window has an id");
        let place = window.with_element_state(id, |place: Option<Rc<Place>>, _| {
            let place = place.unwrap_or_default();
            (place.clone(), place)
        });
        let offset = place.offset.get();
        // A window nobody moved stays where it always was, even if too tall.
        let drawn = if offset.is_zero() {
            offset
        } else {
            kept_in_view(offset, bounds, window.content_mask().bounds)
        };
        place.drawn.set(drawn);
        let _ = self.moving.place.set(place.clone());
        window.with_element_offset(drawn, |window| self.window.prepaint(window, cx));
        place
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        place: &mut Rc<Place>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if place.held.get().is_some() {
            window.set_window_cursor_style(CursorStyle::ClosedHand);
        }
        // Ahead of everything else, so that nothing below sees the drag.
        window.on_mouse_event({
            let place = place.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                let Some(held) = place.held.get().filter(|_| phase.capture()) else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    // Released where the app could not see it.
                    place.held.set(None);
                    return;
                }
                place.offset.set(event.position - held);
                place.dragged.set(true);
                window.refresh();
                cx.stop_propagation();
            }
        });
        window.on_mouse_event({
            let place = place.clone();
            move |event: &MouseUpEvent, phase, window, cx| {
                if !phase.capture()
                    || event.button != MouseButton::Left
                    || place.held.take().is_none()
                {
                    return;
                }
                window.refresh();
                if place.dragged.get() {
                    place.offset.set(place.drawn.get());
                    cx.stop_propagation();
                }
            }
        });
        self.window.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::kept_in_view;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_top_of_a_window_stays_in_view() {
        let at = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let space = at(0., 0., 800., 560.);
        let kept = |x, y, window| {
            let moved = kept_in_view(point(px(x), px(y)), window, space);
            (f32::from(moved.x), f32::from(moved.y))
        };
        let window = at(200., 100., 400., 300.);
        assert_eq!(kept(30., -20., window), (30., -20.));
        assert_eq!(kept(-5000., -5000., window), (-440., -100.));
        assert_eq!(kept(5000., 5000., window), (440., 396.));
        // Larger than the space: the title is never above it.
        assert_eq!(kept(0., -10., at(-50., -20., 900., 600.)), (0., 20.));
        // Smaller than what is kept: all of it stays.
        assert_eq!(kept(5000., 5000., at(0., 0., 100., 30.)), (700., 530.));
    }
}

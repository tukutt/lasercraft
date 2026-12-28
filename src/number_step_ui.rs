//! Steps a number field with its buttons, the Up and Down keys and the wheel.
//! Shift steps ten times as far, Ctrl a tenth. A step edits the field's text,
//! so the field's own draft, limits and errors apply; a run of steps is applied
//! once, as Enter would, when it stops.
use super::*;
use lasercraft::app_preferences::decimal;

::gpui::actions!(number_field, [Up, Down, FarUp, FarDown, FineUp, FineDown]);

/// The arrows step a number field instead of moving its caret.
pub(super) fn key_bindings() -> [KeyBinding; 6] {
    const FINE: [&str; 2] = if cfg!(target_os = "macos") {
        ["cmd-up", "cmd-down"]
    } else {
        ["ctrl-up", "ctrl-down"]
    };
    const FIELD: Option<&str> = Some("NumberField > Input");
    [
        KeyBinding::new("up", Up, FIELD),
        KeyBinding::new("down", Down, FIELD),
        KeyBinding::new("shift-up", FarUp, FIELD),
        KeyBinding::new("shift-down", FarDown, FIELD),
        KeyBinding::new(FINE[0], FineUp, FIELD),
        KeyBinding::new(FINE[1], FineDown, FIELD),
    ]
}

/// How long after the last step a run counts as finished.
const RUN_PAUSE: Duration = Duration::from_millis(400);
/// Touchpad travel for one step.
const WHEEL_STEP_PX: f32 = 20.;

#[derive(Default)]
pub(super) struct NumberSteps {
    /// Touchpad travel not yet turned into a step.
    travel: f32,
    /// Applies the run when it stops; replaced by each step.
    finish: Option<Task<()>>,
}

/// How far one step goes and where steps stop.
#[derive(Clone, Copy)]
pub(super) struct NumberStep {
    base: f64,
    min: f64,
    max: f64,
    whole: bool,
    applies: bool,
}

impl NumberStep {
    pub fn number(min: f64, max: f64) -> Self {
        Self {
            base: 1.,
            min,
            max,
            whole: false,
            applies: true,
        }
    }

    /// A length in the display unit: 1 mm, or 0.1 in.
    pub fn length(units: DisplayUnits, min_mm: f64, max_mm: f64) -> Self {
        Self {
            base: match units {
                DisplayUnits::Mm => 1.,
                DisplayUnits::In => 0.1,
            },
            ..Self::number(min_mm / units.mm_per_unit(), max_mm / units.mm_per_unit())
        }
    }

    /// A small length in mm, such as a line width, stepped by 0.1.
    pub fn tenths(min: f64, max: f64) -> Self {
        Self {
            base: 0.1,
            ..Self::number(min, max)
        }
    }

    pub fn whole(min: f64, max: f64) -> Self {
        Self {
            whole: true,
            ..Self::number(min, max)
        }
    }

    /// For a field already read on every change, or whose Enter does more than
    /// apply it: steps never press Enter.
    pub fn live(self) -> Self {
        Self {
            applies: false,
            ..self
        }
    }

    /// The text `steps` further; `None` when `text` is not a number or the
    /// value is already at the limit.
    fn next(self, text: &str, steps: f64) -> Option<String> {
        let old = decimal(text.trim().trim_end_matches('%'))
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())?;
        let mut by = self.base * steps;
        if self.whole && by.abs() < 1. {
            by = by.signum();
        }
        let places = if self.whole { 1. } else { 1000. };
        let next = (((old + by) * places).round() / places).clamp(self.min, self.max);
        // A value typed past a limit is not pulled back by a step away from it.
        ((next - old) * steps > 0.).then(|| format!("{}", next + 0.))
    }
}

/// A tenth with Ctrl (Cmd on macOS), ten times with Shift.
fn scale(modifiers: Modifiers, cx: &App) -> f64 {
    if modifiers.secondary(cx) {
        0.1
    } else if modifiers.shift {
        10.
    } else {
        1.
    }
}

impl Studio {
    fn step_number(
        &mut self,
        input: &Entity<InputState>,
        step: NumberStep,
        steps: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !input.read(cx).is_editable() {
            return;
        }
        if !input.read(cx).focus_handle(cx).is_focused(window) {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        let Some(text) = step.next(&input.read(cx).value(), steps) else {
            return;
        };
        input.update(cx, |state, cx| state.replace_all(text.clone(), window, cx));
        if !step.applies {
            return;
        }
        let input = input.clone();
        self.number_steps.finish = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(RUN_PAUSE).await;
            let _ = this.update_in(cx, |_, window, cx| {
                // Leaving the field already applied it; typing takes over.
                if input.read(cx).focus_handle(cx).is_focused(window)
                    && input.read(cx).value().as_ref() == text
                {
                    input.update(cx, |_, cx| {
                        cx.emit(InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        })
                    });
                }
            });
        }));
    }

    /// Whole steps in a wheel event; touchpad travel adds up between events.
    fn wheel_steps(&mut self, delta: ScrollDelta) -> f64 {
        match delta {
            ScrollDelta::Lines(lines) if lines.y == 0. => 0.,
            ScrollDelta::Lines(lines) => f64::from(lines.y.signum()),
            ScrollDelta::Pixels(pixels) => {
                let travel = self.number_steps.travel + f32::from(pixels.y);
                let steps = (travel / WHEEL_STEP_PX).trunc();
                self.number_steps.travel = travel - steps * WHEEL_STEP_PX;
                f64::from(steps)
            }
        }
    }
}

/// The text of a number field with its step buttons, for inside its frame.
pub(super) fn stepped_input(
    id: impl Into<SharedString>,
    input: &Entity<InputState>,
    step: NumberStep,
    cx: &mut Context<Studio>,
) -> Div {
    let id: SharedString = id.into();
    let disabled = !input.read(cx).is_editable();
    let button = |name: &'static str, label: &'static str, sign: f64, cx: &mut Context<Studio>| {
        let input = input.clone();
        let id = format!("{id}-{name}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .w(px(13.))
            .h(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(2.))
            .text_size(px(11.))
            .line_height(px(12.))
            .text_color(rgb(palette().text_muted))
            .child(tr(label))
            .when(!disabled, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(rgb(palette().accent_soft)))
                    // The field keeps the focus: losing it would end the run.
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let steps = sign * scale(event.modifiers(), cx);
                        this.step_number(&input, step, steps, window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
            })
    };
    let buttons = div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(button("more", "+", 1., cx))
        .child(button("less", "−", -1., cx));
    let key = |steps: f64| {
        let input = input.clone();
        move |this: &mut Studio, window: &mut Window, cx: &mut Context<Studio>| {
            this.step_number(&input, step, steps, window, cx);
            cx.stop_propagation();
            cx.notify();
        }
    };
    let (up, down, far_up, far_down) = (key(1.), key(-1.), key(10.), key(-10.));
    let (fine_up, fine_down) = (key(0.1), key(-0.1));
    let wheel = input.clone();
    div()
        .key_context("NumberField")
        .w_full()
        .flex()
        .items_center()
        .on_action(cx.listener(move |this, _: &Up, window, cx| up(this, window, cx)))
        .on_action(cx.listener(move |this, _: &Down, window, cx| down(this, window, cx)))
        .on_action(cx.listener(move |this, _: &FarUp, window, cx| far_up(this, window, cx)))
        .on_action(cx.listener(move |this, _: &FarDown, window, cx| far_down(this, window, cx)))
        .on_action(cx.listener(move |this, _: &FineUp, window, cx| fine_up(this, window, cx)))
        .on_action(cx.listener(move |this, _: &FineDown, window, cx| fine_down(this, window, cx)))
        .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
            // Unfocused, the wheel scrolls the panel and changes nothing.
            if !wheel.read(cx).focus_handle(cx).is_focused(window) {
                return;
            }
            let steps = this.wheel_steps(event.delta);
            if steps != 0. {
                let steps = steps * scale(event.modifiers, cx);
                this.step_number(&wheel, step, steps, window, cx);
                cx.notify();
            }
            cx.stop_propagation();
        }))
        .child(div().flex_1().min_w_0().child(Input::new(input)))
        .child(buttons)
}

#[cfg(test)]
mod tests {
    use super::NumberStep;
    use lasercraft::app_preferences::DisplayUnits;

    #[test]
    fn steps_stay_exact_in_range_and_refuse_text() {
        let size = NumberStep::length(DisplayUnits::Mm, 0., 300.);
        assert_eq!(size.next("0.2", 0.1).unwrap(), "0.3");
        assert_eq!(size.next("12,5", 1.).unwrap(), "13.5");
        assert_eq!(size.next("12.345", -10.).unwrap(), "2.345");
        assert_eq!(size.next("0.5", -1.).unwrap(), "0");
        assert_eq!(size.next("299.5", 1.).unwrap(), "300");
        for (text, steps) in [("0", -1.), ("300", 1.), ("", 1.), ("inf", 1.), ("a", 1.)] {
            assert_eq!(size.next(text, steps), None, "{text:?}");
        }
        // Past a limit, only steps back towards the range move it.
        assert_eq!(size.next("400", 1.), None);
        assert_eq!(size.next("400", -1.).unwrap(), "300");
        let inches = NumberStep::length(DisplayUnits::In, 0., 254.);
        assert_eq!(inches.next("1", 1.).unwrap(), "1.1");
        assert_eq!(inches.next("9.99", 1.).unwrap(), "10");
        // Whole numbers never step by a fraction.
        let passes = NumberStep::whole(1., 10.);
        assert_eq!(passes.next("3", 0.1).unwrap(), "4");
        assert_eq!(passes.next("3", 10.).unwrap(), "10");
        assert_eq!(passes.next("1", -0.1), None);
        assert_eq!(NumberStep::number(1., 200.).next("50%", 1.).unwrap(), "51");
    }
}

//! My machine: the page where the owner ticks what he has, and what the window
//! says when the machine or the design uses something else.
use super::*;
use lasercraft::{
    device::{AddressChange, ConnectionState},
    my_machine::OwnedItem,
};
use std::collections::BTreeSet;

/// The ticks being changed; nothing counts before Save.
#[derive(Default)]
pub(super) struct MyMachineDraft {
    items: BTreeSet<OwnedItem>,
    focus: Option<FocusHandle>,
    /// Only for a remembered machine.
    address: Option<AddressField>,
}

/// The machine's address. It changes by its own button, apart from the ticks.
struct AddressField {
    input: Entity<InputState>,
    /// What `said` is about: Enter reports a change of an unchanged text.
    text: SharedString,
    _changes: Subscription,
    /// Looking for the machine at the address typed.
    busy: bool,
    said: Option<AddressSaid>,
}
enum AddressSaid {
    Error(String),
    Change(AddressChange),
}

impl Studio {
    /// The saved list; `None` until the page was saved once.
    pub(super) fn owned(&self) -> Option<BTreeSet<OwnedItem>> {
        self.handle.editor().preferences.my_machine.clone()
    }

    pub(super) fn owns_both_lasers(&self) -> bool {
        (self.owned()).is_some_and(|items| OwnedItem::LASERS.iter().all(|i| items.contains(i)))
    }

    /// Whether to offer `tool`. Everything is until the page was saved.
    pub(super) fn owns_tool(&self, tool: SheetTool) -> bool {
        let Some(items) = self.owned() else {
            return true;
        };
        OwnedItem::for_tool(tool).is_none_or(|item| items.contains(&item))
    }

    /// What to say about a layer's own tool.
    pub(super) fn tool_not_ticked(&self, tool: SheetTool) -> Option<String> {
        let items = self.owned()?;
        let name = tr(tool.label());
        if !self.owns_tool(tool) {
            return Some(t!(
                "{tool}: not ticked in My machine. The project keeps it.",
                tool = name
            ));
        }
        (tool.in_carriage() && !items.contains(&OwnedItem::MultiFunctionModule)).then(|| {
            t!(
                "{tool}: it needs the multi-function module, which is not ticked in My machine.",
                tool = name
            )
        })
    }

    /// What is on the machine or in the sheet and not in the list. It only
    /// informs: nothing is refused and the list stays as it is.
    pub(super) fn my_machine_notes(&self) -> Vec<String> {
        let Some(items) = self.owned() else {
            return Vec::new();
        };
        let connection = &self.handle.device().connection;
        let mut notes = Vec::new();
        if connection.state == ConnectionState::Connected
            && let Some(module) = connection.module
            && let Some(item) = OwnedItem::for_module(module)
            && !items.contains(&item)
        {
            let fitted = tr(item.label());
            notes.push(match lasercraft::my_machine::ticked_laser(&items) {
                Some(laser) if module.is_laser() => t!(
                    "The machine has the {fitted}, but {code} W is ticked in My machine. The settings are those of the laser fitted.",
                    fitted = fitted,
                    code = laser.code()
                ),
                _ => t!(
                    "On the machine but not ticked in My machine: {fitted}.",
                    fitted = fitted
                ),
            });
        }
        let mut missing: Vec<&str> = Vec::new();
        for run in self.document.tool_runs() {
            let name = tr(run.tool.label());
            if !self.owns_tool(run.tool) && !missing.contains(&name) {
                missing.push(name);
            }
        }
        if !missing.is_empty() {
            notes.push(t!(
                "Used in this sheet but not ticked in My machine: {tools}.",
                tools = missing.join(", ")
            ));
        }
        notes
    }

    /// The way to the page from the Machine tab, with its notes.
    pub(super) fn my_machine_row(&self, cx: &mut Context<Self>) -> Div {
        div()
            .px(px(16.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(px(11.))
            .children(
                (self.my_machine_notes().into_iter().enumerate()).map(|(index, note)| {
                    div()
                        .debug_selector(move || format!("my-machine-note-{index}"))
                        .child(note)
                }),
            )
            .child(
                div()
                    .id("my-machine-open")
                    .debug_selector(|| "my-machine-open".into())
                    .cursor_pointer()
                    .text_color(rgb(palette().accent))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .child(tr("My machine…"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_my_machine(window, cx);
                        cx.notify();
                    })),
            )
    }

    pub(super) fn open_my_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_menu = None;
        let address = self.handle.remembered_address().map(|(now, next)| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(next.unwrap_or(now).to_string())
                    .validate(|text, _| text.len() <= 64)
            });
            let changes = cx.subscribe(&input, |this, input, event, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value();
                    if let Some(field) = this.address_field().filter(|field| field.text != text) {
                        field.text = text;
                        field.said = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } => this.change_address(cx),
                _ => {}
            });
            AddressField {
                text: input.read(cx).value(),
                input,
                _changes: changes,
                busy: false,
                said: None,
            }
        });
        self.my_machine = Some(MyMachineDraft {
            items: self.owned().unwrap_or_default(),
            focus: None,
            address,
        });
    }

    fn address_field(&mut self) -> Option<&mut AddressField> {
        self.my_machine.as_mut()?.address.as_mut()
    }

    /// The field of the address, so that typing in it stays in it.
    pub(super) fn address_input(&self) -> Option<&Entity<InputState>> {
        Some(&self.my_machine.as_ref()?.address.as_ref()?.input)
    }

    fn change_address(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.address_field().filter(|field| !field.busy) else {
            return;
        };
        let input = field.input.clone();
        let typed =
            lasercraft_ui_model::device_connection::device_ip_address(&input.read(cx).value());
        let field = self.address_field().expect("the field was there");
        let ip = match typed {
            Ok(ip) => ip,
            Err(error) => {
                field.said = Some(AddressSaid::Error(error.into()));
                cx.notify();
                return;
            }
        };
        field.busy = true;
        field.said = None;
        let handle = self.handle.clone();
        let task = cx
            .background_executor()
            .spawn(async move { handle.change_machine_address(ip) });
        cx.spawn(async move |view, cx| {
            let outcome = task.await;
            let _ = view.update(cx, |studio, cx| {
                // The machine is on: take it to its new address at once, also
                // when the page was closed meanwhile.
                if matches!(outcome, Ok(AddressChange::SameMachine)) {
                    studio.connection_action(true, cx);
                }
                if let Some(field) = studio.address_field().filter(|field| field.input == input) {
                    field.busy = false;
                    field.said = Some(match outcome {
                        Ok(change) => AddressSaid::Change(change),
                        Err(error) => AddressSaid::Error(error.message),
                    });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What to say under the address: an outcome, else a change still waiting.
    fn address_note(&self, field: &AddressField) -> Option<(String, bool)> {
        let (now, next) = self.handle.remembered_address()?;
        if field.busy {
            return Some((
                tr("Looking for your machine at this address…").into(),
                false,
            ));
        }
        match &field.said {
            Some(AddressSaid::Error(error)) => return Some((tr_text(error), true)),
            Some(AddressSaid::Change(AddressChange::OtherMachine)) => {
                return Some((
                    tr("Another machine is at this address, so nothing was changed.").into(),
                    true,
                ));
            }
            Some(AddressSaid::Change(AddressChange::SameMachine)) => {
                return Some((
                    tr("Your machine answered at this address. Its laser, its trust and your ticks are kept.").into(),
                    false,
                ));
            }
            _ => {}
        }
        next.map(|next| {
            (
                t!(
                    "Waiting for your machine at {next}: Lasercraft looks there first each time it connects. {now} is kept until your machine has answered there.",
                    next = next,
                    now = now
                ),
                false,
            )
        })
    }

    fn address_section(&self, field: &AddressField, cx: &mut Context<Self>) -> Div {
        let other = matches!(
            field.said,
            Some(AddressSaid::Change(AddressChange::OtherMachine))
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(tr("IP address"))
                    .child(
                        div()
                            .debug_selector(|| "my-machine-address".into())
                            .w(px(170.))
                            .h(px(32.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(5.))
                            .child(div().flex_1().min_w_0().child(Input::new(&field.input))),
                    )
                    .child(
                        Self::cap_button("my-machine-address-change", "Change the address", false)
                            .on_click(cx.listener(|this, _, _, cx| this.change_address(cx))),
                    ),
            )
            .children(self.address_note(field).map(|(note, wrong)| {
                div()
                    .debug_selector(|| "my-machine-address-note".into())
                    .text_color(rgb(if wrong {
                        palette().danger
                    } else {
                        palette().text_muted
                    }))
                    .child(note)
            }))
            .when(other, |section| {
                section.child(
                    div().flex().child(
                        Self::cap_button(
                            "my-machine-address-other",
                            "Connect that other machine…",
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.connect_other_machine(window, cx);
                        })),
                    ),
                )
            })
    }

    /// The usual way to a new machine, with its confirmation.
    fn connect_other_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(address) = self.address_input().map(|input| input.read(cx).value()) else {
            return;
        };
        self.my_machine = None;
        self.open_devices(window, cx);
        self.open_ip_connection_to(address, window, cx);
    }

    fn save_my_machine(&mut self, cx: &mut Context<Self>) {
        // Another preference is being written: the page stays, to press again.
        if self.preference_busy {
            return;
        }
        if let Some(draft) = self.my_machine.take() {
            self.save_preference(
                "set_my_machine",
                json!({"items": draft.items}),
                "My machine saved",
                cx,
            );
        }
    }

    /// Takes the keyboard when the page opens.
    pub(super) fn focus_my_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scene == Scene::Editor
            && let Some(draft) = &mut self.my_machine
            && draft.focus.is_none()
        {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            draft.focus = Some(focus);
        }
    }

    fn owned_row(&self, item: OwnedItem, on: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let id = format!("own-{}", json!(item).as_str().unwrap_or_default());
        let selector = id.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .w(px(246.))
            .min_h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(palette().raised)))
            .focusable()
            .tab_stop(true)
            .focus(|s| s.bg(rgb(palette().accent_soft)))
            .child(
                div()
                    .size(px(16.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().accent
                    } else {
                        palette().border
                    }))
                    .when(on, |tick| {
                        tick.bg(rgb(palette().accent))
                            .text_color(rgb(palette().on_accent))
                            .text_size(px(11.))
                            .child("✓")
                    }),
            )
            .child(div().flex_1().min_w_0().child(tr(item.label())))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(draft) = &mut this.my_machine
                    && !draft.items.remove(&item)
                {
                    draft.items.insert(item);
                }
                cx.notify();
            }))
    }

    pub(super) fn my_machine_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        let draft = self.my_machine.as_ref()?;
        let title = |text: &'static str| {
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(text))
        };
        let note = |text: &'static str| div().text_color(rgb(palette().text_muted)).child(tr(text));
        let has = |item| draft.items.contains(&item);
        let mut body = div()
            .id("my-machine-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(note("Tick what you have. This list never changes by itself. The laser and tools ticked here are used to prepare work while the machine is off; when it is connected, the module fitted decides."))
            .child(title("Machine").child(
                div()
                    .pt(px(4.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .child("xTool M1 Ultra"),
            ))
            .children((draft.address.as_ref()).map(|field| self.address_section(field, cx)));
        for (name, items) in [
            ("Laser", OwnedItem::LASERS),
            ("Modules", OwnedItem::MODULES),
            ("Tools", OwnedItem::TOOLS),
            ("Accessories", OwnedItem::ACCESSORIES),
        ] {
            let rows: Vec<_> = (items.iter())
                .map(|item| self.owned_row(*item, has(*item), cx).into_any_element())
                .collect();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(title(name))
                    .child(div().flex().flex_wrap().gap_x(px(8.)).children(rows)),
            );
        }
        let blade = has(OwnedItem::CuttingBlade) || has(OwnedItem::RotaryBlade);
        body = body
            .when(blade && !has(OwnedItem::MultiFunctionModule), |body| {
                body.child(
                    div()
                        .debug_selector(|| "my-machine-needs-module".into())
                        .p(px(8.))
                        .rounded(px(5.))
                        .bg(rgb(palette().warning_soft))
                        .child(tr("The cutting blade and the rotary blade need the multi-function module, which is not ticked.")),
                )
            })
            .child(note("The accessories are only a reminder for now: ticking them changes nothing in your work."));
        let moving = MovingWindow::new("my-machine");
        let panel = div()
            .id("my-machine")
            .debug_selector(|| "my-machine".into())
            .when_some(draft.focus.as_ref(), |panel, focus| {
                panel.track_focus(focus)
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.my_machine = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .w(px(560.))
            .max_h(relative(0.92))
            .p(px(22.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .bg(rgb(palette().panel))
            .text_color(rgb(palette().text))
            .rounded(px(10.))
            .text_size(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("My machine"))
                    .map(|title| moving.title(22., title)),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(12.))
                    .child(
                        Self::cap_button("my-machine-cancel", "Cancel", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.my_machine = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(Self::cap_button("my-machine-save", "Save", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.save_my_machine(cx);
                            cx.notify();
                        }),
                    )),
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
}

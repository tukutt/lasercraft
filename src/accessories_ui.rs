//! What is on the machine, at one glance in the Machine tab: the module, the
//! tool beside it and every connected accessory. Only a report: it changes no
//! setting, and the checks before a job read the machine again.
use super::*;
use lasercraft::{
    device::{ConnectionSnapshot, ConnectionState},
    identity::{BladeUnread, HeadModule},
    panels::Panel,
};
use lasercraft_ui_model::properties::PropertiesTab;

const READ_EVERY: Duration = Duration::from_secs(5);

/// Shown wherever a click makes the machine name its blade.
pub(super) const BLADE_MOVES_TEXT: &str =
    "The machine moves for a few seconds to read the blade. Keep your hands out of it.";

/// Why the blade is not known, with the code to pass on.
fn blade_unread_text(unread: BladeUnread) -> String {
    match unread {
        BladeUnread::MachineBusy => tr("The machine was busy, so the blade was not read.").into(),
        BladeUnread::Refused { device_code } => t!(
            "The blade could not be read: the machine refused (code {code}).",
            code = device_code
        ),
        BladeUnread::NoAnswer => {
            tr("The blade could not be read: the machine did not answer in time.").into()
        }
        BladeUnread::UnusableAnswer => {
            tr("The blade could not be read: the machine's answer makes no sense.").into()
        }
        BladeUnread::UnknownTool { code } => t!(
            "The machine names no blade that Lasercraft knows (code {code}). Push the blade in, then read it again.",
            code = code
        ),
        BladeUnread::CarriageGone => tr(
            "The multi-function module is no longer on the head. Put it back, then connect again.",
        )
        .into(),
    }
}

impl Studio {
    /// The blade in the multi-function module, while that is connected, and the
    /// way to read it again. Nothing repeats this read: the machine moves.
    pub(super) fn machine_blade(&self, cx: &mut Context<Self>) -> Option<Div> {
        let device = self.handle.device();
        let connection = &device.connection;
        let in_carriage = connection.module.is_some_and(HeadModule::in_carriage);
        if connection.state != ConnectionState::Connected || !in_carriage {
            return None;
        }
        let muted = || div().text_color(rgb(palette().text_muted));
        Some(
            div()
                .debug_selector(|| "machine-blade".into())
                .px(px(16.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .text_size(px(11.))
                .children(connection.blade_unread.map(|unread| {
                    div()
                        .debug_selector(|| "blade-unread".into())
                        .text_color(rgb(palette().warning_text))
                        .child(blade_unread_text(unread))
                }))
                .children((!self.blade_message.is_empty()).then(|| {
                    div()
                        .debug_selector(|| "blade-message".into())
                        .text_color(rgb(palette().danger))
                        .child(tr(self.blade_message.clone()))
                }))
                .child(
                    Self::cap_button(
                        "read-blade",
                        if self.blade_pending {
                            "Reading the blade…"
                        } else {
                            "Read the blade again"
                        },
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.read_blade_again(cx);
                        cx.notify();
                    })),
                )
                .child(muted().child(tr(BLADE_MOVES_TEXT)))
                .child(muted().child(tr(
                    "It also does this when you connect with this module, and before each cut.",
                ))),
        )
    }

    fn read_blade_again(&mut self, cx: &mut Context<Self>) {
        if self.blade_pending {
            return;
        }
        if let Some(reason) = self.automatic_distance_blocker() {
            self.blade_message = reason.into();
            return;
        }
        self.blade_pending = true;
        self.blade_message.clear();
        let handle = self.handle.clone();
        let epoch = handle.device().connection.epoch;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.read_blade_again(epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.blade_pending = false;
                if let Err(error) = result {
                    studio.blade_message = error.message;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What to know about the blade before framing this sheet: the frame runs
    /// without its name, the cut does not.
    pub(super) fn frame_blade_note(&self) -> Option<&'static str> {
        let blade = lasercraft::carriage_blade::CarriageBlade::of(self.step_carriage_tool()?)?;
        let module = self.connected_carriage()?;
        if module == HeadModule::Carriage {
            Some(
                "The machine has not said which blade is in the module. Framing works without it, since the blade stays up. Before a cut, the blade must be read.",
            )
        } else {
            (!module.is_blade(blade)).then_some(
                "Another tool than the one of this sheet is in the module. Framing works, since it stays up. Change it before the cut.",
            )
        }
    }

    fn connected_carriage(&self) -> Option<HeadModule> {
        let connection: &ConnectionSnapshot = &self.handle.device().connection;
        (connection.state == ConnectionState::Connected)
            .then_some(connection.module)?
            .filter(|module| module.in_carriage())
    }

    /// Asks for the list again while it is on screen and nothing runs.
    /// `true` when the machine has taken the question.
    pub(super) fn request_accessories(&mut self) -> bool {
        let connection = self.handle.device().connection.clone();
        let shown = self.panels.is_visible(Panel::Run)
            || (self.panels.is_visible(Panel::Properties)
                && self.properties_tabs.shown() == PropertiesTab::Machine);
        let due = (self.accessories_read)
            .is_none_or(|(epoch, at)| epoch != connection.epoch || at.elapsed() >= READ_EVERY);
        // A refused question stays due, so it is asked again at the next tick.
        let asked = shown
            && due
            && connection.pending_operation.is_none()
            && self.passive_position_poll_allowed()
            && self.handle.refresh_accessories(connection.epoch).is_ok();
        if asked {
            self.accessories_read = Some((connection.epoch, Instant::now()));
        }
        asked
    }

    pub(super) fn connected_accessories(&self) -> Option<Div> {
        let device = self.handle.device();
        if device.connection.state != ConnectionState::Connected {
            return None;
        }
        let list = device.accessories.as_deref();
        let on = |name: String| (name, true);
        let not_known = |name: &str| (t!("{name}: not known", name = tr_text(name)), false);
        let module = (list.and_then(|list| list.module))
            .map(HeadModule::from_code)
            .or(device.connection.module);
        let mut items = match module {
            // The list does not ask for the blade: this is the one read last.
            Some(module) if module.in_carriage() => vec![
                on(device_connection_ui::module_name(HeadModule::Carriage)),
                match self.connected_carriage() {
                    Some(blade) if blade != HeadModule::Carriage => {
                        on(device_connection_ui::module_name(blade))
                    }
                    _ => not_known("Blade"),
                },
            ],
            Some(module) => vec![on(device_connection_ui::module_name(module))],
            None => vec![not_known("Module")],
        };
        if let Some(list) = list {
            match list.tool {
                // Nothing in the holder beside the module.
                Some(0 | 41) => {}
                Some(code) => items.push(on(device_connection_ui::head_tool_label(Some(code)))),
                None => items.push(not_known("Tool beside the module")),
            }
            let (known, unknown): (Vec<_>, Vec<_>) =
                (list.accessories.iter()).partition(|(_, connected)| connected.is_some());
            items.extend(
                (known
                    .iter()
                    .filter(|(_, connected)| *connected == Some(true)))
                .map(|(name, _)| on((*name).into())),
            );
            items.extend(unknown.iter().map(|(name, _)| not_known(name)));
        }
        Some(
            div()
                .debug_selector(|| "connected-accessories".into())
                .px(px(16.))
                .pt(px(8.))
                .pb(px(4.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .text_size(px(11.))
                .child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child(tr("On the machine")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.))
                        .children(items.into_iter().map(|(name, known)| {
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(rgb(palette().raised))
                                .when(!known, |item| item.text_color(rgb(palette().text_muted)))
                                .child(tr(name))
                        })),
                )
                .when(list.is_none(), |section| {
                    section.child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(tr("The accessories were not read yet.")),
                    )
                }),
        )
    }

    /// Says when the machine and the mat switch of a sheet with a blade
    /// disagree. The switch stays as it is.
    pub(super) fn mat_disagreement(&self) -> Option<Div> {
        let device = self.handle.device();
        let plugged_in = (device.accessories.as_ref())
            .filter(|_| device.connection.state == ConnectionState::Connected)?
            .electrostatic_mat?;
        (self.uses_blade() && plugged_in != self.document.electrostatic_mat).then(|| {
            div()
                .debug_selector(|| "mat-disagreement".into())
                .px(px(16.))
                .pt(px(8.))
                .text_size(px(11.))
                .text_color(rgb(palette().warning_text))
                .child(tr(if plugged_in {
                    "The electrostatic mat is plugged in, but this sheet is set to work without it."
                } else {
                    "This sheet is set to work on the electrostatic mat, but the mat is not plugged in."
                }))
        })
    }
}

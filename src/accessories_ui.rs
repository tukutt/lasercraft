//! What is on the machine, at one glance in the Machine tab: the module, the
//! tool beside it and every connected accessory. Only a report: it changes no
//! setting, and the checks before a job read the machine again.
use super::*;
use lasercraft::{device::ConnectionState, identity::HeadModule, panels::Panel};
use lasercraft_ui_model::properties::PropertiesTab;

const READ_EVERY: Duration = Duration::from_secs(5);

impl Studio {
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
            // The carriage's blade was read when it was connected.
            .filter(|module| *module != HeadModule::Carriage)
            .or(device.connection.module);
        let mut items = vec![match module {
            Some(module) => on(device_connection_ui::module_name(module)),
            None => not_known("Module"),
        }];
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

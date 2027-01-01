//! The Design and Run workspaces: the switch at the top of the window, and
//! the Run panel with the machine, distance, framing, preview and progress.
use super::*;
use lasercraft::panels::{PanelLayout, Workspace};
use lasercraft_ui_model::process::{processing_progress_label, processing_remaining_label};

/// A panel change waiting to be saved. They are saved one by one, in order.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PanelSave {
    Layout(PanelLayout),
    Workspace(Workspace),
}

/// What a job is doing, in the panel's words.
fn job_state(state: &str) -> &str {
    match state {
        "prepared" => "Waiting for the machine's button",
        "working" => "Processing",
        "paused" => "Paused",
        "finished" => "Finished",
        "stopped" => "Stopped",
        "interrupted" => "Interrupted",
        _ => "State unknown",
    }
}

impl Studio {
    /// Shows the other workspace's panels. Only the window changes: not the
    /// project, the selection or a running job.
    pub(super) fn set_workspace(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        if workspace == self.workspace {
            return;
        }
        workspace.switch(&mut self.panels, &mut self.other_panels);
        self.workspace = workspace;
        self.panels_changed(cx);
        self.queue_panel_save(PanelSave::Workspace(workspace), cx);
    }

    /// Saves panel changes in order; a newer layout replaces one still
    /// waiting.
    pub(super) fn queue_panel_save(&mut self, save: PanelSave, cx: &mut Context<Self>) {
        if !self.panels_persist {
            return;
        }
        if matches!(save, PanelSave::Layout(_))
            && matches!(self.panel_saves.back(), Some(PanelSave::Layout(_)))
        {
            self.panel_saves.pop_back();
        }
        self.panel_saves.push_back(save);
        self.flush_panel_saves(cx);
    }

    /// Saves the next panel change once no other preference save is running.
    pub(super) fn flush_panel_saves(&mut self, cx: &mut Context<Self>) {
        if self.preference_busy {
            return;
        }
        let (action, arguments) = match self.panel_saves.pop_front() {
            None => return,
            Some(PanelSave::Layout(layout)) => ("set_panel_layout", json!({ "layout": layout })),
            Some(PanelSave::Workspace(workspace)) => {
                ("set_workspace", json!({ "workspace": workspace }))
            }
        };
        self.save_preference(action, arguments, "", cx);
    }

    /// Design | Run, in the menu row.
    pub(super) fn workspace_switch(&self, cx: &mut Context<Self>) -> Div {
        let mut switch = div()
            .debug_selector(|| "workspace-switch".into())
            .flex_shrink_0()
            .mx(px(8.))
            .p(px(2.))
            .flex()
            .rounded(px(5.))
            .bg(rgb(0x343943));
        for workspace in Workspace::ALL {
            let shown = workspace == self.workspace;
            let id = match workspace {
                Workspace::Design => "workspace-design",
                Workspace::Run => "workspace-run",
            };
            let hint = match workspace {
                Workspace::Design => "Design workspace: objects, layers and properties",
                Workspace::Run => "Run workspace: machine, distance, framing and progress",
            };
            switch = switch.child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.border_color(rgb(palette().accent)))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .px(px(10.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(shown, |button| button.bg(rgb(palette().accent)))
                    .child(tr(workspace.title()))
                    .on_hover(Studio::hint(hint, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_workspace(workspace, cx);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        switch
    }

    /// What the last or running job is doing. Its buttons are on the
    /// Processing page, which opens by itself.
    fn run_progress(&self) -> Div {
        let muted = || div().text_color(rgb(palette().text_muted));
        let section = div()
            .debug_selector(|| "run-progress".into())
            .px(px(16.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(px(11.))
            .child(muted().child(tr("Job")));
        let Some(status) = &self.processing_status else {
            return section.child(tr("No job sent since the app started"));
        };
        section
            .child(div().child(tr_text(job_state(&status.state))))
            .when_some(self.running_job_progress(), |section, progress| {
                section
                    .child(
                        div()
                            .h(px(8.))
                            .w_full()
                            .rounded(px(4.))
                            .bg(rgb(palette().raised))
                            .overflow_hidden()
                            .child(
                                div()
                                    .debug_selector(|| "run-progress-bar".into())
                                    .h_full()
                                    .rounded(px(4.))
                                    .bg(rgb(PROCESSED))
                                    .w(relative(progress.fraction as f32)),
                            ),
                    )
                    .child(muted().child(tr(processing_progress_label(progress.fraction))))
            })
            .children(processing_remaining_label(status).map(|label| muted().child(tr(label))))
    }

    /// The Run panel.
    pub(super) fn run_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("run-panel")
            .debug_selector(|| "run-panel".into())
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(palette().text))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("run-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.run_scroll)
                            .children(self.machine_settings(cx))
                            .child(self.run_progress()),
                    )
                    .child(Scrollbar::vertical(&self.run_scroll).mode(ScrollbarMode::Always)),
            )
            .child(self.run_buttons(cx))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_job_state_the_app_does_not_know_is_not_called_running() {
        assert_eq!(super::job_state("working"), "Processing");
        assert_eq!(super::job_state("P_SOMETHING"), "State unknown");
    }
}

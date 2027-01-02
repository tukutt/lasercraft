//! The Objects panel's tree: layers with their objects under them. All edits
//! pass through the live session guards.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
use super::*;
use crate::editor_chrome::small_icon;
use lasercraft::composition::{member, parent};
use lasercraft::layer_ordering::ordered_children;
use lasercraft_ui_model::tree::{self, Hidden, Key, Kind, Section, Tree};

#[derive(Default)]
pub(super) struct ObjectTreeUi {
    binding: Option<(String, u64)>,
    /// Of the rows drawn so far.
    focus: HashMap<Key, FocusHandle>,
    /// The selection last looked at, and the objects in view because of it:
    /// what the tree itself selects is where the person just clicked.
    seen: Vec<SelectionTarget>,
    revealed: Vec<u64>,
    scroll: UniformListScrollHandle,
    pub(super) input: Option<Entity<InputState>>,
    rename: Option<(Key, TreeIntent)>,
    subscription: Option<Subscription>,
    pub(super) menu: Option<TreeMenu>,
}
#[derive(Clone)]
struct TreeIntent {
    origin: Observed,
    sheet: u64,
    targets: Vec<SelectionTarget>,
}
pub(super) struct TreeMenu {
    intent: TreeIntent,
    row: Key,
    position: Point<Pixels>,
    destinations: bool,
    focus: FocusHandle,
    index: usize,
    scroll: ScrollHandle,
}
#[derive(Clone)]
enum TreeAction {
    Rename,
    Up,
    Down,
    Into,
    Out,
    Delete,
    State(Option<bool>, Option<bool>),
    Destination(Option<u64>),
}
impl Studio {
    pub(super) fn refresh_object_tree(&mut self) {
        let binding = (
            self.metadata.document_id.clone(),
            self.metadata.active_sheet_id,
        );
        if self.object_tree.binding.as_ref() != Some(&binding) {
            self.object_tree = ObjectTreeUi {
                binding: Some(binding),
                ..Default::default()
            };
            self.objects = Default::default();
        }
        self.reveal_selection();
    }
    /// Brings a selection made elsewhere, on the canvas say, into view: one
    /// object opens what it is folded away in; of several, the first shows.
    fn reveal_selection(&mut self) {
        let targets = &self.selection.observed.targets;
        if self.object_tree.seen == *targets {
            return;
        }
        self.object_tree.seen = targets.clone();
        let leaves = selected_leaves(&self.document, targets);
        if leaves == self.object_tree.revealed {
            return;
        }
        self.object_tree.revealed = leaves;
        if let [target] = targets[..] {
            self.objects.reveal(&self.document, target);
        }
        let first = (self.object_rows().iter())
            .position(|row| (row.key.target()).is_some_and(|target| targets.contains(&target)));
        if let Some(index) = first {
            (self.object_tree.scroll).scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }
    /// Shows the selection again, as when the panel opens.
    pub(super) fn reveal_selection_again(&mut self) {
        self.object_tree.seen.clear();
        self.object_tree.revealed.clear();
    }
    /// A selection made in the tree, which stays as it is scrolled and folded.
    pub(super) fn select_from_tree(&mut self, targets: Vec<SelectionTarget>) {
        self.object_tree.revealed = selected_leaves(&self.document, &targets);
        self.select_objects(targets);
    }
    pub(super) fn restore_object_tree_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.object_tree.input {
            let focus = input.read(cx).focus_handle(cx);
            if !focus.is_focused(window) {
                focus.focus(window, cx);
            }
        } else if let Some(menu) = &self.object_tree.menu
            && !menu.focus.is_focused(window)
        {
            menu.focus.focus(window, cx);
        }
    }
    fn tree_intent(&self, target: SelectionTarget) -> TreeIntent {
        TreeIntent {
            origin: self.selection.observed.clone(),
            sheet: self.metadata.active_sheet_id,
            targets: if self.selection.observed.targets.contains(&target) {
                self.selection.observed.targets.clone()
            } else {
                vec![target]
            },
        }
    }
    fn tree_current(&self, intent: &TreeIntent) -> bool {
        intent.origin == self.selection.observed
            && intent.sheet == self.metadata.active_sheet_id
            && intent.origin.document_id == self.metadata.document_id
            && intent.origin.revision == self.metadata.revision
    }
    fn tree_edit(
        &mut self,
        intent: &TreeIntent,
        action: &str,
        mut arguments: serde_json::Value,
    ) -> bool {
        if !self.tree_current(intent) {
            self.message = Notice::warning("Objects changed; choose the action again");
            return false;
        }
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return false;
        }
        arguments["expected_selection_epoch"] = json!(intent.origin.epoch);
        self.dispatch_selection(action, arguments, Transition::Composed);
        self.queued_selection.is_some() || self.message.is_empty()
    }
    fn tree_focus_handle(&mut self, key: Key, cx: &mut Context<Self>) -> FocusHandle {
        (self.object_tree.focus.entry(key))
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }
    fn tree_focus(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_focus_handle(key, cx).focus(window, cx);
    }
    pub(super) fn tree_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = (self.object_tree.menu.take().map(|menu| menu.row))
            .or_else(|| self.object_tree.rename.take().map(|(row, _)| row));
        self.object_tree.input = None;
        self.object_tree.rename = None;
        self.object_tree.subscription = None;
        if let Some(row) = row {
            self.tree_focus(row, window, cx);
        }
        cx.notify();
    }
    fn tree_rename(
        &mut self,
        row: Key,
        mut intent: TreeIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if intent.targets.len() != 1 || !self.tree_current(&intent) {
            self.message = Notice::info("Select one current object to rename");
            return;
        }
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if intent.targets != self.selection.observed.targets {
            self.select_from_tree(intent.targets.clone());
            if self.selection.observed.targets != intent.targets {
                self.message = Notice::info("Waiting for selection; try Rename again");
                return;
            }
            intent.origin = self.selection.observed.clone();
        }
        let value = objects_ui::title(&self.document, intent.targets[0]);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Object name")));
        input.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.select_all(window, cx);
        });
        self.message.clear();
        self.object_tree.rename = Some((row, intent));
        self.object_tree.subscription =
            Some(
                cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    cx.notify();
                    if matches!(event, InputEvent::Change) {
                        this.message.clear();
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.tree_apply_name(window, cx);
                    }
                }),
            );
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.object_tree.input = Some(input);
        cx.defer_in(window, |this, window, cx| {
            if let Some(input) = &this.object_tree.input {
                input.update(cx, |state, cx| state.select_all(window, cx));
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }
    fn tree_apply_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((row, intent)), Some(input)) = (
            self.object_tree.rename.clone(),
            self.object_tree.input.clone(),
        ) else {
            return;
        };
        let value = input.read(cx).value().to_string();
        if let Err(error) = lasercraft::model::normalize_project_name(&value) {
            self.message = Notice::error(error.to_string().replace("Project name", "Object name"));
            cx.defer_in(window, move |_, window, cx| {
                input.update(cx, |state, cx| state.focus(window, cx));
            });
            cx.notify();
            return;
        }

        self.object_tree.rename = None;
        self.object_tree.input = None;
        if self.tree_edit(
            &intent,
            "rename_object",
            json!({"target":intent.targets[0],"name":value}),
        ) {
            self.object_tree.subscription = None;
            self.tree_focus(row, window, cx);
        } else {
            input.read(cx).focus_handle(cx).focus(window, cx);
            self.object_tree.rename = Some((row, intent));
            self.object_tree.input = Some(input);
        }
        cx.notify();
    }
    fn tree_open_menu(
        &mut self,
        row: Key,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = row.target() else {
            return;
        };
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.selection.observed.targets.contains(&target) {
            self.select_from_tree(vec![target]);
            if self.selection.observed.targets != [target] {
                self.message = Notice::info("Waiting for selection; open the menu again");
                return;
            }
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.object_tree.menu = Some(TreeMenu {
            intent: self.tree_intent(target),
            row,
            position,
            destinations: false,
            focus,
            index: 0,
            scroll: ScrollHandle::default(),
        });
        cx.notify();
    }
    fn tree_menu_actions(&self, menu: &TreeMenu) -> Vec<(String, TreeAction, bool)> {
        if menu.destinations {
            let mut actions = vec![("Sheet root".into(), TreeAction::Destination(None), true)];
            for row in objects_ui::rows(&self.document) {
                if let SelectionTarget::Group { id } = row.target {
                    let mut ancestor = Some(id);
                    let mut excluded = false;
                    while let Some(group) = ancestor {
                        if menu
                            .intent
                            .targets
                            .contains(&SelectionTarget::Group { id: group })
                        {
                            excluded = true;
                            break;
                        }
                        ancestor = parent(
                            &self.document,
                            lasercraft::model::GroupMember::Group { id: group },
                        );
                    }
                    if !excluded {
                        actions.push((
                            format!("{}{}", "  ".repeat(row.depth), row.title),
                            TreeAction::Destination(Some(id)),
                            true,
                        ));
                    }
                }
            }
            return actions;
        }
        let single = menu.intent.targets.len() == 1;
        let first = menu.intent.targets.first().copied();
        let siblings = tree::siblings_here(&self.document, &self.object_rows(), menu.row);
        let index = first.and_then(|target| siblings.iter().position(|t| *t == target));
        let leaves =
            lasercraft::controller::resolve_target_leaf_ids(&self.document, &menu.intent.targets)
                .unwrap_or_default();
        let hidden = leaves.iter().all(|id| self.document.is_hidden(*id));
        let locked = leaves.iter().all(|id| self.document.is_locked(*id));
        vec![
            ("Rename".into(), TreeAction::Rename, single),
            (
                "Move up".into(),
                TreeAction::Up,
                single && index.is_some_and(|i| i > 0),
            ),
            (
                "Move down".into(),
                TreeAction::Down,
                single && index.is_some_and(|i| i + 1 < siblings.len()),
            ),
            ("Move into group…".into(), TreeAction::Into, true),
            (
                "Move out of group".into(),
                TreeAction::Out,
                single && first.is_some_and(|t| parent(&self.document, member(t)).is_some()),
            ),
            ("Delete".into(), TreeAction::Delete, true),
            (
                if hidden { "Show" } else { "Hide" }.into(),
                TreeAction::State(Some(!hidden), None),
                true,
            ),
            (
                if locked { "Unlock" } else { "Lock" }.into(),
                TreeAction::State(None, Some(!locked)),
                true,
            ),
        ]
    }
    fn tree_menu_action(
        &mut self,
        action: TreeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut menu) = self.object_tree.menu.take() else {
            return;
        };
        if !self.tree_current(&menu.intent) {
            self.message = Notice::warning("Objects changed; choose the action again");
            cx.notify();
            return;
        }
        if matches!(action, TreeAction::Into) {
            menu.destinations = true;
            menu.index = 0;
            self.object_tree.menu = Some(menu);
            cx.notify();
            return;
        }
        let Some(target) = menu.intent.targets.first().copied() else {
            return;
        };
        match action {
            TreeAction::Rename => self.tree_rename(menu.row, menu.intent, window, cx),
            TreeAction::Delete => {
                self.tree_edit(
                    &menu.intent,
                    "delete_targets",
                    json!({"targets":menu.intent.targets}),
                );
            }
            TreeAction::State(hidden, locked) => {
                self.tree_edit(
                    &menu.intent,
                    "set_object_state",
                    json!({"targets":menu.intent.targets,"hidden":hidden,"locked":locked}),
                );
            }
            TreeAction::Destination(destination) => {
                self.tree_edit(&menu.intent, "move_objects", json!({"targets":menu.intent.targets,"parent_group_id":destination,"before":null}));
                // Its new place may be folded away.
                self.reveal_selection_again();
            }
            TreeAction::Up | TreeAction::Down | TreeAction::Out => {
                let current_parent = parent(&self.document, member(target));
                let (destination, before) = if matches!(action, TreeAction::Out) {
                    let Some(id) = current_parent else {
                        return;
                    };
                    let group = SelectionTarget::Group { id };
                    let destination = parent(&self.document, member(group));
                    let siblings =
                        ordered_children(&self.document, destination).unwrap_or_default();
                    let next = siblings
                        .iter()
                        .position(|t| *t == group)
                        .and_then(|i| siblings.get(i + 1))
                        .copied();
                    (destination, next)
                } else {
                    // Past the next one listed here, whatever lies between
                    // them on other layers.
                    let here = tree::siblings_here(&self.document, &self.object_rows(), menu.row);
                    let Some(index) = here.iter().position(|t| *t == target) else {
                        return;
                    };
                    let before = if matches!(action, TreeAction::Up) {
                        index.checked_sub(1).and_then(|i| here.get(i)).copied()
                    } else {
                        let siblings =
                            ordered_children(&self.document, current_parent).unwrap_or_default();
                        (here.get(index + 1))
                            .and_then(|next| siblings.iter().position(|t| t == next))
                            .and_then(|next| siblings.get(next + 1))
                            .copied()
                    };
                    (current_parent, before)
                };
                self.tree_edit(&menu.intent, "move_objects", json!({"targets":menu.intent.targets,"parent_group_id":destination,"before":before}));
            }
            TreeAction::Into => {}
        }
        if self.object_tree.input.is_none() {
            self.tree_focus(menu.row, window, cx);
        }
        cx.notify();
    }
    fn tree_key(
        &mut self,
        row: Key,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.object_tree.input.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        match (key, row.target()) {
            ("f2", Some(target)) => self.tree_rename(
                row,
                TreeIntent {
                    targets: vec![target],
                    ..self.tree_intent(target)
                },
                window,
                cx,
            ),
            ("f2", None) => {
                if let Key::Section(Section::Layer(layer)) = row {
                    self.start_layer_rename(layer, window, cx);
                }
            }
            ("delete" | "backspace", Some(target)) => {
                let intent = self.tree_intent(target);
                self.tree_edit(&intent, "delete_targets", json!({"targets":intent.targets}));
            }
            ("up" | "down" | "home" | "end" | "left" | "right", _) => {
                self.tree_walk(row, key, event.keystroke.modifiers, window, cx);
            }
            ("enter" | "space", _) => self.select_object_row(row, event.keystroke.modifiers),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    /// Arrow keys. An object reached is selected; a layer or an action only
    /// takes the keyboard, and Enter selects its objects.
    fn tree_walk(
        &mut self,
        from: Key,
        key: &str,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key == "left" && self.objects.set_folded(from, true)
            || key == "right" && self.objects.set_folded(from, false)
        {
            return;
        }
        let rows = self.object_rows();
        let Some(index) = rows.iter().position(|row| row.key == from) else {
            return;
        };
        let stops = |row: &tree::Row| !matches!(row.key, Key::Settings(..));
        let after = |from: usize| (from..rows.len()).find(|i| stops(&rows[*i]));
        let next = match key {
            "up" => (0..index).rev().find(|i| stops(&rows[*i])),
            "down" => after(index + 1),
            "right" if from.folds() => after(index + 1),
            "home" => Some(0),
            "end" => (0..rows.len()).rev().find(|i| stops(&rows[*i])),
            "left" => (0..index)
                .rev()
                .find(|i| rows[*i].depth < rows[index].depth),
            _ => None,
        };
        if let Some(next) = next.filter(|next| *next != index) {
            let row = rows[next].key;
            if row.target().is_some() {
                self.select_object_row(row, modifiers);
            }
            (self.object_tree.scroll).scroll_to_item(next, ScrollStrategy::Nearest);
            self.tree_focus(row, window, cx);
        }
    }
    /// The tree's rows as shown.
    pub(super) fn object_rows(&self) -> Vec<tree::Row> {
        self.objects.rows(&self.document)
    }
    /// The Objects tree. Only the rows in view are built, so a design with
    /// tens of thousands of objects scrolls as quickly as a small one.
    pub(super) fn object_tree_rows(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let highlighted = self.selection.highlighted(&self.document);
        let tree = Tree::new(
            &self.objects,
            &self.document,
            &self.selection.observed.targets,
        )
        .choose(self.chosen_layer());
        let deepest = (tree.rows.iter().enumerate())
            .max_by_key(|(_, row)| row.depth)
            .map(|(index, _)| index);
        uniform_list(
            "objects-tree",
            tree.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| this.object_tree_row(&tree, index, &highlighted, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .debug_selector(|| "objects-tree".into())
        .flex_1()
        .min_h(px(0.))
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(deepest)
        .track_scroll(&self.object_tree.scroll)
    }

    fn object_tree_row(
        &mut self,
        tree: &Tree,
        index: usize,
        highlighted: &HashSet<u64>,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let view = tree.view(&self.document, index, highlighted)?;
        let row = &tree.rows[index];
        let key = row.key;
        let name = row_name(tree, index);
        let indent = px(4. + row.depth as f32 * 12.);
        let line = div()
            .id(SharedString::from(format!("object-row-{key:?}")))
            .h(px(27.))
            .w_full()
            .min_w(px(160. + row.depth as f32 * 12.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .pr(px(3.))
            .pl(indent);
        if let Kind::Settings { then, text, output } = view.kind {
            return Some(self.layer_settings_line(line, key, then, text, output, view.hidden));
        }
        let focus = self.tree_focus_handle(key, cx);
        let header = !matches!(view.kind, Kind::Object { .. });
        let line = self.tree_drag(line, key, &view.kind, cx);
        let back = match view.selected {
            true => palette().accent_soft,
            false if header => palette().raised,
            false => palette().panel,
        };
        let line = line
            .bg(rgb(back))
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .track_focus(&focus)
            .tab_stop(true)
            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                this.tree_key(key, e, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.tree_open_menu(key, e.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(self.tree_fold(key, row.folded, &name, cx));
        let line = match &view.kind {
            Kind::Layer(layer) => self.layer_tree_row(line, layer, row, view.hidden, cx),
            Kind::Object {
                title,
                power,
                elsewhere,
                customised,
            } => self.object_name(
                line,
                key,
                &name,
                title,
                power.clone(),
                *elsewhere,
                *customised,
                &view,
                cx,
            ),
            Kind::Images => self.action_name(
                line,
                key,
                &name,
                &[objects_ui::Work::laser(VectorOperation::Fill)],
                Some("Images"),
                row.leaves.len(),
                cx,
            ),
            Kind::Action(works) => {
                self.action_name(line, key, &name, works, None, row.leaves.len(), cx)
            }
            Kind::Settings { .. } => line,
        };
        let targets = tree.switch_targets(&self.document, index);
        let line = line.child(self.visible_switch(&name, view.hidden, header, targets.clone(), cx));
        // The eye and the Output switch stay in one column down the tree.
        let blank = || div().w(px(20.)).flex_shrink_0();
        Some(match view.kind {
            Kind::Layer(layer) => line
                .child(self.layer_output_switch(layer.layer, layer.output, cx))
                .child(if self.document.layer_has_objects(layer.layer) {
                    blank().into_any_element()
                } else {
                    self.remove_layer_button(layer.layer, cx).into_any_element()
                }),
            Kind::Object { .. } => line
                .child(self.object_output_switch(&name, view.output, targets.clone(), cx))
                .child(self.object_lock(&name, view.locked, targets, cx)),
            _ => line.child(blank()).child(blank()),
        })
    }

    /// The arrow that folds a row; an empty place for a row with nothing under.
    fn tree_fold(
        &self,
        key: Key,
        folded: bool,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("object-expand-{name}");
        let arrow = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .w(px(14.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center();
        if !key.folds() {
            return arrow;
        }
        arrow
            .cursor_pointer()
            .child(small_icon(
                if folded {
                    Icon::ChevronRight
                } else {
                    Icon::Chevron
                },
                palette().text_muted,
            ))
            .on_hover(Studio::hint(
                "Fold or unfold this list. The canvas and the job stay as they are.",
                cx,
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.object_tree.input.is_some() {
                    this.tree_close(window, cx);
                }
                this.objects.toggle(key);
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The coloured letter of an action; a click selects what has it.
    pub(super) fn work_badge(
        &self,
        name: &str,
        work: objects_ui::Work,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("object-work-{name}-{}", work.label());
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex_shrink_0()
            .cursor_pointer()
            .child(operation_badge(work.tool, work.operation))
            .on_hover(Studio::hint(
                "Select every object with this action, on all layers",
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_from_tree(tree::with_work(&this.document, work));
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// An action of a layer, or the sheet's images, with how many there are.
    #[allow(clippy::too_many_arguments)]
    fn action_name(
        &self,
        mut line: Stateful<Div>,
        key: Key,
        name: &str,
        works: &[objects_ui::Work],
        title: Option<&'static str>,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        for (index, work) in works.iter().enumerate() {
            // A layer can run the same operation twice; each has its own name.
            let again = works[..index].contains(work);
            let name = if again {
                format!("{name}-{index}")
            } else {
                name.into()
            };
            line = line.child(self.work_badge(&name, *work, cx));
        }
        let title = title.map_or_else(
            || {
                (works.iter().map(|work| tr(work.label())))
                    .collect::<Vec<_>>()
                    .join(tr(", then "))
            },
            |title| tr(title).to_owned(),
        );
        let id = format!("object-name-{name}");
        line.child(
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .flex_1()
                .min_w(px(24.))
                .h_full()
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .child(div().truncate().child(title))
                .child(row_count(count))
                .on_hover(Studio::hint("Select these objects", cx))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.select_object_row(key, event.modifiers());
                    this.tree_focus(key, window, cx);
                    cx.notify();
                })),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn object_name(
        &self,
        line: Stateful<Div>,
        key: Key,
        name: &str,
        title: &str,
        power: Option<String>,
        elsewhere: usize,
        customised: bool,
        view: &tree::RowView,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let off = view.output == lasercraft::output::OutputState::Off || view.hidden == Hidden::All;
        let id = format!("object-name-{name}");
        let line = line.child(
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .flex_1()
                .min_w(px(24.))
                .h_full()
                .flex()
                .items_center()
                .gap(px(4.))
                .cursor_pointer()
                .child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .text_size(px(10.))
                        .child(if key.folds() { "▱" } else { "◇" }),
                )
                .child(
                    div()
                        .truncate()
                        .when(off, |name| name.text_color(rgb(palette().text_muted)))
                        .child(tr_name(title)),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if this.object_tree.input.is_some() {
                        return;
                    }
                    this.select_object_row(key, event.modifiers());
                    this.tree_focus(key, window, cx);
                    if event.click_count() == 2
                        && let Some(target) = key.target()
                    {
                        this.tree_rename(
                            key,
                            TreeIntent {
                                targets: vec![target],
                                ..this.tree_intent(target)
                            },
                            window,
                            cx,
                        );
                    }
                    cx.notify();
                })),
        );
        let note = |id: String, hint: &'static str, text: String, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .flex_shrink_0()
                .text_size(px(10.))
                .text_color(rgb(palette().text_muted))
                .on_hover(Studio::hint(hint, cx))
                .child(text)
        };
        line.when(customised, |line| {
            let id = format!("object-customised-{name}");
            line.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .flex_shrink_0()
                    .child(small_icon(Icon::Settings, palette().accent))
                    .on_hover(Studio::hint(
                        "Customised: made with tool settings of its own, in the Object tab",
                        cx,
                    )),
            )
        })
        .when(elsewhere > 0, |line| {
            line.child(note(
                format!("object-elsewhere-{name}"),
                "The group's other objects are under their own layer or action",
                format!("+{elsewhere}"),
                cx,
            ))
        })
        .when_some(power, |line, power| {
            line.child(note(
                format!("object-power-{name}"),
                "Power scale; change it in the Object tab",
                tr(power),
                cx,
            ))
        })
    }

    /// The eye: shows or hides a row's objects, in one undo step.
    fn visible_switch(
        &self,
        name: &str,
        hidden: Hidden,
        several: bool,
        targets: Vec<SelectionTarget>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("object-visible-{name}");
        let hide = hidden != Hidden::All;
        row_switch(id)
            .child(small_icon(
                if hide { Icon::Eye } else { Icon::EyeOff },
                if hidden == Hidden::None {
                    palette().text_muted
                } else {
                    palette().danger
                },
            ))
            .on_hover(Studio::hint(
                if several {
                    "Show or hide these objects on the canvas. Hidden objects are not sent to the machine."
                } else {
                    "Show or hide. Hidden objects are not drawn or output."
                },
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !targets.is_empty() {
                    this.set_object_state(targets.clone(), Some(hide), None);
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    fn object_output_switch(
        &self,
        name: &str,
        output: lasercraft::output::OutputState,
        targets: Vec<SelectionTarget>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use lasercraft::output::OutputState;
        let on = output == OutputState::On;
        row_switch(format!("object-output-{name}"))
            .child(mini_switch(on, output == OutputState::Mixed))
            .on_hover(Studio::hint("Output: include in processing", cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_row_output(targets.clone(), !on);
                cx.stop_propagation();
                cx.notify();
            }))
    }

    fn object_lock(
        &self,
        name: &str,
        locked: bool,
        targets: Vec<SelectionTarget>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        row_switch(format!("object-locked-{name}"))
            .child(if locked {
                small_icon(Icon::Lock, palette().text)
            } else {
                small_icon(Icon::Unlock, palette().text_faint)
            })
            .on_hover(Studio::hint(
                "Lock or unlock. Locked objects can't be picked or changed on the canvas.",
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_object_state(targets.clone(), None, Some(!locked));
                cx.stop_propagation();
                cx.notify();
            }))
    }
    pub(super) fn object_rename_popover(&self, cx: &mut Context<Self>) -> Div {
        let Some(input) = &self.object_tree.input else {
            return div();
        };
        let focus_input = input.clone();
        let moving = MovingWindow::new("object-rename");
        let panel = div()
            .absolute()
            .left(px(60.))
            .top(px(200.))
            .w(px(280.))
            .p(px(10.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().divider))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(moving.title(10., div().mb(px(6.)).child(tr("Rename object"))))
            .child(
                div()
                    .h(px(32.))
                    .px(px(4.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(3.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, window, cx| {
                            focus_input.update(cx, |state, cx| state.focus(window, cx));
                        }),
                    )
                    .child(Input::new(input)),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(10.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Enter to apply · Escape to cancel")),
            );
        let panel = panel.when(!self.message.is_empty(), |panel| {
            panel.child(
                div()
                    .mt(px(6.))
                    .text_color(rgb(palette().danger))
                    .child(self.message.shown.clone()),
            )
        });
        div().absolute().inset_0().child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(moving.window(panel)),
        )
    }
    pub(super) fn object_tree_menu(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let Some(menu) = &self.object_tree.menu else {
            return div();
        };
        let actions = self.tree_menu_actions(menu);
        let height = (actions.len() as f32 * 29. + 10.).min(360.);
        let x = menu
            .position
            .x
            .min(window.viewport_size().width - px(244.))
            .max(px(8.));
        let y = menu
            .position
            .y
            .min(window.viewport_size().height - px(height + 8.))
            .max(px(8.));
        let mut panel = div()
            .id("object-menu")
            .debug_selector(|| "object-menu".into())
            .track_scroll(&menu.scroll)
            .absolute()
            .left(x)
            .top(y)
            .w(px(236.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .p(px(5.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().divider))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (index, (label, action, enabled)) in actions.into_iter().enumerate() {
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("object-menu-{index}")))
                    .debug_selector(move || format!("object-menu-{index}"))
                    .h(px(29.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(3.))
                    .text_color(rgb(if enabled {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .when(index == menu.index, |s| s.bg(rgb(palette().accent_soft)))
                    .justify_between()
                    .gap(px(8.))
                    .child(div().truncate().child(tr(label)))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(match action {
                                TreeAction::Rename => "F2".to_owned(),
                                TreeAction::Delete => {
                                    self.action_chord(lasercraft::keymap::Action::Delete)
                                }
                                _ => String::new(),
                            }),
                    )
                    .when(enabled, |s| {
                        s.cursor_pointer()
                            .hover(|s| s.bg(rgb(palette().window)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_menu_action(action.clone(), window, cx)
                            }))
                    }),
            );
        }
        div().absolute().inset_0().child(
            div()
                .id("object-menu-dismiss")
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&menu.focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        this.tree_close(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let Some(menu) = &this.object_tree.menu else {
                        return;
                    };
                    let actions = this.tree_menu_actions(menu);
                    match event.keystroke.key.as_str() {
                        "escape" | "tab" => this.tree_close(window, cx),
                        "up" | "down" => {
                            if let Some(menu) = &mut this.object_tree.menu {
                                let count = actions.len();
                                for _ in 0..count {
                                    menu.index = if event.keystroke.key == "up" {
                                        (menu.index + count - 1) % count
                                    } else {
                                        (menu.index + 1) % count
                                    };
                                    menu.scroll.scroll_to_item(menu.index);
                                    if actions[menu.index].2 {
                                        break;
                                    }
                                }
                            }
                        }
                        "enter" | "space" => {
                            if let Some((_, action, true)) = actions.get(menu.index) {
                                this.tree_menu_action(action.clone(), window, cx);
                            }
                        }
                        _ => {}
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(panel),
        )
    }
}

/// The objects of a selection, in a fixed order.
fn selected_leaves(document: &Document, targets: &[SelectionTarget]) -> Vec<u64> {
    let mut leaves =
        lasercraft::controller::resolve_target_leaf_ids(document, targets).unwrap_or_default();
    leaves.sort_unstable();
    leaves
}

/// What a row's controls are called. An object keeps its own name the first
/// time it is listed; a group listed again adds where.
fn row_name(tree: &Tree, index: usize) -> String {
    match tree.rows[index].key {
        Key::Section(Section::Layer(layer)) => format!("layer-{layer}"),
        Key::Section(Section::Images) => "images".into(),
        Key::Object(place, target) => {
            let again = target_is_group(target)
                && (tree.rows[..index].iter()).any(|row| row.key.target() == Some(target));
            if again {
                format!("{target:?}-{place:?}")
            } else {
                format!("{target:?}")
            }
        }
        Key::Action(tree::Place { section, action }) => {
            let label = match action {
                tree::Action::One(work) => work.label(),
                tree::Action::All => "all",
            };
            match section {
                Section::Layer(layer) => format!("layer-{layer}-{label}"),
                Section::Images => format!("images-{label}"),
            }
        }
        key => format!("{key:?}"),
    }
}

fn target_is_group(target: SelectionTarget) -> bool {
    matches!(target, SelectionTarget::Group { .. })
}

/// The place of a control at the right of a row.
pub(super) fn row_switch(id: String) -> Stateful<Div> {
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .w(px(20.))
        .h_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
}

pub(super) fn row_count(count: usize) -> Div {
    div()
        .flex_shrink_0()
        .text_size(px(10.))
        .text_color(rgb(palette().text_muted))
        .child(count.to_string())
}

/// The coloured letter that marks an operation in the Objects panel.
pub(super) fn operation_badge(tool: SheetTool, operation: VectorOperation) -> Div {
    div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(rgb(objects_ui::colour(tool, operation)))
        .text_size(px(9.))
        .text_color(rgb(palette().on_accent))
        .child(tr_in("badge", &tool.operation_label(operation)[..1]))
}

/// The small Output switch on Objects and Layers rows.
pub(super) fn mini_switch(on: bool, mixed: bool) -> Div {
    div()
        .w(px(18.))
        .h(px(10.))
        .p(px(1.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .when(on, |track| track.justify_end().bg(rgb(palette().success)))
        .when(!on, |track| track.bg(rgb(palette().track)))
        .when(mixed, |track| {
            track.justify_center().bg(rgb(palette().success_border))
        })
        .child(div().size(px(8.)).rounded_full().bg(rgb(palette().panel)))
}

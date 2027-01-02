//! The Objects panel's tree: the layers in the order the job runs them, each
//! with its objects under it. Objects are grouped by action when a layer has
//! more than one. A group whose members are on several layers is listed under
//! each of them, with the members there.
use crate::{
    layers::{self, LayerRow},
    objects::{self, Work},
};
use lasercraft_model::{
    composition::{self, SelectionTarget},
    index::DocumentIndex,
    layer_ordering::ordered_children,
    material_context::VectorOperation,
    model::{Document, GroupMember},
    output::{self, OutputScope, OutputState},
    tool::Tool,
};
use std::collections::{HashMap, HashSet};

/// A top row of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    /// Images the laser engraves; they are on no layer.
    Images,
    Layer(u8),
}

/// What is done to an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    One(Work),
    /// Every operation of its layer, which has several.
    All,
}

/// Where an object is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub section: Section,
    pub action: Action,
}

/// Names a row: the same object or group can be listed in several places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Section(Section),
    /// The settings of a layer's operation, 0 first.
    Settings(u8, usize),
    Action(Place),
    Object(Place, SelectionTarget),
}

impl Key {
    pub fn target(self) -> Option<SelectionTarget> {
        match self {
            Self::Object(_, target) => Some(target),
            _ => None,
        }
    }
    /// Whether rows can be listed under it.
    pub fn folds(self) -> bool {
        match self {
            Self::Section(_) | Self::Action(_) => true,
            Self::Settings(..) => false,
            Self::Object(_, target) => matches!(target, SelectionTarget::Group { .. }),
        }
    }
}

/// One row of the tree. Its look is worked out by [`Tree::view`], for the
/// rows on screen only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub key: Key,
    pub depth: usize,
    /// The objects it stands for, in this place.
    pub leaves: Vec<u64>,
    pub folded: bool,
}

/// What each object is done with, looked up by id.
struct Places(HashMap<u64, Place>);

impl Places {
    fn new(document: &Document) -> Self {
        let work = objects::operations(document);
        let lists: HashSet<u8> = (document.layers.iter())
            .filter(|entry| !entry.more.is_empty() && document.layer_tool(entry.layer).is_laser())
            .map(|entry| entry.layer)
            .collect();
        let shapes = document.processing_settings.iter().map(|binding| {
            let action = if binding.follow_layer && lists.contains(&binding.layer) {
                Action::All
            } else {
                Action::One(work(binding.shape_id))
            };
            (binding.shape_id, binding.layer, action)
        });
        let printed = (document.print_styles.iter()).filter_map(|style| {
            let layer = document.image_print_layer(style.shape_id)?;
            Some((style.shape_id, layer, Action::One(work(style.shape_id))))
        });
        Self(
            (shapes.chain(printed))
                .map(|(id, layer, action)| {
                    let section = Section::Layer(layer);
                    (id, Place { section, action })
                })
                .collect(),
        )
    }
    fn of(&self, id: u64) -> Place {
        self.0.get(&id).copied().unwrap_or(Place {
            section: Section::Images,
            action: Action::One(Work::laser(VectorOperation::Fill)),
        })
    }
}

/// The works an action stands for, in the order they run.
fn works(document: &Document, place: Place) -> Vec<Work> {
    match (place.action, place.section) {
        (Action::One(work), _) => vec![work],
        (Action::All, Section::Images) => Vec::new(),
        (Action::All, Section::Layer(layer)) => (document.layer(layer).into_iter())
            .flat_map(|entry| {
                std::iter::once(&entry.settings).chain(entry.more.iter().map(|more| &more.settings))
            })
            .map(|settings| Work::laser(settings.active_operation))
            .collect(),
    }
}

/// Every object on the sheet that `work` is done to.
pub fn with_work(document: &Document, work: Work) -> Vec<SelectionTarget> {
    let places = Places::new(document);
    let mut known: HashMap<Place, bool> = HashMap::new();
    (document.shapes.iter())
        .map(|shape| shape.id())
        .filter(|id| {
            let place = places.of(*id);
            *(known.entry(place)).or_insert_with(|| works(document, place).contains(&work))
        })
        .map(|id| SelectionTarget::Shape { id })
        .collect()
}

/// The rows listed for one place, while the tree is walked.
#[derive(Default)]
struct Branch {
    rows: Vec<Row>,
    leaves: Vec<u64>,
}

struct Walk<'a> {
    index: DocumentIndex<'a>,
    places: Places,
    folded: &'a HashSet<Key>,
}

impl Walk<'_> {
    fn visit(&self, target: SelectionTarget, depth: usize, out: &mut HashMap<Place, Branch>) {
        match target {
            SelectionTarget::Shape { id } => {
                if self.index.shape_position(id).is_none() {
                    return;
                }
                let place = self.places.of(id);
                let branch = out.entry(place).or_default();
                branch.leaves.push(id);
                branch.rows.push(Row {
                    key: Key::Object(place, target),
                    depth,
                    leaves: vec![id],
                    folded: false,
                });
            }
            SelectionTarget::Group { id } => {
                let Some(group) = self.index.group(id) else {
                    return;
                };
                let mut inside = HashMap::new();
                for member in &group.members {
                    self.visit(composition::target(*member), depth + 1, &mut inside);
                }
                for (place, members) in inside {
                    let key = Key::Object(place, target);
                    let folded = self.folded.contains(&key);
                    let branch = out.entry(place).or_default();
                    branch.leaves.extend_from_slice(&members.leaves);
                    branch.rows.push(Row {
                        key,
                        depth,
                        leaves: members.leaves,
                        folded,
                    });
                    if !folded {
                        branch.rows.extend(members.rows);
                    }
                }
            }
        }
    }
}

/// What the Objects panel keeps between frames: the rows folded shut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectsPanel {
    folded: HashSet<Key>,
}

impl ObjectsPanel {
    /// Folds a row shut or opens it.
    pub fn toggle(&mut self, key: Key) {
        if !self.folded.remove(&key) {
            self.set_folded(key, true);
        }
    }

    /// Returns whether that changed anything.
    pub fn set_folded(&mut self, key: Key, folded: bool) -> bool {
        if folded {
            key.folds() && self.folded.insert(key)
        } else {
            self.folded.remove(&key)
        }
    }

    /// Opens whatever hides `target`.
    pub fn reveal(&mut self, document: &Document, target: SelectionTarget) {
        if self.folded.is_empty() {
            return;
        }
        let places = Places::new(document);
        let groups = objects::group_path(document, &[target]);
        for id in composition::resolve_targets(document, &[target]).unwrap_or_default() {
            let place = places.of(id);
            self.folded.remove(&Key::Section(place.section));
            self.folded.remove(&Key::Action(place));
            for id in &groups {
                let group = SelectionTarget::Group { id: *id };
                if group != target {
                    self.folded.remove(&Key::Object(place, group));
                }
            }
        }
    }

    /// The rows as listed, folded ones left out.
    pub fn rows(&self, document: &Document) -> Vec<Row> {
        let walk = Walk {
            index: DocumentIndex::new(document),
            places: Places::new(document),
            folded: &self.folded,
        };
        let mut branches = HashMap::new();
        for target in ordered_children(document, None).unwrap_or_default() {
            walk.visit(target, 1, &mut branches);
        }
        let mut sections: HashMap<Section, Vec<(Place, Branch)>> = HashMap::new();
        for (place, branch) in branches {
            (sections.entry(place.section).or_default()).push((place, branch));
        }
        // The laser engraves its images before the first layer.
        let list = document.cut_list();
        let order = (sections
            .contains_key(&Section::Images)
            .then_some((Section::Images, None)))
        .into_iter()
        .chain((list.iter()).map(|row| (Section::Layer(row.layer), Some(row))));
        let mut rows = Vec::new();
        for (section, layer) in order {
            let mut actions = sections.remove(&section).unwrap_or_default();
            // What the layer itself does first, then the others as listed.
            let own = layer.map(|row| {
                if row.more.is_empty() || !row.tool.is_laser() {
                    let operation = row.tool.operation(row.settings.active_operation);
                    let tool = if operation.is_output() {
                        row.tool
                    } else {
                        Tool::Laser
                    };
                    Action::One(Work { tool, operation })
                } else {
                    Action::All
                }
            });
            actions.sort_by_key(|(place, _)| {
                let rank = match place.action {
                    Action::One(work) => Work::all().position(|w| w == work),
                    Action::All => Some(0),
                };
                (Some(place.action) != own, rank.unwrap_or(usize::MAX))
            });
            let key = Key::Section(section);
            let folded = self.folded.contains(&key);
            let leaves: Vec<u64> = (actions.iter())
                .flat_map(|(_, branch)| branch.leaves.iter().copied())
                .collect();
            rows.push(Row {
                key,
                depth: 0,
                leaves: leaves.clone(),
                folded,
            });
            // What a layer is made with stays in sight when it is folded.
            if let (Section::Layer(layer), Some(row)) = (section, layer) {
                let count = if row.tool.is_laser() {
                    row.more.len()
                } else {
                    0
                };
                rows.extend((0..=count).map(|operation| Row {
                    key: Key::Settings(layer, operation),
                    depth: 1,
                    // The first line also says how many are hidden.
                    leaves: if operation == 0 {
                        leaves.clone()
                    } else {
                        Vec::new()
                    },
                    folded: false,
                }));
            }
            if folded {
                continue;
            }
            let several = actions.len() > 1;
            for (place, mut branch) in actions {
                if several {
                    let key = Key::Action(place);
                    let folded = self.folded.contains(&key);
                    rows.push(Row {
                        key,
                        depth: 1,
                        leaves: branch.leaves,
                        folded,
                    });
                    if folded {
                        continue;
                    }
                    for row in &mut branch.rows {
                        row.depth += 1;
                    }
                }
                rows.append(&mut branch.rows);
            }
        }
        rows
    }
}

/// What a click on `clicked` selects: that object, or with `toggle` and
/// `range` a change to `current`. `rows` is the tree as shown, so a range
/// never takes in what is folded away.
pub fn row_selection(
    document: &Document,
    rows: &[Row],
    current: &[SelectionTarget],
    anchor: Option<Key>,
    clicked: Key,
    toggle: bool,
    range: bool,
) -> Vec<SelectionTarget> {
    let normalize = |targets: Vec<SelectionTarget>| {
        composition::normalize_targets(document, &targets).unwrap_or_default()
    };
    let position = |key: Key| rows.iter().position(|row| row.key == key);
    let Some(target) = clicked.target() else {
        // A layer or an action stands for its objects.
        let leaves = position(clicked).map_or(&[][..], |at| &rows[at].leaves);
        return toggled(document, current, leaves, toggle || range);
    };
    if range && let Some(end) = position(clicked) {
        let start = anchor.and_then(position).unwrap_or(end);
        let mut targets = if toggle { current.to_vec() } else { Vec::new() };
        targets.extend(
            (rows[start.min(end)..=start.max(end)].iter()).filter_map(|row| row.key.target()),
        );
        return normalize(targets);
    }
    if toggle {
        let selected = composition::resolve_targets(document, current).unwrap_or_default();
        let clicked = composition::resolve_targets(document, &[target]).unwrap_or_default();
        if !clicked.is_empty() && clicked.iter().all(|id| selected.contains(id)) {
            // Deselecting a child of a selected group must actually remove it.
            return toggled(document, current, &clicked, true);
        }
        let mut targets = current.to_vec();
        targets.push(target);
        return normalize(targets);
    }
    vec![target]
}

/// `ids` alone, or added to `current`; all there already, they are taken out.
fn toggled(
    document: &Document,
    current: &[SelectionTarget],
    ids: &[u64],
    toggle: bool,
) -> Vec<SelectionTarget> {
    let shape = |id| SelectionTarget::Shape { id };
    if !toggle {
        return ids.iter().copied().map(shape).collect();
    }
    let selected = composition::resolve_targets(document, current).unwrap_or_default();
    let (held, wanted): (HashSet<u64>, HashSet<u64>) = (
        selected.iter().copied().collect(),
        ids.iter().copied().collect(),
    );
    if wanted.is_subset(&held) {
        return (selected.into_iter())
            .filter(|id| !wanted.contains(id))
            .map(shape)
            .collect();
    }
    let mut targets = current.to_vec();
    targets.extend(
        ids.iter()
            .copied()
            .filter(|id| !held.contains(id))
            .map(shape),
    );
    targets
}

/// How many of a row's objects are hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hidden {
    None,
    Some(usize),
    All,
}

/// What kind of row it is, with what only that kind shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Images,
    Layer(LayerRow),
    /// The settings of a layer's operation.
    Settings {
        /// None for a layer's first operation.
        then: Option<Work>,
        text: String,
        output: bool,
    },
    Action(Vec<Work>),
    Object {
        title: String,
        /// The power scale when it is not 100%, like "80%"; "Mixed" for a
        /// group whose objects differ.
        power: Option<String>,
        /// A group's members listed elsewhere, not counted in the row.
        elsewhere: usize,
        /// It, or a member listed here, has tool settings of its own.
        customised: bool,
    },
}

/// A row as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct RowView {
    pub kind: Kind,
    pub output: OutputState,
    pub selected: bool,
    pub hidden: Hidden,
    pub locked: bool,
}

/// The tree with what its rows share when they are drawn.
pub struct Tree {
    pub rows: Vec<Row>,
    layers: Vec<LayerRow>,
}

impl Tree {
    pub fn new(panel: &ObjectsPanel, document: &Document, selection: &[SelectionTarget]) -> Self {
        Self {
            rows: panel.rows(document),
            layers: layers::view(document, selection).rows,
        }
    }

    /// Show `layer`, which has no objects to select, as the selected one.
    pub fn choose(mut self, layer: Option<u8>) -> Self {
        for row in &mut self.layers {
            row.selected |= Some(row.layer) == layer;
        }
        self
    }

    /// Row `index` as drawn; `highlighted` are the objects shown as selected.
    pub fn view(
        &self,
        document: &Document,
        index: usize,
        highlighted: &HashSet<u64>,
    ) -> Option<RowView> {
        let Row { key, leaves, .. } = self.rows.get(index)?;
        let all = |ids: &[u64]| !ids.is_empty() && ids.iter().all(|id| highlighted.contains(id));
        let layer = |layer: u8| self.layers.iter().find(|row| row.layer == layer);
        let mut selected = all(leaves);
        let kind = match *key {
            Key::Section(Section::Images) => Kind::Images,
            Key::Section(Section::Layer(number)) => {
                let row = layer(number)?;
                selected = row.selected;
                Kind::Layer(row.clone())
            }
            Key::Settings(number, operation) => {
                let row = layer(number)?;
                match row.operations.get(operation) {
                    Some(listed) => Kind::Settings {
                        then: (operation > 0).then(|| Work::laser(listed.operation)),
                        text: listed.summary.clone(),
                        output: listed.output,
                    },
                    None => Kind::Settings {
                        then: None,
                        text: row.summary.clone(),
                        output: true,
                    },
                }
            }
            Key::Action(place) => Kind::Action(works(document, place)),
            Key::Object(_, target) => {
                let mut elsewhere = 0;
                if let SelectionTarget::Group { .. } = target {
                    let ids = composition::resolve_targets(document, &[target]).unwrap_or_default();
                    elsewhere = ids.len().saturating_sub(leaves.len());
                    selected = all(&ids);
                }
                Kind::Object {
                    title: objects::title(document, target),
                    power: power_label(document, leaves),
                    elsewhere,
                    customised: (leaves.iter())
                        .filter_map(|id| document.vector_assignment(*id).ok())
                        .any(|a| {
                            !document.layer_tool(a.layer).prints() && document.is_customised(a)
                        }),
                }
            }
        };
        let hidden = leaves.iter().filter(|id| document.is_hidden(**id)).count();
        Some(RowView {
            kind,
            output: output::leaves_state(document, OutputScope::PRIMARY, leaves)
                .unwrap_or(OutputState::Off),
            selected,
            hidden: match hidden {
                0 => Hidden::None,
                n if n == leaves.len() => Hidden::All,
                n => Hidden::Some(n),
            },
            locked: !leaves.is_empty() && leaves.iter().all(|id| document.is_locked(*id)),
        })
    }

    /// What a switch on row `index` changes: the whole group when all of it is
    /// listed there, and otherwise only the members that are.
    pub fn switch_targets(&self, document: &Document, index: usize) -> Vec<SelectionTarget> {
        let Some(row) = self.rows.get(index) else {
            return Vec::new();
        };
        if let Some(target) = row.key.target()
            && composition::resolve_targets(document, &[target])
                .is_ok_and(|ids| ids.len() == row.leaves.len())
        {
            return vec![target];
        }
        (row.leaves.iter())
            .map(|id| SelectionTarget::Shape { id: *id })
            .collect()
    }
}

/// The objects beside `key` in its group or at the top, as listed there, in
/// the order of the document.
pub fn siblings_here(document: &Document, rows: &[Row], key: Key) -> Vec<SelectionTarget> {
    let Key::Object(place, target) = key else {
        return Vec::new();
    };
    let parent = |target| composition::parent(document, composition::member(target));
    let listed: HashSet<GroupMember> = (rows.iter())
        .filter_map(|row| match row.key {
            Key::Object(at, target) if at == place => Some(composition::member(target)),
            _ => None,
        })
        .collect();
    let mut siblings = ordered_children(document, parent(target)).unwrap_or_default();
    siblings.retain(|target| listed.contains(&composition::member(*target)));
    siblings
}

/// The power scale shared by `leaves`, or that they differ; None at 100% and
/// where another tool than the laser is used.
fn power_label(document: &Document, leaves: &[u64]) -> Option<String> {
    let first = document.power_scale(*leaves.first()?);
    if document.require_laser_objects(leaves).is_err() {
        return None;
    }
    if leaves.iter().any(|id| document.power_scale(*id) != first) {
        return Some("Mixed".into());
    }
    (first != 100.).then(|| format!("{first}%"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use SelectionTarget::{Group, Shape as Object};
    use lasercraft_model::{
        layer_operations::LayerOperation,
        model::{Shape, ShapeGroup},
    };

    /// Rectangles on `layers`, in order, each with an operation.
    fn document(layers: &[(u8, VectorOperation)]) -> (Document, Vec<u64>) {
        let mut doc = Document::default();
        let mut ids = Vec::new();
        for (i, _) in layers.iter().enumerate() {
            let id = doc.next_id().unwrap();
            ids.push(id);
            doc.shapes.push(Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: 10. + 20. * i as f64,
                y: 10.,
                width: 10.,
                height: 10.,
            });
        }
        let mut doc = doc.with_vector_bindings();
        for (binding, (layer, operation)) in doc.processing_settings.iter_mut().zip(layers) {
            binding.layer = *layer;
            binding.active_operation = *operation;
        }
        doc.list_layers();
        (doc, ids)
    }

    /// The tree as indented text.
    fn outline(doc: &Document, panel: &ObjectsPanel) -> Vec<String> {
        let tree = Tree::new(panel, doc, &[]);
        (tree.rows.iter().enumerate())
            .filter(|(_, row)| !matches!(row.key, Key::Settings(..)))
            .map(|(index, row)| {
                let text = match tree.view(doc, index, &HashSet::new()).unwrap().kind {
                    Kind::Images => "Images".into(),
                    Kind::Layer(layer) => format!("{} ({})", layer.title, row.leaves.len()),
                    Kind::Settings { .. } => unreachable!(),
                    Kind::Action(works) => (works.iter())
                        .map(|work| work.label())
                        .collect::<Vec<_>>()
                        .join(", "),
                    Kind::Object { title, .. } => title,
                };
                format!("{}{text}", "  ".repeat(row.depth))
            })
            .collect()
    }

    #[test]
    fn objects_are_under_their_layer_and_by_action_when_it_has_several() {
        use VectorOperation::*;
        let (mut doc, ids) = document(&[(1, Score), (2, Cut), (1, Score), (1, Cut)]);
        let (a, b, c, d) = (ids[0], ids[1], ids[2], ids[3]);
        let mut panel = ObjectsPanel::default();
        assert_eq!(
            outline(&doc, &panel),
            [
                "Layer 1 (3)".to_string(),
                "  Score".into(),
                format!("    Rectangle #{a}"),
                format!("    Rectangle #{c}"),
                "  Cut".into(),
                format!("    Rectangle #{d}"),
                "Layer 2 (1)".into(),
                format!("  Rectangle #{b}"),
            ]
        );
        // Folding keeps the row and its count; a hidden row opens by itself.
        panel.toggle(Key::Section(Section::Layer(1)));
        assert_eq!(
            outline(&doc, &panel),
            [
                "Layer 1 (3)".to_string(),
                "Layer 2 (1)".into(),
                format!("  Rectangle #{b}"),
            ]
        );
        panel.reveal(&doc, Object { id: d });
        assert_eq!(outline(&doc, &panel).len(), 8);
        // A blade's Cut is not the laser's.
        doc.layers.iter_mut().find(|l| l.layer == 2).unwrap().tool = Tool::FineBlade;
        let cut = Work::laser(Cut);
        assert_eq!(with_work(&doc, cut), [Object { id: d }]);
        let blade = Work {
            tool: Tool::FineBlade,
            operation: Score,
        };
        assert_eq!((blade.label(), cut.label()), ("Cut", "Cut"));
        assert_eq!(with_work(&doc, blade), [Object { id: b }]);
    }

    #[test]
    fn objects_running_a_whole_list_are_one_action_found_under_each_of_its_works() {
        use VectorOperation::*;
        let (mut doc, ids) = document(&[(1, Fill), (1, Fill), (1, Score)]);
        let mut cut = doc.layers[0].settings.clone();
        cut.active_operation = Cut;
        doc.layers[0].more.push(LayerOperation {
            air: Default::default(),
            output: true,
            settings: cut,
        });
        let lines = outline(&doc, &ObjectsPanel::default());
        assert_eq!(lines[1], "  Engrave, Cut");
        assert_eq!(lines[4], "  Score");
        assert_eq!(
            with_work(&doc, Work::laser(Cut)),
            [Object { id: ids[0] }, Object { id: ids[1] }]
        );
    }

    #[test]
    fn a_group_on_two_layers_is_under_both_with_its_members_there() {
        use VectorOperation::*;
        let (mut doc, ids) = document(&[(1, Score), (2, Cut), (1, Score), (2, Cut)]);
        let group = doc.next_id().unwrap();
        doc.groups.push(ShapeGroup {
            id: group,
            members: ids[..3]
                .iter()
                .map(|id| GroupMember::Shape { id: *id })
                .collect(),
        });
        let mut panel = ObjectsPanel::default();
        assert_eq!(
            outline(&doc, &panel),
            [
                "Layer 1 (2)".to_string(),
                format!("  Group #{group}"),
                format!("    Rectangle #{}", ids[0]),
                format!("    Rectangle #{}", ids[2]),
                "Layer 2 (2)".into(),
                format!("  Group #{group}"),
                format!("    Rectangle #{}", ids[1]),
                format!("  Rectangle #{}", ids[3]),
            ]
        );
        let tree = Tree::new(&panel, &doc, &[]);
        let keys: HashSet<Key> = tree.rows.iter().map(|row| row.key).collect();
        assert_eq!(keys.len(), tree.rows.len(), "every row has its own name");
        let (at, row) = (tree.rows.iter().enumerate())
            .rfind(|(_, row)| row.key.target() == Some(Group { id: group }))
            .unwrap();
        // Its switches change the member there; the row is the whole group's
        // for the selection.
        assert_eq!(tree.switch_targets(&doc, at), [Object { id: ids[1] }]);
        let part = tree.view(&doc, at, &HashSet::from([ids[1]])).unwrap();
        assert!(!part.selected);
        assert!(matches!(part.kind, Kind::Object { elsewhere: 2, .. }));
        let whole = ids[..3].iter().copied().collect();
        assert!(tree.view(&doc, at, &whole).unwrap().selected);
        // Each listing folds on its own.
        panel.toggle(row.key);
        assert_eq!(outline(&doc, &panel).len(), 7);
        // Moving down skips what is on the other layer.
        let rows = panel.rows(&doc);
        assert_eq!(
            siblings_here(&doc, &rows, row.key),
            [Group { id: group }, Object { id: ids[3] }]
        );
    }

    #[test]
    fn clicks_take_ranges_layers_and_toggles_of_what_is_shown() {
        use VectorOperation::*;
        let (doc, ids) = document(&[(1, Score), (1, Cut), (1, Score), (2, Score)]);
        let mut panel = ObjectsPanel::default();
        let rows = panel.rows(&doc);
        let key = |rows: &[Row], id| {
            (rows.iter().find(|r| r.key.target() == Some(Object { id })))
                .unwrap()
                .key
        };
        let object = |i: usize| Object { id: ids[i] };
        let pick = |rows: &[Row], current: &[SelectionTarget], from, to, toggle, range| {
            row_selection(&doc, rows, current, from, to, toggle, range)
        };
        // Shown order is a, c, b: a range from a to c leaves the Cut out.
        let (a, c, d) = (key(&rows, ids[0]), key(&rows, ids[2]), key(&rows, ids[3]));
        assert_eq!(
            pick(&rows, &[], Some(a), c, false, true),
            [object(0), object(2)]
        );
        // A layer row takes all its objects, and Ctrl takes them out again.
        let layer = Key::Section(Section::Layer(1));
        let all = pick(&rows, &[], None, layer, false, false);
        assert_eq!(all.len(), 3);
        let more = pick(&rows, &all, None, d, true, false);
        assert_eq!(more.len(), 4);
        assert_eq!(pick(&rows, &more, None, layer, true, false), [object(3)]);
        // What is folded away stays out of a range.
        panel.toggle(Key::Section(Section::Layer(2)));
        assert!(panel.rows(&doc).iter().all(|row| row.key != d));
    }

    #[test]
    fn a_layer_says_how_many_of_its_objects_are_hidden() {
        use VectorOperation::*;
        let (mut doc, ids) = document(&[(1, Score), (1, Score)]);
        let hidden = |doc: &Document| {
            let tree = Tree::new(&ObjectsPanel::default(), doc, &[]);
            tree.view(doc, 0, &HashSet::new()).unwrap().hidden
        };
        assert_eq!(hidden(&doc), Hidden::None);
        doc.set_object_state(&ids[..1], Some(true), None);
        assert_eq!(hidden(&doc), Hidden::Some(1));
        doc.set_object_state(&ids, Some(true), None);
        assert_eq!(hidden(&doc), Hidden::All);
    }
}

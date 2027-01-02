//! The order the work is done in: one line for each operation of each layer.
//! A project is in automatic order, in the order a person gave it, or, when it
//! was saved before there was a choice, in the order jobs had then.
//!
//! [`Document::tool_runs`], the planners and the Run order window all read the
//! lines made here, so what is shown is what the job does.
use crate::air::AirAssist;
use crate::ink::InkSettings;
use crate::inside::{Recent, find_inside, inner_first, inside_pairs};
use crate::layer_operations::{MAX_OPERATIONS, operation_index, source_id};
use crate::layers::LAYER_COUNT;
use crate::material_context::{VectorAssignment, VectorOperation};
use crate::model::{Document, DocumentError, MAX_SHAPES, ProcessingDocumentOrdering, Shape};
use crate::output::OutputScope;
use crate::tool::{Tool, ToolRun, ToolStep, share_step};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// Lines a saved order can have: every operation of every layer, objects with
/// their own settings beside them.
const MAX_LINES: usize = 3 * MAX_OPERATIONS * LAYER_COUNT as usize + 1;

fn one() -> u8 {
    1
}
fn is_one(number: &u8) -> bool {
    *number == 1
}

/// One operation of one layer. Objects with their own settings count with the
/// first operation of their layer when theirs is the same, otherwise they make
/// a line of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkKey {
    /// Colour number 1-16, or 0 for the images, which are on no layer.
    pub layer: u8,
    /// The operation's place in its layer, 1 first.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub number: u8,
    pub operation: VectorOperation,
}

impl WorkKey {
    const IMAGES: Self = Self {
        layer: 0,
        number: 1,
        operation: VectorOperation::Fill,
    };
    /// A layer of another tool than the laser is one line.
    fn whole(layer: u8) -> Self {
        Self {
            layer,
            number: 1,
            operation: VectorOperation::Score,
        }
    }
    pub fn is_images(&self) -> bool {
        self.layer == 0
    }
}

/// How a project chooses the order of its work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "lines", rename_all = "snake_case")]
pub enum RunOrder {
    /// Cuts last, then the fewest stops, then what is inside before what is
    /// around it, then the order of the layer list.
    Automatic,
    /// As a person put it. Lines that don't go out now keep their place.
    Manual(Vec<WorkKey>),
}

/// The order a person gave the objects of one line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectOrder {
    pub line: WorkKey,
    /// Every object of the line, also those that don't go out now.
    pub objects: Vec<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunOrderMode {
    Automatic,
    Manual,
    /// As in versions that had no choice: the layer list, engravings first
    /// unless a layer has several operations.
    Earlier,
}

/// Why the automatic order has a line where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceReason {
    /// It cuts inside a line that comes later.
    InnerCut,
    CutsLast,
    BeforeCuts,
    SavesStop,
    LayerOrder,
}

/// An object cut after one that is around it, in an earlier line: its part
/// could have moved by then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LateCut {
    pub object: u64,
    pub around: u64,
    /// The line that cuts the one around it, 1 first.
    pub line: usize,
    /// Each line has objects inside the other, so no order of the two helps.
    pub both: bool,
}

/// The most objects a line names as cut too late.
const LATE_NAMED: usize = 5;

/// One line of the order, as the job does it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkLine {
    #[serde(flatten)]
    pub key: WorkKey,
    pub tool: Tool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub electrostatic_mat: bool,
    pub objects: usize,
    /// Those with their own settings.
    pub own_settings: usize,
    /// Its objects go in a person's order, not in the planner's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub objects_by_hand: bool,
    /// The step it is made in, 1 first.
    pub step: usize,
    /// Set in the automatic order only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<PlaceReason>,
    /// With [`PlaceReason::InnerCut`], the layer it cuts inside of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<u8>,
    /// Objects it cuts after the ones around them, a few at most.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub late: Vec<LateCut>,
    /// The air assist chosen for it; left out as in the job.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air: Option<AirAssist>,
    /// A laser cut with the air off: flames are more likely.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub air_off: bool,
    /// A cut that runs before this line, 1 first, which cuts nothing: the
    /// piece could move before that work.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cuts_before: Option<usize>,
}

impl WorkLine {
    pub fn cuts(&self) -> bool {
        cuts(self.tool, self.key.operation)
    }
    /// Whether its objects are made one after the other, so that a person can
    /// order them. A print is one picture.
    pub fn orders_objects(&self) -> bool {
        !self.tool.prints()
    }
}

/// The whole order, with the stops it needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkPlan {
    pub mode: RunOrderMode,
    pub lines: Vec<WorkLine>,
    /// One for each press of the machine's button.
    pub steps: Vec<ToolStep>,
}

fn cuts(tool: Tool, operation: VectorOperation) -> bool {
    tool.is_blade() || tool.is_laser() && operation == VectorOperation::Cut
}

/// What goes out of one line, before the lines are put in order.
struct Work {
    key: WorkKey,
    objects: Vec<u64>,
    own_settings: usize,
}

/// A line in its place, and why it is there in the automatic order.
struct Placed {
    work: Work,
    reason: Option<PlaceReason>,
    /// The layer it cuts inside of.
    inside: Option<u8>,
}

impl Placed {
    fn plain(work: Work) -> Self {
        Self {
            work,
            reason: None,
            inside: None,
        }
    }
}

/// For two lines, the first inside the second: some of the objects (inner,
/// outer) that say so.
type Insides = HashMap<(usize, usize), Vec<(u64, u64)>>;

/// The pairs (inner, outer) of lines where only one is inside the other.
fn one_way(insides: &Insides) -> Vec<(usize, usize)> {
    let mut pairs: Vec<_> = (insides.keys().copied())
        .filter(|(inner, outer)| !insides.contains_key(&(*outer, *inner)))
        .collect();
    pairs.sort_unstable();
    pairs
}

/// What a line is made with. Lines that agree can follow each other in one run.
#[derive(Clone, Copy, PartialEq)]
struct Made {
    tool: Tool,
    electrostatic_mat: bool,
    ink: Option<InkSettings>,
}

impl Made {
    fn joins(&self, other: &Self) -> bool {
        share_step(
            (self.tool, self.electrostatic_mat),
            (other.tool, other.electrostatic_mat),
        )
    }
}

/// The step being filled: the last run's kind, and whether another can join.
type Open = (Option<usize>, bool);

/// Puts lines in the automatic order: those that don't cut, then the cuts;
/// within each, as few steps as possible; then inner cuts first, as far as
/// that goes; and of the orders left, the one closest to the given one.
struct Planner {
    kinds: Vec<Made>,
    /// Whether the group cuts, its kind, and its lines.
    groups: Vec<(bool, usize, Vec<usize>)>,
    known: HashMap<(u64, Open), usize>,
    /// Lines that must go before others: (inner, outer).
    before: Vec<(usize, usize)>,
    /// Where `before` is known to ask for more steps than there are.
    stuck: HashSet<(Vec<bool>, Open, usize)>,
}

impl Planner {
    /// The order, and the pairs (inner, outer) of `inside` it keeps.
    fn order(
        lines: &[(Made, bool)],
        inside: Vec<(usize, usize)>,
    ) -> (Vec<usize>, Vec<(usize, usize)>) {
        let mut planner = Self {
            kinds: Vec::new(),
            groups: Vec::new(),
            known: HashMap::new(),
            before: Vec::new(),
            stuck: HashSet::new(),
        };
        for (index, (made, cuts)) in lines.iter().enumerate() {
            let kinds = &mut planner.kinds;
            let kind = (kinds.iter().position(|kind| kind == made)).unwrap_or_else(|| {
                kinds.push(*made);
                kinds.len() - 1
            });
            match (planner.groups.iter_mut()).find(|group| (group.0, group.1) == (*cuts, kind)) {
                Some(group) => group.2.push(index),
                None => planner.groups.push((*cuts, kind, vec![index])),
            }
        }
        let mut done = vec![false; lines.len()];
        let mut open = (None, false);
        let mut budget = planner.stops(planner.left(&done), open);
        planner.before = inside.clone();
        if !planner.fits(&done, open, budget) {
            planner.before.clear();
            for pair in inside {
                planner.before.push(pair);
                planner.stuck.clear();
                if !planner.fits(&done, open, budget) {
                    planner.before.pop();
                }
            }
            planner.stuck.clear();
        }
        let mut order = Vec::with_capacity(lines.len());
        while order.len() < lines.len() {
            let mut next: Vec<(usize, usize)> = (planner.candidates(planner.left(&done)))
                .into_iter()
                .filter_map(|group| Some((planner.first(&done, group)?, group)))
                .collect();
            next.sort_unstable();
            let placed = next.into_iter().find_map(|(line, group)| {
                let (stop, then) = planner.add(open, planner.groups[group].1);
                let left = budget.checked_sub(stop)?;
                done[line] = true;
                let fits = planner.fits(&done, then, left);
                done[line] = fits;
                fits.then_some((line, then, left))
            });
            let (line, then, left) = placed.expect("the order fits");
            order.push(line);
            (open, budget) = (then, left);
        }
        (order, planner.before)
    }

    /// The groups with lines that are not done. At most 16 layers and the
    /// images, each in at most two groups.
    fn left(&self, done: &[bool]) -> u64 {
        (self.groups.iter().enumerate())
            .filter(|(_, group)| group.2.iter().any(|line| !done[*line]))
            .fold(0, |left, (at, _)| left | 1 << at)
    }

    /// The first line of a group that is not done and waits for no other.
    fn first(&self, done: &[bool], group: usize) -> Option<usize> {
        let waits = |line: usize| (self.before.iter()).any(|(a, b)| *b == line && !done[*a]);
        (self.groups[group].2.iter().copied()).find(|line| !done[*line] && !waits(*line))
    }

    /// The groups that may come next: no cut while other work is left.
    fn candidates(&self, left: u64) -> Vec<usize> {
        let of = |cuts: bool| -> Vec<usize> {
            (0..self.groups.len())
                .filter(|group| left & (1 << group) != 0 && self.groups[*group].0 == cuts)
                .collect()
        };
        let other = of(false);
        if other.is_empty() { of(true) } else { other }
    }

    /// Whether `kind` needs a new step, and the step that is open after it.
    fn add(&self, (last, free): Open, kind: usize) -> (usize, Open) {
        match last {
            Some(last) if last == kind => (0, (Some(last), free)),
            Some(last) if free && self.kinds[last].joins(&self.kinds[kind]) => {
                (0, (Some(kind), false))
            }
            _ => (1, (Some(kind), !self.kinds[kind].tool.prints())),
        }
    }

    /// The fewest steps the groups `left` add. A group is best made in one go:
    /// taking a run away from a sequence never adds a step to it.
    fn stops(&mut self, left: u64, open: Open) -> usize {
        if left == 0 {
            return 0;
        }
        if let Some(known) = self.known.get(&(left, open)) {
            return *known;
        }
        let next = self.worth(self.candidates(left), open);
        let fewest = (next.into_iter())
            .map(|group| {
                let (stop, then) = self.add(open, self.groups[group].1);
                stop + self.stops(left & !(1 << group), then)
            })
            .min()
            .unwrap_or(0);
        self.known.insert((left, open), fewest);
        fewest
    }

    /// Of the groups that may come next, those to try for the fewest steps.
    fn worth(&self, mut next: Vec<usize>, open: Open) -> Vec<usize> {
        if let Some(same) = (next.iter()).find(|group| Some(self.groups[**group].1) == open.0) {
            return vec![*same];
        }
        // A print is always a step of its own, so which one comes first
        // makes no difference.
        let mut print = false;
        next.retain(|group| {
            let prints = self.kinds[self.groups[*group].1].tool.prints();
            !prints || !std::mem::replace(&mut print, true)
        });
        next
    }

    /// Whether the lines that are not done can follow in `budget` steps with
    /// every pair of `before` kept. A run takes all the lines it can: one made
    /// sooner never holds another back.
    fn fits(&mut self, done: &[bool], open: Open, budget: usize) -> bool {
        let left = self.left(done);
        if self.stops(left, open) > budget {
            return false;
        }
        if self.before.iter().all(|(inner, _)| done[*inner]) {
            return true;
        }
        let key = (done.to_vec(), open, budget);
        if self.stuck.contains(&key) {
            return false;
        }
        let mut next = self.candidates(left);
        next.retain(|group| self.first(done, *group).is_some());
        for group in self.worth(next, open) {
            let (stop, then) = self.add(open, self.groups[group].1);
            let mut done = done.to_vec();
            while let Some(line) = self.first(&done, group) {
                done[line] = true;
            }
            if stop <= budget && self.fits(&done, then, budget - stop) {
                return true;
            }
        }
        self.stuck.insert(key);
        false
    }
}

/// What each saved line is now, taken out of `present`: a line whose operation
/// or place changed is still the same one.
fn found(saved: &[WorkKey], present: &mut Vec<WorkKey>) -> Vec<Option<WorkKey>> {
    let mut found: Vec<Option<WorkKey>> = vec![None; saved.len()];
    let same: [fn(&WorkKey, &WorkKey) -> bool; 3] = [
        |a, b| a == b,
        |a, b| (a.layer, a.operation) == (b.layer, b.operation),
        |a, b| (a.layer, a.number) == (b.layer, b.number),
    ];
    for same in same {
        for (slot, line) in found.iter_mut().zip(saved) {
            if slot.is_none()
                && let Some(at) = present.iter().position(|key| same(key, line))
            {
                *slot = Some(present.remove(at));
            }
        }
    }
    found
}

/// The saved lines brought in line with `present`, which are in the order of
/// the layer list. They stay where they were; a new one goes behind its layer's
/// others, or at the end.
fn resolve(saved: &[WorkKey], mut present: Vec<WorkKey>) -> Vec<WorkKey> {
    let mut lines: Vec<WorkKey> = found(saved, &mut present).into_iter().flatten().collect();
    for key in present {
        let behind = lines.iter().rposition(|line| line.layer == key.layer);
        lines.insert(behind.map_or(lines.len(), |at| at + 1), key);
    }
    lines
}

impl Document {
    /// A new, empty sheet: its work is ordered automatically.
    pub fn started() -> Self {
        Self {
            run_order: Some(RunOrder::Automatic),
            ..Self::default()
        }
    }
    pub fn run_order_mode(&self) -> RunOrderMode {
        match &self.run_order {
            _ if !self.follows_run_order() => RunOrderMode::Earlier,
            Some(RunOrder::Manual(_)) => RunOrderMode::Manual,
            _ => RunOrderMode::Automatic,
        }
    }
    /// Whether the job goes line by line. An ordering of single objects, set
    /// by automation, works as it did before.
    pub fn follows_run_order(&self) -> bool {
        self.run_order.is_some()
            && self.processing_ordering == ProcessingDocumentOrdering::DocumentOrder
    }

    fn made(&self, key: &WorkKey) -> Made {
        if key.is_images() {
            return Made {
                tool: Tool::Laser,
                electrostatic_mat: false,
                ink: None,
            };
        }
        let tool = self.layer_tool(key.layer);
        Made {
            tool,
            electrostatic_mat: self.layer_on_mat(key.layer),
            ink: tool.prints().then(|| self.layer_ink(key.layer)),
        }
    }

    /// The line an object is made in; the first of its lines while the
    /// operations of its layer are not spread out.
    fn binding_key(&self, binding: &VectorAssignment) -> WorkKey {
        if self.layer_tool(binding.layer).is_laser() {
            WorkKey {
                layer: binding.layer,
                number: operation_index(binding.shape_id) as u8 + 1,
                operation: binding.active_operation,
            }
        } else {
            WorkKey::whole(binding.layer)
        }
    }
    fn object_keys(&self) -> HashMap<u64, WorkKey> {
        let images: HashMap<u64, u8> = self.image_layers().collect();
        let image = |shape: &Shape| {
            let printed = (images.get(&shape.id())).filter(|l| self.layer_tool(**l).prints());
            let key = printed.map_or(WorkKey::IMAGES, |layer| WorkKey::whole(*layer));
            matches!(shape, Shape::Bitmap { .. }).then_some((shape.id(), key))
        };
        (self.shapes.iter().filter_map(image))
            .chain((self.processing_settings.iter()).map(|a| (a.shape_id, self.binding_key(a))))
            .collect()
    }

    /// The lines in the order of the layer list: what goes out, or everything
    /// that could.
    fn work(&self, all: bool) -> Vec<Work> {
        let keys = self.object_keys();
        let bindings: HashMap<u64, &VectorAssignment> = (self.processing_settings.iter())
            .map(|binding| (binding.shape_id, binding))
            .collect();
        let goes_out = self.goes_out(OutputScope::PRIMARY);
        let mut work: Vec<Work> = Vec::new();
        let mut places: HashMap<WorkKey, usize> = HashMap::new();
        let mut add = |key: WorkKey, id: u64, own: bool| {
            let at = *places.entry(key).or_insert_with(|| {
                work.push(Work {
                    key,
                    objects: Vec::new(),
                    own_settings: 0,
                });
                work.len() - 1
            });
            work[at].objects.push(id);
            work[at].own_settings += usize::from(own);
        };
        for shape in &self.shapes {
            let Some(key) = keys.get(&shape.id()) else {
                continue;
            };
            let binding = bindings.get(&shape.id());
            let info = binding.is_some_and(|b| !b.active_operation.is_output());
            if info || !all && !goes_out(shape) {
                continue;
            }
            // A layer's further operations run on the objects that follow it.
            let listed = (binding.filter(|binding| binding.follow_layer))
                .and_then(|binding| self.layer(binding.layer))
                .filter(|entry| !entry.more.is_empty() && self.layer_tool(entry.layer).is_laser());
            let Some(entry) = listed else {
                add(
                    *key,
                    shape.id(),
                    binding.is_some_and(|binding| !binding.follow_layer),
                );
                continue;
            };
            if all || entry.first_output {
                add(*key, shape.id(), false);
            }
            for (index, operation) in entry.more.iter().enumerate() {
                if all || operation.output {
                    let key = WorkKey {
                        layer: entry.layer,
                        number: index as u8 + 2,
                        operation: operation.settings.active_operation,
                    };
                    add(key, shape.id(), false);
                }
            }
        }
        work.sort_by_key(|work| {
            let key = work.key;
            let rank = (!key.is_images()).then(|| self.layer_rank(key.layer));
            let operation = match key.operation {
                VectorOperation::Fill => 0,
                VectorOperation::Score => 1,
                _ => 2,
            };
            (rank, key.number, operation)
        });
        work
    }

    fn line_cuts(&self, line: &WorkKey) -> bool {
        cuts(self.made(line).tool, line.operation)
    }

    /// Which of these lines cut inside others. An object that both lines cut
    /// says nothing: the other line does its own inner cuts first.
    fn insides(&self, work: &[Work]) -> Insides {
        let cutting: Vec<usize> = (0..work.len())
            .filter(|at| self.line_cuts(&work[*at].key))
            .collect();
        if cutting.len() < 2 {
            return Insides::new();
        }
        let mut lines: HashMap<u64, Vec<usize>> = HashMap::new();
        for at in cutting {
            for id in &work[at].objects {
                lines.entry(*id).or_default().push(at);
            }
        }
        let shapes: Vec<&Shape> = (self.shapes.iter())
            .filter(|shape| lines.contains_key(&shape.id()))
            .collect();
        let lines: Vec<&[usize]> = shapes.iter().map(|s| &lines[&s.id()][..]).collect();
        let pairs = |inner: usize, outer: usize| -> Vec<(usize, usize)> {
            (lines[inner].iter())
                .flat_map(|a| lines[outer].iter().map(move |b| (*a, *b)))
                .filter(|(_, b)| !lines[inner].contains(b))
                .collect()
        };
        let wants = |insides: &Insides, pair: &(usize, usize)| {
            (insides.get(pair)).is_none_or(|objects| objects.len() < LATE_NAMED)
        };
        static RECENT: Recent<Insides> = Recent::new();
        RECENT.get(&shapes, &lines, || {
            let mut insides = Insides::new();
            find_inside(
                &shapes,
                &mut insides,
                |insides, inner, outer| pairs(inner, outer).iter().any(|pair| wants(insides, pair)),
                |insides, inner, outer| {
                    for pair in pairs(inner, outer) {
                        if wants(insides, &pair) {
                            let objects = (shapes[inner].id(), shapes[outer].id());
                            insides.entry(pair).or_default().push(objects);
                        }
                    }
                },
            );
            insides
        })
    }

    /// Whether blades cut what is inside first within a line that has no order
    /// made by hand.
    pub fn blades_go_inside_first(&self) -> bool {
        self.blades_inside_first || self.run_order_mode() == RunOrderMode::Automatic
    }

    /// Objects in their order, each with what is inside it just before it.
    fn objects_inner_first(&self, objects: &[u64]) -> Vec<u64> {
        let these: HashSet<u64> = objects.iter().copied().collect();
        let shapes: Vec<&Shape> = (self.shapes.iter())
            .filter(|shape| these.contains(&shape.id()))
            .collect();
        inner_first(objects, &inside_pairs(&shapes))
    }

    /// The lines that go out, as the job does them, and why each is there in
    /// the automatic order. `None` when the project has the earlier order.
    fn ordered_work(&self) -> Option<Vec<Placed>> {
        if !self.follows_run_order() {
            return None;
        }
        let mut work = self.work(false);
        if let Some(RunOrder::Manual(saved)) = &self.run_order {
            let all = self.work(true).into_iter().map(|work| work.key).collect();
            let places: HashMap<WorkKey, usize> = (resolve(saved, all).into_iter().enumerate())
                .map(|(at, key)| (key, at))
                .collect();
            work.sort_by_key(|work| places.get(&work.key).copied().unwrap_or(usize::MAX));
            return Some(work.into_iter().map(Placed::plain).collect());
        }
        let lines: Vec<(Made, bool)> = (work.iter())
            .map(|work| {
                let made = self.made(&work.key);
                (made, cuts(made.tool, work.key.operation))
            })
            .collect();
        let (order, kept) = Planner::order(&lines, one_way(&self.insides(&work)));
        let layers: Vec<u8> = work.iter().map(|work| work.key.layer).collect();
        let others = lines.iter().any(|(_, cuts)| !cuts);
        let mut work: Vec<Option<Work>> = work.into_iter().map(Some).collect();
        let ordered = (order.iter().enumerate()).map(|(place, &line)| {
            let cut = lines[line].1;
            // Whether it passed a line that the layer list has first.
            let passed = |cuts: bool| {
                (order[place..].iter()).any(|later| *later < line && lines[*later].1 == cuts)
            };
            let around = (order[place..].iter()).find(|outer| kept.contains(&(line, **outer)));
            let reason = match cut {
                _ if around.is_some() => PlaceReason::InnerCut,
                true if others => PlaceReason::CutsLast,
                _ if passed(cut) => PlaceReason::SavesStop,
                false if passed(true) => PlaceReason::BeforeCuts,
                _ => PlaceReason::LayerOrder,
            };
            Placed {
                work: work[line].take().expect("each line once"),
                reason: Some(reason),
                inside: around.map(|outer| layers[*outer]),
            }
        });
        Some(ordered.collect())
    }

    /// The place of each object in the job when it goes line by line.
    pub(crate) fn line_places(&self) -> Option<HashMap<u64, usize>> {
        let placed = self.ordered_work()?;
        let places = |objects: &[u64]| -> HashMap<u64, usize> {
            (objects.iter().enumerate())
                .map(|(at, id)| (*id, at))
                .collect()
        };
        let mut orders: HashMap<WorkKey, HashMap<u64, usize>> = (self.object_orders.iter())
            .map(|order| (order.line, places(&order.objects)))
            .collect();
        if self.blades_go_inside_first() {
            for Placed { work, .. } in &placed {
                if work.objects.len() > 1 && self.made(&work.key).tool.is_blade() {
                    (orders.entry(work.key))
                        .or_insert_with(|| places(&self.objects_inner_first(&work.objects)));
                }
            }
        }
        let lines: HashMap<WorkKey, usize> = (placed.into_iter().enumerate())
            .map(|(at, placed)| (placed.work.key, at))
            .collect();
        // Every planner goes by these places, so objects with one of their own
        // follow each other; the others share the line's and are planned.
        let place = |id: u64, key: WorkKey| {
            let line = lines.get(&key)? * (MAX_SHAPES + 1);
            let order = orders.get(&key).filter(|_| self.orders_objects(key));
            let at = order.map_or(0, |order| {
                let last = order.len().min(MAX_SHAPES);
                order.get(&source_id(id)).copied().unwrap_or(last)
            });
            Some((id, line + at))
        };
        Some(
            (self.object_keys().into_iter())
                .filter_map(|(id, key)| place(id, key))
                .collect(),
        )
    }
    fn orders_objects(&self, key: WorkKey) -> bool {
        key.is_images() || !self.layer_tool(key.layer).prints()
    }

    /// The objects of a line that go out: in a person's order, or else as in the
    /// project, which is not the order the job takes.
    pub fn line_objects(&self, line: &WorkKey) -> Vec<u64> {
        let masked = self.masked().unwrap_or(Cow::Borrowed(self));
        let work = masked
            .work(false)
            .into_iter()
            .find(|work| work.key == *line);
        let mut objects = work.map_or(Vec::new(), |work| work.objects);
        if let Some(order) = self.object_order(line) {
            let places: HashMap<u64, usize> = (order.iter().enumerate())
                .map(|(at, id)| (*id, at))
                .collect();
            objects.sort_by_key(|id| places.get(id).copied().unwrap_or(usize::MAX));
        }
        objects
    }

    /// The order a person gave the objects of a line.
    pub fn object_order(&self, line: &WorkKey) -> Option<&[u64]> {
        let order = self
            .object_orders
            .iter()
            .find(|order| order.line == *line)?;
        (self.follows_run_order() && self.orders_objects(*line)).then_some(&order.objects)
    }

    /// Let `line` do its objects in this order, or leave it to the planner. A
    /// project in the earlier order keeps its lines by hand from then on.
    pub fn set_object_order(&mut self, line: WorkKey, objects: Option<Vec<u64>>) {
        if !self.follows_run_order() {
            self.set_run_order(false);
        }
        self.object_orders.retain(|order| order.line != line);
        if let Some(objects) = objects {
            self.object_orders.push(ObjectOrder { line, objects });
        }
        self.sync_object_orders();
    }

    /// Objects that left a line leave its order, and new ones go to its end.
    fn sync_object_orders(&mut self) {
        if self.object_orders.is_empty() {
            return;
        }
        let work = self.work(true);
        let saved: Vec<WorkKey> = self.object_orders.iter().map(|order| order.line).collect();
        let lines = found(&saved, &mut work.iter().map(|work| work.key).collect());
        let orders = std::mem::take(&mut self.object_orders);
        for (mut order, line) in orders.into_iter().zip(lines) {
            let Some(work) = work.iter().find(|work| Some(work.key) == line) else {
                continue;
            };
            let here: HashSet<u64> = work.objects.iter().copied().collect();
            order.objects.retain(|id| here.contains(id));
            if order.objects.is_empty() {
                continue;
            }
            let listed: HashSet<u64> = order.objects.iter().copied().collect();
            let new = work.objects.iter().filter(|id| !listed.contains(id));
            order.objects.extend(new);
            order.line = work.key;
            self.object_orders.push(order);
        }
    }

    /// [`Document::tool_runs`] of a project that goes line by line.
    pub(crate) fn line_runs(&self) -> Option<Vec<ToolRun>> {
        let mut runs: Vec<ToolRun> = Vec::new();
        let mut last = None;
        for placed in self.ordered_work()? {
            let key = placed.work.key;
            let made = self.made(&key);
            // Layers printed together are one picture, so with one setting.
            if last.replace(made) != Some(made) {
                runs.push(ToolRun {
                    tool: made.tool,
                    electrostatic_mat: made.electrostatic_mat,
                    images: false,
                    layers: Vec::new(),
                    work: Vec::new(),
                });
            }
            let run = runs.last_mut().expect("just pushed");
            run.work.push(key);
            if key.is_images() {
                run.images = true;
            } else if !run.layers.contains(&key.layer) {
                run.layers.push(key.layer);
            }
        }
        Some(runs)
    }

    /// Leave out every line but `lines`, which keep this order.
    pub(crate) fn keep_lines(&mut self, lines: Vec<WorkKey>) {
        let kept = |layer: u8, number: usize, operation: VectorOperation| {
            lines.contains(&WorkKey {
                layer,
                number: number as u8,
                operation,
            })
        };
        let mut off = Vec::new();
        for index in 0..self.layers.len() {
            let layer = self.layers[index].layer;
            let laser = self.layer_tool(layer).is_laser();
            let entry = &mut self.layers[index];
            if !lines.iter().any(|key| key.layer == layer) {
                entry.output = false;
                continue;
            }
            if !laser {
                continue;
            }
            let listed = !entry.more.is_empty();
            if listed {
                entry.first_output &= kept(layer, 1, entry.settings.active_operation);
                for (index, operation) in entry.more.iter_mut().enumerate() {
                    operation.output &= kept(layer, index + 2, operation.settings.active_operation);
                }
            }
            // With only objects of their own settings left, the list goes: a
            // layer with every operation off is off as a whole.
            let none = listed && !entry.any_operation_on();
            if none {
                entry.more.clear();
                entry.first_output = true;
            }
            let others = (self.processing_settings.iter())
                .filter(|a| a.layer == layer)
                .filter(|a| match a.follow_layer && listed {
                    true => none,
                    false => !kept(layer, 1, a.active_operation),
                })
                .map(|a| a.shape_id);
            off.extend(others);
        }
        self.set_output_ids(OutputScope::PRIMARY, &off, false);
        self.keep_by_hand(lines);
    }

    /// The lines of one run of a project in the earlier order: engravings of
    /// the whole run first, then the lines layer by layer, scores before cuts,
    /// unless a layer has several operations; then layer by layer throughout.
    /// Images and engravings of the first layer alternate as the objects do.
    fn earlier_lines(&self, run: &ToolRun) -> Vec<Work> {
        let only = self.for_runs(std::slice::from_ref(run));
        let output = only.for_output().unwrap_or(Cow::Borrowed(&only));
        let keys = output.object_keys();
        let own: HashSet<u64> = (output.processing_settings.iter())
            .filter(|binding| !binding.follow_layer)
            .map(|binding| binding.shape_id)
            .collect();
        let rank = output.output_rank();
        let planned = |id: u64| {
            (output.processing_ordering == ProcessingDocumentOrdering::StableLayerPriority)
                .then(|| {
                    output
                        .planning_assignments
                        .iter()
                        .find(|a| a.shape_id == id)
                })
                .flatten()
                .map(|a| (a.layer_id, a.priority_id))
        };
        let mut items: Vec<_> = (output.output_shapes(OutputScope::PRIMARY))
            .filter_map(|shape| {
                let id = shape.id();
                let key = *keys.get(&id)?;
                let line = key.operation != VectorOperation::Fill;
                let (rank, cut) = (rank(id), key.operation == VectorOperation::Cut);
                let place = match output.several_operations {
                    true => (rank, usize::from(line)),
                    false => (usize::from(line), rank),
                };
                Some((
                    (place, planned(id), line && cut),
                    key,
                    id,
                    own.contains(&id),
                ))
            })
            .collect();
        items.sort_by_key(|(place, ..)| *place);
        let mut lines: Vec<Work> = Vec::new();
        for (_, key, id, own) in items {
            if lines.last().is_none_or(|line| line.key != key) {
                lines.push(Work {
                    key,
                    objects: Vec::new(),
                    own_settings: 0,
                });
            }
            let line = lines.last_mut().expect("just pushed");
            line.objects.push(source_id(id));
            line.own_settings += usize::from(own);
        }
        lines
    }

    /// The order the job does the work in, with its steps.
    pub fn work_plan(&self) -> WorkPlan {
        let masked = self.masked().unwrap_or(Cow::Borrowed(self));
        let steps = masked.tool_steps();
        let mut ordered = masked.ordered_work().map(Vec::into_iter);
        let (mut lines, mut done) = (Vec::new(), Vec::new());
        for (index, step) in steps.iter().enumerate() {
            for run in &step.runs {
                let placed: Vec<Placed> = match &mut ordered {
                    Some(ordered) => ordered.take(run.work.len()).collect(),
                    None => (masked.earlier_lines(run).into_iter())
                        .map(Placed::plain)
                        .collect(),
                };
                lines.extend(placed.iter().map(
                    |Placed {
                         work,
                         reason,
                         inside,
                     }| WorkLine {
                        key: work.key,
                        tool: run.tool,
                        electrostatic_mat: run.electrostatic_mat,
                        objects: work.objects.len(),
                        objects_by_hand: masked.object_order(&work.key).is_some(),
                        own_settings: work.own_settings,
                        step: index + 1,
                        reason: *reason,
                        inside: *inside,
                        late: Vec::new(),
                        air: masked.line_air(&work.key),
                        air_off: cuts(run.tool, work.key.operation)
                            && masked.line_air(&work.key) == Some(AirAssist::Level(0)),
                        cuts_before: None,
                    },
                ));
                done.extend(placed.into_iter().map(|placed| placed.work));
            }
        }
        masked.find_late(&mut lines, &done);
        for index in 0..lines.len() {
            if lines[index].cuts() {
                lines[index].cuts_before = (index + 1..lines.len())
                    .find(|later| !lines[*later].cuts())
                    .map(|later| later + 1);
            }
        }
        WorkPlan {
            mode: self.run_order_mode(),
            lines,
            steps,
        }
    }

    /// Name the objects of each line that are cut after the ones around them.
    /// One that an earlier line has cut already is not late.
    fn find_late(&self, lines: &mut [WorkLine], work: &[Work]) {
        let mut first: HashMap<u64, usize> = HashMap::new();
        for (at, work) in work.iter().enumerate().filter(|(at, _)| lines[*at].cuts()) {
            for id in &work.objects {
                first.entry(*id).or_insert(at);
            }
        }
        let insides = self.insides(work);
        let mut pairs: Vec<_> = (insides.iter())
            .filter(|((inner, outer), _)| outer < inner)
            .collect();
        pairs.sort_unstable();
        for (&(inner, outer), objects) in pairs {
            let late = &mut lines[inner].late;
            for &(object, around) in objects {
                let named = late.iter().any(|cut| cut.object == object);
                if !named && late.len() < LATE_NAMED && first[&object] > first[&around] {
                    late.push(LateCut {
                        object,
                        around,
                        line: outer + 1,
                        both: insides.contains_key(&(outer, inner)),
                    });
                }
            }
        }
    }

    /// The lines as they are now, for a person to change, with those that
    /// don't go out.
    fn lines_by_hand(&self) -> Vec<WorkKey> {
        let all: Vec<_> = self.work(true).into_iter().map(|work| work.key).collect();
        if let (RunOrderMode::Manual, Some(RunOrder::Manual(saved))) =
            (self.run_order_mode(), &self.run_order)
        {
            return resolve(saved, all);
        }
        let mut shown: Vec<WorkKey> = Vec::new();
        for line in self.work_plan().lines {
            if !shown.contains(&line.key) {
                shown.push(line.key);
            }
        }
        resolve(&shown, all)
    }

    /// The order of the lines is a person's from now on. Blades go on inside
    /// the lines as they did.
    fn keep_by_hand(&mut self, lines: Vec<WorkKey>) {
        self.blades_inside_first = self.blades_go_inside_first();
        self.run_order = Some(RunOrder::Manual(lines));
    }

    /// Go over to the automatic order, or keep the present one by hand.
    pub fn set_run_order(&mut self, automatic: bool) {
        if automatic {
            self.run_order = Some(RunOrder::Automatic);
            self.blades_inside_first = false;
        } else {
            self.keep_by_hand(self.lines_by_hand());
        }
        self.processing_ordering = ProcessingDocumentOrdering::DocumentOrder;
    }

    /// Keep the present order by hand, except that what is inside is cut
    /// before what is around it: the lines, and the objects in them.
    pub fn put_inner_cuts_first(&mut self) {
        let work = self.work(true);
        let pairs: Vec<(WorkKey, WorkKey)> = (one_way(&self.insides(&work)).into_iter())
            .map(|(inner, outer)| (work[inner].key, work[outer].key))
            .collect();
        self.keep_by_hand(inner_first(&self.lines_by_hand(), &pairs));
        self.blades_inside_first = true;
        self.processing_ordering = ProcessingDocumentOrdering::DocumentOrder;
        for at in 0..self.object_orders.len() {
            if self.line_cuts(&self.object_orders[at].line) {
                let objects = self.objects_inner_first(&self.object_orders[at].objects);
                self.object_orders[at].objects = objects;
            }
        }
    }

    /// Move line `from` to place `to` among the lines that go out, 1 first.
    /// The order is a person's from then on.
    pub fn move_work_line(&mut self, from: usize, to: usize) -> Result<(), DocumentError> {
        let shown = self.work_plan().lines;
        let key = |number: usize| {
            (number.checked_sub(1))
                .and_then(|index| shown.get(index))
                .map(|line| line.key)
                .ok_or("The run order has no line with that number")
        };
        let (moved, target) = (key(from)?, key(to)?);
        let mut lines = self.lines_by_hand();
        if moved != target {
            lines.retain(|line| *line != moved);
            let at = (lines.iter().position(|line| *line == target))
                .ok_or("The run order has no line with that number")?;
            lines.insert(at + usize::from(to > from), moved);
        }
        self.keep_by_hand(lines);
        self.processing_ordering = ProcessingDocumentOrdering::DocumentOrder;
        Ok(())
    }

    /// Bring an order made by hand in line with the layers after an edit.
    pub fn sync_run_order(&mut self) {
        if let Some(RunOrder::Manual(saved)) = &self.run_order {
            let all = self.work(true).into_iter().map(|work| work.key).collect();
            self.run_order = Some(RunOrder::Manual(resolve(saved, all)));
        }
        self.sync_object_orders();
    }

    pub(crate) fn validate_run_order(&self) -> Result<(), DocumentError> {
        let mut orders = HashSet::new();
        for order in &self.object_orders {
            let mut seen = HashSet::new();
            let good = orders.insert(order.line)
                && orders.len() <= MAX_LINES
                && order.objects.len() <= MAX_SHAPES
                && order.objects.iter().all(|id| seen.insert(*id));
            if !good {
                return Err("The run order lists a line or an object twice".into());
            }
        }
        let Some(RunOrder::Manual(lines)) = &self.run_order else {
            return Ok(());
        };
        let mut seen = HashSet::new();
        let good = lines.len() <= MAX_LINES
            && lines.iter().all(|line| {
                line.layer <= LAYER_COUNT
                    && (1..=MAX_OPERATIONS as u8).contains(&line.number)
                    && line.operation.is_output()
                    && seen.insert(*line)
            });
        if good {
            Ok(())
        } else {
            Err("The run order lists an unknown line or one line twice".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::Layer;
    use VectorOperation::{Cut, Fill, Score};

    /// A square for each `(layer, tool, operation, on the mat)`.
    fn sheet(objects: &[(u8, Tool, VectorOperation, bool)]) -> Document {
        let mut document = Document::started();
        for (index, (layer, tool, operation, mat)) in objects.iter().enumerate() {
            let id = index as u64 + 1;
            let shape = serde_json::json!({
                "kind":"rectangle","id":id,"x":10. * id as f64,"y":10.,"width":8.,"height":8.
            });
            document.shapes.push(serde_json::from_value(shape).unwrap());
            let mut binding = VectorAssignment::defaults(id);
            binding.layer = *layer;
            binding.active_operation = *operation;
            if !document.layers.iter().any(|entry| entry.layer == *layer) {
                document.layers.push(Layer::new(*layer, &binding));
            }
            document.processing_settings.push(binding);
            document.list_layers();
            document.set_layer_tool(Some(*layer), *tool).unwrap();
            document.set_layer_mat(Some(*layer), *mat).ok();
        }
        document.validate().unwrap();
        document
    }
    fn lines(document: &Document) -> Vec<(u8, VectorOperation)> {
        (document.work_plan().lines.iter())
            .map(|line| (line.key.layer, line.key.operation))
            .collect()
    }
    fn layers(document: &Document) -> Vec<u8> {
        lines(document).into_iter().map(|line| line.0).collect()
    }

    #[test]
    fn automatic_cuts_last_whatever_the_layer_or_the_tool() {
        use Tool::*;
        let mut d = sheet(&[
            (1, Laser, Score, false),
            (2, Laser, Score, false),
            (3, FineBlade, Score, false),
            (4, Pen, Score, false),
            (5, Laser, Fill, false),
        ]);
        d.add_layer_operation(1, Cut).unwrap();
        d.add_layer_operation(2, Cut).unwrap();
        // The laser and the pen share the first step. Going back to the laser
        // needs no stop: it shares the second step with the blade.
        let plan = d.work_plan();
        assert_eq!(
            lines(&d),
            [
                (1, Score),
                (2, Score),
                (4, Score),
                (5, Fill),
                (1, Cut),
                (2, Cut),
                (3, Score)
            ]
        );
        assert_eq!(plan.steps.len(), 2);
        assert!(plan.lines.iter().all(|line| line.cuts_before.is_none()));
        let reasons: Vec<_> = plan.lines.iter().filter_map(|line| line.reason).collect();
        use PlaceReason::*;
        assert_eq!(
            reasons,
            [
                LayerOrder, BeforeCuts, BeforeCuts, BeforeCuts, CutsLast, CutsLast, CutsLast
            ]
        );
    }

    #[test]
    fn automatic_then_takes_the_fewest_stops_and_then_the_layer_list() {
        use Tool::*;
        // The mat goes in once, and both blades that can share it do.
        let d = sheet(&[
            (1, FineBlade, Score, true),
            (2, FineBlade, Score, false),
            (3, CuttingBlade, Score, true),
            (4, Laser, Score, false),
            (5, FineBlade, Score, true),
        ]);
        let plan = d.work_plan();
        assert_eq!(layers(&d), [4, 2, 1, 5, 3]);
        let mats: Vec<_> = plan.steps.iter().map(ToolStep::on_mat).collect();
        assert_eq!(mats, [false, true]);
        // Where it costs no stop, a layer keeps its place in the list.
        let d = sheet(&[
            (1, Laser, Score, false),
            (2, Pen, Score, false),
            (3, Laser, Score, false),
            (4, HotFoilPen, Score, false),
        ]);
        assert_eq!(layers(&d), [1, 2, 3, 4]);
        assert_eq!(d.work_plan().steps.len(), 2);
        assert!((d.work_plan().lines.iter()).all(|l| l.reason == Some(PlaceReason::LayerOrder)));
        // A third run of the laser would cost one.
        let d = sheet(&[
            (1, Laser, Score, false),
            (2, Pen, Score, false),
            (3, Laser, Score, false),
        ]);
        assert_eq!(layers(&d), [1, 3, 2]);
    }

    /// No other order that keeps the cuts last has fewer steps, and no order
    /// with as few is nearer to the list.
    #[test]
    fn automatic_is_the_best_of_all_orders() {
        use Tool::*;
        let kinds = [
            (Laser, Score, false),
            (Laser, Cut, false),
            (Pen, Score, false),
            (FineBlade, Score, false),
            (FineBlade, Score, true),
            (CuttingBlade, Score, true),
            (Inkjet, Score, false),
            (Inkjet, Score, true),
        ];
        let mut seed = 7u32;
        for _ in 0..100 {
            let objects: Vec<_> = (1..=5u8)
                .map(|layer| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let (tool, operation, mat) = kinds[(seed >> 16) as usize % kinds.len()];
                    (layer, tool, operation, mat)
                })
                .collect();
            let d = sheet(&objects);
            let found = layers(&d);
            let steps = d.work_plan().steps.len();
            let cut = |layer: u8| {
                let (_, tool, operation, _) = objects[usize::from(layer) - 1];
                cuts(tool, operation)
            };
            let mut best: Option<(usize, Vec<u8>)> = None;
            let mut orders = vec![Vec::new()];
            for _ in 0..5 {
                orders = (orders.into_iter())
                    .flat_map(|order: Vec<u8>| {
                        (1..=5u8).filter_map(move |next| {
                            let bad = order.contains(&next)
                                || (order.last()).is_some_and(|last| cut(*last) && !cut(next));
                            (!bad).then(|| [&order[..], &[next]].concat())
                        })
                    })
                    .collect();
            }
            for order in orders {
                let mut other = d.clone();
                let key = |layer: &u8| {
                    let (_, tool, operation, _) = objects[usize::from(*layer) - 1];
                    WorkKey {
                        layer: *layer,
                        number: 1,
                        operation: tool.operation(operation),
                    }
                };
                other.run_order = Some(RunOrder::Manual(order.iter().map(key).collect()));
                let candidate = (other.tool_steps().len(), order);
                if best.as_ref().is_none_or(|best| candidate < *best) {
                    best = Some(candidate);
                }
            }
            assert_eq!(Some((steps, found)), best, "{objects:?}");
        }
    }

    /// Object `id` becomes a square of this size around one point.
    fn nest(document: &mut Document, id: u64, size: f64) {
        let at = 150. - size / 2.;
        document.shapes[id as usize - 1] = serde_json::from_value(serde_json::json!({
            "kind":"rectangle","id":id,"x":at,"y":at,"width":size,"height":size
        }))
        .unwrap();
    }
    fn late(document: &Document) -> Vec<(u64, u64, usize, bool)> {
        (document.work_plan().lines.iter())
            .flat_map(|line| &line.late)
            .map(|cut| (cut.object, cut.around, cut.line, cut.both))
            .collect()
    }

    #[test]
    fn automatic_cuts_what_is_inside_before_what_is_around_it() {
        use Tool::*;
        // 3 is inside 2, which is inside 1; 4 lies apart.
        let mut d = sheet(&[1, 2, 3, 4].map(|layer| (layer, Laser, Cut, false)));
        nest(&mut d, 1, 90.);
        nest(&mut d, 2, 60.);
        nest(&mut d, 3, 30.);
        assert_eq!(layers(&d), [3, 2, 1, 4]);
        let why: Vec<_> = (d.work_plan().lines.iter())
            .map(|line| (line.reason.unwrap(), line.inside))
            .collect();
        use PlaceReason::*;
        let expected = [
            (InnerCut, Some(2)),
            (InnerCut, Some(1)),
            (LayerOrder, None),
            (LayerOrder, None),
        ];
        assert_eq!(why, expected);
        assert_eq!(late(&d), []);
        // What engraves inside is no cut, and one alone has nothing around it.
        d.processing_settings[2].active_operation = Fill;
        d.layers[2].settings.active_operation = Fill;
        assert_eq!(layers(&d), [3, 2, 1, 4]);
        assert_eq!(d.work_plan().lines[0].reason, Some(BeforeCuts));
    }

    #[test]
    fn inner_cuts_never_add_a_stop_by_themselves() {
        use Tool::*;
        // The mat is taken out once: what it holds inside can't go first.
        let mut d = sheet(&[
            (1, FineBlade, Score, false),
            (2, Laser, Score, false),
            (3, FineBlade, Score, true),
        ]);
        nest(&mut d, 1, 90.);
        nest(&mut d, 3, 30.);
        assert_eq!(layers(&d), [2, 1, 3]);
        assert_eq!(late(&d), [(3, 1, 2, false)]);
        let stops = d.work_plan().steps.len();
        d.put_inner_cuts_first();
        assert_eq!(d.run_order_mode(), RunOrderMode::Manual);
        assert_eq!((layers(&d), late(&d)), (vec![2, 3, 1], vec![]));
        assert!(d.work_plan().steps.len() > stops);
    }

    #[test]
    fn two_lines_inside_each_other_stay_and_say_so() {
        let cut = |layer| (layer, Tool::Laser, Cut, false);
        let mut d = sheet(&[cut(1), cut(2), cut(2), cut(1)]);
        nest(&mut d, 1, 90.);
        nest(&mut d, 2, 60.);
        nest(&mut d, 4, 30.);
        // 4 is cut with line 1, before 2 around it: only 2 is late.
        assert_eq!(layers(&d), [1, 2]);
        assert_eq!(late(&d), [(2, 1, 1, true)]);
        d.put_inner_cuts_first();
        assert_eq!(layers(&d), [1, 2]);
        // A second pass over both is no late cut: the first did them in order.
        let mut d = sheet(&[cut(1), cut(1)]);
        nest(&mut d, 1, 90.);
        nest(&mut d, 2, 60.);
        d.add_layer_operation(1, Cut).unwrap();
        assert_eq!((lines(&d).len(), late(&d)), (2, vec![]));
    }

    #[test]
    fn an_order_by_hand_is_only_warned_about() {
        let cut = |layer| (layer, Tool::Laser, Cut, false);
        let mut d = sheet(&[cut(1), cut(2), (3, Tool::Laser, Score, false)]);
        nest(&mut d, 1, 90.);
        nest(&mut d, 2, 60.);
        for earlier in [true, false] {
            let mut d = d.clone();
            d.run_order = None;
            if !earlier {
                d.set_run_order(false);
            }
            assert_eq!(layers(&d), [1, 2, 3]);
            assert_eq!(late(&d), [(2, 1, 1, false)]);
            assert!(d.work_plan().lines.iter().all(|line| line.reason.is_none()));
            d.put_inner_cuts_first();
            assert_eq!((layers(&d), late(&d)), (vec![2, 1, 3], vec![]));
            d.validate().unwrap();
        }
    }

    #[test]
    fn blades_cut_what_is_inside_first_within_a_line() {
        let places = |d: &Document| -> Vec<u64> {
            (d.output_shapes(OutputScope::PRIMARY))
                .map(Shape::id)
                .collect()
        };
        let mut d = sheet(&[(1, Tool::CuttingBlade, Score, false); 4]);
        nest(&mut d, 1, 90.);
        nest(&mut d, 3, 60.);
        nest(&mut d, 4, 30.);
        assert_eq!(places(&d), [4, 3, 1, 2]);
        // Made by hand from there, the line goes on as it was; also alone.
        let mut by_hand = d.clone();
        by_hand.set_run_order(false);
        assert_eq!(places(&by_hand), [4, 3, 1, 2]);
        let json = serde_json::to_vec(&by_hand).unwrap();
        assert_eq!(Document::from_json(&json).unwrap(), by_hand);
        // A project put in order before this keeps its job.
        by_hand.blades_inside_first = false;
        assert!(
            !serde_json::to_string(&by_hand)
                .unwrap()
                .contains("inside_first")
        );
        assert_eq!(places(&by_hand), [1, 2, 3, 4]);
        by_hand.put_inner_cuts_first();
        assert_eq!(places(&by_hand), [4, 3, 1, 2]);
        d.run_order = None;
        assert_eq!(places(&d), [1, 2, 3, 4]);
        // So does an order of the objects, until the person asks.
        d.set_object_order(WorkKey::whole(1), Some(vec![2, 1, 3, 4]));
        assert_eq!(places(&d), [2, 1, 3, 4]);
        d.put_inner_cuts_first();
        assert_eq!(places(&d), [2, 4, 3, 1]);
    }

    /// When an order with the fewest steps has every inner cut first, it is
    /// found, and it is the nearest to the list.
    #[test]
    fn inner_cuts_first_is_found_wherever_it_costs_nothing() {
        use Tool::*;
        let kinds = [
            (Laser, Cut, false),
            (FineBlade, Score, false),
            (FineBlade, Score, true),
            (CuttingBlade, Score, true),
        ];
        let mut seed = 3u32;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as usize % n
        };
        let mut orders = vec![Vec::new()];
        for _ in 0..5 {
            orders = (orders.into_iter())
                .flat_map(|order: Vec<u8>| {
                    let left: Vec<u8> = (1..=5).filter(|next| !order.contains(next)).collect();
                    (left.into_iter()).map(move |next| [&order[..], &[next]].concat())
                })
                .collect();
        }
        let (mut kept, mut lost) = (0, 0);
        for _ in 0..60 {
            let objects: Vec<_> = (1..=5u8)
                .map(|layer| {
                    let (tool, operation, mat) = kinds[pick(kinds.len())];
                    (layer, tool, operation, mat)
                })
                .collect();
            let mut d = sheet(&objects);
            let mut sizes = [0.; 5];
            for (index, size) in sizes.iter_mut().enumerate() {
                if pick(4) > 0 {
                    *size = 20. + 20. * pick(5) as f64 + index as f64;
                    nest(&mut d, index as u64 + 1, *size);
                }
            }
            let size = |layer: u8| sizes[usize::from(layer) - 1];
            let steps = |order: &[u8]| {
                let mut other = d.clone();
                let key = |layer: &u8| WorkKey {
                    operation: objects[usize::from(*layer) - 1].1.operation(Cut),
                    ..WorkKey::whole(*layer)
                };
                other.run_order = Some(RunOrder::Manual(order.iter().map(key).collect()));
                other.tool_steps().len()
            };
            let inner_first = |order: &[u8]| {
                let placed: Vec<f64> = order.iter().map(|l| size(*l)).filter(|s| *s > 0.).collect();
                placed.is_sorted()
            };
            let all: Vec<(usize, &Vec<u8>)> = orders.iter().map(|o| (steps(o), o)).collect();
            let fewest = all.iter().map(|(steps, _)| *steps).min().unwrap();
            let found = layers(&d);
            assert_eq!(d.work_plan().steps.len(), fewest, "{objects:?} {sizes:?}");
            let best = (all.iter())
                .filter(|(steps, order)| *steps == fewest && inner_first(order))
                .map(|(_, order)| (*order).clone())
                .min();
            assert_eq!(late(&d).is_empty(), best.is_some(), "{objects:?} {sizes:?}");
            match best {
                Some(best) => {
                    assert_eq!(found, best, "{objects:?} {sizes:?}");
                    kept += 1;
                }
                None => lost += 1,
            }
        }
        assert!(kept > 10 && lost > 3, "{kept} {lost}");
    }

    #[test]
    fn sixteen_printed_layers_with_their_own_ink_are_ordered_at_once() {
        let objects: Vec<_> = (1..=16)
            .map(|layer| (layer, Tool::Inkjet, Score, false))
            .collect();
        let mut d = sheet(&objects);
        for (index, entry) in d.layers.iter_mut().enumerate() {
            entry.ink = Some(InkSettings {
                passes: index as u8 % 10 + 1,
                intensity_percent: index as u8 / 10 * 10 + 50,
            });
        }
        assert_eq!(layers(&d), (1..=16).collect::<Vec<u8>>());
        assert_eq!(d.work_plan().steps.len(), 16);
    }

    #[test]
    fn moving_a_line_makes_the_order_a_persons_and_warns_about_early_cuts() {
        use Tool::Laser;
        let mut d = sheet(&[(1, Laser, Score, false), (2, Laser, Score, false)]);
        d.add_layer_operation(1, Cut).unwrap();
        d.add_layer_operation(2, Cut).unwrap();
        assert_eq!(lines(&d), [(1, Score), (2, Score), (1, Cut), (2, Cut)]);
        d.move_work_line(3, 1).unwrap();
        assert_eq!(d.run_order_mode(), RunOrderMode::Manual);
        assert_eq!(lines(&d), [(1, Cut), (1, Score), (2, Score), (2, Cut)]);
        let plan = d.work_plan();
        let warned: Vec<_> = plan.lines.iter().map(|line| line.cuts_before).collect();
        assert_eq!(warned, [Some(2), None, None, None]);
        assert!(plan.lines.iter().all(|line| line.reason.is_none()));
        for (from, to) in [(0, 1), (1, 5)] {
            assert!(d.clone().move_work_line(from, to).is_err());
        }
        // The layer list no longer decides, and a line out of the job keeps
        // its place for when it is back.
        d.layers.reverse();
        d.layers[1].more[0].output = false;
        d.sync_run_order();
        assert_eq!(lines(&d), [(1, Score), (2, Score), (2, Cut)]);
        d.layers[1].more[0].output = true;
        assert_eq!(lines(&d)[0], (1, Cut));
        // Another operation stays where the line was; new work goes behind
        // the rest of its layer, a new layer to the end.
        d.layers[1].more[0].settings.active_operation = Fill;
        d.sync_run_order();
        d.add_layer_operation(1, Cut).unwrap();
        d.sync_run_order();
        assert_eq!(
            lines(&d),
            [(1, Fill), (1, Score), (1, Cut), (2, Score), (2, Cut)]
        );
        d.validate().unwrap();
        let json = serde_json::to_vec(&d).unwrap();
        assert_eq!(Document::from_json(&json).unwrap(), d);
        d.set_run_order(true);
        assert_eq!(d.run_order_mode(), RunOrderMode::Automatic);
        assert_eq!(lines(&d)[..3], [(2, Score), (1, Score), (1, Fill)]);
    }

    #[test]
    fn objects_with_their_own_settings_are_a_line_of_their_own() {
        use Tool::*;
        let mut d = sheet(&[
            (1, Laser, Score, false),
            (1, Laser, Score, false),
            (2, Pen, Score, false),
        ]);
        d.add_layer_operation(1, Fill).unwrap();
        d.processing_settings[1].follow_layer = false;
        d.processing_settings[1].active_operation = Cut;
        let plan = d.work_plan();
        let found: Vec<_> = (plan.lines.iter())
            .map(|l| (l.key.layer, l.key.number, l.key.operation, l.own_settings))
            .collect();
        assert_eq!(
            found,
            [
                (2, 1, Score, 0),
                (1, 1, Score, 0),
                (1, 2, Fill, 0),
                (1, 1, Cut, 1)
            ]
        );
        // Made by hand around the pen: a run holds just its own lines.
        d.move_work_line(1, 3).unwrap();
        let steps = d.tool_steps();
        assert_eq!(steps.len(), 2);
        let ids = |runs: &[ToolRun]| -> Vec<(u64, VectorOperation)> {
            let only = d.for_runs(runs);
            only.validate().unwrap();
            assert_eq!(only.tool_runs(), runs);
            let output = only.for_output().unwrap();
            assert_eq!(output.tool_runs(), runs);
            (output.output_shapes(OutputScope::PRIMARY))
                .map(|shape| {
                    let binding = output.vector_assignment(shape.id()).unwrap();
                    let id = crate::layer_operations::source_id(shape.id());
                    (id, binding.active_operation)
                })
                .collect()
        };
        assert_eq!(ids(&steps[0].runs[..1]), [(1, Score), (1, Fill)]);
        assert_eq!(ids(&steps[0].runs[1..]), [(3, Score)]);
        assert_eq!(ids(&steps[1].runs), [(2, Cut)]);
        assert_eq!(ids(&d.tool_runs()).len(), 4);
    }

    #[test]
    fn the_earlier_order_is_shown_as_it_was_and_saves_as_before() {
        use Tool::Laser;
        let mut d = sheet(&[
            (1, Laser, Cut, false),
            (2, Laser, Fill, false),
            (1, Laser, Score, false),
        ]);
        d.run_order = None;
        assert!(serde_json::to_value(&d).unwrap().get("run_order").is_none());
        let run = serde_json::to_value(&d.tool_runs()[0]).unwrap();
        assert!(run.get("work").is_none());
        assert_eq!(lines(&d), [(2, Fill), (1, Score), (1, Cut)]);
        assert_eq!(d.work_plan().mode, RunOrderMode::Earlier);
        d.add_layer_operation(2, Score).unwrap();
        assert_eq!(lines(&d), [(1, Score), (1, Cut), (2, Fill), (2, Score)]);
        assert_eq!(d.work_plan().lines[1].cuts_before, Some(3));
        // Kept by hand, it is the same order.
        let before = lines(&d);
        d.set_run_order(false);
        assert_eq!(
            (d.run_order_mode(), lines(&d)),
            (RunOrderMode::Manual, before)
        );
    }

    #[test]
    fn unusable_orders_in_a_file_are_refused() {
        let good = sheet(&[(1, Tool::Laser, Score, false)]);
        let key = WorkKey::whole(1);
        for bad in [
            vec![key, key],
            vec![WorkKey { layer: 17, ..key }],
            vec![WorkKey { number: 9, ..key }],
            vec![WorkKey { number: 0, ..key }],
            vec![WorkKey {
                operation: VectorOperation::Info,
                ..key
            }],
        ] {
            let mut d = good.clone();
            d.run_order = Some(RunOrder::Manual(bad));
            assert!(d.validate().is_err());
        }
    }
}

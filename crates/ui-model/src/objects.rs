//! What the window shows of objects: their names, groups and the work done to
//! each. The Objects panel's tree is in [`crate::tree`].
use lasercraft_model::index::DocumentIndex;
use lasercraft_model::{
    composition::{self, SelectionTarget},
    material_context::VectorOperation,
    model::{Document, GroupMember, Shape},
    tool::Tool,
};
use std::collections::HashMap;

/// What is done to an object: a tool and its operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Work {
    pub tool: Tool,
    pub operation: VectorOperation,
}
impl Work {
    pub const fn laser(operation: VectorOperation) -> Self {
        Self {
            tool: Tool::Laser,
            operation,
        }
    }
    pub fn label(self) -> &'static str {
        self.tool.operation_label(self.operation)
    }
    /// Every kind an object can have, in the order the panel lists them.
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        use VectorOperation::{Cut, Fill, Score};
        let others = Tool::ALL.into_iter().filter(|tool| !tool.is_laser());
        ([Fill, Cut, Score].into_iter().map(Self::laser)).chain(others.map(|tool| Self {
            tool,
            operation: Score,
        }))
    }
}

pub fn operation(document: &Document, id: u64) -> Work {
    operations(document)(id)
}
/// Each shape's work as its layer's tool sees it, looked up by id.
pub fn operations(document: &Document) -> impl Fn(u64) -> Work + '_ {
    let operations: HashMap<u64, Work> = document
        .processing_settings
        .iter()
        .map(|binding| {
            let tool = document.binding_tool(binding);
            let operation = tool.operation(binding.active_operation);
            // A note is the same whatever the tool.
            let tool = if operation.is_output() {
                tool
            } else {
                Tool::Laser
            };
            (binding.shape_id, Work { tool, operation })
        })
        .chain((document.print_styles.iter()).filter_map(|style| {
            let tool = document.layer_tool(document.image_print_layer(style.shape_id)?);
            let operation = tool.operation(VectorOperation::Fill);
            Some((style.shape_id, Work { tool, operation }))
        }))
        .collect();
    move |id| {
        operations
            .get(&id)
            .copied()
            .unwrap_or(Work::laser(VectorOperation::Fill))
    }
}
/// Marker colour for an operation in the Objects panel.
pub fn colour(tool: Tool, operation: VectorOperation) -> u32 {
    match operation {
        _ if tool == Tool::HotFoilPen && operation.is_output() => 0xca8a04,
        _ if tool.is_blade() && operation.is_output() => 0xdc2626,
        _ if tool == Tool::Pen && operation.is_output() => 0x2563eb,
        _ if tool.prints() && operation.is_output() => 0xc026d3,
        VectorOperation::Score => 0x2563eb,
        VectorOperation::Cut => 0xdc2626,
        VectorOperation::Fill => 0xd97706,
        // Neutral grey: a note, not a burn.
        VectorOperation::Info => 0x6b7280,
    }
}
/// Root-to-leaf group path shared by every selected target. A selected group
/// includes itself; selecting a child therefore keeps a route back to its group.
pub fn group_path(document: &Document, targets: &[SelectionTarget]) -> Vec<u64> {
    fn path(document: &Document, target: SelectionTarget) -> Vec<u64> {
        let mut member = match target {
            SelectionTarget::Shape { id } => GroupMember::Shape { id },
            SelectionTarget::Group { id } => GroupMember::Group { id },
        };
        let mut result = match target {
            SelectionTarget::Group { id } => vec![id],
            _ => Vec::new(),
        };
        while let Some(parent) = document.groups.iter().find(|g| g.members.contains(&member)) {
            if result.contains(&parent.id) {
                break;
            }
            result.push(parent.id);
            member = GroupMember::Group { id: parent.id };
        }
        result.reverse();
        result
    }
    let Some(first) = targets.first() else {
        return Vec::new();
    };
    let mut common = path(document, *first);
    for target in &targets[1..] {
        let other = path(document, *target);
        let shared = common
            .iter()
            .zip(&other)
            .take_while(|(a, b)| a == b)
            .count();
        common.truncate(shared);
    }
    common
}

pub fn scope_targets(document: &Document, targets: &[SelectionTarget]) -> Vec<SelectionTarget> {
    if let Some(id) = group_path(document, targets).last() {
        vec![SelectionTarget::Group { id: *id }]
    } else {
        rows(document)
            .into_iter()
            .filter(|row| row.depth == 0)
            .map(|row| row.target)
            .collect()
    }
}

pub fn summary(document: &Document, targets: &[SelectionTarget]) -> String {
    let ids = resolve_target_leaf_ids(document, targets).unwrap_or_default();
    let operation = operations(document);
    Work::all()
        .filter_map(|op| {
            let count = ids.iter().filter(|id| operation(**id) == op).count();
            (count > 0).then(|| format!("{count} {}", op.label()))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}
pub fn name(shape: &Shape) -> String {
    let kind = match shape {
        Shape::Ellipse {
            radius_x, radius_y, ..
        } if (radius_x - radius_y).abs() < 1e-6 => "Circle",
        Shape::Ellipse { .. } => "Ellipse",
        Shape::Rectangle { .. } => "Rectangle",
        Shape::Line { .. } => "Line",
        Shape::RegularPolygon { count: 6, .. } => "Hexagon",
        Shape::RegularPolygon { .. } => "Polygon",
        Shape::Star { .. } => "Star",
        Shape::Bitmap { .. } => "Image",
        Shape::Text { .. } => "Text",
        Shape::Path { .. } => "Path",
        Shape::CurvePath { .. } => "Curve",
        Shape::Outline { .. } => "Outline",
        Shape::Code { spec, .. } => spec.kind.label(),
    };
    format!("{kind} #{}", shape.id())
}
pub fn title(document: &Document, target: SelectionTarget) -> String {
    let member = composition::member(target);
    if let Some(name) = document.object_name(member) {
        return name.to_owned();
    }
    match target {
        SelectionTarget::Shape { id } => document
            .shapes
            .iter()
            .find(|s| s.id() == id)
            .map(name)
            .unwrap_or_else(|| "Missing object".into()),
        SelectionTarget::Group { id } => format!("Group #{id}"),
    }
}
/// An object or group as listed: in document order, members under their group.
pub struct Row {
    pub target: SelectionTarget,
    pub depth: usize,
    pub title: String,
}
pub fn rows(document: &Document) -> Vec<Row> {
    struct Tree<'a> {
        document: &'a Document,
        index: DocumentIndex<'a>,
        names: HashMap<GroupMember, &'a str>,
        rows: Vec<Row>,
    }
    impl Tree<'_> {
        fn visit(&mut self, target: SelectionTarget, depth: usize) {
            let member = composition::member(target);
            if !self.index.contains(member) {
                return;
            }
            let title = match (self.names.get(&member), target) {
                (Some(name), _) => (*name).to_owned(),
                (None, SelectionTarget::Shape { id }) => self.index.shape_position(id).map_or_else(
                    || "Missing object".into(),
                    |i| name(&self.document.shapes[i]),
                ),
                (None, SelectionTarget::Group { id }) => format!("Group #{id}"),
            };
            self.rows.push(Row {
                target,
                depth,
                title,
            });
            if let SelectionTarget::Group { id } = target
                && let Some(group) = self.index.group(id)
            {
                for member in &group.members {
                    self.visit(composition::target(*member), depth + 1);
                }
            }
        }
    }
    let mut tree = Tree {
        document,
        index: DocumentIndex::new(document),
        names: document
            .object_names
            .iter()
            .map(|entry| (entry.target, entry.name.as_str()))
            .collect(),
        rows: Vec::new(),
    };
    if let Ok(roots) = lasercraft_model::layer_ordering::ordered_children(document, None) {
        for target in roots {
            tree.visit(target, 0);
        }
    }
    tree.rows
}

fn resolve_target_leaf_ids(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Vec<u64>, composition::CompositionError> {
    composition::resolve_targets(document, targets)
}

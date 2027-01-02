//! The tool each layer is made with, and the steps a job needs for them. A
//! layer has one tool. Objects keep their laser operation and every tool's
//! settings, so choosing another tool loses nothing. Images are laser work
//! unless they were put on a layer that prints.
use crate::material_context::{VectorAssignment, VectorOperation};
use crate::model::{Document, DocumentError, Shape};
use crate::output::OutputScope;
use crate::run_order::WorkKey;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    #[default]
    Laser,
    /// On the accessory side, like every tool below; no laser output.
    HotFoilPen,
    /// The fine-point drag blade.
    FineBlade,
    /// The drawing pen; its colour is whichever pen is fitted.
    Pen,
    /// In the multi-function carriage, which takes the place of the laser and
    /// turns the blade itself.
    CuttingBlade,
    /// The round blade, in the same carriage.
    RotaryBlade,
    /// Prints in colour. A module of its own in the place of the laser.
    Inkjet,
}

impl Tool {
    pub const ALL: [Self; 7] = [
        Self::Laser,
        Self::Pen,
        Self::HotFoilPen,
        Self::FineBlade,
        Self::CuttingBlade,
        Self::RotaryBlade,
        Self::Inkjet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Laser => "Laser",
            Self::HotFoilPen => "Hot foil pen",
            Self::FineBlade => "Fine-point blade",
            Self::Pen => "Drawing pen",
            Self::CuttingBlade => "Cutting blade",
            Self::RotaryBlade => "Rotary blade",
            Self::Inkjet => "Inkjet module",
        }
    }
    /// For the Tool row, where three of them share a line.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Laser => "Laser",
            Self::Pen => "Pen",
            Self::HotFoilPen => "Foil pen",
            Self::FineBlade => "Fine blade",
            Self::CuttingBlade => "Cutting blade",
            Self::RotaryBlade => "Rotary blade",
            Self::Inkjet => "Inkjet",
        }
    }
    pub fn is_blade(self) -> bool {
        matches!(
            self,
            Self::FineBlade | Self::CuttingBlade | Self::RotaryBlade
        )
    }
    /// Whether the tool is held by the multi-function carriage, so the machine
    /// has no laser while it is fitted.
    pub fn in_carriage(self) -> bool {
        matches!(self, Self::CuttingBlade | Self::RotaryBlade)
    }
    /// Whether it is held beside the carriage, on the accessory side.
    pub fn beside_carriage(self) -> bool {
        matches!(self, Self::Pen | Self::HotFoilPen | Self::FineBlade)
    }
    /// Whether its material may lie on the electrostatic mat. The laser would
    /// burn it, the rotary blade would cut into it and the pens would press
    /// too hard on it.
    pub fn works_on_mat(self) -> bool {
        matches!(self, Self::FineBlade | Self::CuttingBlade | Self::Inkjet)
    }
    /// Whether it prints: images on its layers go out with them, and every
    /// object in its print colours.
    pub fn prints(self) -> bool {
        self == Self::Inkjet
    }
    /// The operation as this tool sees it: the laser's own, or one for every
    /// output object (Score stands for it).
    pub fn operation(self, operation: VectorOperation) -> VectorOperation {
        if self.is_laser() || !operation.is_output() {
            operation
        } else {
            VectorOperation::Score
        }
    }
    pub fn is_laser(&self) -> bool {
        *self == Self::Laser
    }
    /// What the tool does to an object with this operation. Score, Engrave and
    /// Cut are the laser's; another tool does one thing to every output object.
    pub fn operation_label(self, operation: VectorOperation) -> &'static str {
        match self {
            Self::HotFoilPen if operation.is_output() => "Foil",
            _ if self.is_blade() && operation.is_output() => "Cut",
            Self::Pen if operation.is_output() => "Draw",
            Self::Inkjet if operation.is_output() => "Print",
            _ => operation.label(),
        }
    }
}

/// Layers that one tool makes one after the other, all on the
/// electrostatic mat or all without it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolRun {
    pub tool: Tool,
    /// The material lies on the electrostatic mat.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub electrostatic_mat: bool,
    /// Whether the sheet's images are part of it; they come first.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub images: bool,
    pub layers: Vec<u8>,
    /// The lines of the run order it makes; empty for the earlier order, where
    /// a layer's operations stay together.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub work: Vec<WorkKey>,
}

/// What the machine does from one press of its button to the next: one run, or
/// two whose tools are fitted together, one in the carriage and one beside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolStep {
    pub runs: Vec<ToolRun>,
    /// The tools to fit before it: those that take another one's place, or
    /// that no earlier step used.
    pub fit: Vec<Tool>,
}

impl ToolStep {
    pub fn uses(&self, tool: Tool) -> bool {
        self.runs.iter().any(|run| run.tool == tool)
    }
    /// Whether the material lies on the electrostatic mat, the same for every
    /// run of a step.
    pub fn on_mat(&self) -> bool {
        self.runs.iter().any(|run| run.electrostatic_mat)
    }
    /// The blade this step needs in the multi-function carriage.
    pub fn carriage_tool(&self) -> Option<Tool> {
        (self.runs.iter().map(|run| run.tool)).find(|tool| tool.in_carriage())
    }
    /// What this step needs where the laser usually is.
    pub fn main_tool(&self) -> Tool {
        (self.runs.iter().map(|run| run.tool))
            .find(|tool| !tool.beside_carriage())
            .unwrap_or(Tool::Laser)
    }
}

impl Document {
    /// The tool a layer is made with.
    pub fn layer_tool(&self, layer: u8) -> Tool {
        self.layer(layer)
            .map(|entry| entry.tool)
            .filter(|tool| !tool.is_laser())
            .unwrap_or(self.tool)
    }
    /// Whether the material lies on the electrostatic mat for a layer. Always
    /// off for a tool that can't work there.
    pub fn layer_on_mat(&self, layer: u8) -> bool {
        self.layer_tool(layer).works_on_mat()
            && (self.electrostatic_mat
                || (self.layer(layer)).is_some_and(|entry| entry.electrostatic_mat))
    }
    /// Whether any of the output is made on the electrostatic mat; for the
    /// document of one step, whether all of it is.
    pub fn output_on_mat(&self) -> bool {
        self.tool_runs().iter().any(|run| run.electrostatic_mat)
    }
    /// The tool an object is made with.
    pub fn binding_tool(&self, binding: &VectorAssignment) -> Tool {
        self.layer_tool(binding.layer)
    }
    /// The same by id; images are laser work unless their layer prints.
    pub fn shape_tool(&self, id: u64) -> Tool {
        (self.vector_assignment(id).ok())
            .map(|binding| binding.layer)
            .or_else(|| self.image_print_layer(id))
            .map_or(Tool::Laser, |layer| self.layer_tool(layer))
    }
    /// The tool of all of `ids`, if they share one.
    pub fn common_tool(&self, ids: &[u64]) -> Option<Tool> {
        let mut tools = ids.iter().map(|id| self.shape_tool(*id));
        let first = tools.next()?;
        tools.all(|tool| tool == first).then_some(first)
    }
    /// A project saved when a sheet had one tool: every layer takes it. Such a
    /// sheet never burned its pictures, so they leave the job. One saved when
    /// the whole sheet was on the electrostatic mat or not gives that to every
    /// layer whose tool works there.
    pub fn adopt_sheet_tool(&mut self) {
        let tool = std::mem::take(&mut self.tool);
        if !tool.is_laser() {
            self.adopt_tool(tool);
        }
        if std::mem::take(&mut self.electrostatic_mat) {
            self.list_layers();
            for entry in &mut self.layers {
                entry.electrostatic_mat |= entry.tool.works_on_mat();
            }
        }
    }
    fn adopt_tool(&mut self, tool: Tool) {
        let images: Vec<u64> = (self.shapes.iter())
            .filter(|shape| matches!(shape, Shape::Bitmap { .. }))
            .map(Shape::id)
            .collect();
        self.set_output_ids(OutputScope::PRIMARY, &images, false);
        self.list_layers();
        for entry in self.layers.iter_mut().filter(|e| e.tool.is_laser()) {
            entry.tool = tool;
        }
    }
    /// Say whether the material lies on the electrostatic mat for `layer`, or
    /// for every layer whose tool works there.
    pub fn set_layer_mat(&mut self, layer: Option<u8>, on: bool) -> Result<(), DocumentError> {
        self.adopt_sheet_tool();
        self.list_layers();
        let mut found = false;
        let mut set = false;
        for entry in &mut self.layers {
            if layer.is_none_or(|layer| layer == entry.layer) {
                found = true;
                // Off holds whatever the tool, so that it does not come back
                // on with the next blade.
                if !on || entry.tool.works_on_mat() {
                    entry.electrostatic_mat = on;
                    set = true;
                }
            }
        }
        if !found {
            return Err("No objects are on that layer".into());
        }
        if on && !set {
            return Err("Only the fine-point blade, the cutting blade and the inkjet module work on the electrostatic mat".into());
        }
        Ok(())
    }
    /// Choose the tool of `layer`, or of every layer in use. Every tool's
    /// settings stay; open paths can't be filled by a pen, so they get Line.
    pub fn set_layer_tool(&mut self, layer: Option<u8>, tool: Tool) -> Result<(), DocumentError> {
        use crate::material_context::{FoilStyle, ProfileOrigin};
        self.adopt_sheet_tool();
        self.list_layers();
        let mut found = false;
        for entry in &mut self.layers {
            if layer.is_none_or(|layer| layer == entry.layer) {
                entry.tool = tool;
                if !tool.is_laser() {
                    // The one switch it has now says what it does.
                    entry.output &= entry.any_operation_on();
                }
                found = true;
            }
        }
        if !found {
            return Err("No objects are on that layer".into());
        }
        if !matches!(tool, Tool::Pen | Tool::HotFoilPen) {
            return Ok(());
        }
        let style = |settings: &mut VectorAssignment| match tool {
            Tool::Pen => settings.pen.settings.style,
            _ => settings.foil.settings.style,
        };
        for binding in &mut self.processing_settings {
            if layer.is_some_and(|layer| layer != binding.layer)
                || style(binding) != FoilStyle::Fill
                || !self.shapes.iter().any(|shape| {
                    shape.id() == binding.shape_id
                        && crate::engraving_geometry::shape_geometry(shape)
                            .is_ok_and(|geometry| !geometry.fill_eligible)
                })
            {
                continue;
            }
            if tool == Tool::Pen {
                binding.pen.settings.style = FoilStyle::Line;
                binding.pen.origin = ProfileOrigin::Custom;
            } else {
                binding.foil.settings.style = FoilStyle::Line;
                binding.foil.origin = ProfileOrigin::Custom;
            }
        }
        Ok(())
    }

    /// The tool all of this document's output needs; `None` when its layers
    /// use several. A document without output counts as laser work.
    pub fn sole_tool(&self) -> Option<Tool> {
        let laser = self.tool.is_laser() && self.layers.iter().all(|e| e.tool.is_laser());
        if laser {
            return Some(Tool::Laser);
        }
        match self.tool_runs().as_slice() {
            [] => Some(Tool::Laser),
            [run] => Some(run.tool),
            _ => None,
        }
    }
    /// Refuse laser work on a document whose output needs another tool. Its
    /// objects still have laser settings, so every laser compiler asks this.
    pub fn require_laser(&self) -> Result<(), DocumentError> {
        if self.sole_tool() == Some(Tool::Laser) {
            return Ok(());
        }
        let tool = (self.tool_runs().iter())
            .map(|run| run.tool)
            .find(|tool| !tool.is_laser())
            .unwrap_or(self.tool);
        Err(not_laser(tool))
    }
    /// Refuse laser settings for objects on another tool's layers.
    pub fn require_laser_objects(&self, ids: &[u64]) -> Result<(), DocumentError> {
        match (ids.iter().map(|id| self.shape_tool(*id))).find(|tool| !tool.is_laser()) {
            Some(tool) => Err(not_laser(tool)),
            None => Ok(()),
        }
    }
    /// The same for one layer.
    pub fn require_laser_layer(&self, layer: u8) -> Result<(), DocumentError> {
        match self.layer_tool(layer) {
            Tool::Laser => Ok(()),
            tool => Err(not_laser(tool)),
        }
    }

    /// The layers that go out, in the order of the work, split wherever the tool
    /// or the electrostatic mat changes.
    pub fn tool_runs(&self) -> Vec<ToolRun> {
        // A mask's own shape is not output, whichever layer it is on.
        let masked = self.masked().unwrap_or(Cow::Borrowed(self));
        if let Some(runs) = masked.line_runs() {
            return runs;
        }
        let layers = masked.shape_layers();
        let mut runs: Vec<ToolRun> = Vec::new();
        let output: Vec<&Shape> = masked.output_shapes(OutputScope::PRIMARY).collect();
        if output.iter().any(|shape| !layers.contains_key(&shape.id())) {
            runs.push(ToolRun {
                tool: Tool::Laser,
                electrostatic_mat: false,
                images: true,
                layers: Vec::new(),
                work: Vec::new(),
            });
        }
        for layer in (output.iter()).filter_map(|shape| layers.get(&shape.id())) {
            let tool = self.layer_tool(*layer);
            let electrostatic_mat = self.layer_on_mat(*layer);
            match runs.last_mut() {
                Some(run) if run.layers.contains(layer) => {}
                // Layers printed together are one picture, so with one setting.
                Some(run)
                    if run.tool == tool
                        && run.electrostatic_mat == electrostatic_mat
                        && (!tool.prints()
                            || run
                                .layers
                                .iter()
                                .all(|other| self.layer_ink(*other) == self.layer_ink(*layer))) =>
                {
                    run.layers.push(*layer);
                }
                _ => runs.push(ToolRun {
                    tool,
                    electrostatic_mat,
                    images: false,
                    layers: vec![*layer],
                    work: Vec::new(),
                }),
            }
        }
        runs
    }
    /// The job as the machine can do it, in the order of the work.
    /// A step holds at most one run on each side of the head, a print is a step
    /// of its own, and the electrostatic mat is never moved within a step.
    pub fn tool_steps(&self) -> Vec<ToolStep> {
        let mut steps: Vec<ToolStep> = Vec::new();
        for run in self.tool_runs() {
            let joins = steps.last().is_some_and(|step| {
                let made = |run: &ToolRun| (run.tool, run.electrostatic_mat);
                step.runs.len() == 1 && share_step(made(&step.runs[0]), made(&run))
            });
            if joins {
                steps.last_mut().expect("just seen").runs.push(run);
            } else {
                steps.push(ToolStep {
                    runs: vec![run],
                    fit: Vec::new(),
                });
            }
        }
        // What was last fitted in the carriage's place, and beside it.
        let mut fitted = [None; 2];
        for step in &mut steps {
            for run in &step.runs {
                let side = usize::from(run.tool.beside_carriage());
                if fitted[side].replace(run.tool) != Some(run.tool) {
                    step.fit.push(run.tool);
                }
            }
            // A pen or the fine-point blade alone works beside the laser.
            if step.runs.iter().all(|run| run.tool.beside_carriage())
                && fitted[0].is_some_and(|tool| !tool.is_laser())
            {
                fitted[0] = Some(Tool::Laser);
                step.fit.push(Tool::Laser);
            }
        }
        steps
    }
    /// Whether the job burns with the laser while the material may lie on a
    /// blade's mat, which the laser can damage or make give off fumes. A layer
    /// kept out of the job counts: its material is still on the mat.
    pub fn laser_over_mat(&self) -> bool {
        (self.layers.iter())
            .any(|entry| entry.tool.is_blade() && self.layer_has_objects(entry.layer))
            && self.tool_runs().iter().any(|run| run.tool.is_laser())
    }
    /// Only what `runs` make: every other layer and image is left out.
    pub fn for_runs(&self, runs: &[ToolRun]) -> Cow<'_, Self> {
        if self.tool_runs() == runs {
            return Cow::Borrowed(self);
        }
        let mut next = self.clone();
        next.adopt_sheet_tool();
        next.list_layers();
        let lines: Vec<WorkKey> = runs.iter().flat_map(|run| &run.work).copied().collect();
        if lines.is_empty() {
            for entry in &mut next.layers {
                entry.output &= runs.iter().any(|run| run.layers.contains(&entry.layer));
            }
        } else {
            next.keep_lines(lines);
        }
        if !runs.iter().any(|run| run.images) {
            // Printed images follow their layer.
            let images: Vec<u64> = (next.shapes.iter())
                .filter(|shape| matches!(shape, Shape::Bitmap { .. }))
                .map(Shape::id)
                .filter(|id| next.image_print_layer(*id).is_none())
                .collect();
            next.set_output_ids(OutputScope::PRIMARY, &images, false);
        }
        Cow::Owned(next)
    }
}

/// Whether the machine can hold both at once, each given with whether its
/// material lies on the electrostatic mat: one in the carriage, one beside it.
pub(crate) fn share_step((one, mat): (Tool, bool), (other, other_mat): (Tool, bool)) -> bool {
    !one.prints()
        && !other.prints()
        && mat == other_mat
        && one.beside_carriage() != other.beside_carriage()
}

fn not_laser(tool: Tool) -> DocumentError {
    format!(
        "This layer uses the {}. Choose the Laser tool for it first.",
        tool.label().to_lowercase()
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Squares on layers 1, 2, 3 … made with `tools`.
    fn sheet(tools: &[Tool]) -> Document {
        let mut document = Document::default();
        for (index, tool) in tools.iter().enumerate() {
            let id = index as u64 + 1;
            document.shapes.push(
                serde_json::from_value(serde_json::json!({
                    "kind":"rectangle","id":id,"x":20. * id as f64,"y":10.,"width":10.,"height":10.
                }))
                .unwrap(),
            );
            let mut binding = VectorAssignment::defaults(id);
            binding.layer = id as u8;
            document.processing_settings.push(binding);
            document.list_layers();
            document.set_layer_tool(Some(id as u8), *tool).unwrap();
        }
        document.validate().unwrap();
        document
    }
    fn steps(tools: &[Tool]) -> Vec<(Vec<Vec<u8>>, Vec<Tool>)> {
        (sheet(tools).tool_steps().into_iter())
            .map(|step| {
                (
                    step.runs.into_iter().map(|run| run.layers).collect(),
                    step.fit,
                )
            })
            .collect()
    }

    #[test]
    fn layers_next_to_each_other_share_a_step_when_their_tools_fit_together() {
        use Tool::*;
        assert_eq!(
            steps(&[Laser, Laser, FineBlade]),
            [(vec![vec![1, 2], vec![3]], vec![Laser, FineBlade])]
        );
        // The accessory side holds one tool, and so does the carriage.
        assert_eq!(
            steps(&[FineBlade, Pen]),
            [(vec![vec![1]], vec![FineBlade]), (vec![vec![2]], vec![Pen])]
        );
        assert_eq!(
            steps(&[Laser, CuttingBlade, FineBlade]),
            [
                (vec![vec![1]], vec![Laser]),
                (vec![vec![2], vec![3]], vec![CuttingBlade, FineBlade]),
            ]
        );
        // The order is the owner's; back on a fitted tool needs no change.
        assert_eq!(
            steps(&[Laser, FineBlade, Laser]),
            [
                (vec![vec![1], vec![2]], vec![Laser, FineBlade]),
                (vec![vec![3]], vec![]),
            ]
        );
        assert_eq!(
            steps(&[Laser, CuttingBlade, Laser])[2],
            (vec![vec![3]], vec![Laser])
        );
        assert!(sheet(&[]).tool_steps().is_empty());
        // The carriage goes back out before a pen works alone.
        assert_eq!(
            steps(&[CuttingBlade, FineBlade, Pen])[1],
            (vec![vec![3]], vec![Pen, Laser])
        );
    }

    #[test]
    fn a_layers_objects_stay_in_one_run_wherever_they_are_in_the_document() {
        let mut document = sheet(&[Tool::Laser, Tool::Pen, Tool::Laser]);
        document.processing_settings[2].layer = 1;
        document.list_layers();
        let runs = document.tool_runs();
        let layers: Vec<_> = runs.iter().map(|run| run.layers.clone()).collect();
        assert_eq!(layers, [[1], [2]]);
        // Putting the pen first is the owner's choice and is kept.
        document.layers.sort_by_key(|entry| entry.layer != 2);
        let first = &document.tool_runs()[0];
        assert_eq!((first.tool, first.layers.as_slice()), (Tool::Pen, &[2][..]));
    }

    #[test]
    fn the_laser_over_a_mat_is_noticed_even_when_the_blade_stays_out_of_the_job() {
        let mut document = sheet(&[Tool::Laser, Tool::FineBlade]);
        assert!(document.laser_over_mat());
        document.layers[1].output = false;
        assert!(document.laser_over_mat());
        document.layers[1].output = true;
        document.layers[0].output = false;
        assert!(!document.laser_over_mat());
        assert!(!sheet(&[Tool::Laser, Tool::Pen]).laser_over_mat());
    }

    #[test]
    fn another_mat_setting_is_another_step_and_the_order_stays() {
        use Tool::*;
        let mut document = sheet(&[FineBlade, FineBlade, FineBlade, CuttingBlade, Laser]);
        for layer in [1, 3, 4] {
            document.set_layer_mat(Some(layer), true).unwrap();
        }
        let steps = document.tool_steps();
        let made: Vec<_> = (steps.iter())
            .map(|step| {
                let layers: Vec<u8> = step.runs.iter().flat_map(|r| r.layers.clone()).collect();
                (layers, step.on_mat(), step.fit.clone())
            })
            .collect();
        assert_eq!(
            made,
            [
                (vec![1], true, vec![FineBlade]),
                (vec![2], false, vec![]),
                // Both tools work on the mat, so they share a step there.
                (vec![3, 4], true, vec![CuttingBlade]),
                (vec![5], false, vec![Laser]),
            ]
        );
        // Each step's document knows its own setting.
        for step in &steps {
            let only = document.for_runs(&step.runs);
            assert_eq!(only.tool_runs(), step.runs);
            assert_eq!(only.output_on_mat(), step.on_mat());
        }
        // The same setting everywhere takes no step more than the tools do.
        document.set_layer_mat(None, false).unwrap();
        assert_eq!(document.tool_steps().len(), 1 + 1);
    }

    #[test]
    fn the_mat_is_off_for_every_tool_that_cannot_work_there() {
        use Tool::*;
        let mut document = sheet(&[CuttingBlade]);
        document.set_layer_mat(Some(1), true).unwrap();
        for tool in Tool::ALL {
            document.set_layer_tool(Some(1), tool).unwrap();
            let expected = matches!(tool, FineBlade | CuttingBlade | Inkjet);
            assert_eq!(document.layer_on_mat(1), expected, "{tool:?}");
            let mut other = sheet(&[tool]);
            assert_eq!(other.set_layer_mat(Some(1), true).is_ok(), expected);
            assert_eq!(other.set_layer_mat(None, true).is_ok(), expected);
            other.set_layer_mat(Some(1), false).unwrap();
        }
        // Back on the blade, the layer has the setting it was given.
        document.set_layer_tool(Some(1), CuttingBlade).unwrap();
        assert!(document.layer_on_mat(1));
        // Turned off while it had another tool, it stays off.
        document.set_layer_tool(Some(1), Pen).unwrap();
        document.set_layer_mat(None, false).unwrap();
        document.set_layer_tool(Some(1), CuttingBlade).unwrap();
        assert!(!document.layer_on_mat(1));
        assert!(document.set_layer_mat(Some(9), true).is_err());
    }

    #[test]
    fn an_older_sheet_gives_its_mat_to_the_layers_that_can_take_it() {
        use Tool::*;
        let mut old = sheet(&[Laser, FineBlade, Pen, CuttingBlade, RotaryBlade]);
        let without = serde_json::to_vec(&old).unwrap();
        old.electrostatic_mat = true;
        let opened = Document::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(!opened.electrostatic_mat);
        let on: Vec<u8> = (opened.layers.iter())
            .filter(|entry| entry.electrostatic_mat)
            .map(|entry| entry.layer)
            .collect();
        assert_eq!(on, [2, 4]);
        // Saved and opened again it stays; a layer without it says nothing.
        let json = serde_json::to_value(&opened).unwrap();
        assert_eq!(json["layers"][1]["electrostatic_mat"], true);
        assert!(json["layers"][0].get("electrostatic_mat").is_none());
        assert!(json.get("electrostatic_mat").is_none());
        let again = Document::from_json(&serde_json::to_vec(&opened).unwrap()).unwrap();
        assert_eq!(again, opened);
        let off = Document::from_json(&without).unwrap();
        assert!(!off.layers.iter().any(|entry| entry.electrostatic_mat));
        // Saved with one tool and one mat for the whole sheet.
        let mut older = sheet(&[Laser, Laser]);
        (older.tool, older.electrostatic_mat) = (FineBlade, true);
        let opened = Document::from_json(&serde_json::to_vec(&older).unwrap()).unwrap();
        assert!(opened.layers.iter().all(|entry| entry.on_mat()));
    }

    #[test]
    fn a_run_holds_only_its_own_layers() {
        use Tool::*;
        let document = sheet(&[Laser, Pen, Laser]);
        assert_eq!(document.sole_tool(), None);
        assert!(document.require_laser().is_err());
        let runs = document.tool_runs();
        for run in &runs {
            let only = document.for_runs(std::slice::from_ref(run));
            assert_eq!(only.sole_tool(), Some(run.tool));
            assert_eq!(only.require_laser().is_ok(), run.tool == Laser);
            let ids: Vec<_> = (only.output_shapes(OutputScope::PRIMARY))
                .map(|shape| shape.id() as u8)
                .collect();
            assert_eq!(ids, run.layers);
        }
        assert!(matches!(document.for_runs(&runs), Cow::Borrowed(_)));
    }

    #[test]
    fn an_older_sheet_gives_its_tool_to_every_layer() {
        let mut old = sheet(&[Tool::Laser, Tool::Laser]);
        old.tool = Tool::FineBlade;
        let json = serde_json::to_vec(&old).unwrap();
        let opened = Document::from_json(&json).unwrap();
        assert!(opened.tool.is_laser());
        assert!(opened.layers.iter().all(|e| e.tool == Tool::FineBlade));
        // One that never listed its layers too; a laser sheet stays as it was.
        old.layers.clear();
        for binding in &mut old.processing_settings {
            binding.layer = 1;
        }
        let opened = Document::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(opened.shape_tool(1), Tool::FineBlade);
        old.tool = Tool::Laser;
        let opened = Document::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(opened, old);
    }

    #[test]
    fn switching_a_layers_tool_keeps_every_tools_settings() {
        let mut document = sheet(&[Tool::Laser, Tool::Laser]);
        document.processing_settings[0].blade.settings.pressure_g = 222;
        document.processing_settings[0].score.settings.power_percent = 33.;
        let before = document.processing_settings.clone();
        for tool in Tool::ALL.into_iter().chain([Tool::Laser]) {
            document.set_layer_tool(Some(1), tool).unwrap();
            assert_eq!(document.layer_tool(2), Tool::Laser);
        }
        assert_eq!(document.processing_settings, before);
        assert!(document.set_layer_tool(Some(9), Tool::Pen).is_err());
    }
}

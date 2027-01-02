//! Random edits in random order, and what must hold after every one: nothing
//! is lost by undo, saving or copying a sheet, arrays stay in line, and the
//! job burns exactly the objects and powers the cut list says.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{
        MaterialCategory, PlanarJobContext, PlanarJobError, PlanarSetupProfile,
        prepare_ordinary_planar_job,
    },
    material_context::VectorOperation,
    model::{Document, Shape},
    output::OutputScope,
    score::PlanarTranslation,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % sides as u64) as usize
    }
    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len())]
    }
    fn within(&mut self, from: f64, to: f64) -> f64 {
        let v = from + (to - from) * self.roll(1001) as f64 / 1000.;
        (v * 100.).round() / 100.
    }
}

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
fn shapes(ids: &[u64]) -> Value {
    (ids.iter())
        .map(|id| json!({"kind":"shape","id":id}))
        .collect()
}

/// A random edit: its action and arguments.
fn edit(d: &mut Dice, c: &Controller) -> (&'static str, Value) {
    let document = c.document();
    let ids: Vec<u64> = document.shapes.iter().map(Shape::id).collect();
    let count = document.shapes.len();
    if count < 3 || (count < 30 && d.roll(9) == 0) {
        let (x, y) = (d.within(10., 200.), d.within(10., 200.));
        return match d.roll(5) {
            0 => (
                "add_ellipse",
                json!({"x":x,"y":y,"width":d.within(8., 40.),"height":d.within(8., 40.)}),
            ),
            1 => (
                "add_text",
                json!({"spec":{"text":d.one(&["{serial}", "BO", "A{serial}"]),"font":{"family":"Lato"},
                "font_size_pt":40,"variables":{"serial_start":5}},
                "placement":{"center_x_mm":x + 20.,"baseline_y_mm":y + 20.}}),
            ),
            2 => (
                "add_path",
                json!({"points":[{"x":x,"y":y},{"x":x + 30.,"y":y + 5.},{"x":x + 10.,"y":y + 25.},{"x":x,"y":y}]}),
            ),
            _ => (
                "add_rectangle",
                json!({"x":x,"y":y,"width":d.within(8., 60.),"height":d.within(8., 60.)}),
            ),
        };
    }
    let mut some: Vec<u64> = Vec::new();
    for _ in 0..1 + d.roll(4) {
        let id = d.one(&ids);
        if !some.contains(&id) {
            some.push(id);
        }
    }
    if d.roll(5) == 0 {
        some = ids.clone();
    }
    if d.roll(4) == 0
        && let Some(array) = document.arrays.first()
    {
        some = array.members();
    }
    let targets = shapes(&some);
    let one = some[0];
    let layer = |d: &mut Dice| -> u8 {
        let used: Vec<u8> = document
            .processing_settings
            .iter()
            .map(|a| a.layer)
            .collect();
        if used.is_empty() { 1 } else { d.one(&used) }
    };
    match d.roll(51) {
        48 | 49 => (
            "set_print_colours",
            json!({"targets":targets,"fill":d.one(&["none", "#FF8000"]),"line":d.one(&["none", "#0000FF"]),"line_width_mm":1}),
        ),
        50 => (
            "set_images_printed",
            json!({"targets":targets,"printed":d.roll(3) != 0}),
        ),
        45..=47 => {
            let tools = [
                "laser",
                "laser",
                "fine_blade",
                "pen",
                "cutting_blade",
                "inkjet",
            ];
            let layer = layer(d);
            if d.roll(3) == 0 {
                let on = d.roll(3) != 0;
                return ("set_tool", json!({"layer":layer,"electrostatic_mat":on}));
            }
            ("set_tool", json!({"tool":d.one(&tools),"layer":layer}))
        }
        39 | 40 => ("apply_user_recipe", json!({"id":1})),
        41 | 42 => ("update_user_recipe", material(d)),
        43 | 44 => ("update_layer_material", json!({"layer":layer(d)})),
        37 => ("save_layer_default", json!({"layer":layer(d)})),
        38 => ("reset_layer", json!({"layer":layer(d)})),
        34 => (
            "add_line",
            json!({"x":d.within(20., 200.),"y":d.within(20., 200.)}),
        ),
        35 | 36 => {
            let lines: Vec<u64> = (document.shapes.iter())
                .filter(|s| matches!(s, Shape::Line { .. }))
                .map(Shape::id)
                .collect();
            let Some(&line) = lines.first() else {
                return ("move_layer", json!({"layer":layer(d),"position":0}));
            };
            some.retain(|id| *id != line);
            some.push(line);
            match d.roll(2) {
                0 => (
                    "mirror_targets",
                    json!({"targets":shapes(&some),"line":line,"copy":d.roll(2) == 0}),
                ),
                _ => (
                    "array_targets",
                    json!({"targets":shapes(&some),"layout":{"kind":"path","path":line,"copies":3,"rotate_copies":d.roll(2) == 0}}),
                ),
            }
        }
        0 => (
            "translate_targets",
            json!({"targets":targets,"delta_x":d.within(-30., 30.),"delta_y":d.within(-30., 30.)}),
        ),
        1 => (
            "rotate_targets",
            json!({"targets":targets,"degrees":d.one(&[90., 45., 180., 12.5])}),
        ),
        2 => (
            "resize_targets",
            json!({"targets":targets,"width":d.within(8., 90.),"height":d.within(8., 90.),"lock_aspect":d.roll(2) == 0}),
        ),
        3 => (
            "skew_targets",
            json!({"targets":targets,"horizontal_degrees":d.within(-30., 30.),"vertical_degrees":0}),
        ),
        4 => (
            "flip_targets",
            json!({"targets":targets,"axis":d.one(&["horizontal", "vertical"])}),
        ),
        5 => (
            "set_corner_radius",
            json!({"targets":targets,"radius":d.within(0., 5.)}),
        ),
        6 | 7 => {
            let layout = match d.roll(3) {
                0 => {
                    json!({"kind":"circular","copies":2 + d.roll(4),"rotate_copies":d.roll(2) == 0,"center":{"x":120,"y":120}})
                }
                _ => {
                    json!({"kind":"grid","columns":1 + d.roll(3),"rows":1 + d.roll(3),"x_spacing":2,"y_spacing":3})
                }
            };
            (
                if d.roll(2) == 0 {
                    "array_targets"
                } else {
                    "edit_array"
                },
                json!({"targets":targets,"layout":layout}),
            )
        }
        8 => ("release_array", json!({"targets":targets})),
        9 | 10 => (
            "make_clipping_mask",
            json!({"targets":targets,"mask":one,"outside":d.roll(2) == 0}),
        ),
        11 => ("release_clipping_mask", json!({"targets":targets})),
        12 => (
            "set_power_scale",
            json!({"targets":targets,"percent":d.one(&[50., 80., 100., 150.])}),
        ),
        13 => (
            "set_targets_output",
            json!({"targets":targets,"scope":OutputScope::PRIMARY,"enabled":d.roll(3) == 0}),
        ),
        14 => (
            "set_object_state",
            json!({"targets":targets,"hidden":d.roll(3) == 0}),
        ),
        15 | 16 => (
            "set_targets_layer",
            json!({"targets":targets,"layer":1 + d.roll(6)}),
        ),
        17 | 18 => (
            "add_layer_operation",
            json!({"layer":layer(d),"operation":d.one(&["score", "cut", "fill"])}),
        ),
        19 => (
            "remove_layer_operation",
            json!({"layer":layer(d),"number":1 + d.roll(2)}),
        ),
        20 => (
            "move_layer_operation",
            json!({"layer":layer(d),"number":1 + d.roll(2),"to":1 + d.roll(2)}),
        ),
        21 => {
            let on = d.roll(2) == 0;
            let patch = match d.roll(6) {
                0 => json!({"tabs_enabled":on,"tab_count":3,"tab_size_mm":0.8}),
                1 => json!({"perforation_enabled":on}),
                2 => json!({"shared_edges_enabled":on}),
                3 => json!({"leads_enabled":on}),
                4 => json!({"overcut_enabled":on,"overcut_mm":1}),
                _ => json!({"kerf_enabled":on,"kerf_distance_mm":0.1}),
            };
            ("set_layer", json!({"layer":layer(d),"cut":patch}))
        }
        22 => {
            let kind = d.one(&["score", "cut", "fill"]);
            let mut edit = json!({"layer":layer(d),"number":1 + d.roll(2),"operation":kind,"output":d.roll(4) != 0});
            edit[kind] = json!({"power_percent":10 + d.roll(80),"passes":1 + d.roll(3)});
            ("set_layer", edit)
        }
        23 if d.roll(2) == 0 => (
            "customise_targets",
            json!({"targets":targets,"customise":d.roll(2) == 0}),
        ),
        23 => (
            "patch_targets_process_settings",
            json!({"targets":targets,"mode":d.one(&["score", "cut"]),"patch":{"power_percent":10 + d.roll(80)}}),
        ),
        24 => ("duplicate_targets", json!({"targets":targets})),
        25 => ("group_targets", json!({"targets":targets})),
        26 => match document.groups.first() {
            Some(g) => (
                "ungroup_targets",
                json!({"targets":[{"kind":"group","id":g.id}]}),
            ),
            None => ("delete_targets", json!({"targets":shapes(&some[..1])})),
        },
        27 => ("delete_targets", json!({"targets":shapes(&some[..1])})),
        28 => (
            "warp_targets",
            json!({"targets":targets,"warp":{"kind":"perspective","corners":[[0.2, 0.], [0., 0.1], [0., 0.], [-0.1, 0.]]}}),
        ),
        29 => ("release_warp", json!({"targets":targets})),
        30 => {
            let (x, y, w, h) = document
                .shapes
                .iter()
                .find(|s| s.id() == one)
                .unwrap()
                .bounds();
            let points = json!([{"x":x + w * 0.3,"y":y}, {"x":x + w,"y":y + h * 0.6}]);
            (
                d.one(&["set_hand_tabs", "set_start_points"]),
                json!({"id":one,"points":points}),
            )
        }
        31 => {
            let turn = d.within(-0.2, 0.2);
            let (s, co) = turn.sin_cos();
            let (x, y) = (d.within(20., 40.), d.within(20., 40.));
            (
                "align_to_marks",
                json!({"design":[{"x":30,"y":30},{"x":130,"y":30}],
                "measured":[{"x":x,"y":y},{"x":x + 101. * co,"y":y + 101. * s}],"scale":d.roll(2) == 0}),
            )
        }
        32 => (
            "nest_targets",
            json!({"targets":targets,"spacing_mm":1,"rotate":true}),
        ),
        _ => match d.roll(4) {
            0 => (
                "bolden_targets",
                json!({"targets":targets,"distance_mm":0.3}),
            ),
            1 => ("advance_text_variables", json!({"by":1})),
            2 => (
                "combine_targets",
                json!({"targets":targets,"operation":"subtract"}),
            ),
            _ => match d.roll(4) {
                0 => (
                    "set_run_order",
                    json!({"mode":d.one(&["automatic", "manual"])}),
                ),
                1 => (
                    "move_run_order_line",
                    json!({"line":1 + d.roll(3),"object":1 + d.roll(8),"to":1 + d.roll(3)}),
                ),
                2 => (
                    "move_run_order_line",
                    json!({"line":1 + d.roll(4),"to":1 + d.roll(4)}),
                ),
                _ => ("move_layer", json!({"layer":layer(d),"position":0})),
            },
        },
    }
}

fn same_place(a: &Shape, b: &Shape) -> bool {
    let (a, b) = (a.bounds(), b.bounds());
    [(a.0, b.0), (a.1, b.1), (a.2, b.2), (a.3, b.3)]
        .iter()
        .all(|(a, b)| (a - b).abs() < 1e-3)
}

/// Every copy still in an array is its source where the layout puts it, with
/// the source's settings.
fn check_arrays(document: &Document) {
    for array in &document.arrays {
        let maps = lasercraft::controller::array_maps(document, array).unwrap();
        assert_eq!(maps.len(), array.copies.len(), "array {}", array.id);
        for (map, copy) in maps.iter().zip(&array.copies) {
            for (source, copy) in array.source.iter().zip(copy) {
                let Some(copy) = copy else { continue };
                let find = |id: u64| document.shapes.iter().find(|s| s.id() == id).unwrap();
                let counts = matches!(find(*source), Shape::Text { spec, .. } if spec.text.contains("{serial}"));
                if !counts {
                    let mut moved = find(*source).clone();
                    moved.retransform(*map).unwrap();
                    assert!(
                        same_place(&moved, find(*copy)),
                        "copy {copy} of {source}: {:?} instead of {:?}",
                        find(*copy).bounds(),
                        moved.bounds()
                    );
                }
                if matches!(find(*source), Shape::Bitmap { .. }) {
                    continue;
                }
                let settings = |id: u64| {
                    let mut own = document.vector_assignment(id).unwrap().clone();
                    own.shape_id = 0;
                    (own, document.power_scale(id))
                };
                assert_eq!(
                    settings(*source),
                    settings(*copy),
                    "copy {copy} of {source}"
                );
                let (own, _) = settings(*source);
                for placed in [&own.hand_tabs, &own.start_points] {
                    let there = lasercraft::hand_tabs::positions(find(*copy), placed);
                    let here = lasercraft::hand_tabs::positions(find(*source), placed);
                    for (from, to) in here.iter().zip(&there) {
                        let from = *map * kurbo::Point::new(from.x, from.y);
                        assert!(
                            counts || (from.x - to.x).hypot(from.y - to.y) < 1e-3,
                            "a tab of copy {copy} is at {to:?} instead of {from:?}"
                        );
                    }
                }
            }
        }
    }
}

type Burned = BTreeMap<u64, BTreeSet<u32>>;
/// The powers, in tenths of a percent, each object is burned at.
fn burned(document: &Document) -> Result<(Burned, String), PlanarJobError> {
    let job = prepare_ordinary_planar_job(document, context())?;
    let mut found = Burned::new();
    let owners: BTreeMap<usize, u64> = (job.motion_line_metadata.iter())
        .map(|line| (line.line_number as usize, line.object_id))
        .collect();
    let mut power = 0f64;
    for (number, text) in job.gcode.lines().enumerate() {
        if !text.starts_with("G1") {
            continue;
        }
        if let Some((_, rest)) = text.split_once('S') {
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(rest.len());
            power = rest[..end].parse::<f64>().unwrap();
        }
        if power > 0.
            && let Some(id) = owners.get(&(number + 1))
        {
            found.entry(*id).or_default().insert(power.round() as u32);
        }
    }
    Ok((found, job.gcode))
}

/// The powers the cut list gives each object, worked out here from the
/// project alone.
fn expected(document: &Document) -> Burned {
    let mut powers = Burned::new();
    let masks: BTreeSet<u64> = document.clip_masks.iter().map(|clip| clip.mask).collect();
    for shape in &document.shapes {
        let id = shape.id();
        if masks.contains(&id)
            || document.is_hidden(id)
            || !document.output_enabled(OutputScope::PRIMARY, id)
        {
            continue;
        }
        let tenths = |percent: f64| {
            let scaled = lasercraft::power_scale::scaled(percent, document.power_scale(id));
            (scaled * 10.).round() as u32
        };
        if let Shape::Bitmap { engrave, .. } = shape {
            // A printed picture is not the laser's: it must not burn.
            if document.image_print_layer(id).is_none() {
                powers.insert(id, [tenths(engrave.power_percent)].into());
            }
            continue;
        }
        let own = document.vector_assignment(id).unwrap();
        let layer = document.layer(own.layer);
        if layer.is_some_and(|l| !l.output) {
            continue;
        }
        let mut operations = Vec::new();
        match layer.filter(|l| !l.more.is_empty()) {
            Some(layer) => {
                if layer.first_output || (!own.follow_layer && layer.more.iter().any(|o| o.output))
                {
                    operations.push(own.clone());
                }
                if own.follow_layer {
                    operations.extend(
                        layer
                            .more
                            .iter()
                            .filter(|o| o.output)
                            .map(|o| o.settings.clone()),
                    );
                }
            }
            None => operations.push(own.clone()),
        }
        let mut set = BTreeSet::new();
        for operation in operations {
            set.extend(match operation.active_operation {
                VectorOperation::Score => vec![tenths(operation.score.settings.power_percent)],
                VectorOperation::Fill => vec![tenths(operation.fill.settings.power_percent)],
                VectorOperation::Cut => vec![tenths(operation.cut.settings.power_percent)],
                VectorOperation::Info => vec![],
            });
        }
        if !set.is_empty() {
            powers.insert(id, set);
        }
    }
    powers
}

/// Each tool alone: the laser burns its own layers and no other, and another
/// tool follows only its own.
fn check_tools(document: &Document) {
    let runs = document.tool_runs();
    // What is shown is what the runs do, and the automatic order cuts last.
    let plan = document.work_plan();
    if document.follows_run_order() {
        let shown: Vec<_> = plan.lines.iter().map(|line| line.key).collect();
        let done: Vec<_> = runs.iter().flat_map(|run| run.work.clone()).collect();
        assert_eq!(shown, done);
    }
    if plan.mode == lasercraft::run_order::RunOrderMode::Automatic {
        assert!(plan.lines.iter().is_sorted_by_key(|line| line.cuts()));
    }
    let laser: Vec<_> = (runs.iter().filter(|run| run.tool.is_laser()))
        .cloned()
        .collect();
    let laser = document.for_runs(&laser);
    check_job(&laser);
    check_preview(&laser);
    check_frame(&laser);
    for run in runs.iter().filter(|run| !run.tool.is_laser()) {
        let only = document.for_runs(std::slice::from_ref(run));
        let laser = lasercraft::processing::compile_processing_document(
            &only,
            PlanarTranslation::document_coordinates(),
        );
        assert!(laser.is_err(), "the laser took a layer of {run:?}");
        if let Ok(paths) = lasercraft::foil::accessory_paths(&only) {
            for (id, _) in paths {
                let layer = document.vector_assignment(id).unwrap().layer;
                assert!(run.layers.contains(&layer), "#{id} is not in {run:?}");
            }
        }
    }
}

fn check_job(document: &Document) {
    if (document.for_output().unwrap().validate_for_processing())
        .is_err_and(|e| e.to_string().contains("off the bed"))
    {
        return;
    }
    let expected = expected(document);
    let (found, _) = match burned(document) {
        Ok(found) => found,
        Err(error) => {
            // A refusal burns nothing wrong; it must only be a known one.
            let text = format!("{error:?}");
            let known = [
                "EmptyDocument",
                "NothingOnBed",
                "OutsideBed",
                "Fill",
                "TooLarge",
                "Resource",
                "ClipMask",
                "TooDetailed",
                "OffBed",
                // Manual order: an object added later has no place in it.
                "InvalidPlanningKeys",
            ];
            assert!(known.iter().any(|k| text.contains(k)), "{text}");
            assert!(!text.contains("ClipMask"), "{text}");
            return;
        }
    };
    let clipped: BTreeSet<u64> = (document.clip_masks.iter())
        .flat_map(|clip| clip.members.clone())
        .collect();
    let shares = (document.processing_settings.iter())
        .any(|a| a.cut.settings.cut_options.shared_edges_enabled)
        || (document.layers.iter()).any(|l| {
            l.more
                .iter()
                .any(|o| o.settings.cut.settings.cut_options.shared_edges_enabled)
        });
    // A turned picture has soft edges, burned with less.
    let picture = |id: u64| {
        let shape = document.shapes.iter().find(|s| s.id() == id);
        matches!(shape, Some(Shape::Bitmap { .. }))
    };
    let mut found = found;
    for (id, powers) in &mut found {
        if picture(*id) {
            powers.retain(|power| expected.get(id).is_none_or(|w| w.last() <= Some(power)));
        }
    }
    for (id, powers) in &found {
        let wanted = expected
            .get(id)
            .unwrap_or_else(|| panic!("object {id} must not burn"));
        assert!(
            powers.is_subset(wanted),
            "object {id}: {powers:?} instead of {wanted:?}"
        );
    }
    for (id, wanted) in &expected {
        let shape = document.shapes.iter().find(|s| s.id() == *id).unwrap();
        let (x, y, w, h) = shape.bounds();
        let inside = x > 0.5 && y > 0.5 && x + w < 299. && y + h < 299. && w > 3. && h > 3.;
        if inside && !clipped.contains(id) && !shares {
            assert_eq!(found.get(id), Some(wanted), "object {id}");
        }
    }
}

/// The length burned by the cuts and scores of each object at each power, in
/// mm, from the lines of the job and as Preview draws it.
fn check_preview(document: &Document) {
    let Ok(job) = lasercraft::job::prepare_planar_job(document, context()) else {
        return;
    };
    let Ok(preview) = lasercraft::processing::compile_processing_document(
        document,
        PlanarTranslation::explicit_offline(0., 0.),
    ) else {
        // Preview says so for a sheet with pictures.
        return;
    };
    let mut drawn: BTreeMap<u64, f64> = BTreeMap::new();
    let passes: BTreeMap<u64, u8> = (preview.items.iter())
        .map(|item| (item.source.id(), item.settings.passes))
        .collect();
    let mut vectors = BTreeSet::new();
    for cut in lasercraft::shared_edges::cut_preview(&preview).unwrap() {
        let length: f64 = (cut.cut.iter().flat_map(|line| line.windows(2)))
            .map(|e| (e[1].x - e[0].x).hypot(e[1].y - e[0].y))
            .sum();
        let id = lasercraft::layer_operations::source_id(cut.object_id);
        *drawn.entry(id).or_default() += length * f64::from(passes[&cut.object_id]);
        vectors.insert(id);
    }
    let owners: BTreeMap<usize, (u64, bool)> = (job.motion_line_metadata.iter())
        .map(|line| {
            (
                line.line_number as usize,
                (line.object_id, line.row_index.is_none()),
            )
        })
        .collect();
    let (mut at, mut power) = ((0f64, 0f64), 0f64);
    let mut emitted: BTreeMap<u64, f64> = BTreeMap::new();
    for (number, text) in job.gcode.lines().enumerate() {
        if !(text.starts_with("G1") || text.starts_with("G0")) {
            continue;
        }
        let word = |letter: char| -> Option<f64> {
            let rest = &text[text.find(letter)? + 1..];
            let end = rest
                .find(|c: char| c.is_ascii_alphabetic())
                .unwrap_or(rest.len());
            rest[..end].parse().ok()
        };
        power = word('S').unwrap_or(power);
        let to = (word('X').unwrap_or(at.0), word('Y').unwrap_or(at.1));
        if text.starts_with("G1")
            && power > 0.
            && let Some((id, true)) = owners.get(&(number + 1))
        {
            *emitted.entry(*id).or_default() += (to.0 - at.0).hypot(to.1 - at.1);
        }
        at = to;
    }
    for id in vectors {
        let (drawn, emitted) = (drawn[&id], emitted.get(&id).copied().unwrap_or_default());
        assert!(
            (drawn - emitted).abs() < 0.05 + drawn * 1e-3,
            "Preview draws {drawn} mm of object {id}, the job burns {emitted} mm"
        );
    }
}

/// The frame holds everything the job burns, but for what the Cut options
/// add outside the artwork; Process opens the job; and construction lines are
/// in neither.
fn check_frame(document: &Document) {
    let Ok(job) = prepare_ordinary_planar_job(document, context()) else {
        return;
    };
    let mut lined = document.clone();
    lined.construction.lines = vec![
        lasercraft::construction::ConstructionLine::vertical(150.),
        lasercraft::construction::ConstructionLine::horizontal(150.),
    ];
    let with_lines = prepare_ordinary_planar_job(&lined, context()).unwrap();
    assert_eq!(with_lines.gcode, job.gcode, "construction lines");
    let (observation, input) = ("a".repeat(64), |sha: &'static str| {
        lasercraft::framing::WholeDesignFrameInput {
            document_id: "design",
            revision: 1,
            speed_mm_s: 100,
            return_xy_mm: [10., 10.],
            position_observation_sha256: sha,
            position_observed_at_ms: 1,
            connection_epoch: 1,
        }
    });
    let frame = |d: &Document| {
        lasercraft::framing::prepare_regional_frame_plan(
            d,
            input(Box::leak(observation.clone().into_boxed_str())),
            lasercraft::framing::FrameRegionMode::OneFrame,
            0.,
        )
        .map(|plan| plan.bounds())
        .map_err(|e| format!("{e:?}"))
    };
    let bounds = frame(document);
    assert_eq!(bounds, frame(&lined), "construction lines");
    let bounds = match bounds {
        Ok(bounds) => bounds,
        // Artwork past the bed's edge is burned up to it, but not framed.
        Err(error) => {
            assert!(
                error.contains("OutOfBed") || error.contains("bitmap"),
                "{error}"
            );
            return;
        }
    };
    let widest = 6.;
    for item in &job.processing.items {
        let lasercraft::prepared_processing::PreparedItem::Vector(item) = item else {
            continue;
        };
        let options = &item.settings.cut_options;
        let room = if options.leads_enabled || options.kerf_enabled || options.overcut_enabled {
            widest
        } else {
            0.06
        };
        let points = (item.contours.iter().flatten())
            .flat_map(|c| &c.emitted_points)
            .chain(&item.emitted_points);
        for p in points {
            assert!(
                p.x > bounds.min_x - room
                    && p.x < bounds.max_x + room
                    && p.y > bounds.min_y - room
                    && p.y < bounds.max_y + room,
                "{p:?} of object {} is outside the frame {bounds:?}",
                item.source.id()
            );
        }
    }
    let mut c = Controller::new();
    if document
        .shapes
        .iter()
        .any(|s| matches!(s, Shape::Bitmap { .. }))
    {
        return;
    }
    c.load_json(&document.to_json().unwrap()).unwrap();
    let reply = run_action(
        &mut c,
        "begin_prepared_preview",
        json!({ "context": context() }),
    )
    .unwrap_or_else(|e| panic!("viewer: {}", e.message));
    drop(reply);
    let summary = run_action(&mut c, "prepare_job", json!({ "context": context() })).unwrap();
    let objects = burned(document).unwrap().0.len();
    assert!(
        summary["summary"]["object_count"].as_u64().unwrap() as usize >= objects,
        "{}",
        summary["summary"]
    );
}

/// Copying everything to another sheet burns the same there.
fn check_paste(c: &Controller) {
    let mut c2 = Controller::new();
    c2.load_project_bytes(&c.project_bytes().unwrap()).unwrap();
    let all: Vec<_> = (c2.document().shapes.iter())
        .map(|s| lasercraft::composition::SelectionTarget::Shape { id: s.id() })
        .collect();
    let burns = |c: &Controller, from: u64| -> Vec<BTreeSet<u32>> {
        let mut powers: Vec<_> = (expected(c.document()).into_iter())
            .filter(|(id, _)| *id >= from)
            .map(|(_, powers)| powers)
            .collect();
        powers.sort();
        powers
    };
    let before = burns(&c2, 1);
    let fragment = c2.copy_fragment(&all).unwrap();
    run_action(&mut c2, "add_sheet", json!({})).unwrap();
    // The colours are in use on the other sheet, with other settings.
    for layer in [1u64, 2] {
        run_action(
            &mut c2,
            "add_rectangle",
            json!({"x":1,"y":1,"width":5,"height":5}),
        )
        .unwrap();
        run_action(
            &mut c2,
            "set_targets_layer",
            json!({"targets":shapes(&[layer]),"layer":layer}),
        )
        .unwrap();
        run_action(
            &mut c2,
            "set_layer",
            json!({"layer":layer,"operation":"cut","cut":{"power_percent":1}}),
        )
        .unwrap();
    }
    run_action(
        &mut c2,
        "add_layer_operation",
        json!({"layer":1,"operation":"score"}),
    )
    .unwrap();
    let guard = c2.clipboard_guard().unwrap();
    match c2.paste_fragment(
        &fragment,
        lasercraft::clipboard::PastePlacement::Ordinary,
        &guard,
    ) {
        Ok(_) => {
            assert_eq!(burns(&c2, 3), before, "pasted");
            check_arrays(c2.document());
        }
        Err(error) => assert!(
            error.to_string().contains("no colour is free")
                || error.to_string().contains("must overlap"),
            "{error}"
        ),
    }
}

/// A material with settings for each operation, as one save of it.
fn material(d: &mut Dice) -> Value {
    let mut line = |operation: &str| {
        json!({"operation":operation,"settings":{"power_percent":10 + d.roll(80),
            "speed_mm_s":20,"passes":1}})
    };
    let (score, cut) = (line("score"), line("cut"));
    let mut fill = json!(lasercraft::material_context::FillSettings::default());
    fill["power_percent"] = json!(10 + d.roll(80));
    json!({"id":1,"details":{"name":"Clean","material":"Birch"},"settings":score,
        "other_settings":[{"operation":"fill","settings":fill}, cut]})
}

/// A colour not in use yet runs what the layer of the objects ran, and never
/// what was off.
fn check_recolour(before: &Document, after: &Document, arguments: &Value, has_default: bool) {
    let mut before = before.clone();
    before.list_layers();
    let colour = arguments["layer"].as_u64().unwrap() as u8;
    if before.layer(colour).is_some() {
        return;
    }
    let (was, now) = (expected(&before), expected(after));
    for target in arguments["targets"].as_array().unwrap() {
        let id = target["id"].as_u64().unwrap();
        let Ok(old) = before.vector_assignment(id) else {
            continue;
        };
        let source = before.layer(old.layer).unwrap();
        if !before.layer_output(old.layer) {
            assert!(!now.contains_key(&id), "{id} was off and burns now");
        }
        if has_default {
            continue;
        }
        assert_eq!(
            before.layer_output(old.layer),
            after.layer_output(colour),
            "Output of {id}"
        );
        if old.follow_layer {
            let info = |d: &Document| {
                !d.vector_assignment(id)
                    .unwrap()
                    .active_operation
                    .is_output()
            };
            assert_eq!(info(&before), info(after), "Info of {id}");
        }
        if !source.more.is_empty() && old.follow_layer {
            assert_eq!(was.get(&id), now.get(&id), "operations of {id}");
        }
    }
}

/// Customising starts as the layer was, and going back takes what it has; no
/// other object changes.
fn check_customised(before: &Document, after: &Document, targets: &Value, customise: bool) {
    let mut before = before.clone();
    before.list_layers();
    let targets: Vec<lasercraft::composition::SelectionTarget> =
        serde_json::from_value(targets.clone()).unwrap();
    let ids = lasercraft::controller::resolve_target_leaf_ids(after, &targets).unwrap();
    for now in &after.processing_settings {
        let was = before.vector_assignment(now.shape_id).unwrap();
        // A live copy takes what its source has, which `check_arrays` checks.
        let follows_source = after.arrays.iter().any(|array| {
            (array.copies.iter()).any(|copy| {
                (array.source.iter().zip(copy))
                    .any(|(source, copy)| *copy == Some(now.shape_id) && ids.contains(source))
            })
        });
        if follows_source && !ids.contains(&now.shape_id) {
            continue;
        }
        if !ids.contains(&now.shape_id) {
            assert_eq!(now, was, "not asked for");
            continue;
        }
        assert_eq!(now.follow_layer, !customise);
        assert_eq!(now.layer, was.layer);
        if customise {
            assert!(now.same_settings(was), "starts as it was");
        } else {
            let layer = after.layer_settings(now.layer).unwrap();
            assert!(now.same_settings(layer), "as its layer");
        }
    }
}

/// An update reaches the operations that were as the material gave them, and
/// no others where there are several.
fn check_update(before: &Document, after: &Document, layer: u8, material: &Value) {
    use lasercraft::material_context::{VectorAssignment, VectorOperation};
    let power = |a: &VectorAssignment| match a.active_operation {
        VectorOperation::Score => a.score.settings.power_percent,
        VectorOperation::Fill => a.fill.settings.power_percent,
        _ => a.cut.settings.power_percent,
    };
    let (old, new) = (before.layer(layer).unwrap(), after.layer(layer).unwrap());
    let link = old.material.as_ref().unwrap();
    let list = |entry: &lasercraft::layers::Layer| -> Vec<VectorAssignment> {
        std::iter::once(entry.settings.clone())
            .chain(entry.more.iter().map(|o| o.settings.clone()))
            .collect()
    };
    let (olds, news) = (list(old), list(new));
    assert_eq!(olds.len(), news.len());
    for (a, b) in olds.iter().zip(&news) {
        assert_eq!(a.active_operation, b.active_operation);
        let (given, now) = match a.active_operation {
            VectorOperation::Score => (
                link.score.as_ref().map(|p| p.settings.power_percent),
                &material["settings"],
            ),
            VectorOperation::Fill => (
                link.fill.as_ref().map(|p| p.settings.power_percent),
                &material["other_settings"][0],
            ),
            VectorOperation::Cut => (
                link.cut.as_ref().map(|p| p.settings.power_percent),
                &material["other_settings"][1],
            ),
            VectorOperation::Info => continue,
        };
        let now = now["settings"]["power_percent"].as_f64();
        if olds.len() > 1 && given != Some(power(a)) {
            assert_eq!(a, b, "changed by hand");
        } else {
            assert!(
                Some(power(b)) == now || a == b && olds.len() > 1,
                "{:?} is at {} instead of {now:?}",
                a.active_operation,
                power(b)
            );
        }
    }
}

fn play(seed: u64, steps: usize) {
    let mut d = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut c = Controller::new();
    if seed.is_multiple_of(3) {
        // A dark picture, 20 mm wide.
        let image = image::RgbaImage::from_pixel(40, 30, image::Rgba([0, 0, 0, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        c.import_bitmap(png.get_ref(), Default::default()).unwrap();
    }
    if let Ok(files) = std::env::var("FUZZ_FILES") {
        let files: Vec<&str> = files.split(',').collect();
        let path = files[seed as usize % files.len()];
        run_action(&mut c, "open_file", json!({ "path": path })).unwrap();
    }
    let mut saved = material(&mut d);
    let mut first = saved.clone();
    first.as_object_mut().unwrap().remove("id");
    run_action(&mut c, "save_user_recipe", first).unwrap();
    let mut done: Vec<String> = Vec::new();
    for step in 0..steps {
        let (action, arguments) = edit(&mut d, &c);
        if arguments.get("targets").is_some() && action != "make_clipping_mask" {
            let _ = run_action(
                &mut c,
                "select_targets",
                json!({"targets":arguments["targets"],"change":"replace"}),
            );
        }
        let before = c.document().clone();
        let result = if action == "add_line" {
            let at = |key: &str| arguments[key].as_f64().unwrap();
            let epoch = c.vector_state().selection_epoch;
            run_action(
                &mut c,
                "create_line",
                json!({"start":{"x":at("x"),"y":at("y")},"end_point":{"x":40,"y":25},"expected_selection_epoch":epoch}),
            )
        } else {
            run_action(&mut c, action, arguments.clone())
        };
        let label = format!("{action} {arguments}");
        if let Err(error) = result {
            assert_eq!(
                c.document(),
                &before,
                "seed {seed}: refused {label} changed something"
            );
            assert!(
                !error.message.contains("Invalid arguments"),
                "{label}: {}",
                error.message
            );
            continue;
        }
        done.push(label);
        if action == "update_user_recipe" {
            saved = arguments.clone();
        }
        let after = c.document().clone();
        let checks = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            after.validate().unwrap();
            let mut again = Controller::new();
            again
                .load_project_bytes(&c.project_bytes().unwrap())
                .unwrap();
            assert_eq!(again.document(), &after, "saving");
            match action {
                "set_targets_layer" => {
                    let colour = arguments["layer"].as_u64().unwrap() as u8;
                    let has_default = c.layers_with_defaults().contains(&colour);
                    check_recolour(&before, &after, &arguments, has_default);
                }
                "customise_targets" => {
                    let customise = arguments["customise"].as_bool().unwrap();
                    check_customised(&before, &after, &arguments["targets"], customise);
                }
                "update_layer_material" => {
                    let layer = arguments["layer"].as_u64().unwrap() as u8;
                    check_update(&before, &after, layer, &saved);
                }
                _ => {}
            }
            check_arrays(&after);
            check_tools(&after);
            if step % 5 == 0 && !after.shapes.is_empty() && after.require_laser().is_ok() {
                check_paste(&c);
            }
        }));
        if after != before {
            assert!(c.undo());
            assert!(
                c.document() == &before,
                "seed {seed} step {step}: undo of {action}"
            );
            assert!(c.redo());
            assert!(
                c.document() == &after,
                "seed {seed} step {step}: redo of {action}"
            );
        }
        if let Err(panic) = checks {
            let text = (panic.downcast_ref::<String>().cloned())
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            panic!(
                "SEED {seed} step {step}: {text}\n  after:\n  {}",
                done.join("\n  ")
            );
        }
    }
    // A copied sheet burns the same.
    if let Ok((_, gcode)) = burned(c.document()) {
        let sheet = c.active_sheet_id();
        run_action(&mut c, "duplicate_sheet", json!({"sheet_id":sheet})).unwrap();
        assert_eq!(
            burned(c.document()).unwrap().1,
            gcode,
            "seed {seed}: duplicated sheet"
        );
    }
}

#[test]
#[ignore = "takes minutes; FUZZ_FROM, FUZZ_COUNT and FUZZ_FILES choose the sessions"]
fn random_edits_never_lose_or_burn_anything_else() {
    let from: u64 = std::env::var("FUZZ_FROM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let count: u64 = std::env::var("FUZZ_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    let mut failed = Vec::new();
    for seed in from..from + count {
        if let Err(panic) = std::panic::catch_unwind(|| play(seed, 40)) {
            let text = (panic.downcast_ref::<String>().cloned())
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            failed.push(format!("seed {seed}: {text}"));
        }
    }
    assert!(
        failed.is_empty(),
        "{} failed\n{}",
        failed.len(),
        failed.join("\n\n")
    );
}

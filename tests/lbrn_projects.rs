//! Opening LightBurn projects: real files saved by LightBurn (see
//! `fixtures/lightburn/README.md`) and small ones written here.
use crate::raster_job::gcode_runs;
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    material_context::VectorOperation,
    model::{Document, GroupMember, Shape},
    score::PlanarTranslation,
    session::SessionOwner,
};
use serde_json::{Value, json};
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lightburn")
        .join(name)
}
fn open(path: &std::path::Path) -> (Controller, Vec<String>) {
    let mut c = Controller::new();
    let reply = run_action(&mut c, "open_file", json!({ "path": path })).unwrap();
    (
        c,
        serde_json::from_value(reply["warnings"].clone()).unwrap(),
    )
}
/// A project written for one test, opened.
fn written(name: &str, body: &str) -> Result<(Controller, Vec<String>), String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/lbrn-projects");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}-{name}.lbrn2", std::process::id()));
    std::fs::write(&path, body).unwrap();
    let mut c = Controller::new();
    let reply = run_action(&mut c, "open_file", json!({ "path": path }));
    std::fs::remove_file(&path).unwrap();
    match reply {
        Ok(reply) => Ok((
            c,
            serde_json::from_value(reply["warnings"].clone()).unwrap(),
        )),
        Err(error) => {
            assert!(c.document().shapes.is_empty());
            Err(error.message)
        }
    }
}
fn project(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><LightBurnProject AppVersion="1.7.08" FormatVersion="1" MirrorX="False" MirrorY="False">{body}</LightBurnProject>"#
    )
}
fn operation(document: &Document, id: u64) -> VectorOperation {
    document.vector_assignment(id).unwrap().active_operation
}
fn layers(document: &Document) -> Vec<(String, bool)> {
    (document.layers.iter())
        .map(|entry| (entry.name.clone().unwrap_or_default(), entry.output))
        .collect()
}
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

/// Saved by LightBurn 2.1: grouped paths that share their points, a turned and
/// flipped copy, text, one picture used three times and a guide on T1.
#[test]
fn a_real_project_keeps_sizes_groups_layers_and_shared_data() {
    let (mut c, notes) = open(&fixture("layer-modes.lbrn2"));
    let document = c.document();
    assert_eq!(document.name.as_deref(), Some("layer-modes"));
    let kinds: Vec<String> = (document.shapes.iter())
        .map(|shape| {
            let shape = serde_json::to_value(shape).unwrap();
            shape["kind"].as_str().unwrap().to_owned()
        })
        .collect();
    let group = ["curve_path", "curve_path", "curve_path", "ellipse"];
    let rest = ["outline", "bitmap", "bitmap", "bitmap", "rectangle"];
    assert_eq!(kinds, [&group[..], &group, &rest].concat());
    let members: Vec<Vec<_>> = document.groups.iter().map(|g| g.members.clone()).collect();
    let shapes = |ids: [u64; 4]| ids.map(|id| GroupMember::Shape { id }).to_vec();
    assert_eq!(members, [shapes([1, 2, 3, 4]), shapes([5, 6, 7, 8])]);

    // The plate is 40 × 25 mm; its circle of 8 mm is centred 28 mm from the
    // left and 12 mm from the top.
    let bounds: Vec<_> = document.shapes.iter().map(Shape::bounds).collect();
    let (plate, circle) = (bounds[0], bounds[3]);
    assert!(near(plate.2, 40.) && near(plate.3, 25.), "{plate:?}");
    assert!(near(circle.0 + circle.2 / 2. - plate.0, 28.), "{circle:?}");
    assert!(near(circle.1 + circle.3 / 2. - plate.1, 12.), "{circle:?}");
    // The guide keeps its place beside the artwork.
    let guide = bounds[12];
    assert!(near(guide.2, 52.) && near(guide.3, 26.), "{guide:?}");
    assert!(near(guide.0 - plate.0, 226. - 26. - 110.), "{guide:?}");
    let pictures: Vec<_> = (document.shapes.iter())
        .filter_map(|shape| match shape {
            Shape::Bitmap { asset, .. } => Some((asset.info.sha256.clone(), shape.bounds())),
            _ => None,
        })
        .collect();
    assert!(pictures.iter().all(|p| p.0 == pictures[0].0));
    assert!(near(pictures[1].1.0 - pictures[0].1.0, 30.));
    assert!(near(pictures[0].1.2, 8.4656086) && near(pictures[0].1.3, 6.3492064));

    // LightBurn's settings are shown, not used.
    assert_eq!(
        layers(document),
        [
            ("CUT (LightBurn: 35 %, 20 mm/s)".into(), true),
            ("ENGRAVE+CUT (LightBurn: 20 %, 100 mm/s)".into(), true),
            ("C02 (LightBurn: 20 %, 100 mm/s)".into(), true),
            ("T1".into(), true),
        ]
    );
    assert_eq!(
        [1, 3, 4, 13].map(|id| operation(document, id)),
        [
            VectorOperation::Score,
            VectorOperation::Fill,
            VectorOperation::Fill,
            VectorOperation::Info
        ]
    );
    let defaults = lasercraft::material_context::VectorAssignment::defaults(0);
    for binding in &document.processing_settings {
        assert_eq!(binding.score, defaults.score);
        assert_eq!(binding.fill, defaults.fill);
        assert_eq!(binding.cut, defaults.cut);
    }
    let expected = [
        "Kerf, lead-ins, tabs and perforation of LightBurn layers were not imported",
        "LightBurn layers with several operations kept only the first",
        "LightBurn's power and speed are only shown in the layer names: choose settings for this laser before processing",
        "LightBurn's settings for images were not applied: C00 (LightBurn: 20 %, 100 mm/s)",
        "Text was imported as outlines, which can't be retyped",
        "The drawing was centred on the bed",
    ];
    assert_eq!(notes, expected);

    // An ordinary project from here on.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/lbrn-projects");
    std::fs::create_dir_all(&dir).unwrap();
    let saved = dir.join(format!("{}-saved.lcraft", std::process::id()));
    run_action(&mut c, "save_file", json!({ "path": saved })).unwrap();
    let mut again = Controller::new();
    run_action(&mut again, "open_file", json!({ "path": saved })).unwrap();
    std::fs::remove_file(&saved).unwrap();
    assert_eq!(again.document(), c.document());
}

#[test]
fn real_files_of_other_versions_open_with_their_switched_off_layers_and_skipped_text() {
    let (c, _) = open(&fixture("keychain-template.lbrn2"));
    let document = c.document();
    assert_eq!(document.shapes.len(), 3);
    assert_eq!(document.groups.len(), 1);
    assert!(layers(document).iter().all(|(_, output)| !output));
    let (x, y, w, h) = document.shapes[0].bounds();
    assert!(near(w, 69.400002) && near(h, 35.339973));
    assert!(near(x + w / 2., 150.) && near(y + h / 2., 150.), "centred");

    // Letters with their counters open.
    let (c, notes) = open(&fixture("word.lbrn2"));
    let Shape::Outline { outline, .. } = &c.document().shapes[0] else {
        panic!("outlines");
    };
    assert!(outline.contours.len() > 7, "seven letters and their holes");
    assert_eq!(notes.len(), 2, "{notes:?}");

    // The older format, from a machine with its origin at the top right.
    let (c, notes) = open(&fixture("test-pattern.lbrn"));
    let document = c.document();
    assert_eq!(document.shapes.len(), 28);
    assert_eq!(document.layers.len(), 16, "28 colours share 16 layers");
    let text = |start: &str| notes.iter().any(|note| note.starts_with(start));
    assert!(
        text(
            r#"Text without outlines in the file was skipped: "LightBurn Test (mode=Scan+Cut)", "#
        ),
        "{notes:?}"
    );
    assert!(text("The file has more colours than there are layers"));
    assert!(text(
        "The file's own notes: Generated with lightburn-tester"
    ));
}

const SETTINGS: &str = r#"<CutSetting type="Scan"><index Value="1"/><name Value="Fill"/><maxPower Value="35"/><speed Value="20"/><priority Value="1"/></CutSetting><CutSetting type="Cut"><index Value="2"/><priority Value="0"/></CutSetting>"#;

/// Three squares inside each other on one Fill layer: LightBurn leaves the
/// middle ring bare, and so does the job, at Lasercraft's own power.
#[test]
fn nested_shapes_on_a_fill_layer_burn_with_their_holes() {
    let square = |size: f64| {
        format!(
            r#"<Shape Type="Rect" CutIndex="1" W="{size}" H="{size}" Cr="0"><XForm>1 0 0 1 500 400</XForm></Shape>"#
        )
    };
    let squares = [30., 20., 10.].map(square).concat();
    let (c, notes) = written("nested", &project(&format!("{SETTINGS}{squares}"))).unwrap();
    assert_eq!(c.document().shapes.len(), 1);
    assert!(
        notes
            .iter()
            .any(|note| note.starts_with("Engraved shapes lying over each other were joined"))
    );
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    let gcode = c.prepare_job(context).unwrap().gcode;
    let runs = gcode_runs(&gcode);
    let default = lasercraft::material_context::FillSettings::default().power_percent;
    assert!(
        runs.iter().all(|run| f64::from(run.3) == default * 10.),
        "never 35 %"
    );
    let middle = (runs.iter().map(|run| run.0))
        .min_by(|a, b| (a - 150.).abs().total_cmp(&(b - 150.).abs()))
        .unwrap();
    let mut row: Vec<_> = runs.iter().filter(|run| run.0 == middle).collect();
    row.sort_by(|a, b| a.1.total_cmp(&b.1));
    let ends: Vec<_> = row.iter().flat_map(|run| [run.1, run.2]).collect();
    let expected = [135., 140., 145., 155., 160., 165.];
    assert_eq!(ends.len(), expected.len(), "{ends:?}");
    for (end, expected) in ends.iter().zip(expected) {
        assert!((end - expected).abs() < 0.17, "{ends:?}");
    }

    // Filled one by one, they stay three objects.
    let alone = SETTINGS.replace("<priority Value=\"1\"/>", "<scanOpt Value=\"individual\"/>");
    let (c, _) = written("alone", &project(&format!("{alone}{squares}"))).unwrap();
    assert_eq!(c.document().shapes.len(), 3);
}

#[test]
fn y_points_up_unless_the_origin_is_at_the_top() {
    // An L: its corner at (0, 0), a long leg up and a short one to the right,
    // with a curve whose handle leaves out the zero coordinate.
    let shape = r#"<Shape Type="Path" CutIndex="2"><XForm>1 0 0 1 50 50</XForm><VertList>V0 0c0x5c1x1V20 0c0x1c1x15c1y0V0 40c0x1c1x1</VertList><PrimList>B0 1L1 2L2 0</PrimList></Shape><Shape Type="Rect" CutIndex="2" W="4" H="4"><XForm>1 0 0 1 70 50</XForm></Shape>"#;
    let marker = |flags: (&str, &str)| {
        let body = project(&format!("{SETTINGS}{shape}"))
            .replace(r#"MirrorX="False""#, &format!(r#"MirrorX="{}""#, flags.0))
            .replace(r#"MirrorY="False""#, &format!(r#"MirrorY="{}""#, flags.1));
        let (c, _) = written("origin", &body).unwrap();
        let shapes = &c.document().shapes;
        let (leg, marker) = (shapes[0].bounds(), shapes[1].bounds());
        assert!(near(leg.2, 20.) && near(leg.3, 40.), "{leg:?}");
        // Where the marker at the end of the short leg is.
        (marker.0 > leg.0 + 10., marker.1 > leg.1 + 20.)
    };
    assert_eq!(marker(("False", "False")), (true, true));
    assert_eq!(marker(("False", "True")), (true, false));
    assert_eq!(marker(("True", "True")), (false, false));
    assert_eq!(marker(("True", "False")), (false, true));
}

#[test]
fn the_older_path_layout_polygons_and_hidden_layers_open() {
    let hidden = SETTINGS.replace(
        "<index Value=\"2\"/>",
        "<index Value=\"2\"/><hide Value=\"1\"/>",
    );
    let body = project(&format!(
        r#"{hidden}<Shape Type="Path" CutIndex="2"><XForm>1 0 0 1 9 9</XForm><V vx="0" vy="0"/><V vx="10" vy="0" c0x="14" c0y="5"/><V vx="10" vy="10" c1x="14" c1y="6"/><P T="L" p0="0" p1="1"/><P T="B" p0="1" p1="2"/><P T="L" p0="2" p1="0"/></Shape><Shape Type="Polygon" CutIndex="1" Rx="10" Ry="10" N="6"><XForm>1 0 0 1 60 9</XForm></Shape><Shape Type="Star" CutIndex="1"><XForm>1 0 0 1 0 0</XForm></Shape>"#
    ))
    .replace(r#"FormatVersion="1""#, r#"FormatVersion="0""#);
    let (c, notes) = written("older", &body).unwrap();
    let document = c.document();
    assert_eq!(document.shapes.len(), 2);
    assert_eq!(document.hidden_shape_ids, [1]);
    let (_, _, w, h) = document.shapes[0].bounds();
    assert!(w > 12. && near(h, 10.), "the curve bulges out");
    // A hexagon with a corner on the left and right.
    let (_, _, w, h) = document.shapes[1].bounds();
    assert!(near(w, 20.) && near(h, 20. * 0.75f64.sqrt()), "{w} {h}");
    assert!(
        notes.contains(&"LightBurn Star objects aren't supported and were skipped".into()),
        "{notes:?}"
    );
}

#[test]
fn damaged_and_hostile_files_are_refused_or_opened_without_the_bad_parts() {
    let refused = |name: &str, body: &str| written(name, body).err().unwrap();
    let not_ours = "This file isn't a LightBurn project, or it is damaged";
    let good =
        r#"<Shape Type="Rect" CutIndex="2" W="10" H="10"><XForm>1 0 0 1 0 0</XForm></Shape>"#;
    let whole = project(&format!("{SETTINGS}{good}"));
    for (name, body) in [
        ("empty", String::new()),
        ("other", "<svg/>".into()),
        ("cut-short", whole[..whole.len() - 30].into()),
        ("two-roots", format!("{whole}<LightBurnProject/>")),
        (
            "entities",
            whole.replace(
                "<LightBurnProject",
                r#"<!DOCTYPE x [<!ENTITY a "aaaa">]><LightBurnProject"#,
            ),
        ),
    ] {
        assert_eq!(refused(name, &body), not_ours, "{name}");
    }
    let limit = refused("limit", &project(&"<Children>".repeat(5000)));
    assert_ne!(limit, not_ours);
    let attributes: String = (0..5000).map(|n| format!(" a{n}=\"\"")).collect();
    assert_eq!(
        refused("attributes", &project(&format!("<Shape{attributes}/>"))),
        limit
    );

    // Each of these is left out; the good square stays.
    let path = |points: &str, lines: &str| {
        format!(
            r#"<Shape Type="Path" CutIndex="2"><XForm>1 0 0 1 0 0</XForm><VertList>{points}</VertList><PrimList>{lines}</PrimList></Shape>"#
        )
    };
    let bad = [
        path("V0 0V5 5", "L0 1L1 99999999999"),
        path("V0 0VNaN 5", "LineClosed"),
        path("V0 0V1e300 5", "LineClosed"),
        path("V0 0V5", "LineClosed"),
        path("Vé 0", "LineClosed"),
        path("V0 0cé1", "LineClosed"),
        path("V0 0V5 5", "Q0 1"),
        path("V3 3", "LineClosed"),
        path("", ""),
        good.replace("1 0 0 1 0 0", "1 0 0 1 0"),
        good.replace("1 0 0 1 0 0", "0 0 0 0 0 0"),
        good.replace(r#"W="10""#, r#"W="-10""#),
        r#"<Shape Type="Path" VertID="7" PrimID="8"/>"#.into(),
        r#"<Shape Type="Bitmap" W="5" H="5" Data="not base64!"/>"#.into(),
        r#"<Shape Type="Bitmap" W="5" H="5" File="C:/secret.png"/>"#.into(),
        r#"<Shape Type="Polygon" Rx="5" Ry="5" N="1e6"/>"#.into(),
    ];
    let (c, notes) = written(
        "bad-parts",
        &project(&format!("{SETTINGS}{}{good}", bad.concat())),
    )
    .unwrap();
    assert_eq!(c.document().shapes.len(), 1, "{notes:?}");

    // A long list named by many paths, and groups inside groups.
    let points: String = (0..2000)
        .map(|n| format!("V{} {}", n % 50, n / 50))
        .collect();
    let first = format!(
        r#"<Shape Type="Path" CutIndex="2" VertID="1" PrimID="1"><VertList>{points}</VertList><PrimList>LineClosed</PrimList></Shape>"#
    );
    let copies = r#"<Shape Type="Path" CutIndex="2" VertID="1" PrimID="1"/>"#.repeat(20_000);
    let start = std::time::Instant::now();
    let (c, notes) = written("shared", &project(&format!("{SETTINGS}{first}{copies}"))).unwrap();
    assert!(
        c.document().shapes.len() < 600,
        "a million segments at most"
    );
    assert!(
        notes
            .iter()
            .any(|note| note.starts_with("Objects with missing, damaged or too detailed"))
    );
    assert!(start.elapsed().as_secs() < 60);
    let deep = format!(
        "{}{good}{}",
        r#"<Shape Type="Group"><Children>"#.repeat(50),
        "</Children></Shape>".repeat(50)
    );
    let (c, notes) = written("deep", &project(&deep)).unwrap();
    assert_eq!(c.document().shapes.len(), 1);
    assert_eq!(c.document().groups.len(), 32);
    assert!(notes.contains(&"Groups past the limit were opened up".into()));
}

#[test]
fn a_session_opens_a_lightburn_project_unsaved_in_its_own_tab() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let path = fixture("layer-modes.lbrn2");
    let reply = handle.action("open_project", json!({ "path": path }), false);
    assert!(reply.ok, "{reply:?}");
    let result: Value = reply.result.unwrap();
    assert_eq!(result["projects"].as_array().unwrap().len(), 2);
    assert_eq!(result["warnings"].as_array().unwrap().len(), 6);
    let metadata = handle.metadata();
    assert!(metadata.dirty && metadata.path.is_none());
}

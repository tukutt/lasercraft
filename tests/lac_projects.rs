//! Opening Bambu Suite `.lac` projects through the command layer, with an
//! invented project.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job},
    lac_import,
    score::PlanarTranslation,
    session::SessionOwner,
};
use serde_json::json;
use std::path::PathBuf;

fn written(name: &str, bytes: &[u8]) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/lac-projects");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{}-{name}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn a_lac_project_opens_as_a_new_unsaved_project() {
    // The ending is read whatever its case.
    let path = written("shelf.LAC", &lac_import::sample_lac());
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    for action in ["open_file", "open_project"] {
        let reply = handle.action(action, json!({"path": path}), false);
        assert!(reply.ok, "{action}: {reply:?}");
        let result = reply.result.unwrap();
        assert!(!result["warnings"].as_array().unwrap().is_empty());
        // Nothing is connected: the laser taken for granted is not the file's
        // 10 W one, so its power and speed are left behind.
        let machine = &result["other_machine"];
        assert_eq!(machine["name"], "Bambu Lab H2S");
        assert_eq!(machine["settings_left"], true);
        assert_eq!(machine["to_test"], json!([]));
        let metadata = handle.metadata();
        assert!(metadata.dirty && metadata.path.is_none());
    }
    let sheets = (handle.action("list_sheets", json!({}), false).result).unwrap();
    assert_eq!(sheets["sheets"][0]["name"], "1 · 3mm Test Wood");
    assert_eq!(sheets["sheets"][1]["shape_count"], 1);
    // Saved, it is an ordinary project that keeps its tabs.
    let saved = path.with_extension("lcraft");
    assert!(handle.action("save_file", json!({"path": saved}), false).ok);
    let before = handle.document();
    let reply = handle.action("open_project", json!({"path": saved}), false);
    assert!(reply.ok, "{reply:?}");
    let after = handle.document();
    assert_eq!(after.processing_settings, before.processing_settings);
    std::fs::remove_file(saved).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_damaged_lac_project_leaves_the_open_one_alone() {
    let path = written("damaged.lac", b"PK\x03\x04 nothing else");
    let mut controller = Controller::new();
    let error = run_action(&mut controller, "open_file", json!({"path": path})).unwrap_err();
    assert!(
        error.message.contains("isn't a Bambu Suite laser project"),
        "{}",
        error.message
    );
    assert!(controller.document().shapes.is_empty());
    std::fs::remove_file(path).unwrap();
}

/// The imported sheet makes a job: engraving first, the outlines last, with a
/// gap at each tab and at no other place.
#[test]
fn an_imported_sheet_makes_a_job_with_the_authors_tabs() {
    let laser = lasercraft::material_context::LaserModule::W10;
    let import = lac_import::import_lac(&lac_import::sample_lac(), None, laser).unwrap();
    let document = &import.design.sheets[0].document;
    let prepared = prepare_ordinary_planar_job(
        document,
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::explicit_offline(0., 0.),
            manual_distance_mm: Some(3.),
        },
    )
    .unwrap();
    let mut powers: Vec<u32> = Vec::new();
    let mut tabs = 0;
    for line in prepared.gcode.lines().filter(|line| line.starts_with('G')) {
        let Some((_, power)) = line.split_once('S') else {
            continue;
        };
        let end = power.find(|c: char| !c.is_ascii_digit());
        let power: u32 = power[..end.unwrap_or(power.len())].parse().unwrap();
        if power > 0 && powers.last() != Some(&power) {
            // Tabs are cut at 20 %: three on closed outlines, in two passes.
            tabs += usize::from(power == 200);
            powers.push(power);
        }
    }
    assert_eq!(tabs, 6, "{powers:?}");
    let first_cut = powers.iter().position(|&power| power == 950).unwrap();
    assert!(
        powers[first_cut..].iter().all(|p| [950, 200].contains(p)),
        "{powers:?}"
    );
    assert!(powers[..first_cut].contains(&700), "{powers:?}");
}

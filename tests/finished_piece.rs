//! The finished piece of whole projects: geometry that adds up, in time.
use lasercraft::finished_piece::{FinishedPiece, FinishedPieceError, PartKind};
use lasercraft::model::Point;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

fn area(outline: &[Point]) -> f64 {
    let next = outline.iter().cycle().skip(1);
    let twice: f64 = outline
        .iter()
        .zip(next)
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    twice.abs() / 2.0
}

#[test]
fn the_example_projects_have_a_finished_piece() {
    let fonts = lasercraft::text::FontRegistry::standard();
    let mut shown = 0;
    let mut files: Vec<_> = std::fs::read_dir("examples")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "lcraft"))
        .collect();
    files.sort();
    for path in files {
        let design =
            lasercraft::design::decode_design(&std::fs::read(&path).unwrap(), &fonts).unwrap();
        for (index, sheet) in design.sheets.iter().enumerate() {
            let document = &sheet.document;
            let before = document.clone();
            let (w, h) = (document.width_mm, document.height_mm);
            let outline = [(0., 0.), (w, 0.), (w, h), (0., h)].map(|(x, y)| Point { x, y });
            let start = Instant::now();
            let piece = FinishedPiece::new(document, &outline, &AtomicBool::new(false));
            let took = start.elapsed();
            let name = format!("{} sheet {}", path.display(), index + 1);
            let piece = match piece {
                Ok(piece) => piece,
                Err(FinishedPieceError::OtherTool) => continue,
                Err(error) => panic!("{name}: {error}"),
            };
            println!(
                "{name}: {took:?}, {} parts, {} offcuts, {} held, {}x{} px",
                piece.count(PartKind::Part),
                piece.count(PartKind::Offcut),
                piece.held.len(),
                piece.surface.width,
                piece.surface.height,
            );
            // Generous: the time of an unoptimised build on a busy computer.
            assert!(took < Duration::from_secs(60), "{name} took {took:?}");
            assert_eq!(document, &before, "{name}");
            // Slits aside, the pieces make up the sheet again.
            let pieces: f64 = piece.parts.iter().map(|part| part.area_mm2).sum();
            assert!(
                pieces <= w * h + 1e-6 && pieces > w * h * 0.9,
                "{name}: {pieces}"
            );
            for part in &piece.parts {
                assert!((0.0..=1.0).contains(&part.freed), "{name}");
                assert!(part.area_mm2 <= area(&part.outline) + 1e-6, "{name}");
            }
            assert_eq!(piece.at(0.0).len(), 1, "{name}");
            assert_eq!(piece.at(1.0).len(), piece.parts.len(), "{name}");
            shown += 1;
        }
    }
    assert!(shown >= 7, "{shown}");
}

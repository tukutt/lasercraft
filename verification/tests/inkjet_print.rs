//! A print prepared by the app, read back by the simulator's own reader: every
//! drop must land where the picture is, in its colour.
use lasercraft::ink::InkSettings;
use lasercraft::inkjet::{
    InkCalibration, InkjetSetup, PRINT_DPI_X, PRINT_DPI_Y, PreparedPrint, PrintSupport,
    prepare_print,
};
use lasercraft::material_context::VectorAssignment;
use lasercraft::model::Document;
use lasercraft::print_style::{PrintColour, PrintPaint, PrintStyle};
use lasercraft_simulator::inkjet::{Dot, Print};

const SIDE_MM: f64 = 8.;
/// Each square: its corner and its colour.
type Square = (f64, f64, u32);

fn printed(squares: &[Square], distance_mm: f64) -> PreparedPrint {
    let mut document = Document::default();
    for (at, (x, y, colour)) in squares.iter().enumerate() {
        let id = at as u64 + 1;
        document.shapes.push(
            serde_json::from_value(serde_json::json!({
                "kind":"rectangle","id":id,"x":x,"y":y,"width":SIDE_MM,"height":SIDE_MM
            }))
            .unwrap(),
        );
        document
            .processing_settings
            .push(VectorAssignment::defaults(id));
        let paint = PrintPaint {
            fill: Some(PrintColour::new(*colour)),
            line: None,
            line_width_mm: 0.3,
        };
        document.set_print_style(
            &[id],
            Some(PrintStyle {
                shape_id: id,
                layer: None,
                paint: Some(paint),
            }),
        );
    }
    let page = (document.print_page(&[1], PRINT_DPI_X, PRINT_DPI_Y))
        .unwrap()
        .unwrap();
    let setup = InkjetSetup {
        support: PrintSupport::Baseplate,
        calibration: InkCalibration {
            points_um: [[35_500, -6_500, 2_000], [36_500, -7_500, 22_000]],
        },
    };
    prepare_print(&page, InkSettings::default(), setup, Some(distance_mm)).unwrap()
}

/// Dots of each ink inside a square.
fn inside(dots: &[Dot], (x, y, _): Square) -> [usize; 3] {
    let mut count = [0; 3];
    for dot in dots {
        if (x..=x + SIDE_MM).contains(&dot.x_mm) && (y..=y + SIDE_MM).contains(&dot.y_mm) {
            count[usize::from(dot.ink)] += 1;
        }
    }
    count
}

#[test]
fn every_drop_lands_on_the_picture_in_its_colour() {
    let squares = [
        (100., 100., 0x00ffff),
        (120., 100., 0xff00ff),
        (100., 130., 0xffff00),
        (120., 130., 0x0000ff),
    ];
    let print = printed(&squares, 10.);
    let read = Print::read(&print.archive).unwrap();
    assert_eq!(
        (read.passes(), &read.program),
        (print.bands, &print.program)
    );
    let dots = read.dots();
    let room = SIDE_MM * PRINT_DPI_X / 25.4 * SIDE_MM * PRINT_DPI_Y / 25.4;
    for (square, inks) in squares.into_iter().zip([
        [0.6, 0., 0.],
        [0., 0.6, 0.],
        [0., 0., 0.6],
        [0.67, 0.62, 0.],
    ]) {
        for (found, wanted) in inside(&dots, square).into_iter().zip(inks) {
            let found = found as f64 / room;
            assert!(
                (found - wanted).abs() < 0.02,
                "{square:?}: {found} {wanted}"
            );
        }
    }
    // The machine's own steps are 0.1 % and 0.4 % off the page's, so a drop
    // may be a little past the edge of a picture 38 mm high.
    for dot in &dots {
        let near = squares.iter().any(|(x, y, _)| {
            (x - 0.2..=x + SIDE_MM + 0.2).contains(&dot.x_mm)
                && (y - 0.2..=y + SIDE_MM + 0.2).contains(&dot.y_mm)
        });
        assert!(near, "{dot:?}");
    }
}

#[test]
fn far_material_prints_at_both_ends_of_the_print_area() {
    for square in [(4., 13., 0), (292., 291., 0)] {
        let read = Print::read(&printed(&[square], 20.).archive).unwrap();
        let dots = read.dots();
        let count: usize = inside(&dots, square).into_iter().sum();
        assert!(count > dots.len() * 95 / 100, "{count} of {}", dots.len());
    }
}

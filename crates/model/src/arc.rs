//! Circular arcs, drawn through three points or around a centre. Angles are
//! degrees clockwise on the canvas (y points down), from pointing right.
use crate::curves::{CurveGeometry, CurveSegment};
use crate::model::{DocumentError, Point};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, TAU};

/// Larger arcs are straight lines for any purpose on this bed.
pub const MAX_RADIUS_MM: f64 = 10_000.;
/// A smaller radius is lost in the kerf.
pub const MIN_RADIUS_MM: f64 = 0.05;
/// Below this an arc has no length worth processing, and this far from a full
/// turn its ends would meet: that is a circle.
pub const MIN_SWEEP_DEGREES: f64 = 0.1;

/// Part of a circle: from `start_degrees`, `sweep_degrees` further round.
/// A negative sweep runs anticlockwise.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Arc {
    pub center: Point,
    #[schemars(range(min = 0.05, max = 10_000))]
    pub radius_mm: f64,
    pub start_degrees: f64,
    #[schemars(range(min = -359.9, max = 359.9))]
    pub sweep_degrees: f64,
}

/// The two ways to draw an arc.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArcSpec {
    /// From `start` to `end` by way of `through`.
    Through {
        start: Point,
        through: Point,
        end: Point,
    },
    Center(Arc),
}

impl ArcSpec {
    pub fn arc(&self) -> Result<Arc, DocumentError> {
        match *self {
            Self::Through {
                start,
                through,
                end,
            } => Arc::through(start, through, end),
            Self::Center(arc) => arc.checked(),
        }
    }
}

fn degrees_from(center: Point, p: Point) -> f64 {
    (p.y - center.y).atan2(p.x - center.x).to_degrees()
}

fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

impl Arc {
    /// The arc from `start` to `end` that passes through `through`.
    pub fn through(start: Point, through: Point, end: Point) -> Result<Self, DocumentError> {
        let straight = || {
            DocumentError::from(
                "Those three points are on a straight line; move one aside or draw a line",
            )
        };
        // The circumcentre, relative to `start` to keep the arithmetic small.
        let (bx, by) = (through.x - start.x, through.y - start.y);
        let (cx, cy) = (end.x - start.x, end.y - start.y);
        let twice_area = 2. * (bx * cy - by * cx);
        let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
        let (ux, uy) = (
            (cy * b2 - by * c2) / twice_area,
            (bx * c2 - cx * b2) / twice_area,
        );
        let radius_mm = ux.hypot(uy);
        if !radius_mm.is_finite() || radius_mm > MAX_RADIUS_MM {
            return Err(straight());
        }
        let center = Point {
            x: start.x + ux,
            y: start.y + uy,
        };
        let start_degrees = degrees_from(center, start);
        let clockwise = |p: Point| (degrees_from(center, p) - start_degrees).rem_euclid(360.);
        let to_end = clockwise(end);
        let sweep_degrees = if clockwise(through) < to_end {
            to_end
        } else {
            to_end - 360.
        };
        Self {
            center,
            radius_mm,
            start_degrees,
            sweep_degrees,
        }
        .checked()
    }

    /// The arc from `start` to `end` that turns through `sweep_degrees`.
    pub fn between(start: Point, end: Point, sweep_degrees: f64) -> Result<Self, DocumentError> {
        let chord = distance(start, end);
        let half = sweep_degrees.to_radians() / 2.;
        // From the middle of the chord, to its clockwise side.
        let aside = 0.5 / half.tan();
        let center = Point {
            x: (start.x + end.x) / 2. - (end.y - start.y) * aside,
            y: (start.y + end.y) / 2. + (end.x - start.x) * aside,
        };
        Self {
            center,
            radius_mm: chord / (2. * half.sin().abs()),
            start_degrees: degrees_from(center, start),
            sweep_degrees,
        }
        .checked()
    }

    /// The arc from `start` to `end` with `radius_mm`, on the same side and
    /// as much of a turn (under or over half) as `like`.
    pub fn with_radius(
        start: Point,
        end: Point,
        radius_mm: f64,
        like: f64,
    ) -> Result<Self, DocumentError> {
        let half_chord = distance(start, end) / 2.;
        if !radius_mm.is_finite() || radius_mm < half_chord {
            return Err(format!(
                "The radius must be at least {half_chord:.2} mm to reach both ends"
            )
            .into());
        }
        let short = 2. * (half_chord / radius_mm).asin().to_degrees();
        let sweep = if like.abs() > 180. {
            360. - short
        } else {
            short
        };
        Self::between(start, end, sweep.copysign(like))
    }

    /// `self` if it can be drawn, or why not.
    pub fn checked(self) -> Result<Self, DocumentError> {
        let finite = [
            self.center.x,
            self.center.y,
            self.start_degrees,
            self.sweep_degrees,
        ]
        .iter()
        .all(|value| value.is_finite());
        if !finite || !(MIN_RADIUS_MM..=MAX_RADIUS_MM).contains(&self.radius_mm) {
            return Err(format!(
                "The radius must be between {MIN_RADIUS_MM} and {MAX_RADIUS_MM:.0} mm"
            )
            .into());
        }
        if !(MIN_SWEEP_DEGREES..=360. - MIN_SWEEP_DEGREES).contains(&self.sweep_degrees.abs()) {
            return Err(format!(
                "The angle must be between {MIN_SWEEP_DEGREES} and {}°; draw a circle for a full turn",
                360. - MIN_SWEEP_DEGREES
            )
            .into());
        }
        Ok(self)
    }

    /// The point `degrees` round the arc's circle.
    pub fn at(&self, degrees: f64) -> Point {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Point {
            x: self.center.x + self.radius_mm * cos,
            y: self.center.y + self.radius_mm * sin,
        }
    }

    /// The arc as an open curve, in pieces of at most a quarter turn like the
    /// app's circles.
    pub fn geometry(&self) -> Result<CurveGeometry, DocumentError> {
        let arc = self.checked()?;
        let start_angle = arc.start_degrees.to_radians().rem_euclid(TAU);
        let sweep = arc.sweep_degrees.to_radians();
        let pieces = (sweep.abs() / FRAC_PI_2 - 1e-9).ceil().max(1.);
        let at = |angle: f64| arc.at(angle.to_degrees());
        let sweep_angle = sweep / pieces;
        Ok(CurveGeometry {
            start: at(start_angle),
            segments: (0..pieces as usize)
                .map(|piece| {
                    let from = start_angle + sweep_angle * piece as f64;
                    CurveSegment::Arc {
                        center: arc.center,
                        axis_u: Point {
                            x: arc.radius_mm,
                            y: 0.,
                        },
                        axis_v: Point {
                            x: 0.,
                            y: arc.radius_mm,
                        },
                        start_angle: from,
                        sweep_angle,
                        to: at(from + sweep_angle),
                    }
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn near(a: Point, b: Point) {
        assert!(distance(a, b) < 1e-6, "{a:?} {b:?}");
    }
    fn ends(arc: &Arc) -> (Point, Point) {
        let geometry = arc.geometry().unwrap();
        let Some(CurveSegment::Arc { to, .. }) = geometry.segments.last() else {
            panic!("an arc");
        };
        (geometry.start, *to)
    }

    #[test]
    fn three_points_give_the_arc_that_passes_through_the_middle_one() {
        // Over the top, left to right: clockwise on the canvas.
        let over = Arc::through(p(0., 10.), p(10., 0.), p(20., 10.)).unwrap();
        near(over.center, p(10., 10.));
        assert!((over.radius_mm - 10.).abs() < 1e-9);
        assert!((over.sweep_degrees - 180.).abs() < 1e-9);
        // Under it: the other way round.
        let under = Arc::through(p(0., 10.), p(10., 20.), p(20., 10.)).unwrap();
        assert!((under.sweep_degrees + 180.).abs() < 1e-9);
        // Any three points: both ends exact, the third on the arc, and every
        // piece at most a quarter turn.
        for (a, b, c) in [
            (p(3., 4.), p(50., 9.), p(20., 60.)),
            (p(120., 30.), p(119., 31.), p(20., 60.)),
            (p(5., 5.), p(5.5, 90.), p(6., 5.)),
        ] {
            for (a, c) in [(a, c), (c, a)] {
                let arc = Arc::through(a, b, c).unwrap();
                near(ends(&arc).0, a);
                near(ends(&arc).1, c);
                assert!((distance(arc.center, b) - arc.radius_mm).abs() < 1e-6);
                let on_the_way = (degrees_from(arc.center, b) - arc.start_degrees).rem_euclid(360.)
                    - if arc.sweep_degrees < 0. { 360. } else { 0. };
                assert!(on_the_way.abs() < arc.sweep_degrees.abs(), "{arc:?}");
                for segment in arc.geometry().unwrap().segments {
                    let CurveSegment::Arc { sweep_angle, .. } = segment else {
                        panic!("an arc");
                    };
                    assert!(sweep_angle.abs() <= FRAC_PI_2 + 1e-9);
                }
            }
        }
    }

    #[test]
    fn a_typed_angle_or_radius_keeps_both_ends() {
        let (a, b) = (p(10., 10.), p(40., 10.));
        for sweep in [30., 90., 180., 270., -30., -90., -180., -270.] {
            let arc = Arc::between(a, b, sweep).unwrap();
            near(ends(&arc).0, a);
            near(ends(&arc).1, b);
            // Clockwise from left to right passes over the top.
            let middle = arc.at(arc.start_degrees + sweep / 2.);
            assert_eq!(middle.y < 10., sweep > 0., "{sweep}");
            // And its radius gives it back.
            let again = Arc::with_radius(a, b, arc.radius_mm + 1e-9, sweep).unwrap();
            assert!((again.sweep_degrees - sweep).abs() < 0.01, "{sweep}");
        }
        let short = Arc::with_radius(a, b, 14.9, 90.).unwrap_err().to_string();
        assert_eq!(
            short,
            "The radius must be at least 15.00 mm to reach both ends"
        );
    }

    #[test]
    fn arcs_that_cannot_be_drawn_are_refused() {
        let error = |arc: Result<Arc, DocumentError>| arc.unwrap_err().to_string();
        let line = "straight line";
        assert!(error(Arc::through(p(0., 0.), p(5., 5.), p(10., 10.))).contains(line));
        assert!(error(Arc::through(p(0., 0.), p(0., 0.), p(10., 10.))).contains(line));
        assert!(error(Arc::through(p(0., 0.), p(5., 0.), p(0., 0.))).contains(line));
        let arc = Arc {
            center: p(50., 50.),
            radius_mm: 10.,
            start_degrees: 0.,
            sweep_degrees: 90.,
        };
        for sweep_degrees in [0., 360., -400., f64::NAN] {
            assert!(
                Arc {
                    sweep_degrees,
                    ..arc
                }
                .geometry()
                .is_err()
            );
        }
        for radius_mm in [0., -5., 20_000., f64::INFINITY] {
            assert!(Arc { radius_mm, ..arc }.geometry().is_err());
        }
        assert!(error(Arc::between(p(1., 1.), p(1., 1.), 90.)).contains("radius"));
    }
}

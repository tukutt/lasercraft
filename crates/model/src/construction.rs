//! Construction lines: endless straight lines to draw against. They belong to
//! their sheet but are not objects, so no job, frame or export can hold them.
use crate::model::{DocumentError, Point};
use kurbo::Affine;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Construction lines on one sheet.
pub const MAX_LINES: usize = 64;
const MAX_POSITION_MM: f64 = 10_000.;

/// An endless line through a point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConstructionLine {
    /// A point the line goes through, in canvas mm.
    #[schemars(range(min = -10000.0, max = 10000.0))]
    pub x: f64,
    #[schemars(range(min = -10000.0, max = 10000.0))]
    pub y: f64,
    /// 0 is horizontal, 90 vertical; clockwise on the canvas.
    pub angle_degrees: f64,
}

impl ConstructionLine {
    pub fn horizontal(y: f64) -> Self {
        Self {
            x: 0.,
            y,
            angle_degrees: 0.,
        }
    }
    pub fn vertical(x: f64) -> Self {
        Self {
            x,
            y: 0.,
            angle_degrees: 90.,
        }
    }
    /// The same line with its angle from 0 up to 180.
    pub fn normalized(self) -> Self {
        let turned = self.angle_degrees.rem_euclid(180.);
        Self {
            // A tiny negative angle rounds to 180 itself.
            angle_degrees: if turned >= 180. { 0. } else { turned },
            ..self
        }
    }
    /// Unit direction, exact for horizontal and vertical lines.
    pub fn direction(&self) -> (f64, f64) {
        match self.angle_degrees {
            0. => (1., 0.),
            90. => (0., 1.),
            angle => {
                let (sin, cos) = angle.to_radians().sin_cos();
                (cos, sin)
            }
        }
    }
    /// The move that takes `p` straight onto the line.
    pub fn offset_from(&self, p: Point) -> (f64, f64) {
        let (dx, dy) = self.direction();
        let distance = (self.x - p.x) * -dy + (self.y - p.y) * dx;
        (-dy * distance, dx * distance)
    }
    /// Where two lines cross; none when they are parallel.
    pub fn crossing(&self, other: &Self) -> Option<Point> {
        let ((ax, ay), (bx, by)) = (self.direction(), other.direction());
        let cross = ax * by - ay * bx;
        if cross.abs() < 1e-9 {
            return None;
        }
        let along = ((other.x - self.x) * by - (other.y - self.y) * bx) / cross;
        Some(Point {
            x: self.x + ax * along,
            y: self.y + ay * along,
        })
    }
    /// The part inside a bed of this size; none when the line misses it.
    pub fn within(&self, width: f64, height: f64) -> Option<(Point, Point)> {
        let (dx, dy) = self.direction();
        let (mut from, mut to) = (f64::NEG_INFINITY, f64::INFINITY);
        for (at, step, size) in [(self.x, dx, width), (self.y, dy, height)] {
            if step.abs() < 1e-12 {
                if !(0. ..=size).contains(&at) {
                    return None;
                }
                continue;
            }
            let (a, b) = (-at / step, (size - at) / step);
            from = from.max(a.min(b));
            to = to.min(a.max(b));
        }
        let point = |along: f64| Point {
            x: self.x + dx * along,
            y: self.y + dy * along,
        };
        (from < to).then(|| (point(from), point(to)))
    }
    pub fn transformed(&self, affine: Affine) -> Self {
        let (dx, dy) = self.direction();
        let from = affine * kurbo::Point::new(self.x, self.y);
        let along = affine * kurbo::Point::new(self.x + dx, self.y + dy) - from;
        Self {
            x: from.x,
            y: from.y,
            angle_degrees: along.atan2().to_degrees(),
        }
        .normalized()
    }
}

/// The construction lines of a sheet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Construction {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<ConstructionLine>,
    /// Not drawn, and nothing snaps to them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Neither moved nor removed until unlocked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

/// A change to the construction lines; omitted fields keep their value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConstructionEdit {
    /// Replaces every line; an empty list removes them all. Refused while they are locked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = MAX_LINES))]
    pub lines: Option<Vec<ConstructionLine>>,
    /// Hidden lines are not drawn, and nothing snaps to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
}

impl Construction {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    /// The lines in view, which are those things snap to.
    pub fn visible(&self) -> &[ConstructionLine] {
        if self.hidden { &[] } else { &self.lines }
    }
    pub fn edited(&self, edit: ConstructionEdit) -> Result<Self, DocumentError> {
        let locked = edit.locked.unwrap_or(self.locked);
        let lines = match edit.lines {
            Some(_) if locked => return Err("Unlock the construction lines first".into()),
            Some(lines) => lines
                .into_iter()
                .map(ConstructionLine::normalized)
                .collect(),
            None => self.lines.clone(),
        };
        let next = Self {
            lines,
            hidden: edit.hidden.unwrap_or(self.hidden),
            locked,
        };
        next.validate()?;
        Ok(next)
    }
    pub fn validate(&self) -> Result<(), DocumentError> {
        if self.lines.len() > MAX_LINES {
            return Err(format!("A sheet holds up to {MAX_LINES} construction lines").into());
        }
        let ok = |line: &ConstructionLine| {
            line.x.abs() <= MAX_POSITION_MM
                && line.y.abs() <= MAX_POSITION_MM
                && (0. ..180.).contains(&line.angle_degrees)
        };
        if !self.lines.iter().all(ok) {
            return Err("A construction line needs a position within 10 m and an angle".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_cross_turn_and_are_checked() {
        let diagonal = ConstructionLine {
            x: 10.,
            y: 10.,
            angle_degrees: 45.,
        };
        let at = diagonal
            .crossing(&ConstructionLine::horizontal(30.))
            .unwrap();
        assert!((at.x - 30.).abs() < 1e-9 && (at.y - 30.).abs() < 1e-9);
        assert!(diagonal.crossing(&diagonal).is_none());
        let (dx, dy) = diagonal.offset_from(Point { x: 12., y: 10. });
        assert!((dx + 1.).abs() < 1e-9 && (dy - 1.).abs() < 1e-9);
        let turned = diagonal.transformed(Affine::rotate(std::f64::consts::FRAC_PI_2));
        assert!((turned.angle_degrees - 135.).abs() < 1e-9);
        assert!((turned.x + 10.).abs() < 1e-9 && (turned.y - 10.).abs() < 1e-9);

        // Drawn from edge to edge of the bed, or not at all.
        let (from, to) = diagonal.within(100., 50.).unwrap();
        assert!(from.x.abs() < 1e-9 && from.y.abs() < 1e-9);
        assert!((to.x - 50.).abs() < 1e-9 && (to.y - 50.).abs() < 1e-9);
        assert!(ConstructionLine::vertical(101.).within(100., 50.).is_none());
        assert!(
            ConstructionLine::horizontal(20.)
                .within(100., 50.)
                .is_some()
        );

        let edit = |angle: f64, x: f64| ConstructionEdit {
            lines: Some(vec![ConstructionLine {
                x,
                y: 0.,
                angle_degrees: angle,
            }]),
            ..Default::default()
        };
        let set = Construction::default().edited(edit(-90., 5.)).unwrap();
        assert_eq!(set.lines[0].angle_degrees, 90.);
        for bad in [edit(f64::NAN, 0.), edit(0., f64::INFINITY), edit(0., 1e5)] {
            assert!(set.edited(bad).is_err());
        }
        // Locked lines stay until the same or an earlier edit unlocks them.
        let lock = |locked| ConstructionEdit {
            locked: Some(locked),
            ..Default::default()
        };
        let locked = set.edited(lock(true)).unwrap();
        assert!(locked.edited(edit(0., 1.)).is_err());
        assert_eq!(locked.edited(lock(false)).unwrap(), set);
    }
}

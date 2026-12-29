//! Draws a cut sheet in perspective into an ordinary image, without a graphics
//! card: flat faces and upright walls, a depth buffer and one marked surface.
//! Presentation only; it never reads the document or the device.
use lasercraft_plan::finished_piece::Surface;
use std::thread;

/// A flat piece of the sheet: closed outlines (even-odd) between two heights.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solid {
    /// Closed outlines in mm, without a repeated end point.
    pub outlines: Vec<Vec<[f32; 2]>>,
    /// Height of the underside above the resting place of the sheet, in mm.
    pub lift: f32,
    /// How far it is moved across the sheet, with its marks.
    pub shift: [f32; 2],
}

/// How dark the laser leaves the point `x`, `y` of the top face at `progress`,
/// by kind of mark.
fn marked(surface: &Surface, x: f32, y: f32, progress: u16) -> [f32; 4] {
    let scale = surface.pixels_per_mm as f32;
    let (u, v) = (
        (x - surface.origin[0] as f32) * scale - 0.5,
        (y - surface.origin[1] as f32) * scale - 0.5,
    );
    let mut ink = [0.0; 4];
    if u < -1.0 || v < -1.0 || u > surface.width as f32 || v > surface.height as f32 {
        return ink;
    }
    let (left, top) = (u.floor(), v.floor());
    let (right, below) = (u - left, v - top);
    for (dx, dy, share) in [
        (0, 0, (1.0 - right) * (1.0 - below)),
        (1, 0, right * (1.0 - below)),
        (0, 1, (1.0 - right) * below),
        (1, 1, right * below),
    ] {
        let (x, y) = (left as isize + dx, top as isize + dy);
        if x < 0 || y < 0 || x >= surface.width as isize || y >= surface.height as isize {
            continue;
        }
        let index = y as usize * surface.width + x as usize;
        if surface.ink[index] > 0 && surface.when[index] <= progress {
            ink[usize::from(surface.kind[index])] += f32::from(surface.ink[index]) * share / 255.0;
        }
    }
    ink
}

/// Where the sheet is looked at from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Turn about the vertical, in degrees.
    pub turn: f32,
    /// Height of the eye: 90 is straight above, negative is from below.
    pub tilt: f32,
    pub zoom: f32,
    /// Shift of the picture, as a share of its smaller side.
    pub pan: [f32; 2],
}

impl Camera {
    pub const START: Self = Self {
        turn: -25.0,
        tilt: 45.0,
        zoom: 1.0,
        pan: [0.0, 0.0],
    };
    pub const ZOOM: std::ops::RangeInclusive<f32> = 0.2..=40.0;

    pub fn turned(mut self, turn: f32, tilt: f32) -> Self {
        self.turn = (self.turn + turn).rem_euclid(360.0);
        self.tilt = (self.tilt + tilt).clamp(-90.0, 90.0);
        self
    }

    pub fn moved(mut self, x: f32, y: f32) -> Self {
        let limit = 2.0 * self.zoom.max(1.0);
        self.pan[0] = (self.pan[0] + x).clamp(-limit, limit);
        self.pan[1] = (self.pan[1] + y).clamp(-limit, limit);
        self
    }

    /// Closer by `factor`, keeping what is at `at` (a share of the smaller
    /// side, from the middle of the picture) in its place.
    pub fn zoomed(mut self, factor: f32, at: [f32; 2]) -> Self {
        let zoom = (self.zoom * factor).clamp(*Self::ZOOM.start(), *Self::ZOOM.end());
        let real = zoom / self.zoom;
        self.zoom = zoom;
        for (pan, at) in self.pan.iter_mut().zip(at) {
            *pan = at - (at - *pan) * real;
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colours {
    pub background: [f32; 3],
    pub face: [f32; 3],
    pub edge: [f32; 3],
    /// By `MarkKind`.
    pub marks: [[f32; 3]; 4],
}

/// Everything one picture needs.
pub struct View<'a> {
    pub solids: &'a [Solid],
    pub surface: &'a Surface,
    /// Left, top, right and bottom of the sheet, in mm.
    pub sheet: [f32; 4],
    pub thickness: f32,
    pub camera: Camera,
    pub progress: f32,
    pub colours: Colours,
}

/// How far the eye is, in half diagonals of the sheet.
const DISTANCE: f32 = 4.0;

struct Projection {
    centre: [f32; 2],
    turn: (f32, f32),
    tilt: (f32, f32),
    distance: f32,
    focal: f32,
    middle: [f32; 2],
}

impl Projection {
    fn new(view: &View, width: usize, height: usize) -> Self {
        let [left, top, right, bottom] = view.sheet;
        let radius = ((right - left).hypot(bottom - top) / 2.0).max(0.1);
        let small = width.min(height) as f32;
        Self {
            centre: [(left + right) / 2.0, (top + bottom) / 2.0],
            turn: view.camera.turn.to_radians().sin_cos(),
            tilt: view.camera.tilt.to_radians().sin_cos(),
            distance: radius * DISTANCE,
            // At zoom 1 a tilted sheet fills the picture, with a little room.
            focal: view.camera.zoom * (width as f32 * 0.46).min(height as f32 * 0.6) * DISTANCE,
            middle: [
                width as f32 / 2.0 + view.camera.pan[0] * small,
                height as f32 / 2.0 + view.camera.pan[1] * small,
            ],
        }
    }

    /// Screen position and nearness (one over the distance).
    fn point(&self, x: f32, y: f32, z: f32) -> [f32; 3] {
        let (x, y) = (x - self.centre[0], y - self.centre[1]);
        let ((ts, tc), (s, c)) = (self.turn, self.tilt);
        let (across, along) = (x * tc - y * ts, x * ts + y * tc);
        let near = 1.0 / (self.distance - along * c - z * s).max(self.distance * 0.05);
        [
            self.middle[0] + self.focal * across * near,
            self.middle[1] + self.focal * (along * s - z * c) * near,
            near,
        ]
    }

    /// The nearness of the plane at height `z` along row `y`.
    fn plane(&self, y: f32, z: f32) -> f32 {
        let v = (y - self.middle[1]) / self.focal;
        (self.tilt.0 + self.tilt.1 * v) / (self.distance * self.tilt.0 - z)
    }

    /// The sheet position seen at `x`, `y` on the plane at height `z`.
    fn sheet(&self, x: f32, y: f32, z: f32, near: f32) -> [f32; 2] {
        let across = (x - self.middle[0]) / self.focal / near;
        let up = (y - self.middle[1]) / self.focal / near;
        let along = (up + z * self.tilt.1) / self.tilt.0;
        let (ts, tc) = self.turn;
        [
            across * tc + along * ts + self.centre[0],
            along * tc - across * ts + self.centre[1],
        ]
    }
}

struct Wall {
    /// Ends of the upper edge, then of the lower one.
    corners: [[f32; 3]; 4],
    colour: [f32; 3],
}

struct Face<'a> {
    outlines: Vec<Vec<[f32; 3]>>,
    /// Its first and last row.
    rows: [f32; 2],
    height: f32,
    shift: [f32; 2],
    surface: Option<&'a Surface>,
    colour: [f32; 3],
}

/// The highest and lowest of `points` on the screen.
fn ends<'a>(points: impl Iterator<Item = &'a [f32; 3]>) -> [f32; 2] {
    points.fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], p| {
        [low.min(p[1]), high.max(p[1])]
    })
}

fn shaded(colour: [f32; 3], light: f32) -> [f32; 3] {
    colour.map(|c| (c * light).min(1.0))
}

/// Draw `view` as rows of BGRA bytes. `smooth` samples each pixel four times.
pub fn draw(view: &View, width: usize, height: usize, smooth: bool) -> Vec<u8> {
    let times = if smooth { 2 } else { 1 };
    let (wide, high) = (width * times, height * times);
    let projection = Projection::new(view, wide, high);
    let above = view.camera.tilt >= 0.0;
    let mut faces = Vec::with_capacity(view.solids.len());
    let mut walls = Vec::new();
    for solid in view.solids {
        let (low, top) = (solid.lift, solid.lift + view.thickness);
        let height = if above { top } else { low };
        let at = |z: f32| -> Vec<Vec<[f32; 3]>> {
            let ([x, y], outlines) = (solid.shift, solid.outlines.iter());
            outlines
                .map(|o| {
                    o.iter()
                        .map(|p| projection.point(p[0] + x, p[1] + y, z))
                        .collect()
                })
                .collect()
        };
        let (tops, lows) = (at(top), at(low));
        // Seen from its edge a face has no area.
        if projection.tilt.0.abs() > 0.005 {
            faces.push(Face {
                rows: ends(if above { &tops } else { &lows }.iter().flatten()),
                outlines: if above { tops.clone() } else { lows.clone() },
                height,
                shift: solid.shift,
                surface: above.then_some(view.surface),
                colour: shaded(view.colours.face, if above { 1.0 } else { 0.8 }),
            });
        }
        for ((outline, tops), lows) in solid.outlines.iter().zip(&tops).zip(&lows) {
            for (index, a) in outline.iter().enumerate() {
                let next = (index + 1) % outline.len();
                let b = outline[next];
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let length = dx.hypot(dy);
                if length == 0.0 {
                    continue;
                }
                // Light from the upper left of the sheet, the same on both
                // sides of a wall.
                let light = 0.72 + 0.28 * ((dy * 0.8 - dx * 0.6) / length).abs();
                let corners = [tops[index], tops[next], lows[index], lows[next]];
                let rows = ends(corners.iter());
                if rows[1] > 0.0 && rows[0] < high as f32 {
                    walls.push(Wall {
                        corners,
                        colour: shaded(view.colours.edge, light),
                    });
                }
            }
        }
    }
    let mut picture = vec![0_u8; width * height * 4];
    let bands = thread::available_parallelism()
        .map_or(4, usize::from)
        .clamp(1, 12);
    let rows = height.div_ceil(bands).max(1);
    // Each band looks only at the walls that reach it.
    let mut reach = vec![Vec::new(); bands];
    for (index, wall) in walls.iter().enumerate() {
        let [low, high] = ends(wall.corners.iter()).map(|y| y.max(0.0) as usize / (rows * times));
        for list in &mut reach[low.min(bands - 1)..=high.min(bands - 1)] {
            list.push(index as u32);
        }
    }
    thread::scope(|scope| {
        for (band, out) in picture.chunks_mut(rows * width * 4).enumerate() {
            let (projection, faces, walls, reach) = (&projection, &faces, &walls, &reach[band]);
            scope.spawn(move || {
                let first = band * rows * times;
                let count = out.len() / (width * 4) * times;
                let mut near = vec![0.0_f32; wide * count];
                let mut colour = vec![view.colours.background; wide * count];
                let mut band = Band {
                    wide,
                    first,
                    count,
                    near: &mut near,
                    colour: &mut colour,
                };
                for &index in reach {
                    band.wall(&walls[index as usize]);
                }
                let mut crossings = vec![Vec::new(); count];
                for face in faces {
                    band.face(face, view, projection, &mut crossings);
                }
                let share = 255.0 / (times * times) as f32;
                for (index, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (index % width * times, index / width * times);
                    let mut sum = [0.0; 3];
                    for dy in 0..times {
                        for dx in 0..times {
                            let sample = colour[(y + dy) * wide + x + dx];
                            for (sum, sample) in sum.iter_mut().zip(sample) {
                                *sum += sample;
                            }
                        }
                    }
                    let [r, g, b] = sum.map(|c| (c * share + 0.5) as u8);
                    *pixel = [b, g, r, 255];
                }
            });
        }
    });
    picture
}

struct Band<'a> {
    wide: usize,
    first: usize,
    count: usize,
    near: &'a mut [f32],
    colour: &'a mut [[f32; 3]],
}

impl Band<'_> {
    /// The rows of this band whose middle lies between `low` and `high`.
    fn rows(&self, low: f32, high: f32) -> std::ops::Range<usize> {
        let row =
            |y: f32| ((y - 0.5).ceil() - self.first as f32).clamp(0.0, self.count as f32) as usize;
        row(low)..row(high)
    }

    fn columns(&self, left: f32, right: f32) -> std::ops::Range<usize> {
        let column = |x: f32| (x - 0.5).ceil().clamp(0.0, self.wide as f32) as usize;
        column(left)..column(right)
    }

    fn wall(&mut self, wall: &Wall) {
        let [a, b, c, d] = wall.corners;
        for [p, q, r] in [[a, b, c], [b, d, c]] {
            let area = (q[0] - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (q[1] - p[1]);
            if area.abs() < 1e-6 {
                continue;
            }
            let (low, high) = (p[1].min(q[1]).min(r[1]), p[1].max(q[1]).max(r[1]));
            // Nearness is linear on the screen.
            let slope_x = ((q[2] - p[2]) * (r[1] - p[1]) - (r[2] - p[2]) * (q[1] - p[1])) / area;
            let slope_y = ((r[2] - p[2]) * (q[0] - p[0]) - (q[2] - p[2]) * (r[0] - p[0])) / area;
            for row in self.rows(low, high) {
                let y = (row + self.first) as f32 + 0.5;
                let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
                for (s, e) in [(p, q), (q, r), (r, p)] {
                    if (s[1] <= y) != (e[1] <= y) {
                        let x = s[0] + (e[0] - s[0]) * (y - s[1]) / (e[1] - s[1]);
                        left = left.min(x);
                        right = right.max(x);
                    }
                }
                for column in self.columns(left, right) {
                    let x = column as f32 + 0.5;
                    let near = p[2] + slope_x * (x - p[0]) + slope_y * (y - p[1]);
                    let index = row * self.wide + column;
                    if near > self.near[index] {
                        self.near[index] = near;
                        self.colour[index] = wall.colour;
                    }
                }
            }
        }
    }

    fn face(
        &mut self,
        face: &Face,
        view: &View,
        projection: &Projection,
        crossings: &mut [Vec<f32>],
    ) {
        let rows = self.rows(face.rows[0], face.rows[1]);
        if rows.is_empty() {
            return;
        }
        for outline in &face.outlines {
            for (index, a) in outline.iter().enumerate() {
                let b = outline[(index + 1) % outline.len()];
                for row in self.rows(a[1].min(b[1]), a[1].max(b[1])) {
                    let y = (row + self.first) as f32 + 0.5;
                    crossings[row].push(a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]));
                }
            }
        }
        let progress = (view.progress.clamp(0.0, 1.0) * 65535.0) as u16;
        for row in rows {
            let crossings = &mut crossings[row];
            crossings.sort_unstable_by(f32::total_cmp);
            let y = (row + self.first) as f32 + 0.5;
            // In front of the walls that end at this face.
            let near = projection.plane(y, face.height) * 1.000_01;
            for span in crossings.as_chunks::<2>().0 {
                for column in self.columns(span[0], span[1]) {
                    let index = row * self.wide + column;
                    if near <= self.near[index] {
                        continue;
                    }
                    self.near[index] = near;
                    let mut colour = face.colour;
                    if let Some(surface) = face.surface {
                        let x = column as f32 + 0.5;
                        let [x, y] = projection.sheet(x, y, face.height, near);
                        let ink = marked(surface, x - face.shift[0], y - face.shift[1], progress);
                        for (ink, mark) in ink.into_iter().zip(view.colours.marks) {
                            for (colour, mark) in colour.iter_mut().zip(mark) {
                                *colour += (mark - *colour) * ink;
                            }
                        }
                    }
                    self.colour[index] = colour;
                }
            }
            crossings.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACE: [f32; 3] = [0.8, 0.6, 0.4];
    const INK: [f32; 3] = [0.0, 0.0, 1.0];

    fn ring(left: f32, top: f32, right: f32, bottom: f32) -> Vec<[f32; 2]> {
        vec![[left, top], [right, top], [right, bottom], [left, bottom]]
    }

    /// 200x200 pixels of a 100 mm sheet, as `[r, g, b]` at `x`, `y`.
    fn picture(solids: &[Solid], tilt: f32, progress: f32, x: usize, y: usize) -> [u8; 3] {
        let mut surface = Surface {
            origin: [10.0, 10.0],
            pixels_per_mm: 1.0,
            width: 10,
            height: 10,
            ink: vec![255; 100],
            when: vec![30_000; 100],
            kind: vec![1; 100],
        };
        surface.ink[0] = 0;
        let view = View {
            solids,
            surface: &surface,
            sheet: [0.0, 0.0, 100.0, 100.0],
            thickness: 10.0,
            camera: Camera {
                turn: 0.0,
                tilt,
                ..Camera::START
            },
            progress,
            colours: Colours {
                background: [0.0; 3],
                face: FACE,
                edge: [1.0, 0.0, 0.0],
                marks: [INK; 4],
            },
        };
        let picture = draw(&view, 200, 200, false);
        let at = (y * 200 + x) * 4;
        [picture[at + 2], picture[at + 1], picture[at]]
    }

    #[test]
    fn a_sheet_seen_from_above_has_its_openings() {
        let sheet = [Solid {
            outlines: vec![ring(0., 0., 100., 100.), ring(40., 40., 60., 60.)],
            lift: 0.0,
            shift: [0.0; 2],
        }];
        assert_eq!(picture(&sheet, 90.0, 0.0, 60, 60), [204, 153, 102]);
        // Straight through the opening, and beside the sheet.
        assert_eq!(picture(&sheet, 90.0, 0.0, 100, 100), [0, 0, 0]);
        assert_eq!(picture(&sheet, 90.0, 0.0, 2, 100), [0, 0, 0]);
        // At a slant the far wall of the opening shows its thickness.
        let shows_wall = (60..140).any(|y| {
            let [r, g, b] = picture(&sheet, 40.0, 0.0, 100, y);
            r > 150 && g == 0 && b == 0
        });
        assert!(shows_wall);
    }

    #[test]
    fn what_is_nearer_hides_what_is_behind() {
        let sheet = Solid {
            outlines: vec![ring(0., 0., 100., 100.)],
            lift: 0.0,
            shift: [0.0; 2],
        };
        let part = Solid {
            outlines: vec![ring(40., 40., 60., 60.)],
            lift: 40.0,
            shift: [0.0; 2],
        };
        // The order of the pieces does not matter.
        for solids in [[sheet.clone(), part.clone()], [part, sheet]] {
            let from_above = picture(&solids, 90.0, 1.0, 100, 100);
            let from_below = picture(&solids, -90.0, 1.0, 100, 100);
            assert_eq!(from_above, [204, 153, 102]);
            assert_eq!(from_below, [163, 122, 82]);
        }
    }

    #[test]
    fn marks_appear_when_the_job_reaches_them_on_the_top_only() {
        let sheet = [Solid {
            outlines: vec![ring(0., 0., 100., 100.)],
            lift: 0.0,
            shift: [0.0; 2],
        }];
        // 15 mm from the left and the top of the sheet.
        let at = |tilt, progress, y| picture(&sheet, tilt, progress, 49, y);
        assert_eq!(at(90.0, 0.2, 49), [204, 153, 102]);
        assert_eq!(at(90.0, 0.8, 49), [0, 0, 255]);
        assert_eq!(at(-90.0, 0.8, 151), [163, 122, 82]);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let camera = Camera::START.moved(0.1, 0.0).zoomed(2.0, [0.3, 0.2]);
        assert_eq!(camera.zoom, 2.0);
        assert!((camera.pan[0] - -0.1).abs() < 1e-6 && (camera.pan[1] - -0.2).abs() < 1e-6);
        assert_eq!(
            Camera::START.zoomed(1e9, [0.0; 2]).zoom,
            *Camera::ZOOM.end()
        );
        assert_eq!(Camera::START.turned(0.0, 500.0).tilt, 90.0);
    }
}

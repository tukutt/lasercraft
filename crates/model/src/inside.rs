//! Which cut outlines lie inside others, so that a part is not cut loose
//! before the holes in it are made.
use crate::engraving_geometry::{
    contains_point, point_bounds, region_contours, segment_distance, shape_geometry,
};
use crate::model::{Point, Shape};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Mutex, PoisonError};

/// Outlines closer than this touch: neither is inside the other.
const TOUCH_MM: f64 = 1e-3;

/// Left, top, right, bottom.
type Edges = [f64; 4];

struct Contour {
    points: Vec<Point>,
    bounds: Edges,
}

fn overlap(a: Edges, b: Edges) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

fn within(i: Edges, o: Edges) -> bool {
    o[0] < i[0] && o[1] < i[1] && i[2] < o[2] && i[3] < o[3]
}

/// The outline of a box.
fn framed(bounds: Edges) -> Contour {
    let [left, top, right, bottom] = bounds;
    let corners = [
        (left, top),
        (right, top),
        (right, bottom),
        (left, bottom),
        (left, top),
    ];
    Contour {
        points: corners.map(|(x, y)| Point { x, y }).to_vec(),
        bounds,
    }
}

fn contours(shape: &Shape) -> Vec<Contour> {
    (shape_geometry(shape).ok())
        .and_then(|geometry| region_contours(&geometry.path).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|points| Contour {
            bounds: point_bounds(&points),
            points,
        })
        .collect()
}

/// Whether two edges cross or touch.
fn meet(a: Point, b: Point, c: Point, d: Point) -> bool {
    let side = |p: Point, q: Point, r: Point| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    side(a, b, c) * side(a, b, d) < 0. && side(c, d, a) * side(c, d, b) < 0.
        || segment_distance(a, c, d) < TOUCH_MM
        || segment_distance(b, c, d) < TOUCH_MM
        || segment_distance(c, a, b) < TOUCH_MM
        || segment_distance(d, a, b) < TOUCH_MM
}

/// Whether all of `inner` lies inside the closed outline `outer`, without
/// touching it: one point does, and no edges meet.
fn encloses(outer: &Contour, inner: &Contour) -> bool {
    let i = inner.bounds;
    if outer.points.first() != outer.points.last()
        || !within(i, outer.bounds)
        || !contains_point(&outer.points, inner.points[0])
    {
        return false;
    }
    let around = |edge: &[Point]| {
        let [left, top, right, bottom] = point_bounds(edge);
        [
            left - TOUCH_MM,
            top - TOUCH_MM,
            right + TOUCH_MM,
            bottom + TOUCH_MM,
        ]
    };
    !outer.points.windows(2).any(|e| {
        let near = around(e);
        overlap(near, i)
            && (inner.points.windows(2))
                .any(|f| overlap(near, point_bounds(f)) && meet(e[0], e[1], f[0], f[1]))
    })
}

/// A box around a shape: its bounds, or for an ellipse, whose bounds take long
/// to work out exactly, the box of its frame.
fn roughly(shape: &Shape) -> Edges {
    if let Shape::Ellipse {
        radius_x: x,
        radius_y: y,
        transform,
        ..
    } = shape
    {
        let corner = |x, y| transform.apply(Point { x, y }).ok();
        let corners = [(-x, -y), (*x, -y), (*x, *y), (-x, *y)].map(|(x, y)| corner(x, y));
        return point_bounds(&corners.into_iter().flatten().collect::<Vec<_>>());
    }
    let (x, y, width, height) = shape.bounds();
    [x, y, x + width, y + height]
}

/// Calls `found` for each pair (inner, outer) of places in `shapes` where an
/// outline of the one lies inside an outline of the other. Pairs that `wanted`
/// turns down are not looked at.
pub(crate) fn find_inside<S>(
    shapes: &[&Shape],
    state: &mut S,
    wanted: impl Fn(&S, usize, usize) -> bool,
    found: impl Fn(&mut S, usize, usize),
) {
    let bounds: Vec<Edges> = shapes.iter().map(|shape| roughly(shape)).collect();
    let outlines: Vec<OnceCell<Vec<Contour>>> = shapes.iter().map(|_| OnceCell::new()).collect();
    let outline = |at: usize| outlines[at].get_or_init(|| contours(shapes[at]));
    let mut order: Vec<usize> = (0..shapes.len()).collect();
    order.sort_by(|a, b| bounds[*a][0].total_cmp(&bounds[*b][0]));
    // Those that reach the left edge of the one looked at.
    let mut open: Vec<usize> = Vec::new();
    for at in order {
        open.retain(|other| bounds[*other][2] >= bounds[at][0]);
        for &other in &open {
            if !overlap(bounds[at], bounds[other]) {
                continue;
            }
            for (inner, outer) in [(at, other), (other, at)] {
                // Most often the frame settles it, without the curves.
                let inside = || {
                    (within(bounds[inner], bounds[outer]) && {
                        let frame = framed(bounds[inner]);
                        outline(outer).iter().any(|o| encloses(o, &frame))
                    }) || (outline(inner).iter())
                        .filter(|i| within(i.bounds, bounds[outer]))
                        .any(|i| outline(outer).iter().any(|o| encloses(o, i)))
                };
                if wanted(state, inner, outer) && inside() {
                    found(state, inner, outer);
                }
            }
        }
        open.push(at);
    }
}

/// What was worked out for the last few sets of shapes. The order of the work
/// is asked for many times between two edits, even for each frame.
pub(crate) struct Recent<V>(Mutex<VecDeque<Known<V>>>);

/// Shapes, the lines each is on, and what was worked out for them.
type Known<V> = (Vec<Shape>, Vec<Vec<usize>>, V);

/// Shapes kept for all the sets together; the last set is always kept.
const MAX_RECENT: usize = 50_000;

impl<V: Clone> Recent<V> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    /// The value of `make` for these shapes and the lines each is on.
    pub(crate) fn get(&self, shapes: &[&Shape], lines: &[&[usize]], make: impl FnOnce() -> V) -> V {
        let sets = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let known = (sets().iter())
            .find(|(s, l, _)| l == lines && s.iter().eq(shapes.iter().copied()))
            .map(|(.., value)| value.clone());
        if let Some(value) = known {
            return value;
        }
        let value = make();
        let mut sets = sets();
        sets.push_back((
            shapes.iter().map(|shape| (*shape).clone()).collect(),
            lines.iter().map(|lines| lines.to_vec()).collect(),
            value.clone(),
        ));
        while sets.len() > 1 && sets.iter().map(|(s, ..)| s.len()).sum::<usize>() > MAX_RECENT {
            sets.pop_front();
        }
        value
    }
}

/// Every pair (inner, outer) of `shapes`, by their ids.
pub fn inside_pairs(shapes: &[&Shape]) -> Vec<(u64, u64)> {
    static RECENT: Recent<Vec<(u64, u64)>> = Recent::new();
    RECENT.get(shapes, &[], || {
        let mut pairs = Vec::new();
        find_inside(
            shapes,
            &mut pairs,
            |_, _, _| true,
            |pairs, inner, outer| pairs.push((shapes[inner].id(), shapes[outer].id())),
        );
        pairs
    })
}

/// `items` in their order, except that what is inside an item goes just before
/// it. Two that lie inside each other stay as they are.
pub(crate) fn inner_first<T: Copy + Eq + Hash>(items: &[T], pairs: &[(T, T)]) -> Vec<T> {
    let all: HashSet<(T, T)> = pairs.iter().copied().collect();
    let places: HashMap<T, usize> = items.iter().enumerate().map(|(at, t)| (*t, at)).collect();
    let mut inner: HashMap<T, Vec<T>> = HashMap::new();
    for &(a, b) in &all {
        if !all.contains(&(b, a)) && places.contains_key(&a) {
            inner.entry(b).or_default().push(a);
        }
    }
    for list in inner.values_mut() {
        // Taken from the end.
        list.sort_by_key(|item| std::cmp::Reverse(places[item]));
    }
    let mut seen = HashSet::new();
    let mut order = Vec::with_capacity(items.len());
    for &item in items {
        let mut stack = Vec::new();
        if seen.insert(item) {
            stack.push(item);
        }
        while let Some(&top) = stack.last() {
            match inner.get_mut(&top).and_then(Vec::pop) {
                Some(next) if seen.insert(next) => stack.push(next),
                Some(_) => {}
                None => order.extend(stack.pop()),
            }
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn path(id: u64, points: &[(f64, f64)]) -> Shape {
        let points: Vec<_> = points.iter().map(|(x, y)| json!({"x":x,"y":y})).collect();
        serde_json::from_value(json!({"kind":"path","id":id,"points":points})).unwrap()
    }
    fn square(id: u64, x: f64, y: f64, side: f64) -> Shape {
        let (right, bottom) = (x + side, y + side);
        path(
            id,
            &[(x, y), (right, y), (right, bottom), (x, bottom), (x, y)],
        )
    }
    /// Open at the top.
    fn u(id: u64) -> Shape {
        let arms = [
            (0., 0.),
            (10., 0.),
            (10., 40.),
            (30., 40.),
            (30., 0.),
            (40., 0.),
            (40., 50.),
            (0., 50.),
            (0., 0.),
        ];
        path(id, &arms)
    }

    #[test]
    fn inside_means_inside_the_outline_and_not_its_bounds() {
        let across = [(2., 30.), (38., 30.), (38., 45.), (2., 45.), (2., 30.)];
        let shapes = [
            u(1),
            // In the gap, in the left arm, every corner inside but across the
            // gap, along the edge, an open line, and the same outline again.
            square(2, 15., 10., 10.),
            square(3, 2., 10., 5.),
            path(4, &across),
            square(5, 0., 20., 5.),
            path(6, &[(3., 32.), (5., 35.)]),
            u(7),
        ];
        let mut pairs = inside_pairs(&shapes.iter().collect::<Vec<_>>());
        pairs.sort();
        assert_eq!(pairs, [(3, 1), (3, 7), (6, 1), (6, 4), (6, 7)]);
    }

    #[test]
    fn what_is_inside_goes_just_before_what_is_around_it() {
        // 3 in 1, 5 in 3, 4 and 2 around each other, 9 is not in the list.
        let pairs = [(3, 1), (5, 3), (5, 1), (4, 2), (2, 4), (9, 1)];
        assert_eq!(inner_first(&[1, 2, 3, 4, 5], &pairs), [5, 3, 1, 2, 4]);
        // A ring of three ends, with everything in it once.
        let ring = inner_first(&[1, 2, 3], &[(1, 2), (2, 3), (3, 1)]);
        assert_eq!(ring.len(), 3);
    }
}

//! Tabs and start points placed by hand; see `crate::hand_tabs`.
use super::*;

impl Controller {
    /// Where the hand-placed tabs of object `id` are on the canvas.
    pub fn hand_tabs(&self, id: u64) -> Result<Vec<Point>, CompositionError> {
        let (shape, assignment) = self.tabbed(id)?;
        Ok(crate::hand_tabs::positions(shape, &assignment.hand_tabs))
    }
    /// Replace the hand-placed tabs of object `id`, each at the nearest point
    /// of its closed outlines; one undo step. False when nothing changed.
    pub fn set_hand_tabs(&mut self, id: u64, points: &[Point]) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let (shape, assignment) = self.tabbed(id)?;
        let tabs = crate::hand_tabs::place(shape, points)?;
        if tabs == assignment.hand_tabs {
            return Ok(false);
        }
        let mut next = self.document().clone();
        next.processing_settings
            .iter_mut()
            .find(|a| a.shape_id == id)
            .expect("found above")
            .hand_tabs = tabs;
        self.commit_composition(next, self.selection_targets.clone(), false)?;
        Ok(true)
    }
    /// Where the cuts of object `id` start on the canvas, for the outlines given
    /// a start point.
    pub fn start_points(&self, id: u64) -> Result<Vec<Point>, CompositionError> {
        let (shape, assignment) = self.tabbed(id)?;
        Ok(crate::hand_tabs::positions(shape, &assignment.start_points))
    }
    /// Replace the start points of object `id`, each at the nearest point of its
    /// closed outlines, the last one on an outline counting; one undo step.
    /// False when nothing changed.
    pub fn set_start_points(
        &mut self,
        id: u64,
        points: &[Point],
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let (shape, assignment) = self.tabbed(id)?;
        let starts = crate::hand_tabs::place_starts(shape, points)?;
        if starts == assignment.start_points {
            return Ok(false);
        }
        let mut next = self.document().clone();
        next.processing_settings
            .iter_mut()
            .find(|a| a.shape_id == id)
            .expect("found above")
            .start_points = starts;
        self.commit_composition(next, self.selection_targets.clone(), false)?;
        Ok(true)
    }
    fn tabbed(
        &self,
        id: u64,
    ) -> Result<(&Shape, &crate::material_context::VectorAssignment), CompositionError> {
        let document = self.document();
        let shape = document.shapes.iter().find(|s| s.id() == id);
        let assignment = document
            .processing_settings
            .iter()
            .find(|a| a.shape_id == id);
        shape
            .zip(assignment)
            .ok_or_else(|| CompositionError::validation(format!("Shape #{id} has no outline")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_edit::{NodeRef, PathEdit};

    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn near(c: &Controller, id: u64, expected: &[(f64, f64)]) {
        let tabs = c.hand_tabs(id).unwrap();
        assert_eq!(tabs.len(), expected.len(), "{tabs:?}");
        for (tab, &(x, y)) in tabs.iter().zip(expected) {
            assert!(
                (tab.x - x).abs() < 1e-6 && (tab.y - y).abs() < 1e-6,
                "{tabs:?} instead of {expected:?}"
            );
        }
    }
    fn target(id: u64) -> [SelectionTarget; 1] {
        [SelectionTarget::Shape { id }]
    }

    #[test]
    fn placing_tabs_is_one_undo_step_and_they_follow_edits() {
        let mut c = Controller::new();
        let id = c.add_rectangle(20., 20., 40., 20.).unwrap();
        assert!(
            c.set_hand_tabs(id, &[point(30., 21.), point(60., 35.)])
                .unwrap()
        );
        near(&c, id, &[(30., 20.), (60., 35.)]);
        assert!(
            !c.set_hand_tabs(id, &[point(30., 20.), point(60., 35.)])
                .unwrap()
        );
        c.translate_targets(&target(id), 100., 10.).unwrap();
        near(&c, id, &[(130., 30.), (160., 45.)]);
        c.set_bounds(id, 100., 100., 80., 40.).unwrap();
        near(&c, id, &[(120., 100.), (180., 130.)]);
        c.flip_targets(&target(id), crate::flip::FlipAxis::Horizontal)
            .unwrap();
        near(&c, id, &[(160., 100.), (100., 130.)]);
        while c.hand_tabs(id).is_ok_and(|tabs| !tabs.is_empty()) {
            assert!(c.undo());
        }
        assert_eq!(c.document().shapes.len(), 1, "one step placed both tabs");
    }

    #[test]
    fn copies_keep_their_tabs_and_new_or_pasted_settings_do_not_bring_any() {
        let mut c = Controller::new();
        let id = c.add_rectangle(20., 20., 40., 20.).unwrap();
        c.set_hand_tabs(id, &[point(30., 20.)]).unwrap();
        let copies = c.duplicate_targets(&target(id)).unwrap();
        let SelectionTarget::Shape { id: copy } = copies.selection_targets[0] else {
            panic!("{copies:?}");
        };
        c.set_bounds(copy, 20., 70., 40., 20.).unwrap();
        near(&c, copy, &[(30., 70.)]);
        // Moving the copy leaves the original's tab alone.
        c.translate_targets(&target(copy), 10., 0.).unwrap();
        near(&c, id, &[(30., 20.)]);
        near(&c, copy, &[(40., 70.)]);
        let new = c.add_rectangle(100., 100., 10., 10.).unwrap();
        near(&c, new, &[]);
        let mut project = Controller::new();
        project.load_json(&c.document().to_json().unwrap()).unwrap();
        near(&project, copy, &[(40., 70.)]);
    }

    /// Start points are kept, copied and cleared the way tabs are, but an
    /// outline has only one.
    #[test]
    fn a_start_point_follows_its_object_and_each_outline_has_one() {
        let mut c = Controller::new();
        let id = c.add_rectangle(20., 20., 40., 20.).unwrap();
        let start = |c: &Controller, id: u64| c.start_points(id).unwrap()[0];
        assert!(
            c.set_start_points(id, &[point(30., 20.), point(60., 31.)])
                .unwrap()
        );
        assert_eq!(c.start_points(id).unwrap(), [point(60., 31.)]);
        assert!(c.set_start_points(id, &[point(40., 30.)]).is_err());
        c.translate_targets(&target(id), 100., 10.).unwrap();
        assert!((start(&c, id).x - 160.).abs() < 1e-9);
        assert!((start(&c, id).y - 41.).abs() < 1e-9);
        let copies = c.duplicate_targets(&target(id)).unwrap();
        let SelectionTarget::Shape { id: copy } = copies.selection_targets[0] else {
            panic!("{copies:?}");
        };
        assert_eq!(c.start_points(copy).unwrap().len(), 1);
        let new = c.add_rectangle(20., 100., 10., 10.).unwrap();
        assert!(c.start_points(new).unwrap().is_empty());
        assert!(c.hand_tabs(id).unwrap().is_empty());
        // Joined, the two outlines each have their own.
        let hole = c.add_rectangle(125., 35., 5., 5.).unwrap();
        let both = [id, hole].map(|id| SelectionTarget::Shape { id });
        let joined = c.make_compound(&both).unwrap();
        c.set_start_points(joined, &[point(120., 40.), point(130., 37.)])
            .unwrap();
        assert_eq!(c.start_points(joined).unwrap().len(), 2);
    }

    /// Released from a compound path, each outline takes the tabs on it.
    #[test]
    fn split_parts_take_their_own_tabs() {
        let mut c = Controller::new();
        let outer = c.add_rectangle(20., 20., 40., 40.).unwrap();
        let inner = c.add_rectangle(30., 30., 10., 10.).unwrap();
        let both = [outer, inner].map(|id| SelectionTarget::Shape { id });
        let joined = c.make_compound(&both).unwrap();
        c.set_hand_tabs(joined, &[point(50., 20.), point(30., 35.), point(20., 25.)])
            .unwrap();
        let parts = c.release_compound(&target(joined)).unwrap();
        assert_eq!(parts.len(), 2);
        for id in parts {
            let shape = c.document().shapes.iter().find(|s| s.id() == id).unwrap();
            if shape.bounds().2 > 20. {
                near(&c, id, &[(50., 20.), (20., 25.)]);
            } else {
                near(&c, id, &[(30., 35.)]);
            }
        }
    }

    /// A node edit turns the rectangle into a path in canvas coordinates; its
    /// tabs stay in place, also when the path then moves.
    #[test]
    fn tabs_survive_a_node_edit() {
        let mut c = Controller::new();
        let id = c.add_rectangle(20., 20., 40., 20.).unwrap();
        c.set_hand_tabs(id, &[point(30., 40.)]).unwrap();
        c.edit_path(
            id,
            &PathEdit::MoveNodes {
                nodes: vec![NodeRef {
                    contour: 0,
                    node: 1,
                }],
                dx: 30.,
                dy: -15.,
            },
        )
        .unwrap();
        near(&c, id, &[(30., 40.)]);
        c.translate_targets(&target(id), 5., 5.).unwrap();
        near(&c, id, &[(35., 45.)]);
    }

    #[test]
    fn tabs_follow_every_kind_of_shape_when_it_turns_and_scales() {
        let mut c = Controller::new();
        let square = [(150., 100.), (170., 100.), (170., 120.), (150., 100.)];
        let ids = [
            c.add_rectangle(20., 20., 40., 20.).unwrap(),
            c.add_ellipse(80., 20., 40., 20.).unwrap(),
            c.add_path(square.map(|(x, y)| point(x, y)).to_vec())
                .unwrap(),
        ];
        for id in ids {
            let shape = |c: &Controller| {
                let shapes = &c.document().shapes;
                shapes.iter().find(|s| s.id() == id).unwrap().clone()
            };
            let (x, y, ..) = shape(&c).bounds();
            // The point of the outline nearest the box's top-left corner.
            let (start, _) = crate::hand_tabs::nearest_point(&shape(&c), point(x, y)).unwrap();
            c.set_hand_tabs(id, &[start]).unwrap();
            let before = shape(&c).transform().affine();
            let mut next = c.document().clone();
            next.shapes
                .iter_mut()
                .find(|s| s.id() == id)
                .unwrap()
                .retransform(
                    kurbo::Affine::translate((90., 90.))
                        * kurbo::Affine::rotate(0.7)
                        * kurbo::Affine::scale_non_uniform(1.5, 0.5),
                )
                .unwrap();
            c.commit_composition(next, Vec::new(), false).unwrap();
            let moved = shape(&c).transform().affine()
                * before.inverse()
                * kurbo::Point::new(start.x, start.y);
            near(&c, id, &[(moved.x, moved.y)]);
            let (_, off) =
                crate::hand_tabs::nearest_point(&shape(&c), c.hand_tabs(id).unwrap()[0]).unwrap();
            assert!(off < 0.02, "{off}");
        }
    }
}

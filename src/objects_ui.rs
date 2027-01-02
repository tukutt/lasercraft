//! The Objects panel's view model lives in `lasercraft_ui_model::objects`.
pub use lasercraft_ui_model::objects::*;

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::{
        composition::SelectionTarget, material_context::VectorOperation, model::GroupMember,
    };
    use lasercraft_ui_model::tree::{ObjectsPanel, Row, row_selection, with_work};
    #[test]
    fn rows_keep_mixed_root_order_and_persistent_names() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(1., 1., 2., 2.).unwrap();
        let b = c.add_rectangle(5., 1., 2., 2.).unwrap();
        let d = c.add_rectangle(9., 1., 2., 2.).unwrap();
        let shape = |id| SelectionTarget::Shape { id };
        let group = c.group_targets(&[shape(b), shape(d)]).unwrap().group_id;
        c.rename_object(shape(a), "Loose reference").unwrap();
        let tree = rows(c.document());
        assert_eq!(tree[0].target, shape(a));
        assert_eq!(tree[0].title, "Loose reference");
        assert_eq!(tree[1].target, SelectionTarget::Group { id: group });
        assert_eq!(tree[2].depth, 1);
    }
    #[test]
    fn tree_gestures_toggle_children_and_select_visible_ranges() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        let d = c.add_rectangle(50., 10., 10., 10.).unwrap();
        let mut doc = c.document().clone();
        doc.groups.push(lasercraft::model::ShapeGroup {
            id: 7,
            members: vec![GroupMember::Shape { id: a }, GroupMember::Shape { id: b }],
        });
        let shape = |id| SelectionTarget::Shape { id };
        let group = SelectionTarget::Group { id: 7 };
        let open = ObjectsPanel::default().rows(&doc);
        let key = |target| {
            (open.iter().map(|row| row.key))
                .find(|key| key.target() == Some(target))
                .unwrap()
        };
        let mut panel = ObjectsPanel::default();
        panel.toggle(key(group));
        let folded = panel.rows(&doc);
        let select = |rows: &[Row], current: &[_], anchor, clicked, toggle, range| {
            let (anchor, clicked) = (Some(key(anchor)), key(clicked));
            row_selection(&doc, rows, current, anchor, clicked, toggle, range)
        };
        assert_eq!(
            select(&open, &[shape(a)], shape(a), shape(b), true, false),
            vec![shape(a), shape(b)]
        );
        assert_eq!(
            select(&open, &[group], group, shape(a), true, false),
            vec![shape(b)]
        );
        assert_eq!(
            select(&open, &[shape(a)], shape(a), shape(d), false, true),
            vec![shape(a), shape(b), shape(d)]
        );
        assert_eq!(
            select(&open, &[shape(d)], shape(a), shape(b), true, true),
            vec![shape(d), shape(a), shape(b)]
        );
        assert_eq!(
            select(&folded, &[shape(a)], shape(a), shape(d), false, true),
            vec![shape(d)]
        );
        assert_eq!(
            select(&open, &[shape(d)], shape(d), group, false, true),
            vec![group, shape(d)]
        );
    }

    #[test]
    fn nested_selection_keeps_ancestors_and_operation_scope() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        let outside = c.add_rectangle(50., 10., 10., 10.).unwrap();
        c.set_vector_operation(b, VectorOperation::Cut, c.vector_state().selection_epoch)
            .unwrap();
        c.set_vector_operation(
            outside,
            VectorOperation::Cut,
            c.vector_state().selection_epoch,
        )
        .unwrap();
        let mut doc = c.document().clone();
        doc.groups = vec![
            lasercraft::model::ShapeGroup {
                id: 10,
                members: vec![GroupMember::Group { id: 11 }, GroupMember::Shape { id: b }],
            },
            lasercraft::model::ShapeGroup {
                id: 11,
                members: vec![GroupMember::Shape { id: a }],
            },
        ];
        let shape = |id| SelectionTarget::Shape { id };
        let group = |id| SelectionTarget::Group { id };
        assert_eq!(group_path(&doc, &[shape(a)]), vec![10, 11]);
        assert_eq!(group_path(&doc, &[group(11)]), vec![10, 11]);
        assert_eq!(group_path(&doc, &[shape(a), shape(b)]), vec![10]);
        assert!(group_path(&doc, &[shape(a), shape(outside)]).is_empty());
        assert_eq!(scope_targets(&doc, &[shape(a)]), vec![group(11)]);
        assert_eq!(scope_targets(&doc, &[shape(b)]), vec![group(10)]);
        assert_eq!(scope_targets(&doc, &[]), vec![group(10), shape(outside)]);
        let tree = rows(&doc);
        assert_eq!(
            tree.iter().map(|r| (r.target, r.depth)).collect::<Vec<_>>(),
            vec![
                (group(10), 0),
                (group(11), 1),
                (shape(a), 2),
                (shape(b), 1),
                (shape(outside), 0)
            ]
        );
        let mut panel = ObjectsPanel::default();
        let listed = panel.rows(&doc);
        let inner = (listed.iter().map(|row| row.key))
            .find(|key| key.target() == Some(group(11)))
            .unwrap();
        panel.toggle(inner);
        assert_eq!(panel.rows(&doc).len(), listed.len() - 1);
    }

    #[test]
    fn actions_list_a_group_twice_and_folding_only_changes_rows() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        c.set_vector_operation(a, VectorOperation::Fill, c.vector_state().selection_epoch)
            .unwrap();
        c.set_vector_operation(b, VectorOperation::Cut, c.vector_state().selection_epoch)
            .unwrap();
        let mut doc = c.document().clone();
        doc.groups.push(lasercraft::model::ShapeGroup {
            id: 7,
            members: vec![GroupMember::Shape { id: a }, GroupMember::Shape { id: b }],
        });
        let before = doc.clone();
        // The group is under both actions; folding one leaves the other.
        let mut panel = ObjectsPanel::default();
        let listed = panel.rows(&doc);
        let groups: Vec<_> = (listed.iter().map(|row| row.key))
            .filter(|key| key.target() == Some(SelectionTarget::Group { id: 7 }))
            .collect();
        assert_eq!(groups.len(), 2);
        panel.toggle(groups[0]);
        assert_eq!(panel.rows(&doc).len(), listed.len() - 1);
        assert_eq!(
            with_work(&doc, Work::laser(VectorOperation::Fill)),
            vec![SelectionTarget::Shape { id: a }]
        );
        assert_eq!(
            summary(&doc, &[SelectionTarget::Group { id: 7 }]),
            "1 Engrave · 1 Cut"
        );
        assert_eq!(doc, before);
    }
}

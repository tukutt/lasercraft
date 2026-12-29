//! Arrays of the selection, and keeping their copies in line with their
//! source. An array is made, edited and released in one history step each;
//! an edit of the source carries its copies along in the same step.
use super::*;
use crate::arrays::{ArrayCopy, ArrayLayout, array_copies, bounds_center, default_circle_center};
use crate::live_arrays::{LiveArray, moved_together, moves};
use crate::output::OutputScope;

fn invalid(message: &str) -> CompositionError {
    CompositionError::validation(message)
}

fn shape_targets(ids: &[u64]) -> Vec<SelectionTarget> {
    (ids.iter())
        .map(|&id| SelectionTarget::Shape { id })
        .collect()
}

fn find(document: &Document, id: u64) -> Option<&Shape> {
    document.shapes.iter().find(|shape| shape.id() == id)
}

/// The shapes `ids` as they were before the array's frame, in a document of
/// their own.
fn unframed(
    document: &Document,
    array: &LiveArray,
    ids: &[u64],
) -> Result<Document, CompositionError> {
    let shapes = (document.shapes.iter())
        .filter(|shape| ids.contains(&shape.id()))
        .cloned()
        .collect();
    let mut own = Document {
        width_mm: document.width_mm,
        height_mm: document.height_mm,
        shapes,
        ..Default::default()
    };
    if !array.frame.is_identity() {
        let back = array.frame.affine().inverse();
        for shape in &mut own.shapes {
            shape.retransform(back)?;
        }
    }
    Ok(own)
}

/// Where the copies of an array go, and the centre they turn about, both as
/// before its frame.
fn array_places(
    document: &Document,
    array: &LiveArray,
) -> Result<(Vec<ArrayCopy>, Point), CompositionError> {
    let ids: Vec<u64> = array.source.iter().copied().chain(array.path()).collect();
    let own = unframed(document, array, &ids)?;
    let bounds = targets_bounds_in(&own, &shape_targets(&array.source))?;
    Ok((
        array_copies(&array.layout, bounds, &own)?,
        bounds_center(bounds),
    ))
}

/// The map from the source to each copy of `array`, for a preview.
pub fn array_maps(
    document: &Document,
    array: &LiveArray,
) -> Result<Vec<kurbo::Affine>, CompositionError> {
    let (copies, center) = array_places(document, array)?;
    let center = kurbo::Vec2::new(center.x, center.y);
    let frame = array.frame.affine();
    Ok((copies.into_iter())
        .map(|copy| {
            frame
                * kurbo::Affine::translate(center + kurbo::Vec2::new(copy.dx, copy.dy))
                * kurbo::Affine::rotate(copy.degrees.to_radians())
                * kurbo::Affine::translate(-center)
                * frame.inverse()
        })
        .collect())
}

fn parent_of(document: &Document, member: GroupMember) -> Option<u64> {
    (document.groups.iter())
        .find(|g| g.members.contains(&member))
        .map(|g| g.id)
}

/// The largest objects made of nothing but `ids`: whole groups where they
/// can be, and single shapes.
fn roots_of(document: &Document, ids: &[u64]) -> Vec<SelectionTarget> {
    let whole = |group: u64| {
        composition::resolve_targets(document, &[SelectionTarget::Group { id: group }])
            .is_ok_and(|leaves| leaves.iter().all(|id| ids.contains(id)))
    };
    let mut roots = Vec::new();
    for &id in ids {
        let mut member = GroupMember::Shape { id };
        while let Some(group) = parent_of(document, member).filter(|g| whole(*g)) {
            member = GroupMember::Group { id: group };
        }
        let root = match member {
            GroupMember::Shape { id } => SelectionTarget::Shape { id },
            GroupMember::Group { id } => SelectionTarget::Group { id },
        };
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// The group new copies belong in: the one that holds both the source and
/// other copies of the array.
fn shared_group(document: &Document, array: &LiveArray, root: SelectionTarget) -> Option<u64> {
    let id = parent_of(document, composition::member(root))?;
    let leaves = composition::resolve_targets(document, &[SelectionTarget::Group { id }]).ok()?;
    array
        .copy_ids()
        .any(|copy| leaves.contains(&copy))
        .then_some(id)
}

/// Whether each copy of the shape shows another number or data row.
fn counts(shape: &Shape) -> bool {
    matches!(shape, Shape::Text { spec, .. }
        if spec.variables.is_some()
            && crate::text_variables::TextVariables::counts(&spec.text))
}

/// Whether shape `id` has the same settings, power and print colours in both.
fn same_settings(before: &Document, after: &Document, id: u64) -> bool {
    before.vector_assignment(id).ok() == after.vector_assignment(id).ok()
        && before.power_scale(id) == after.power_scale(id)
        && before.print_style(id) == after.print_style(id)
}

/// Whether anything changed that the copies of `source` take over.
fn source_changed(before: &Document, after: &Document, source: &[u64]) -> bool {
    let masks = |document: &Document| -> Vec<_> {
        (document.clip_masks.iter())
            .filter(|clip| source.contains(&clip.mask))
            .cloned()
            .collect()
    };
    let shown = |document: &Document, id| {
        (
            document.output_enabled(OutputScope::PRIMARY, id),
            document.is_hidden(id),
        )
    };
    masks(before) != masks(after)
        || source.iter().any(|&id| {
            find(before, id) != find(after, id)
                || !same_settings(before, after, id)
                || shown(before, id) != shown(after, id)
                || before.warped_shape(id) != after.warped_shape(id)
        })
}

impl Controller {
    /// Add the copies `layout` makes of the targets (each a duplicate turned
    /// about the selection centre and moved), keep the source, and select the
    /// source with every copy, in one history step. The copies follow the
    /// source until the array is released.
    pub fn array_targets(
        &mut self,
        targets: &[SelectionTarget],
        layout: &ArrayLayout,
    ) -> Result<DuplicateResult, CompositionError> {
        self.composition_edit()?;
        let mut roots = composition::normalize_targets(self.document(), targets)?;
        if let ArrayLayout::Path(array) = layout {
            // The path is often selected with what goes along it.
            roots.retain(|target| *target != SelectionTarget::Shape { id: array.path });
            if roots.is_empty() {
                return Err(invalid("Select something to copy besides the path"));
            }
        }
        let source = composition::resolve_targets(self.document(), &roots)?;
        if matches!(layout, ArrayLayout::Path(array) if source.contains(&array.path)) {
            return Err(invalid("The path can't be part of a copied group"));
        }
        let mut layout = *layout;
        if let ArrayLayout::Circular(circle) = &mut layout {
            // Fixed now, so that moving the source later changes the radius.
            let bounds = self.targets_bounds(&roots)?;
            circle.center.get_or_insert(default_circle_center(bounds));
        }
        let mut next = self.document().clone();
        next.arrays.push(LiveArray {
            id: next.next_array_id(),
            layout,
            frame: Default::default(),
            source,
            copies: Vec::new(),
        });
        let at = next.arrays.len() - 1;
        let mut added = self.fill_array(&mut next, at, true)?;
        if next.arrays[at].copies.is_empty() {
            return Err(invalid("The array adds no copies"));
        }
        added.selection_targets.splice(0..0, roots);
        self.commit_composition(next, added.selection_targets.clone(), false)?;
        added.selection_targets = self.selection_targets.clone();
        Ok(added)
    }

    /// Lay out anew the array the targets are in. Copies that were deleted
    /// or changed on their own come back; the whole array is selected.
    /// Returns what was added.
    pub fn edit_array(
        &mut self,
        targets: &[SelectionTarget],
        layout: &ArrayLayout,
    ) -> Result<DuplicateResult, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        let ids = composition::resolve_targets(&next, targets)?;
        let at = (ids.iter())
            .find_map(|id| next.array_of(*id))
            .and_then(|array| next.arrays.iter().position(|a| a.id == array.id))
            .ok_or_else(|| invalid("Select an array or one of its copies"))?;
        let array = &mut next.arrays[at];
        array.layout = *layout;
        if array.path().is_some_and(|id| array.members().contains(&id)) {
            return Err(invalid("The path can't be part of the array"));
        }
        if matches!(layout, ArrayLayout::Circular(circle) if circle.center.is_none()) {
            return Err(invalid("Give the circle's centre"));
        }
        let mut added = self.fill_array(&mut next, at, true)?;
        if next.arrays[at].copies.is_empty() {
            return Err(invalid("The array adds no copies"));
        }
        let selection = roots_of(&next, &next.arrays[at].members());
        self.commit_composition(next, selection, false)?;
        added.selection_targets = self.selection_targets.clone();
        Ok(added)
    }

    /// Turn the copies of the arrays the targets are in into objects of
    /// their own. Returns how many arrays there were.
    pub fn release_array(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<usize, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        let released = next.release_arrays(&ids);
        if released == 0 {
            return Err(invalid("Select an array or one of its copies"));
        }
        let selection = composition::normalize_targets(self.document(), targets)?;
        self.commit_composition(next, selection, false)?;
        Ok(released)
    }

    /// Bring every array of the candidate in line with the edit that made
    /// it: copies follow their source and path, a copy changed or deleted on
    /// its own leaves a gap, and an array without source or copies ends.
    pub(super) fn settle_arrays(&self, next: &mut Document) -> Result<(), DocumentError> {
        let mut at = 0;
        while at < next.arrays.len() {
            if self.settle_array(next, at)? {
                at += 1;
            } else {
                next.arrays.remove(at);
            }
        }
        next.prune_arrays();
        Ok(())
    }

    /// Settle one array; false when nothing is left of it.
    fn settle_array(&self, next: &mut Document, at: usize) -> Result<bool, DocumentError> {
        let before = self.document.as_ref();
        let here: std::collections::HashSet<u64> = next.shapes.iter().map(Shape::id).collect();
        let mut array = next.arrays[at].clone();
        for id in array.copies.iter_mut().flatten() {
            *id = id.filter(|id| here.contains(id));
        }
        let kept: Vec<bool> = array.source.iter().map(|id| here.contains(id)).collect();
        if !kept.contains(&true) || array.path().is_some_and(|id| !here.contains(&id)) {
            return Ok(false);
        }
        if kept.contains(&false) {
            // A shape taken out of the source goes from every copy too.
            let gone: Vec<u64> = (array.copies.iter())
                .flat_map(|copy| copy.iter().zip(&kept))
                .filter(|(_, kept)| !**kept)
                .filter_map(|(id, _)| *id)
                .collect();
            let mut keep = kept.iter();
            array.source.retain(|_| keep.next() == Some(&true));
            for copy in &mut array.copies {
                let mut keep = kept.iter();
                copy.retain(|_| keep.next() == Some(&true));
            }
            remove_shapes(next, before, &gone);
        }
        if array.copy_ids().next().is_none() {
            return Ok(false);
        }
        let old = before.arrays.iter().find(|old| old.id == array.id);
        // A new array, or one just laid out, is in line already.
        let Some(old) = old.filter(|old| (old.layout, old.frame) == (array.layout, array.frame))
        else {
            next.arrays[at] = array;
            return Ok(true);
        };
        let grown = old.source.len() < array.source.len();
        let path = array.path();
        let path_changed = path.is_some_and(|id| find(before, id) != find(next, id));
        // What is left of a source is laid out anew at once, not at some later
        // edit.
        let shrunk = kept.contains(&false);
        if !grown && !shrunk && !path_changed && !source_changed(before, next, &array.source) {
            for copy in &mut array.copies {
                let own = copy.iter().flatten().any(|&id| {
                    find(before, id).is_some_and(|old| {
                        Some(old) != find(next, id) || !same_settings(before, next, id)
                    })
                });
                if own {
                    copy.fill(None);
                }
            }
            let left = array.copy_ids().next().is_some();
            next.arrays[at] = array;
            return Ok(left);
        }
        let mut all = array.members();
        all.extend(path);
        let moved = moved_together(before, next, &all).filter(|map| !shrunk && moves(*map));
        if let Some(map) = moved {
            array.follow(map)?;
            next.arrays[at] = array;
            return Ok(true);
        }
        // A numbered text that became a path no longer counts: its copies
        // would all take its number, so they keep their own instead.
        let counted = |id: u64| {
            find(before, id).is_some_and(counts)
                && !matches!(find(next, id), Some(Shape::Text { .. }))
        };
        if array.source.iter().any(|id| counted(*id)) {
            return Ok(false);
        }
        next.arrays[at] = array;
        self.leave_separately_edited(next, at)
            .and_then(|()| self.fill_array(next, at, false))
            .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Take out of array `at` the copies this edit itself put somewhere else
    /// than the array would, such as when its items are nested or aligned one
    /// by one: they stay where the edit put them.
    fn leave_separately_edited(
        &self,
        next: &mut Document,
        at: usize,
    ) -> Result<(), CompositionError> {
        let edited = |id: u64| {
            let old = find(self.document(), id);
            old.is_some() && old != find(next, id)
        };
        if !next.arrays[at].copy_ids().any(edited) {
            return Ok(());
        }
        let mut placed = next.clone();
        self.fill_array(&mut placed, at, false)?;
        let stays = |id: u64| {
            !edited(id)
                || find(next, id) == find(&placed, id)
                || moved_together(next, &placed, &[id]).is_some_and(|map| !moves(map))
        };
        let own: Vec<bool> = (next.arrays[at].copies.iter())
            .map(|copy| !copy.iter().flatten().all(|id| stays(*id)))
            .collect();
        for (copy, own) in next.arrays[at].copies.iter_mut().zip(own) {
            if own {
                copy.fill(None);
            }
        }
        Ok(())
    }

    /// Make array `at` have the copies its layout asks for, each as its
    /// source is now. Gaps are filled when `refill`. Returns what was added.
    fn fill_array(
        &self,
        next: &mut Document,
        at: usize,
        refill: bool,
    ) -> Result<DuplicateResult, CompositionError> {
        let mut result = DuplicateResult {
            shape_ids: Vec::new(),
            group_ids: Vec::new(),
            selection_targets: Vec::new(),
        };
        let mut array = next.arrays[at].clone();
        let (places, center) = array_places(next, &array)?;
        let had = array.copies.len();
        if places.len() < had {
            let extra: Vec<u64> = (array.copies.drain(places.len()..))
                .flatten()
                .flatten()
                .collect();
            remove_shapes(next, self.document(), &extra);
        }
        array
            .copies
            .resize(places.len(), vec![None; array.source.len()]);
        // A shape new to the source is new to every copy.
        let fresh: Vec<bool> = (array.source.iter())
            .map(|id| find(self.document(), *id).is_none())
            .collect();
        for i in 0..places.len() {
            let ids: Vec<u64> = (array.source.iter().zip(&fresh).zip(&array.copies[i]))
                .filter(|((_, fresh), copy)| {
                    // A copy that left the array takes nothing new.
                    let here = array.copies[i].iter().any(Option::is_some);
                    copy.is_none() && (refill || i >= had || (**fresh && here))
                })
                .map(|((id, _), _)| *id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            let roots = roots_of(next, &ids);
            let leaves = composition::resolve_targets(next, &roots)?;
            let group = shared_group(next, &array, roots[0]);
            let arrays = std::mem::take(&mut next.arrays);
            let (mut candidate, added) = duplicated_document(next, &roots)?;
            candidate.arrays = arrays;
            if let Some(group) =
                group.and_then(|id| candidate.groups.iter_mut().find(|g| g.id == id))
            {
                let new = added.selection_targets.iter();
                group.members.extend(new.map(|t| composition::member(*t)));
            }
            *next = candidate;
            for (leaf, copy) in leaves.iter().zip(&added.shape_ids) {
                if let Some(k) = array.source.iter().position(|id| id == leaf) {
                    array.copies[i][k] = Some(*copy);
                }
            }
            result.shape_ids.extend(added.shape_ids);
            result.group_ids.extend(added.group_ids);
            result.selection_targets.extend(added.selection_targets);
        }
        composition::sort_members(next)?;
        let now = next.clone();
        for (i, place) in places.iter().enumerate() {
            self.place_copy(&now, next, &array, i, place, center)?;
        }
        next.processing_settings.sort_by_key(|a| a.shape_id);
        // An array made of this one's items copies the new ones too.
        let is_new = |id: &u64| result.shape_ids.contains(id);
        for other in next.arrays.iter_mut().skip(at + 1) {
            if (array.copy_ids()).any(|id| !is_new(&id) && other.source.contains(&id)) {
                other.source.extend(&result.shape_ids);
                for copy in &mut other.copies {
                    copy.resize(other.source.len(), None);
                }
            }
        }
        next.arrays[at] = array;
        Ok(result)
    }

    /// Make copy `index` of `array` its source as it is `now`, at `place`,
    /// with serial numbers and data rows that much further.
    fn place_copy(
        &self,
        now: &Document,
        next: &mut Document,
        array: &LiveArray,
        index: usize,
        place: &ArrayCopy,
        center: Point,
    ) -> Result<(), CompositionError> {
        let map: HashMap<u64, u64> = (array.source.iter().zip(&array.copies[index]))
            .filter_map(|(source, copy)| Some((*source, (*copy)?)))
            .collect();
        if map.is_empty() {
            return Ok(());
        }
        let sources: Vec<u64> = map.keys().copied().collect();
        let mut own = unframed(now, array, &sources)?;
        for shape in &mut own.shapes {
            let by = (index as u32 + 1).saturating_mul(now.numbers_before(array, shape.id()));
            if let Some(numbered) = self.numbered(shape, by)? {
                *shape = numbered;
            }
        }
        let targets = shape_targets(&sources);
        if place.degrees != 0. {
            own = rotated_targets_document(&own, &targets, center, place.degrees)?;
        }
        own = translated_targets_document(&own, &targets, place.dx, place.dy)?;
        if !array.frame.is_identity() {
            own = mapped_targets_document(&own, &targets, array.frame.affine())?;
        }
        let copied = |id: u64| map.values().any(|copy| *copy == id);
        next.warped_shapes.retain(|w| !copied(w.shape_id));
        // A copy may also clip artwork that is not the array's.
        next.clip_masks.retain(|clip| {
            !copied(clip.mask) || !clip.members.iter().all(|member| copied(*member))
        });
        next.processing_settings.retain(|a| !copied(a.shape_id));
        next.copy_warps(now, &map);
        next.copy_clip_masks(now, &map);
        for mut shape in own.shapes {
            let source = shape.id();
            let copy = map[&source];
            shape.set_id(copy);
            if let Some(old) = next.shapes.iter_mut().find(|s| s.id() == copy) {
                *old = shape;
            }
            if let Some(own) = (now.processing_settings.iter()).find(|a| a.shape_id == source) {
                let mut own = own.clone();
                own.shape_id = copy;
                next.processing_settings.push(own);
            }
            next.set_power_scale(&[copy], now.power_scale(source));
            next.set_print_style(&[copy], now.print_style(source).copied());
            // Switching a copy off or hiding it lasts until that changes for
            // the source.
            let before = self.document();
            let new = find(before, copy).is_none();
            let output = now.output_enabled(OutputScope::PRIMARY, source);
            if new || output != before.output_enabled(OutputScope::PRIMARY, source) {
                next.set_output_ids(OutputScope::PRIMARY, &[copy], output);
            }
            let hidden = now.is_hidden(source);
            if new || hidden != before.is_hidden(source) {
                next.set_object_state(&[copy], Some(hidden), None);
            }
        }
        Ok(())
    }

    /// A text that counts or reads data, `by` copies further; `None` for
    /// anything else.
    fn numbered(&self, shape: &Shape, by: u32) -> Result<Option<Shape>, DocumentError> {
        let Shape::Text { spec, .. } = shape else {
            return Ok(None);
        };
        let mut spec = spec.clone();
        let counts = crate::text_variables::TextVariables::counts(&spec.text);
        let Some(variables) = spec.variables.as_mut().filter(|_| counts) else {
            return Ok(None);
        };
        variables.index = (variables.index.checked_add(by))
            .ok_or_else(|| DocumentError::from("The serial number is out of range"))?;
        Ok(self.retext_shape(shape, spec, None)?)
    }
}

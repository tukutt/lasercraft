//! Which panel the selection brings to the front: Object or Layer.
use crate::panels::Panel;

/// Selecting something opens Object. From then on a panel chosen by hand stays
/// in front while the selection moves between objects.
#[derive(Clone, Debug, Default)]
pub struct FollowSelection {
    has_selection: bool,
    next: Option<Panel>,
}

impl FollowSelection {
    /// A layer is being selected: its settings open instead of Object.
    pub fn select_layer(&mut self) -> Panel {
        self.next = (!self.has_selection).then_some(Panel::Layer);
        Panel::Layer
    }
    /// The panel to bring forward now, if any.
    pub fn observe(&mut self, has_selection: bool) -> Option<Panel> {
        let begins = has_selection && !self.has_selection;
        self.has_selection = has_selection;
        begins.then(|| self.next.take().unwrap_or(Panel::Object))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_opens_object_once_and_a_layer_its_settings() {
        let mut follow = FollowSelection::default();
        assert_eq!(follow.observe(false), None);
        assert_eq!(follow.observe(true), Some(Panel::Object));
        assert_eq!(follow.observe(true), None);
        // Chosen while something is selected: at once, and only then.
        assert_eq!(follow.select_layer(), Panel::Layer);
        assert_eq!(follow.observe(true), None);
        assert_eq!(follow.observe(false), None);
        assert_eq!(follow.observe(true), Some(Panel::Object));
        // Chosen with nothing selected: the selection that follows keeps it.
        follow.observe(false);
        follow.select_layer();
        assert_eq!(follow.observe(false), None);
        assert_eq!(follow.observe(true), Some(Panel::Layer));
    }
}

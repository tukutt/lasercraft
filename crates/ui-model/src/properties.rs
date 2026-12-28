//! Which tab of the Properties panel is showing.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropertiesTab {
    /// The selected objects and their own options.
    Object,
    /// Operation and settings of the selected colour.
    Layer,
    /// Device, tool, material and distance.
    #[default]
    Machine,
}

impl PropertiesTab {
    pub const ALL: [Self; 3] = [Self::Object, Self::Layer, Self::Machine];
    pub fn title(self) -> &'static str {
        match self {
            Self::Object => "Object",
            Self::Layer => "Layer",
            Self::Machine => "Machine",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Object => "object",
            Self::Layer => "layer",
            Self::Machine => "machine",
        }
    }
}

/// Selecting something opens its tab. From then on a tab chosen by hand stays
/// open while the selection moves between objects.
#[derive(Clone, Debug, Default)]
pub struct PropertiesTabs {
    shown: PropertiesTab,
    has_selection: bool,
    next: Option<PropertiesTab>,
}

impl PropertiesTabs {
    pub fn shown(&self) -> PropertiesTab {
        self.shown
    }
    pub fn show(&mut self, tab: PropertiesTab) {
        self.shown = tab;
    }
    /// A layer is being selected: its settings open instead of Object.
    pub fn show_layer(&mut self) {
        self.shown = PropertiesTab::Layer;
        self.next = (!self.has_selection).then_some(PropertiesTab::Layer);
    }
    pub fn observe(&mut self, has_selection: bool) {
        if has_selection && !self.has_selection {
            self.shown = self.next.take().unwrap_or(PropertiesTab::Object);
        }
        self.has_selection = has_selection;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_opens_object_and_a_chosen_tab_stays() {
        let mut tabs = PropertiesTabs::default();
        assert_eq!(tabs.shown(), PropertiesTab::Machine);
        tabs.observe(true);
        assert_eq!(tabs.shown(), PropertiesTab::Object);
        tabs.show(PropertiesTab::Machine);
        tabs.observe(true);
        assert_eq!(tabs.shown(), PropertiesTab::Machine);
        tabs.observe(false);
        assert_eq!(tabs.shown(), PropertiesTab::Machine);
        tabs.observe(true);
        assert_eq!(tabs.shown(), PropertiesTab::Object);
    }

    #[test]
    fn selecting_a_layer_opens_its_settings() {
        let mut tabs = PropertiesTabs::default();
        tabs.show_layer();
        tabs.observe(false);
        tabs.observe(true);
        assert_eq!(tabs.shown(), PropertiesTab::Layer);
        tabs.show(PropertiesTab::Object);
        tabs.show_layer();
        tabs.observe(true);
        assert_eq!(tabs.shown(), PropertiesTab::Layer);
        tabs.observe(false);
        tabs.observe(true);
        assert_eq!(tabs.shown(), PropertiesTab::Object);
    }
}

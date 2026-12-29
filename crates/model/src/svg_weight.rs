//! What an SVG grows to when it is opened, estimated from its source.
//!
//! `usvg` limits the clones of `use`, but it converts a mask, a clip, a pattern,
//! a filter or a marker again for every object that uses it. Masks of masks make
//! a few hundred bytes grow to billions of objects, and all of the memory is
//! taken while the file is read. So this counts first: every element once for
//! each time it would be converted. It never counts too few, and each element of
//! the source is visited once.
use crate::raster::RasterError;
use resvg::usvg::roxmltree::{Document, Node, NodeId, ParsingOptions};
use simplecss::{DeclarationTokenizer, StyleSheet};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The estimated bytes of a picture and of all drawings embedded in it.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_NODES: u32 = 1_000_000;
/// Elements in elements, through references too. The library follows them on
/// the stack.
const MAX_DEPTH: usize = 256;
/// Style rules times elements: each rule is tried on each element.
const MAX_MATCHES: usize = 200_000_000;

const ELEMENT: u64 = 1500;
/// A gradient is small, and drawings use one for many objects.
const GRADIENT_PART: u64 = 200;
/// For a character of attributes: path data becomes points.
const ATTRIBUTE: u64 = 8;
/// More than a glyph's outline takes: the time to lay out a text grows with the
/// square of its length, and this keeps it to seconds.
const LETTER: u64 = 16 * 1024;
/// One of a script or a symbol font with far more detail.
const DETAILED_LETTER: u64 = 32 * 1024;

/// The room left for a picture and for what is embedded in it.
pub(crate) struct Room(AtomicU64);
impl Default for Room {
    fn default() -> Self {
        Self(AtomicU64::new(MAX_BYTES))
    }
}

/// Read the XML of an SVG and take what it grows to from `room`; refused when
/// there is not enough.
pub(crate) fn admit<'a>(text: &'a str, room: &Room) -> Result<Document<'a>, RasterError> {
    use resvg::usvg::roxmltree::Error;
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_NODES,
        ..Default::default()
    };
    let document = Document::parse_with_options(text, options).map_err(|error| match error {
        Error::NodesLimitReached => RasterError::ResourceLimit,
        _ => RasterError::InvalidSvg,
    })?;
    let bytes = Weigher::new(&document)?.of(document.root(), 0)?.bytes;
    room.0
        .try_update(Relaxed, Relaxed, |left| left.checked_sub(bytes))
        .map_err(|_| RasterError::ResourceLimit)?;
    Ok(document)
}

/// An element with all that is converted along with it.
#[derive(Clone, Copy, Default)]
struct Weight {
    bytes: u64,
    /// Drawn objects, which paints and line ends are converted for.
    objects: u64,
    /// The most points of those objects, for the markers on each point.
    points: u64,
    depth: usize,
}
impl Weight {
    fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.objects = self.objects.saturating_add(other.objects);
        self.points = self.points.saturating_add(other.points);
        self.depth = self.depth.max(other.depth);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Reference {
    /// A mask, clip or filter of the element itself.
    Own,
    /// A paint or a line end, once or twice for each object inside.
    Object,
    /// A marker for each point of the objects inside.
    Point,
}
type Properties<'a> = Vec<(&'a str, &'a str)>;

struct Weigher<'a, 'input> {
    ids: HashMap<&'a str, Vec<Node<'a, 'input>>>,
    styles: StyleSheet<'a>,
    /// What each element hands down to those inside: references, and `none`.
    handed: HashMap<NodeId, Properties<'a>>,
    /// `None` while it is being weighed: a reference back to it is a loop.
    done: HashMap<NodeId, Option<Weight>>,
    /// Whether `inherit` could hand down a property that isn't inherited.
    hands_down: bool,
}

fn is_drawn(name: &str) -> bool {
    matches!(
        name,
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
    ) || is_text(name)
}
fn is_text(name: &str) -> bool {
    matches!(name, "text" | "tspan" | "tref" | "textPath")
}

/// The ids named by `url(#id)` in a value.
fn named(value: &str) -> impl Iterator<Item = &str> {
    value.split("url(").skip(1).filter_map(|rest| {
        let inside = rest.split(')').next()?;
        let inside = inside.trim().trim_matches(['"', '\'']).trim();
        inside.strip_prefix('#')
    })
}

impl<'a, 'input: 'a> Weigher<'a, 'input> {
    fn new(document: &'a Document<'input>) -> Result<Self, RasterError> {
        let mut ids: HashMap<_, Vec<_>> = HashMap::new();
        let mut styles = StyleSheet::new();
        let mut hands_down = false;
        let mut elements = 0;
        for node in document.descendants().filter(Node::is_element) {
            elements += 1;
            if let Some(id) = node.attribute("id") {
                ids.entry(id).or_default().push(node);
            }
            if node.tag_name().name() == "style" {
                // `usvg` reads one text of each, and only of some types.
                for text in node.children().filter_map(|child| child.text()) {
                    hands_down |= text.contains("inherit");
                    styles.parse_more(text);
                }
            }
            hands_down |= node.attributes().any(|own| own.value().contains("inherit"));
        }
        if styles.rules.len().saturating_mul(elements) > MAX_MATCHES {
            return Err(RasterError::ResourceLimit);
        }
        Ok(Self {
            ids,
            styles,
            handed: HashMap::new(),
            done: HashMap::new(),
            hands_down,
        })
    }

    /// The properties of an element that may name another, wherever they are
    /// written. The later one of a name isn't always the one that applies, so
    /// each is given.
    fn properties(&self, node: Node<'a, 'input>) -> Properties<'a> {
        let mut all: Vec<_> = (node.attributes())
            .filter(|own| own.name() != "style")
            .map(|own| (own.name(), own.value()))
            .collect();
        for rule in &self.styles.rules {
            if rule.selector.matches(&Styled(node)) {
                all.extend(rule.declarations.iter().map(|d| (d.name, d.value)));
            }
        }
        if let Some(style) = node.attribute("style") {
            all.extend(DeclarationTokenizer::from(style).map(|d| (d.name, d.value)));
        }
        all
    }

    fn kind(&self, property: &str) -> Reference {
        match property {
            "mask" | "clip-path" | "filter" if !self.hands_down => Reference::Own,
            "marker" | "marker-mid" => Reference::Point,
            _ => Reference::Object,
        }
    }

    /// The paints and line ends an element gets from those around it.
    fn inherited(&mut self, node: Node<'a, 'input>) -> Properties<'a> {
        let mut all = Properties::new();
        for around in node.ancestors().filter(Node::is_element) {
            if !self.handed.contains_key(&around.id()) {
                let mut own = self.properties(around);
                own.retain(|(name, value)| {
                    let paint = value.contains("url(") || value.trim() == "none";
                    paint && self.kind(name) != Reference::Own
                });
                self.handed.insert(around.id(), own);
            }
            // A nearer one replaces a farther one of the same name.
            let nearer = all.len();
            for (name, value) in &self.handed[&around.id()] {
                if !all[..nearer].iter().any(|(known, _)| known == name) {
                    all.push((name, value));
                }
            }
        }
        all
    }

    /// Whether a marker named by `node` is the one it is part of, as when a
    /// style gives every path the arrow head that is itself a path. The library
    /// leaves that one out. Not when a part of the marker can be used alone.
    fn is_own_marker(&self, node: Node<'a, 'input>, property: &str, id: &str) -> bool {
        property.starts_with("marker")
            && self.ids.get(id).is_some_and(|marker| {
                let [marker] = marker[..] else { return false };
                node.ancestors().any(|around| around == marker)
                    && !(marker.descendants().skip(1)).any(|part| part.has_attribute("id"))
            })
    }

    fn target(&mut self, id: &str, depth: usize) -> Result<Weight, RasterError> {
        // Of two elements with one id, the heavier.
        let mut most = Weight::default();
        for node in self.ids.get(id).cloned().unwrap_or_default() {
            let own = self.of(node, depth)?;
            most.bytes = most.bytes.max(own.bytes);
            most.objects = most.objects.max(own.objects);
            most.points = most.points.max(own.points);
            most.depth = most.depth.max(own.depth);
        }
        Ok(most)
    }

    fn of(&mut self, node: Node<'a, 'input>, depth: usize) -> Result<Weight, RasterError> {
        match self.done.get(&node.id()) {
            Some(Some(known)) if depth + known.depth <= MAX_DEPTH => return Ok(*known),
            Some(Some(_)) => return Err(RasterError::ResourceLimit),
            Some(None) => return Err(RasterError::InvalidSvg),
            None if depth > MAX_DEPTH => return Err(RasterError::ResourceLimit),
            None => {}
        }
        self.done.insert(node.id(), None);
        let name = node.tag_name().name();
        let mut weight = Weight::default();
        if node.is_text() {
            let around = node.parent_element();
            if around.is_some_and(|e| is_text(e.tag_name().name()) || e.tag_name().name() == "a") {
                weight.bytes = (node.text().unwrap_or_default().chars())
                    .map(|c| {
                        if c < '\u{2000}' {
                            LETTER
                        } else {
                            DETAILED_LETTER
                        }
                    })
                    .fold(0, u64::saturating_add);
            }
        }
        if !node.is_element() || name == "style" {
            for child in node.children().filter(|_| !node.is_element()) {
                weight.add(self.of(child, depth + 1)?);
            }
            weight.depth += 1;
            self.done.insert(node.id(), Some(weight));
            return Ok(weight);
        }

        let properties = self.properties(node);
        let size = |value: &str| value.len() as u64;
        weight.bytes = match name {
            "stop" | "linearGradient" | "radialGradient" => GRADIENT_PART,
            _ => ELEMENT,
        };
        for (_, value) in &properties {
            // An embedded image is kept once decoded, and counted then.
            let each = if value.starts_with("data:") {
                2
            } else {
                ATTRIBUTE
            };
            weight.bytes = weight.bytes.saturating_add(size(value) * each);
        }
        if is_drawn(name) {
            weight.objects = 1;
            weight.points = ["d", "points"]
                .into_iter()
                .filter_map(|data| node.attribute(data))
                .fold(4, |most, data| most + size(data));
        }
        // What `use` puts here gets the paints of the `use`.
        let mut given = weight;
        for child in node.children() {
            weight.add(self.of(child, depth + 1)?);
        }
        if name != "a" {
            for (_, value) in (properties.iter()).filter(|(name, _)| *name == "href") {
                if let Some(id) = value.trim().strip_prefix('#') {
                    let target = self.target(id, depth + 1)?;
                    weight.add(target);
                    given.add(target);
                }
            }
        }
        for (property, value) in &properties {
            if self.kind(property) == Reference::Own {
                for id in named(value) {
                    let mut target = self.target(id, depth + 1)?;
                    // It is beside the drawing, not in it.
                    (target.objects, target.points) = (0, 0);
                    weight.add(target);
                }
            }
        }
        if given.objects > 0 {
            for (property, value) in self.inherited(node) {
                let times = match self.kind(property) {
                    Reference::Point => given.points,
                    _ => given.objects,
                };
                for id in named(value) {
                    if self.is_own_marker(node, property, id) {
                        continue;
                    }
                    let target = self.target(id, depth + 1)?;
                    weight.add(Weight {
                        bytes: target.bytes.saturating_mul(times),
                        depth: target.depth,
                        ..Default::default()
                    });
                }
            }
        }
        weight.depth += 1;
        self.done.insert(node.id(), Some(weight));
        Ok(weight)
    }
}

/// An element as style selectors see it.
struct Styled<'a, 'input>(Node<'a, 'input>);
impl simplecss::Element for Styled<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Styled)
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Styled)
    }
    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }
    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        (self.0.attribute(name)).is_some_and(|value| operator.matches(value))
    }
    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild)
            && self.0.prev_sibling_element().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weigh(body: &str) -> Result<u64, RasterError> {
        let room = Room::default();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"#
        );
        admit(&svg, &room)?;
        Ok(MAX_BYTES - room.0.load(Relaxed))
    }

    #[test]
    fn whatever_is_converted_for_each_use_is_counted_for_each_use() {
        // Ten in ten, nine times: 10^9 objects from a few kilobytes.
        let nested =
            |open: &dyn Fn(usize) -> String, close: &str, using: &dyn Fn(usize) -> String| {
                let mut all = format!(r#"{}<path d="M0 0h9v9z"/>{close}"#, open(0));
                for level in 1..=9 {
                    all += &open(level);
                    all += &using(level - 1).repeat(10);
                    all += close;
                }
                all + &using(9)
            };
        let element = |tag: &'static str| move |n: usize| format!(r#"<{tag} id="m{n}">"#);
        let path = |given: &'static str| {
            move |n: usize| {
                format!(
                    r#"<path d="M0 0h9v9z" {}/>"#,
                    given.replace('N', &n.to_string())
                )
            }
        };
        for (tag, close, given) in [
            ("mask", "</mask>", "mask='url(#mN)'"),
            ("clipPath", "</clipPath>", "clip-path='url(#mN)'"),
            ("pattern", "</pattern>", "fill='url(#mN) red'"),
            ("pattern", "</pattern>", "style='stroke : url( \"#mN\" )'"),
            ("marker", "</marker>", "marker-end='url(#mN)'"),
            ("mask", "</mask>", "style='fill:red;mask:url(#mN)'"),
            ("mask", "</mask>", "mask='url(#mN'"),
        ] {
            let svg = nested(&element(tag), close, &path(given));
            assert_eq!(weigh(&svg), Err(RasterError::ResourceLimit), "{given}");
        }
        let used = |n: usize| format!(r##"<use xlink:href="#m{n}"/>"##);
        assert_eq!(
            weigh(&nested(&element("g"), "</g>", &used)),
            Err(RasterError::ResourceLimit)
        );
        // Named by a style rule, and handed down from around the objects.
        let styles: String = (0..10)
            .map(|n| format!(".s{n} {{ mask: url(#m{n}) }}"))
            .collect();
        let ruled = nested(&element("mask"), "</mask>", &|n| {
            format!(r#"<path class="s{n}" d="M0 0h9"/>"#)
        });
        assert_eq!(
            weigh(&format!("<style>{styles}</style>{ruled}")),
            Err(RasterError::ResourceLimit)
        );
        let around = nested(&|n| format!(r#"<pattern id="m{n}">"#), "</pattern>", &|n| {
            format!(r#"<g fill="url(#m{n})"><path d="M0 0h9"/></g>"#)
        });
        assert_eq!(weigh(&around), Err(RasterError::ResourceLimit));
        // A marker on each of many points, itself of many objects.
        let points = "1 1 ".repeat(20_000);
        let marked = format!(
            r#"<marker id="a">{}</marker><polyline points="{points}" marker-mid="url(#a)"/>"#,
            r#"<path d="M0 0h1"/>"#.repeat(100)
        );
        assert_eq!(weigh(&marked), Err(RasterError::ResourceLimit));
        // A text that would take minutes to lay out.
        let text = format!("<text>{}</text>", "a ".repeat(100_000));
        assert_eq!(weigh(&text), Err(RasterError::ResourceLimit));
        // A long value given to many objects by one rule.
        let long = format!(
            "<style>path{{font-family:{}}}</style>{}",
            "x".repeat(1_000_000),
            "<path/>".repeat(1000)
        );
        assert_eq!(weigh(&long), Err(RasterError::ResourceLimit));
    }

    #[test]
    fn loops_and_deep_chains_are_refused() {
        for svg in [
            r#"<mask id="a"><path mask="url(#b)"/></mask><mask id="b"><path mask="url(#a)"/></mask>"#,
            r##"<g id="a"><use xlink:href="#a"/></g>"##,
        ] {
            assert_eq!(weigh(svg), Err(RasterError::InvalidSvg));
        }
        let mut chain = r#"<mask id="m0"/>"#.to_owned();
        for level in 1..100_000 {
            chain += &format!(r#"<mask id="m{level}" mask="url(#m{})"/>"#, level - 1);
        }
        chain += r#"<path mask="url(#m99999)"/>"#;
        assert_eq!(weigh(&chain), Err(RasterError::ResourceLimit));
        assert_eq!(
            weigh(&"<path/>".repeat(1_000_001)),
            Err(RasterError::ResourceLimit)
        );
    }

    #[test]
    fn ordinary_drawings_have_plenty_of_room() {
        // 5000 uses of a symbol of 20 objects, each with a gradient and a clip.
        let symbol = r#"<path d="M0 0c1 1 2 2 3 3h9v9z" fill="url(#g)" clip-path="url(#c)"/>"#;
        let shared = format!(
            r##"<linearGradient id="g"><stop/><stop/></linearGradient><clipPath id="c"><rect/></clipPath>
            <symbol id="s">{}</symbol>{}"##,
            symbol.repeat(20),
            r##"<use xlink:href="#s"/>"##.repeat(5000)
        );
        assert!(weigh(&shared).is_ok());
        // Every path has the arrow head, which is a path.
        let arrows = format!(
            r#"<style>path {{ marker-end: url(#a) }}</style><marker id="a"><path d="M0 0h1"/></marker>{}"#,
            r#"<path d="M0 0h1"/>"#.repeat(1000)
        );
        assert!(weigh(&arrows).unwrap() < MAX_BYTES / 100);
    }
}

//! Every text of the interface has its French. The interface's sources are
//! read here, so a new text without a translation fails, naming the file.
use lasercraft::keymap::Action;
use lasercraft_ui_model::i18n::FRENCH_JSON;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Texts that are data, contract or names, the same in every language.
const NOT_TRANSLATED: &str = include_str!("../crates/ui-model/locales/not-translated.txt");
/// A text inside one of these is for a developer, an id or the machine.
const NOT_SHOWN: [&str; 17] = [
    "expect(",
    "expect_err(",
    "panic!(",
    "unreachable!(",
    "assert!(",
    "assert_eq!(",
    "debug_assert!(",
    "eprintln!(",
    "println!(",
    "debug_selector(",
    ".id(",
    "starts_with(",
    "ends_with(",
    "contains(",
    "env(",
    "#[error(",
    "doc =",
];

/// Engine files whose labels and refusals the window shows.
const ENGINE: [&str; 54] = [
    "crates/model/src/alignment.rs",
    "crates/model/src/arc.rs",
    "crates/model/src/arrays.rs",
    "crates/model/src/clip_mask.rs",
    "crates/model/src/code.rs",
    "crates/model/src/construction.rs",
    "crates/model/src/dxf_import.rs",
    "crates/model/src/export.rs",
    "crates/model/src/generators.rs",
    "crates/model/src/hand_tabs.rs",
    "crates/model/src/lac_import.rs",
    "crates/model/src/laser_speed.rs",
    "crates/model/src/layer_material.rs",
    "crates/model/src/layer_operations.rs",
    "crates/model/src/layers.rs",
    "crates/model/src/lbrn_import.rs",
    "crates/model/src/model.rs",
    "crates/model/src/nesting.rs",
    "crates/model/src/node_edit.rs",
    "crates/model/src/node_edit/corners.rs",
    "crates/model/src/pdf_import.rs",
    "crates/model/src/print_and_cut.rs",
    "crates/model/src/raster.rs",
    "crates/model/src/recipe_library.rs",
    "crates/model/src/shape_nesting.rs",
    "crates/model/src/shape_warp.rs",
    "crates/model/src/slots.rs",
    "crates/model/src/svg_import.rs",
    "crates/model/src/text.rs",
    "crates/model/src/text_variables.rs",
    "crates/model/src/tool.rs",
    "crates/model/src/trace.rs",
    "crates/model/src/warp.rs",
    "crates/model/src/xs_import.rs",
    "crates/model/src/xs_machine.rs",
    "crates/plan/src/framing.rs",
    "crates/plan/src/processing.rs",
    "crates/plan/src/templates.rs",
    "src/controller.rs",
    "src/controller/arrays.rs",
    "src/controller/clip_mask.rs",
    "src/controller/hand_tabs.rs",
    "src/controller/history.rs",
    "src/controller/layers.rs",
    "src/controller/mirror.rs",
    "src/controller/object_state.rs",
    "src/controller/outline_edit.rs",
    "src/controller/path_edit.rs",
    "src/controller/path_ops.rs",
    "src/controller/recipes.rs",
    "src/controller/shape_warp.rs",
    "src/controller/sheets.rs",
    "src/geometry.rs",
    "src/process_preparation.rs",
];

/// `{a} of {b:.1}` as `{} of {}`.
fn open(text: &str) -> String {
    let mut pieces = text.split('{');
    let mut open = pieces.next().unwrap().to_owned();
    for piece in pieces {
        open.push_str("{}");
        open.push_str(piece.split_once('}').map_or("", |(_, after)| after));
    }
    open
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn lines(text: &str) -> BTreeSet<&str> {
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with("# "))
        .collect()
}

fn french() -> BTreeMap<String, String> {
    serde_json::from_str(FRENCH_JSON).unwrap()
}

/// The window's own sources: its views and the view models they draw.
fn interface_files() -> Vec<String> {
    let mut files = Vec::new();
    for dir in ["src", "crates/ui-model/src"] {
        for entry in std::fs::read_dir(root().join(dir)).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let view = dir != "src"
                || (name.ends_with("_ui.rs") && name != "ui_tests.rs")
                || [
                    "main.rs",
                    "theme.rs",
                    "editor_chrome.rs",
                    "framing_panel.rs",
                    "camera_photo.rs",
                    "phone_photo.rs",
                ]
                .contains(&name.as_str());
            if view && name.ends_with(".rs") && name != "i18n.rs" {
                files.push(format!("{dir}/{name}"));
            }
        }
    }
    // Labels the window takes from the engine.
    files.extend(ENGINE.map(str::to_owned));
    files.sort();
    files
}

struct Literal {
    text: String,
    /// The source just before it.
    before: String,
    line: usize,
    at: usize,
}

/// The string literals of a source file, without its comments and tests.
fn literals(path: &Path) -> Vec<Literal> {
    let source = std::fs::read_to_string(path).unwrap();
    // The tests of a file come last in it; `mod tests;` is another file.
    let tests = source
        .match_indices("#[cfg(test)]\nmod ")
        .find(|(at, _)| source[*at..].lines().nth(1).unwrap().ends_with('{'));
    let source = tests.map_or(&*source, |(at, _)| &source[..at]);
    let bytes = source.as_bytes();
    let (mut found, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let rest = &source[at..];
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if let Some(raw) = rest.strip_prefix("r#\"") {
            at += raw.find("\"#").unwrap() + 5;
        } else if rest.starts_with("'\"'") || rest.starts_with("'\\\"'") {
            at += rest[1..].find("\"'").unwrap() + 3;
        } else if bytes[at] == b'"' {
            let (mut text, mut chars, mut end) = (String::new(), rest[1..].char_indices(), 0);
            while let Some((index, c)) = chars.next() {
                match c {
                    '"' => {
                        end = index + 2;
                        break;
                    }
                    '\\' => match chars.next().unwrap().1 {
                        'n' => text.push('\n'),
                        // A line continued below.
                        '\n' => {
                            let after = chars.as_str();
                            let skipped = after.len() - after.trim_start().len();
                            for _ in 0..after[..skipped].chars().count() {
                                chars.next();
                            }
                        }
                        other => text.push(other),
                    },
                    c => text.push(c),
                }
            }
            let start = source[..at]
                .char_indices()
                .rev()
                .nth(39)
                .map_or(0, |(i, _)| i);
            found.push(Literal {
                text,
                before: source[start..at].trim_end().to_owned(),
                line: source[..at].matches('\n').count() + 1,
                at,
            });
            at += end;
        } else {
            at += rest.chars().next().unwrap().len_utf8();
        }
    }
    found
}

/// Whether a literal reads as words rather than an id, a key or a symbol.
fn words(text: &str) -> bool {
    // The outline of an SVG, the answer to a browser, and the path of a function.
    let mut start = text.chars();
    let outline = matches!(start.next(), Some('M' | 'L'))
        && start.next().is_some_and(|c| c == '{' || c.is_ascii_digit());
    if (outline && text.contains(":.3}"))
        || text.starts_with("HTTP/")
        || (text.contains("::") && !text.contains(' '))
    {
        return false;
    }
    let lower = |c: char| c.is_ascii_lowercase();
    let mut letters = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let capital = letters.starts_with(|c: char| c.is_ascii_uppercase());
    let two = text
        .as_bytes()
        .windows(2)
        .any(|w| w.iter().all(u8::is_ascii_lowercase));
    if capital && !letters.contains(|c: char| !c.is_ascii_alphabetic()) {
        // CamelCase names a type or a key.
        letters = &letters[1..];
        if letters.contains(|c: char| c.is_ascii_uppercase()) {
            return false;
        }
    }
    let pair = text.split(' ').collect::<Vec<_>>().windows(2).any(|pair| {
        pair[0].len() > 1
            && pair[0].ends_with(lower)
            && pair[1].starts_with(|c| lower(c) || c == '(')
    });
    two && (capital || pair)
}

fn shown(literal: &Literal) -> bool {
    words(&literal.text) && !NOT_SHOWN.iter().any(|call| literal.before.ends_with(call))
}

#[test]
fn every_text_of_the_interface_has_its_french() {
    let (french, kept) = (french(), lines(NOT_TRANSLATED));
    let known =
        |text: &str| french.contains_key(text) || kept.contains(text.replace('\n', "\\n").as_str());
    let opened: BTreeSet<_> = french.keys().map(|key| open(key)).collect();
    let mut missing = Vec::new();
    for file in interface_files() {
        for literal in literals(&root().join(&file)) {
            // `t!` finds the sentence itself; one put together elsewhere is
            // found again by its words, so its values may have any name.
            let exact = ["t!(", "message!("]
                .iter()
                .any(|m| literal.before.ends_with(m) && !literal.before.ends_with("format!("));
            let engine =
                !exact && opened.contains(&open(literal.text.trim_start_matches([' ', '·'])));
            if shown(&literal) && !engine && !known(&literal.text) {
                missing.push(format!("{file}:{}: {:?}", literal.line, literal.text));
            } else if !ENGINE.contains(&file.as_str())
                && words(&literal.text)
                && [".child(", ".placeholder("]
                    .iter()
                    .any(|call| literal.before.ends_with(call))
            {
                missing.push(format!(
                    "{file}:{}: {:?} needs tr()",
                    literal.line, literal.text
                ));
            }
        }
    }
    for action in Action::ALL {
        for text in [
            action.label(),
            action.category().label(),
            action.context().label(),
        ] {
            if !known(text) {
                missing.push(format!("src/keymap.rs: {text:?}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "add the French to crates/ui-model/locales/fr.json, or the text to \
         not-translated.txt if it is data:\n{}",
        missing.join("\n")
    );
}

/// `.child(guidance)`, with `guidance` chosen among English texts above it.
#[test]
fn text_drawn_through_a_variable_is_translated() {
    let name = |c: char| c.is_alphanumeric() || c == '_';
    let mut missing = Vec::new();
    for file in interface_files() {
        if ENGINE.contains(&file.as_str()) {
            continue;
        }
        let path = root().join(&file);
        let source = std::fs::read_to_string(&path).unwrap();
        let literals = literals(&path);
        for (at, call) in source.match_indices(".child(") {
            let drawn = &source[at + call.len()..];
            let drawn = drawn[..drawn.find(')').unwrap()].trim();
            let line = source[..at].matches('\n').count() + 1;
            // The heading and the instructions of a window.
            if drawn.chars().all(|c| name(c) || c == '.')
                && [".title", ".guidance"]
                    .iter()
                    .any(|end| drawn.ends_with(end))
            {
                missing.push(format!("{file}:{line}: {drawn}"));
            }
            if drawn.is_empty() || !drawn.chars().all(name) {
                continue;
            }
            // Its closest `let`, up to the end of that statement.
            let binding = source[..at].match_indices("let ").filter_map(|(start, _)| {
                let (names, _) = source[start + 4..at].split_once('=')?;
                (names.len() < 80 && names.split(|c| !name(c)).any(|n| n == drawn)).then_some(start)
            });
            let Some(start) = binding.last() else {
                continue;
            };
            let mut depth = 0;
            let end = source[start..at]
                .find(|c| {
                    depth += i32::from("([{".contains(c)) - i32::from(")]}".contains(c));
                    c == ';' && depth == 0
                })
                .map_or(at, |end| start + end);
            let statement = &source[start..end];
            // An element, or a button that translates its own label, is not text.
            if ![
                "tr(", "tr_text(", "tr_name(", "t!(", "div()", "button(", "self.",
            ]
            .iter()
            .any(|call| statement.contains(call))
                && literals
                    .iter()
                    .any(|literal| (start..end).contains(&literal.at) && shown(literal))
            {
                missing.push(format!("{file}:{line}: {drawn}"));
            }
        }
    }
    assert!(missing.is_empty(), "needs tr():\n{}", missing.join("\n"));
}

/// A line must not start with the `;` or `»` of the line before.
#[test]
fn french_marks_keep_their_space_from_breaking() {
    let mut wrong = Vec::new();
    for (english, french) in french() {
        let marks = [" ;", " :", " ?", " !", " »", "« "];
        if marks.iter().any(|mark| french.contains(mark)) {
            wrong.push(format!("{english:?}: {french:?}"));
        }
    }
    assert!(wrong.is_empty(), "use U+00A0:\n{}", wrong.join("\n"));
}

#[test]
fn every_value_of_a_translation_has_its_own_name() {
    for english in french().keys() {
        let unnamed = english.matches("{}").count() + english.matches("{:").count();
        // All would show the first one.
        assert!(unnamed < 2, "name the values of {english:?}");
    }
}

#[test]
fn every_translation_is_used_and_keeps_its_values() {
    let names = |text: &str| -> BTreeSet<String> {
        text.split('{')
            .skip(1)
            .filter_map(|rest| Some(rest.split_once('}')?.0.to_owned()))
            .collect()
    };
    let mut used: BTreeSet<String> = BTreeSet::new();
    // A step of the history is named after its command.
    for name in lasercraft::command::names(false) {
        let words: Vec<_> = name
            .split('_')
            .filter(|word| !matches!(*word, "targets" | "target"))
            .collect();
        let mut step = words.join(" ");
        step[..1].make_ascii_uppercase();
        used.insert(step);
    }
    let mut folders = vec![root().join("src"), root().join("crates")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                for literal in literals(&path) {
                    used.insert(open(literal.text.trim_start_matches([' ', '·'])));
                    used.insert(open(&literal.text));
                }
            }
        }
    }
    let mut unused = Vec::new();
    for (english, french) in french() {
        assert!(
            !french.trim().is_empty(),
            "{english:?} has an empty translation"
        );
        assert_eq!(names(&english), names(&french), "values of {english:?}");
        // The first letter of an operation; a heading of the material library.
        if english.starts_with("badge|") || english == "Acrylic" {
            continue;
        }
        let text = english.rsplit_once('|').map_or(&*english, |(_, text)| text);
        if !used.contains(&open(text)) {
            unused.push(english);
        }
    }
    assert!(unused.is_empty(), "no longer in the sources: {unused:#?}");
}

/// Score fires the laser and Mark area does not, and French uses "marquer"
/// for both, so every text about Score says "contour" too.
#[test]
fn french_never_confuses_score_with_mark_area() {
    let texts: BTreeMap<String, String> = serde_json::from_str(FRENCH_JSON).unwrap();
    let mut scored = 0;
    for (english, french) in &texts {
        let mut words = english.split(|c: char| !c.is_alphabetic());
        if words.any(|word| matches!(word, "Score" | "score" | "scored")) {
            scored += 1;
            assert!(french.contains("contour"), "{english:?}: {french:?}");
        }
        if english.contains("Mark area") {
            assert!(!french.contains("contour"), "{english:?}: {french:?}");
        }
    }
    assert!(scored > 20, "{scored}");
}

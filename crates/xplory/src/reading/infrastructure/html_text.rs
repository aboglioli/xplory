use ego_tree::iter::Edge;
use scraper::ElementRef;
use scraper::node::Node;

pub(super) const SKIPPED_ELEMENTS: [&str; 8] = [
    "script", "style", "noscript", "template", "svg", "head", "iframe", "canvas",
];
const BLOCK_ELEMENTS: [&str; 30] = [
    "p",
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "nav",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "br",
    "hr",
    "pre",
    "blockquote",
    "dd",
    "dt",
    "dl",
    "figure",
    "form",
    "details",
];

pub(super) fn visible_text(root: ElementRef<'_>) -> String {
    visible_text_outside(root, &[])
}

pub(super) fn visible_text_outside(root: ElementRef<'_>, left_out: &[&str]) -> String {
    let is_skipped = |name: &str| SKIPPED_ELEMENTS.contains(&name) || left_out.contains(&name);
    let mut raw = String::new();
    let mut skipped_depth = 0_usize;
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(element) if is_skipped(element.name()) => skipped_depth += 1,
                Node::Element(element)
                    if skipped_depth == 0 && BLOCK_ELEMENTS.contains(&element.name()) =>
                {
                    raw.push('\n');
                }
                Node::Text(text) if skipped_depth == 0 => raw.push_str(&text.text),
                _ => {}
            },
            Edge::Close(node) => match node.value() {
                Node::Element(element) if is_skipped(element.name()) => {
                    skipped_depth = skipped_depth.saturating_sub(1);
                }
                Node::Element(element)
                    if skipped_depth == 0 && BLOCK_ELEMENTS.contains(&element.name()) =>
                {
                    raw.push('\n');
                }
                _ => {}
            },
        }
    }
    clean_text(&raw)
        .lines()
        .map(collapse)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| !is_dangerous_character(*c))
        .collect()
}

fn is_dangerous_character(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

pub(super) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

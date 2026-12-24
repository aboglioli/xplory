use std::collections::BTreeMap;

use crate::kernel::{DomainError, Result};

const MAX_FIELDS: usize = 40;
const MAX_DEPTH: usize = 3;
const MAX_NAME_CHARS: usize = 64;
const MAX_SELECTOR_CHARS: usize = 500;
const ELEMENT_ITSELF: &str = ":scope";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldRules(BTreeMap<String, FieldRule>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldRule {
    selector: Option<String>,
    attribute: Option<String>,
    value: FieldValue,
    takes_all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FieldValue {
    Text,
    Number,
    Html,
    Markdown,
    Object(FieldRules),
}

impl FieldRules {
    pub fn new(rules: impl IntoIterator<Item = (String, FieldRule)>) -> Result<Self> {
        let rules: BTreeMap<String, FieldRule> = rules.into_iter().collect();
        if rules.is_empty() || rules.len() > MAX_FIELDS {
            return Err(invalid(format!(
                "must name between 1 and {MAX_FIELDS} fields"
            )));
        }
        if let Some(name) = rules
            .keys()
            .find(|name| name.trim().is_empty() || name.chars().count() > MAX_NAME_CHARS)
        {
            return Err(invalid(format!("has an invalid field name: {name:?}")));
        }
        let rules = Self(rules);
        if rules.depth() > MAX_DEPTH {
            return Err(invalid(format!("nests more than {MAX_DEPTH} levels")));
        }
        Ok(rules)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &FieldRule)> {
        self.0.iter().map(|(name, rule)| (name.as_str(), rule))
    }

    pub fn canonical(&self) -> String {
        let fields: Vec<String> = self
            .0
            .iter()
            .map(|(name, rule)| format!("{name:?}:{}", rule.canonical()))
            .collect();
        format!("{{{}}}", fields.join(","))
    }

    fn depth(&self) -> usize {
        1 + self
            .0
            .values()
            .filter_map(|rule| match &rule.value {
                FieldValue::Object(fields) => Some(fields.depth()),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }
}

impl FieldRule {
    pub fn new(place: &str, value: FieldValue) -> Result<Self> {
        let (selector, attribute) = split_attribute(place);
        if selector.is_none() && attribute.is_none()
            || selector
                .as_ref()
                .is_some_and(|selector| selector.len() > MAX_SELECTOR_CHARS)
        {
            return Err(invalid("has an empty or oversized selector"));
        }
        let selector = selector.filter(|selector| selector != ELEMENT_ITSELF);
        if attribute.is_some() && !matches!(value, FieldValue::Text | FieldValue::Number) {
            return Err(invalid(
                "an attribute is text or a number; it has no html, markdown or fields inside",
            ));
        }
        Ok(Self {
            selector,
            attribute,
            value,
            takes_all: false,
        })
    }

    pub fn every_match(self) -> Result<Self> {
        if self.takes_all {
            return Err(invalid("a list cannot hold another list"));
        }
        if self.selector.is_none() {
            return Err(invalid(
                "a list needs a selector that can match more than the element itself",
            ));
        }
        Ok(Self {
            takes_all: true,
            ..self
        })
    }

    pub fn selector(&self) -> Option<&str> {
        self.selector.as_deref()
    }

    pub fn attribute(&self) -> Option<&str> {
        self.attribute.as_deref()
    }

    pub fn value(&self) -> &FieldValue {
        &self.value
    }

    pub fn takes_all(&self) -> bool {
        self.takes_all
    }

    fn canonical(&self) -> String {
        let value = match &self.value {
            FieldValue::Text => "text".to_owned(),
            FieldValue::Number => "number".to_owned(),
            FieldValue::Html => "html".to_owned(),
            FieldValue::Markdown => "markdown".to_owned(),
            FieldValue::Object(fields) => fields.canonical(),
        };
        format!(
            "[{:?},{:?},{},{value}]",
            self.selector, self.attribute, self.takes_all
        )
    }
}

fn split_attribute(place: &str) -> (Option<String>, Option<String>) {
    let place = place.trim();
    let kept = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let Some((selector, attribute)) = place.rsplit_once('@').filter(|(_, attribute)| {
        !attribute.is_empty()
            && attribute
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
    }) else {
        return (kept(place), None);
    };
    (kept(selector), Some(attribute.to_ascii_lowercase()))
}

fn invalid(message: impl Into<String>) -> DomainError {
    DomainError::validation("select.fields", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(place: &str) -> FieldRule {
        FieldRule::new(place, FieldValue::Text).unwrap()
    }

    fn holding(name: &str, rule: FieldRule) -> FieldRules {
        FieldRules::new([(name.to_owned(), rule)]).unwrap()
    }

    #[test]
    fn rules_need_at_least_one_named_field_and_a_bounded_count() {
        assert!(FieldRules::new([]).is_err());
        assert!(FieldRules::new([(" ".to_owned(), text("h1"))]).is_err());
        let many = (0..=MAX_FIELDS).map(|index| (format!("f{index}"), text("p")));
        assert!(FieldRules::new(many).is_err());
        assert!(FieldRules::new([("title".to_owned(), text("h1"))]).is_ok());
    }

    #[test]
    fn an_attribute_is_written_after_the_selector() {
        for (place, selector, attribute) in [
            ("a@href", Some("a"), Some("href")),
            ("li a @ HREF", Some("li a @ HREF"), None),
            ("img.photo@data-Src", Some("img.photo"), Some("data-src")),
            ("@class", None, Some("class")),
            ("h1", Some("h1"), None),
            (":scope", None, None),
            (":scope > a@href", Some(":scope > a"), Some("href")),
            (
                "a[href='mailto:a@example.com']",
                Some("a[href='mailto:a@example.com']"),
                None,
            ),
            ("a[href*='@x']@title", Some("a[href*='@x']"), Some("title")),
        ] {
            let rule = text(place);
            assert_eq!((rule.selector(), rule.attribute()), (selector, attribute));
        }
    }

    #[test]
    fn a_rule_refuses_an_empty_place_and_anything_inside_an_attribute() {
        assert!(FieldRule::new("  ", FieldValue::Text).is_err());
        assert!(FieldRule::new("b@data-price", FieldValue::Number).is_ok());
        for value in [
            FieldValue::Html,
            FieldValue::Markdown,
            FieldValue::Object(holding("name", text("h3"))),
        ] {
            assert!(FieldRule::new("a@href", value).is_err());
        }
    }

    #[test]
    fn a_list_is_of_what_one_selector_matches() {
        assert!(text("li").every_match().unwrap().takes_all());
        assert!(text("@class").every_match().is_err());
        assert!(text(":scope").every_match().is_err());
        assert!(text("li").every_match().unwrap().every_match().is_err());
    }

    #[test]
    fn nesting_is_bounded() {
        let inside = |rules| FieldRule::new("div", FieldValue::Object(rules)).unwrap();
        let mut rules = holding("leaf", text("b"));
        for _ in 1..MAX_DEPTH {
            rules = holding("inner", inside(rules));
        }
        assert!(FieldRules::new([("outer".to_owned(), inside(rules))]).is_err());
    }

    #[test]
    fn the_same_rules_have_the_same_canonical_text() {
        let every = |place: &str| text(place).every_match().unwrap();
        let number = FieldRule::new("h1", FieldValue::Number).unwrap();
        assert_eq!(text("h1").canonical(), text("h1").canonical());
        for other in [text("h2"), text("h1@id"), every("h1"), number] {
            assert_ne!(text("h1").canonical(), other.canonical());
        }
    }
}

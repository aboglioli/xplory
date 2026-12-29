use std::collections::BTreeMap;

use crate::kernel::{DomainError, Result};

pub const MAX_FIELDS: usize = 40;
const MAX_DEPTH: usize = 3;
const MAX_NAME_CHARS: usize = 64;
const MAX_SELECTOR_CHARS: usize = 500;
const ELEMENT_ITSELF: &str = ":scope";
const DATA_ROOT: char = '$';

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldRules(BTreeMap<String, FieldRule>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldRule {
    place: FieldPlace,
    value: FieldValue,
    exclude: Option<String>,
    max_chars: Option<usize>,
    takes_all: bool,
    is_optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FieldPlace {
    Current,
    Element {
        selector: Option<String>,
        attribute: Option<String>,
    },
    Data(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FieldValue {
    Text,
    Number,
    Html,
    Markdown,
    Links,
    Assets,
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

    pub fn reads_elements(&self) -> bool {
        self.0
            .values()
            .any(|rule| match (&rule.place, &rule.value) {
                (FieldPlace::Current, FieldValue::Object(group)) => group.reads_elements(),
                (FieldPlace::Element { .. }, _) => true,
                _ => false,
            })
    }

    pub fn reads_data(&self) -> bool {
        self.0
            .values()
            .any(|rule| match (&rule.place, &rule.value) {
                (FieldPlace::Current, FieldValue::Object(group)) => group.reads_data(),
                (FieldPlace::Data(_), _) => true,
                _ => false,
            })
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
    pub const MAX_CHARS: usize = 20_000;

    pub fn group(fields: FieldRules) -> Self {
        Self {
            place: FieldPlace::Current,
            value: FieldValue::Object(fields),
            exclude: None,
            max_chars: None,
            takes_all: false,
            is_optional: false,
        }
    }

    pub fn limited_to(self, limit: usize) -> Result<Self> {
        if !(1..=Self::MAX_CHARS).contains(&limit) {
            return Err(invalid(format!(
                "must be between 1 and {}",
                Self::MAX_CHARS
            )));
        }
        if !matches!(self.place, FieldPlace::Element { .. })
            || !matches!(
                self.value,
                FieldValue::Text | FieldValue::Html | FieldValue::Markdown
            )
        {
            return Err(invalid(
                "max_chars needs text, HTML or Markdown from an element",
            ));
        }
        Ok(Self {
            max_chars: Some(limit),
            ..self
        })
    }

    pub fn max_chars(&self) -> usize {
        self.max_chars.unwrap_or(Self::MAX_CHARS)
    }

    pub fn new(place: &str, value: FieldValue) -> Result<Self> {
        if place.trim_start().starts_with(DATA_ROOT) {
            return Self::in_data(place.trim(), value);
        }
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
            place: FieldPlace::Element {
                selector,
                attribute,
            },
            value,
            exclude: None,
            max_chars: None,
            takes_all: false,
            is_optional: false,
        })
    }

    fn in_data(path: &str, value: FieldValue) -> Result<Self> {
        if path.len() > MAX_SELECTOR_CHARS {
            return Err(invalid("has an oversized path"));
        }
        match &value {
            FieldValue::Html | FieldValue::Markdown | FieldValue::Links | FieldValue::Assets => {
                return Err(invalid(
                    "a value of the data comes back as it is; it is not html or markdown",
                ));
            }
            FieldValue::Object(fields) if fields.reads_elements() => {
                return Err(invalid(
                    "holds only data, so every field inside it is a path that starts with $",
                ));
            }
            _ => {}
        }
        Ok(Self {
            place: FieldPlace::Data(path.to_owned()),
            value,
            exclude: None,
            max_chars: None,
            takes_all: false,
            is_optional: false,
        })
    }

    pub fn every_match(self) -> Result<Self> {
        if self.takes_all {
            return Err(invalid("a list cannot hold another list"));
        }
        if matches!(
            self.place,
            FieldPlace::Current | FieldPlace::Element { selector: None, .. }
        ) {
            return Err(invalid(
                "a list needs a selector that can match more than the element itself",
            ));
        }
        Ok(Self {
            takes_all: true,
            ..self
        })
    }

    pub fn optional(self) -> Self {
        Self {
            is_optional: true,
            ..self
        }
    }

    pub fn without(self, exclude: &str) -> Result<Self> {
        if exclude.trim().is_empty() || exclude.len() > MAX_SELECTOR_CHARS {
            return Err(invalid("has an empty or oversized exclude"));
        }
        let holds_content = matches!(
            self.place,
            FieldPlace::Element {
                attribute: None,
                ..
            }
        );
        if !holds_content {
            return Err(invalid(
                "exclude leaves elements out of an element; an attribute or a path into data has none",
            ));
        }
        Ok(Self {
            exclude: Some(exclude.trim().to_owned()),
            ..self
        })
    }

    pub fn exclude(&self) -> Option<&str> {
        self.exclude.as_deref()
    }

    pub fn place(&self) -> &FieldPlace {
        &self.place
    }

    pub fn value(&self) -> &FieldValue {
        &self.value
    }

    pub fn takes_all(&self) -> bool {
        self.takes_all
    }

    pub fn is_optional(&self) -> bool {
        self.is_optional
    }

    fn canonical(&self) -> String {
        let value = match &self.value {
            FieldValue::Text => "text".to_owned(),
            FieldValue::Number => "number".to_owned(),
            FieldValue::Html => "html".to_owned(),
            FieldValue::Markdown => "markdown".to_owned(),
            FieldValue::Links => "links".to_owned(),
            FieldValue::Assets => "assets".to_owned(),
            FieldValue::Object(fields) => fields.canonical(),
        };
        format!(
            "[{:?},{:?},{},{},{},{value}]",
            self.place,
            self.exclude,
            self.takes_all,
            self.is_optional,
            self.max_chars()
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
    DomainError::validation("fields", message)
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
            assert_eq!(
                text(place).place(),
                &FieldPlace::Element {
                    selector: selector.map(str::to_owned),
                    attribute: attribute.map(str::to_owned),
                },
                "{place}"
            );
        }
    }

    #[test]
    fn a_place_that_starts_with_a_dollar_is_a_path_into_the_data() {
        let path = "$..[?@['@type'] == 'Product'].name";
        assert_eq!(
            text(&format!(" {path} ")).place(),
            &FieldPlace::Data(path.to_owned())
        );
        assert_eq!(
            text("[data-price^='$']").place(),
            &FieldPlace::Element {
                selector: Some("[data-price^='$']".to_owned()),
                attribute: None,
            }
        );
        assert!(FieldRule::new("$.price", FieldValue::Number).is_ok());
        assert!(text("$..tag").every_match().is_ok());
        for value in [
            FieldValue::Html,
            FieldValue::Markdown,
            FieldValue::Object(holding("name", text("h3"))),
        ] {
            assert!(FieldRule::new("$.offers", value).is_err());
        }
        let inside = FieldValue::Object(holding("name", text("$.name")));
        assert!(FieldRule::new("$.offers", inside.clone()).is_ok());
        assert!(FieldRule::new("script#state", inside).is_ok());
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
    fn only_the_content_of_an_element_can_leave_something_out() {
        let kept = text("article").without(" .ad ").unwrap();
        assert_eq!(kept.exclude(), Some(".ad"));
        assert_ne!(kept.canonical(), text("article").canonical());
        assert!(text(":scope").without(".ad").is_ok());
        for place in ["a@href", "$.price"] {
            assert!(text(place).without(".ad").is_err(), "{place}");
        }
        assert!(text("article").without(" ").is_err());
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
        for other in [text("h2"), text("h1@id"), text("$.h1"), every("h1"), number] {
            assert_ne!(text("h1").canonical(), other.canonical());
        }
    }
}

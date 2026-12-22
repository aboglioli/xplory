use std::collections::BTreeMap;

use crate::kernel::{DomainError, Result};

const MAX_FIELDS: usize = 40;
const MAX_DEPTH: usize = 3;
const MAX_NAME_CHARS: usize = 64;
const MAX_SELECTOR_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldRules(BTreeMap<String, FieldRule>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldRule {
    selector: Option<String>,
    attribute: Option<String>,
    takes_all: bool,
    fields: Option<FieldRules>,
}

impl FieldRules {
    pub fn new(rules: impl IntoIterator<Item = (String, FieldRule)>) -> Result<Self> {
        let rules: BTreeMap<String, FieldRule> = rules.into_iter().collect();
        if rules.is_empty() || rules.len() > MAX_FIELDS {
            return Err(invalid(format!("names between 1 and {MAX_FIELDS} fields")));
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
            .filter_map(|rule| rule.fields.as_ref())
            .map(Self::depth)
            .max()
            .unwrap_or(0)
    }
}

impl FieldRule {
    pub fn new(
        selector: Option<String>,
        attribute: Option<String>,
        takes_all: bool,
        fields: Option<FieldRules>,
    ) -> Result<Self> {
        let selector = selector.map(|selector| selector.trim().to_owned());
        if selector
            .as_ref()
            .is_some_and(|selector| selector.is_empty() || selector.len() > MAX_SELECTOR_CHARS)
        {
            return Err(invalid("has an empty or oversized selector"));
        }
        let attribute = attribute.map(|attribute| attribute.trim().to_ascii_lowercase());
        if attribute.as_ref().is_some_and(|attribute| {
            attribute.is_empty()
                || !attribute
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
        }) {
            return Err(invalid("has an invalid attribute name"));
        }
        if attribute.is_some() && fields.is_some() {
            return Err(invalid(
                "a field takes an attribute or nested fields, not both",
            ));
        }
        Ok(Self {
            selector,
            attribute,
            takes_all,
            fields,
        })
    }

    pub fn selector(&self) -> Option<&str> {
        self.selector.as_deref()
    }

    pub fn attribute(&self) -> Option<&str> {
        self.attribute.as_deref()
    }

    pub fn takes_all(&self) -> bool {
        self.takes_all
    }

    pub fn fields(&self) -> Option<&FieldRules> {
        self.fields.as_ref()
    }

    fn canonical(&self) -> String {
        format!(
            "[{:?},{:?},{},{}]",
            self.selector,
            self.attribute,
            self.takes_all,
            self.fields
                .as_ref()
                .map(FieldRules::canonical)
                .unwrap_or_default()
        )
    }
}

fn invalid(message: impl Into<String>) -> DomainError {
    DomainError::validation("select.extract", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(selector: &str) -> FieldRule {
        FieldRule::new(Some(selector.to_owned()), None, false, None).unwrap()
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
    fn a_rule_refuses_an_empty_selector_a_bad_attribute_and_both_kinds_at_once() {
        assert!(FieldRule::new(Some("  ".to_owned()), None, false, None).is_err());
        assert!(
            FieldRule::new(
                Some("a".to_owned()),
                Some("on click".to_owned()),
                false,
                None
            )
            .is_err()
        );
        let nested = FieldRules::new([("name".to_owned(), text("h3"))]).unwrap();
        assert!(
            FieldRule::new(
                Some("li".to_owned()),
                Some("href".to_owned()),
                true,
                Some(nested.clone())
            )
            .is_err()
        );
        let items = FieldRule::new(Some("li".to_owned()), None, true, Some(nested)).unwrap();
        assert!(items.takes_all() && items.fields().is_some());
        let link = FieldRule::new(None, Some("HREF".to_owned()), false, None).unwrap();
        assert_eq!((link.selector(), link.attribute()), (None, Some("href")));
    }

    #[test]
    fn nesting_is_bounded() {
        let mut rules = FieldRules::new([("leaf".to_owned(), text("b"))]).unwrap();
        for _ in 1..MAX_DEPTH {
            let inner = FieldRule::new(Some("div".to_owned()), None, true, Some(rules)).unwrap();
            rules = FieldRules::new([("inner".to_owned(), inner)]).unwrap();
        }
        let too_deep = FieldRule::new(Some("div".to_owned()), None, true, Some(rules)).unwrap();
        assert!(FieldRules::new([("outer".to_owned(), too_deep)]).is_err());
    }

    #[test]
    fn the_same_rules_have_the_same_canonical_text() {
        let build =
            |selector: &str| FieldRules::new([("title".to_owned(), text(selector))]).unwrap();
        assert_eq!(build("h1").canonical(), build("h1").canonical());
        assert_ne!(build("h1").canonical(), build("h2").canonical());
    }
}

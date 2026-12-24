use std::collections::BTreeMap;

use scraper::{ElementRef, Selector};
use serde_json::{Map, Number, Value};
use xplory_address::WebAddress;

use crate::kernel::written_number;
use crate::reading::domain::{FieldRule, FieldRules, FieldValue, SelectionGap, SelectionNote};

use super::html_document_extractor::{collapse, markdown, visible_text};

const MAX_ITEMS: usize = 1000;
const MAX_VALUE_CHARS: usize = 20_000;
const MAX_TOTAL_CHARS: usize = 2_000_000;
const LARGEST_WHOLE_NUMBER: f64 = 9_007_199_254_740_992.0;
const ADDRESS_ATTRIBUTES: [&str; 4] = ["href", "src", "action", "poster"];

pub(super) struct FieldExtraction<'a> {
    base: &'a WebAddress,
    left_chars: usize,
    found: BTreeMap<String, Findings>,
}

#[derive(Default)]
struct Findings {
    has_value: bool,
    has_unread_number: bool,
    is_cut: bool,
}

impl<'a> FieldExtraction<'a> {
    pub(super) fn of(
        scope: ElementRef<'_>,
        rules: &FieldRules,
        base: &'a WebAddress,
    ) -> (Value, Vec<SelectionNote>) {
        let mut extraction = Self {
            base,
            left_chars: MAX_TOTAL_CHARS,
            found: BTreeMap::new(),
        };
        let value = extraction.object(scope, rules, "select.fields");
        (value, extraction.notes())
    }

    fn object(&mut self, scope: ElementRef<'_>, rules: &FieldRules, path: &str) -> Value {
        let mut object = Map::new();
        for (name, rule) in rules.iter() {
            let path = format!("{path}.{name}");
            self.found.entry(path.clone()).or_default();
            let value = self.field(scope, rule, &path);
            object.insert(name.to_owned(), value);
        }
        Value::Object(object)
    }

    fn field(&mut self, scope: ElementRef<'_>, rule: &FieldRule, path: &str) -> Value {
        let Some(selector) = rule.selector() else {
            return self.value(scope, rule, path);
        };
        let Ok(selector) = Selector::parse(selector) else {
            return Value::Null;
        };
        let mut matched = scope.select(&selector);
        if !rule.takes_all() {
            return matched
                .next()
                .map_or(Value::Null, |element| self.value(element, rule, path));
        }
        let mut values = Vec::new();
        for element in matched {
            if values.len() == MAX_ITEMS || self.left_chars == 0 {
                self.findings(path).is_cut = true;
                break;
            }
            values.push(self.value(element, rule, path));
        }
        Value::Array(values)
    }

    fn value(&mut self, element: ElementRef<'_>, rule: &FieldRule, path: &str) -> Value {
        if let FieldValue::Object(rules) = rule.value() {
            self.findings(path).has_value = true;
            self.left_chars = self.left_chars.saturating_sub(1);
            return self.object(element, rules, path);
        }
        let written = match rule.attribute() {
            Some(name) => match element.attr(name) {
                Some(value) => self.attribute(name, value),
                None => return Value::Null,
            },
            None => match rule.value() {
                FieldValue::Html => element.html(),
                FieldValue::Markdown => markdown(&element.html()),
                _ => collapse(&visible_text(element)),
            },
        };
        self.findings(path).has_value = true;
        if *rule.value() != FieldValue::Number {
            return Value::String(self.bounded(written, path));
        }
        self.left_chars = self.left_chars.saturating_sub(1);
        let number = written_number(&written).and_then(number);
        self.findings(path).has_unread_number |= number.is_none();
        number.map_or(Value::Null, Value::Number)
    }

    fn attribute(&self, name: &str, value: &str) -> String {
        if !ADDRESS_ATTRIBUTES.contains(&name) {
            return value.to_owned();
        }
        self.base
            .join(value)
            .map_or_else(|_| value.to_owned(), |address| address.as_str().to_owned())
    }

    fn bounded(&mut self, text: String, path: &str) -> String {
        let length = text.chars().count();
        let allowed = MAX_VALUE_CHARS.min(self.left_chars);
        self.left_chars = self.left_chars.saturating_sub(length.max(1));
        if length <= allowed {
            return text;
        }
        self.findings(path).is_cut = true;
        text.chars().take(allowed).collect()
    }

    fn findings(&mut self, path: &str) -> &mut Findings {
        self.found.entry(path.to_owned()).or_default()
    }

    fn notes(self) -> Vec<SelectionNote> {
        self.found
            .into_iter()
            .flat_map(|(option, findings)| {
                [
                    (!findings.has_value, SelectionGap::NoMatch),
                    (findings.has_unread_number, SelectionGap::NotANumber),
                    (findings.is_cut, SelectionGap::Cut),
                ]
                .into_iter()
                .filter(|(is_so, _)| *is_so)
                .map(move |(_, gap)| SelectionNote {
                    option: option.clone(),
                    gap,
                })
            })
            .collect()
    }
}

fn number(value: f64) -> Option<Number> {
    if value.fract() == 0.0 && value.abs() < LARGEST_WHOLE_NUMBER {
        return Some(Number::from(value as i64));
    }
    Number::from_f64(value)
}

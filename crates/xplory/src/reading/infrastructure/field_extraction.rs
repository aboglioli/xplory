use std::collections::{BTreeMap, HashMap, HashSet};

use ego_tree::NodeId;
use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Number, Value};
use serde_json_path::JsonPath;
use xplory_address::WebAddress;

use crate::kernel::written_number;
use crate::reading::domain::{
    FieldPlace, FieldRule, FieldRules, FieldValue, SelectionGap, SelectionNote,
};

use super::html_assets::assets;
use super::html_links::links;
use super::html_markdown::markdown;
use super::html_region::matches_in;
use super::html_signals::is_waiting;
use super::html_text::{collapse, visible_text};

const MAX_ITEMS: usize = 1000;
const MAX_TOTAL_CHARS: usize = 2_000_000;
const MAX_DESCENTS: usize = 2;
const MAX_VISITS: usize = 5_000_000;
const LARGEST_WHOLE_NUMBER: f64 = 9_007_199_254_740_992.0;
const ADDRESS_ATTRIBUTES: [&str; 4] = ["href", "src", "action", "poster"];

#[derive(Default)]
pub(super) struct FieldEvidence {
    pub(super) has_match: bool,
    pub(super) has_placeholder: bool,
}

pub(super) struct FieldExtraction<'a> {
    origin: Option<(&'a WebAddress, &'a WebAddress)>,
    left_chars: usize,
    evidence: FieldEvidence,
    found: BTreeMap<String, Findings>,
}

#[derive(Clone, Copy)]
pub(super) struct FieldScope<'s> {
    pub(super) elements: FieldElements<'s>,
    pub(super) data: Option<&'s Value>,
}

#[derive(Clone, Copy)]
pub(super) enum FieldElements<'s> {
    NotMarkup,
    Inside(ElementRef<'s>),
    Included(&'s [ElementRef<'s>]),
}

#[derive(Default)]
struct Findings {
    is_optional: bool,
    is_not_markup: bool,
    has_value: bool,
    has_unread_number: bool,
    has_placeholder: bool,
    is_cut: bool,
}

impl<'a> FieldExtraction<'a> {
    pub(super) fn of(
        scope: FieldScope<'_>,
        rules: &FieldRules,
        origin: Option<(&'a WebAddress, &'a WebAddress)>,
        path: &str,
    ) -> (Value, Vec<SelectionNote>, FieldEvidence) {
        let mut extraction = Self {
            origin,
            evidence: FieldEvidence::default(),
            left_chars: MAX_TOTAL_CHARS,
            found: BTreeMap::new(),
        };
        let value = extraction.object(scope, rules, path);
        let evidence = std::mem::take(&mut extraction.evidence);
        (value, extraction.notes(), evidence)
    }

    fn object(&mut self, scope: FieldScope<'_>, rules: &FieldRules, path: &str) -> Value {
        let mut object = Map::new();
        for (name, rule) in rules.iter() {
            let path = format!("{path}.{name}");
            self.findings(&path).is_optional = rule.is_optional();
            let value = self.field(scope, rule, &path);
            object.insert(name.to_owned(), value);
        }
        Value::Object(object)
    }

    fn field(&mut self, scope: FieldScope<'_>, rule: &FieldRule, path: &str) -> Value {
        match (rule.place(), scope.elements) {
            (FieldPlace::Current, _) => {
                self.findings(path).has_value = true;
                match rule.value() {
                    FieldValue::Object(fields) => self.object(scope, fields, path),
                    _ => unreachable!(),
                }
            }
            (FieldPlace::Data(place), _) => {
                let Some((found, data)) = JsonPath::parse(place).ok().zip(scope.data) else {
                    return nothing(rule);
                };
                if descents(place) == MAX_DESCENTS && depth_sum(data, 1) > MAX_VISITS {
                    let findings = self.findings(path);
                    findings.has_value = true;
                    findings.is_cut = true;
                    return nothing(rule);
                }
                let matched = found.query(data);
                self.matched(matched.iter().copied(), rule, path, Self::data_value)
            }
            (FieldPlace::Element { .. }, FieldElements::NotMarkup) => {
                self.findings(path).is_not_markup = true;
                nothing(rule)
            }
            (
                FieldPlace::Element {
                    selector: None,
                    attribute,
                },
                FieldElements::Inside(element) | FieldElements::Included(&[element, ..]),
            ) => self.element_value(element, attribute.as_deref(), rule, path),
            (FieldPlace::Element { .. }, FieldElements::Included([])) => nothing(rule),
            (
                FieldPlace::Element {
                    selector: Some(selector),
                    attribute,
                },
                elements,
            ) => {
                let Ok(selector) = Selector::parse(selector) else {
                    return nothing(rule);
                };
                let read = |extraction: &mut Self,
                            element: ElementRef<'_>,
                            rule: &FieldRule,
                            path: &str| {
                    extraction.element_value(element, attribute.as_deref(), rule, path)
                };
                match elements {
                    FieldElements::Inside(element) => {
                        self.matched(element.select(&selector), rule, path, read)
                    }
                    FieldElements::Included(roots) => {
                        self.matched(matches_in(roots, &selector), rule, path, read)
                    }
                    FieldElements::NotMarkup => unreachable!(),
                }
            }
        }
    }

    fn matched<T>(
        &mut self,
        mut matched: impl Iterator<Item = T>,
        rule: &FieldRule,
        path: &str,
        read: impl Fn(&mut Self, T, &FieldRule, &str) -> Value,
    ) -> Value {
        if !rule.takes_all() {
            return matched
                .next()
                .map_or(Value::Null, |found| read(self, found, rule, path));
        }
        let mut values = Vec::new();
        for found in matched {
            if values.len() == MAX_ITEMS || self.left_chars == 0 {
                self.findings(path).is_cut = true;
                break;
            }
            values.push(read(self, found, rule, path));
        }
        Value::Array(values)
    }

    fn data_value(&mut self, found: &Value, rule: &FieldRule, path: &str) -> Value {
        self.findings(path).has_value = true;
        self.evidence.has_match |= !matches!(rule.value(), FieldValue::Object(_));
        match (rule.value(), found) {
            (FieldValue::Object(rules), _) => {
                self.left_chars = self.left_chars.saturating_sub(1);
                let scope = FieldScope {
                    elements: FieldElements::NotMarkup,
                    data: Some(found),
                };
                self.object(scope, rules, path)
            }
            (FieldValue::Number, Value::Number(_)) => found.clone(),
            (FieldValue::Number, Value::String(written)) => self.number(written, path),
            (FieldValue::Number, _) => {
                self.findings(path).has_unread_number = true;
                Value::Null
            }
            (_, Value::String(text)) => Value::String(self.bounded(text.clone(), rule, path)),
            _ => {
                let length = found.to_string().len();
                let is_too_long = length > self.left_chars;
                self.left_chars = self.left_chars.saturating_sub(length);
                if is_too_long {
                    self.findings(path).is_cut = true;
                    return Value::Null;
                }
                found.clone()
            }
        }
    }

    fn element_value(
        &mut self,
        element: ElementRef<'_>,
        attribute: Option<&str>,
        rule: &FieldRule,
        path: &str,
    ) -> Value {
        if let Some(excluded) = rule.exclude().and_then(|text| Selector::parse(text).ok()) {
            let excluded: HashSet<NodeId> = element
                .select(&excluded)
                .map(|element| element.id())
                .collect();
            if !excluded.is_empty() {
                let (copy, id) = copied_without(element, &excluded);
                return copy
                    .tree
                    .get(id)
                    .and_then(ElementRef::wrap)
                    .map_or(Value::Null, |pruned| {
                        self.content_value(pruned, attribute, rule, path)
                    });
            }
        }
        self.content_value(element, attribute, rule, path)
    }

    fn content_value(
        &mut self,
        element: ElementRef<'_>,
        attribute: Option<&str>,
        rule: &FieldRule,
        path: &str,
    ) -> Value {
        if let FieldValue::Object(rules) = rule.value() {
            self.findings(path).has_value = true;
            self.left_chars = self.left_chars.saturating_sub(1);
            let held: Option<Value> = rules
                .reads_data()
                .then(|| element.text().collect::<String>())
                .and_then(|text| serde_json::from_str(&text).ok());
            let scope = FieldScope {
                elements: FieldElements::Inside(element),
                data: held.as_ref(),
            };
            return self.object(scope, rules, path);
        }
        if let Some((base, address)) = self.origin {
            match rule.value() {
                FieldValue::Links => {
                    return self.collection(links(&[element], base, address).into_iter(), path);
                }
                FieldValue::Assets => {
                    return self.collection(assets(&[element], base).into_iter(), path);
                }
                _ => {}
            }
        }
        let written = match attribute {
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
        let waiting = attribute.is_none()
            && match rule.value() {
                FieldValue::Html | FieldValue::Markdown => {
                    is_waiting(element, &collapse(&visible_text(element)))
                }
                _ => is_waiting(element, &written),
            };
        self.findings(path).has_placeholder |= waiting;
        self.evidence.has_placeholder |= waiting && !rule.is_optional();
        self.evidence.has_match |= !waiting && !written.trim().is_empty();
        if *rule.value() != FieldValue::Number {
            return Value::String(self.bounded(written, rule, path));
        }
        self.number(&written, path)
    }

    fn collection(
        &mut self,
        items: impl Iterator<Item = impl serde::Serialize>,
        path: &str,
    ) -> Value {
        let mut values = Vec::new();
        self.findings(path).has_value = true;
        for item in items {
            let Ok(value) = serde_json::to_value(item) else {
                break;
            };
            let size = value.to_string().len();
            if values.len() >= MAX_ITEMS || size > self.left_chars {
                self.findings(path).is_cut = true;
                break;
            }
            self.left_chars -= size;
            values.push(value);
        }
        self.evidence.has_match |= !values.is_empty();
        Value::Array(values)
    }

    fn number(&mut self, written: &str, path: &str) -> Value {
        self.left_chars = self.left_chars.saturating_sub(1);
        let number = written_number(written).and_then(number);
        self.findings(path).has_unread_number |= number.is_none();
        number.map_or(Value::Null, Value::Number)
    }

    fn attribute(&self, name: &str, value: &str) -> String {
        if !ADDRESS_ATTRIBUTES.contains(&name) {
            return value.to_owned();
        }
        self.origin
            .and_then(|(base, _)| base.join(value).ok())
            .map_or_else(|| value.to_owned(), |address| address.as_str().to_owned())
    }

    fn bounded(&mut self, text: String, rule: &FieldRule, path: &str) -> String {
        let length = text.chars().count();
        let allowed = rule.max_chars().min(self.left_chars);
        self.left_chars = self.left_chars.saturating_sub(length.min(allowed).max(1));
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
                    (findings.is_not_markup, SelectionGap::NotMarkup),
                    (
                        !findings.has_value && !findings.is_not_markup && !findings.is_optional,
                        SelectionGap::NoMatch,
                    ),
                    (findings.has_unread_number, SelectionGap::NotANumber),
                    (findings.has_placeholder, SelectionGap::Placeholder),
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

fn copied_without(element: ElementRef<'_>, excluded: &HashSet<NodeId>) -> (Html, NodeId) {
    let mut copy = Html::new_fragment();
    let mut place = copy.tree.root().id();
    let mut above: Vec<_> = element.ancestors().collect();
    above.pop();
    for node in above.into_iter().rev().chain([*element]) {
        if let Some(mut parent) = copy.tree.get_mut(place) {
            place = parent.append(node.value().clone()).id();
        }
    }
    let mut copied_by_original = HashMap::from([(element.id(), place)]);
    for edge in element.traverse().skip(1) {
        let Edge::Open(node) = edge else {
            continue;
        };
        if excluded.contains(&node.id()) {
            continue;
        }
        let parent = node
            .parent()
            .and_then(|parent| copied_by_original.get(&parent.id()).copied());
        if let Some(mut parent) = parent.and_then(|parent| copy.tree.get_mut(parent)) {
            let copied = parent.append(node.value().clone()).id();
            copied_by_original.insert(node.id(), copied);
        }
    }
    (copy, place)
}

pub(super) fn check_path(path: &str) -> Result<(), &'static str> {
    if JsonPath::parse(path).is_err() {
        return Err("is not a valid JSONPath");
    }
    if descents(path) > MAX_DESCENTS {
        return Err("may look at every depth, with `..`, at most twice");
    }
    if outside_quotes(path).skip(1).any(|c| c == '$') {
        return Err("may start again from $ nowhere; inside a filter use @");
    }
    Ok(())
}

fn descents(path: &str) -> usize {
    let written: String = outside_quotes(path).collect();
    written.matches("..").count()
}

fn outside_quotes(path: &str) -> impl Iterator<Item = char> {
    let mut quote = None;
    let mut is_escaped = false;
    path.chars().filter(move |c| {
        let Some(open) = quote else {
            if matches!(c, '\'' | '"') {
                quote = Some(*c);
            }
            return true;
        };
        if is_escaped {
            is_escaped = false;
        } else if *c == '\\' {
            is_escaped = true;
        } else if *c == open {
            quote = None;
        }
        false
    })
}

fn depth_sum(value: &Value, depth: usize) -> usize {
    let inside = |values: &mut dyn Iterator<Item = &Value>| {
        values.fold(depth, |sum, value| {
            sum.saturating_add(depth_sum(value, depth + 1))
        })
    };
    match value {
        Value::Array(items) => inside(&mut items.iter()),
        Value::Object(fields) => inside(&mut fields.values()),
        _ => depth,
    }
}

fn nothing(rule: &FieldRule) -> Value {
    if rule.takes_all() {
        return Value::Array(Vec::new());
    }
    Value::Null
}

fn number(value: f64) -> Option<Number> {
    if value.fract() == 0.0 && value.abs() < LARGEST_WHOLE_NUMBER {
        return Some(Number::from(value as i64));
    }
    Number::from_f64(value)
}

use std::collections::BTreeMap;

use crate::kernel::{DomainError, Result};
use crate::reading::contract::{FieldKind, FieldSpec};
use crate::reading::domain::{FieldRule, FieldRules, FieldValue};

pub(super) fn field_rules(path: &str, specs: &BTreeMap<String, FieldSpec>) -> Result<FieldRules> {
    let rules = specs
        .iter()
        .map(|(name, spec)| Ok((name.clone(), field_rule(&format!("{path}.{name}"), spec)?)))
        .collect::<Result<Vec<_>>>()?;
    FieldRules::new(rules).map_err(|error| error.at(path))
}

fn field_rule(path: &str, spec: &FieldSpec) -> Result<FieldRule> {
    let refuse = |message: &str| DomainError::validation(path, message);
    let rule = match spec {
        FieldSpec::First(place) => FieldRule::new(place, FieldValue::Text),
        FieldSpec::Every(specs) => {
            let [spec] = specs.as_slice() else {
                return Err(refuse(
                    "a list holds exactly one field, taken from every match",
                ));
            };
            field_rule(path, spec)?.every_match()
        }
        FieldSpec::Rule(rule) => {
            let value = match (&rule.fields, rule.kind) {
                (Some(_), Some(_)) => {
                    return Err(refuse("takes `fields` or `as`, not both"));
                }
                (None, None)
                    if !rule.optional && rule.exclude.is_none() && rule.max_chars.is_none() =>
                {
                    return Err(refuse(
                        "needs `fields`, `as`, `exclude`, `max_chars` or `optional`; for its text, write the selector alone",
                    ));
                }
                (None, None) => FieldValue::Text,
                (Some(fields), None) => FieldValue::Object(field_rules(path, fields)?),
                (None, Some(FieldKind::Number)) => FieldValue::Number,
                (None, Some(FieldKind::Html)) => FieldValue::Html,
                (None, Some(FieldKind::Markdown)) => FieldValue::Markdown,
                (None, Some(FieldKind::Links)) => FieldValue::Links,
                (None, Some(FieldKind::Assets)) => FieldValue::Assets,
            };
            let Some(selector) = &rule.selector else {
                if let FieldValue::Object(fields) = value
                    && rule.exclude.is_none()
                    && rule.max_chars.is_none()
                    && !rule.optional
                {
                    return Ok(FieldRule::group(fields));
                }
                return Err(refuse("only a group of fields can omit selector"));
            };
            FieldRule::new(selector, value)
                .and_then(|read| match &rule.exclude {
                    Some(exclude) => read.without(exclude),
                    None => Ok(read),
                })
                .and_then(|read| match rule.max_chars {
                    Some(limit) => read.limited_to(limit),
                    None => Ok(read),
                })
                .map(|read| if rule.optional { read.optional() } else { read })
        }
    };
    rule.map_err(|error| error.at(path))
}

use std::collections::BTreeMap;
use std::fmt;
use std::result::Result as StdResult;

use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{FieldRule, FieldRules, FieldValue};

/// Where one value is, written in the shape the value comes back in: a text, a list or an object.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FieldSpec {
    /// A CSS selector: the text of its first match. `selector@attribute` takes an attribute instead, and
    /// `@attribute` one of the element the field is read in, which is also `:scope`. Addresses in `href`, `src`, `action` and `poster`
    /// come back absolute.
    ///
    /// Text that starts with `$` is a JSONPath (RFC 9535): the first value it finds, as it is. `$` is the `data` part of a
    /// page (`$.linked_data`, `$.open_graph`, `$.twitter`), the whole document when the address answers JSON, and
    /// inside `fields` the value found or the JSON written in the element.
    #[cfg_attr(feature = "openapi", schema(example = "a@href"))]
    First(String),
    /// Exactly one field: what it describes is taken from every match, as a list.
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    Every(Vec<FieldSpec>),
    Rule(FieldRuleSpec),
}

/// A field that is an object, a value that is not plain text or one a page may lack. It takes `fields` or `as`, never both.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRuleSpec {
    /// A CSS selector, with `@attribute` when wanted, or a JSONPath that starts with `$`. `:scope` is the element
    /// the field is read in, and `$` the value.
    #[serde(
        default,
        deserialize_with = "super::asked::given",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub selector: Option<String>,
    /// Fields read inside the match; the value becomes an object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    pub fields: Option<BTreeMap<String, FieldSpec>>,
    /// The kind of value.
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FieldKind>,
    /// Leave out what this CSS selector matches inside the element, for the value and for the `fields` in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 20000))]
    pub max_chars: Option<usize>,
    /// The page may lack it: when nothing matches, it is `null` without a note, and no browser is opened to look for
    /// it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// The first number written in it: `$ 1.234,56` is `1234.56`.
    Number,
    Html,
    Markdown,
    Links,
    Assets,
}

struct FieldSpecVisitor;

impl<'de> Deserialize<'de> for FieldSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> StdResult<Self, D::Error> {
        deserializer.deserialize_any(FieldSpecVisitor)
    }
}

impl<'de> Visitor<'de> for FieldSpecVisitor {
    type Value = FieldSpec;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "a CSS selector or a JSONPath, a list with one field, or an object with `selector` and `fields`, `as`, `exclude` or `optional`",
        )
    }

    fn visit_str<E: de::Error>(self, text: &str) -> StdResult<FieldSpec, E> {
        Ok(FieldSpec::First(text.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> StdResult<FieldSpec, A::Error> {
        Vec::deserialize(SeqAccessDeserializer::new(items)).map(FieldSpec::Every)
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> StdResult<FieldSpec, A::Error> {
        FieldRuleSpec::deserialize(MapAccessDeserializer::new(entries)).map(FieldSpec::Rule)
    }
}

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

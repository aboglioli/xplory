use serde_json::{Map, Value, json};
use xplory::browsing::contract::NetworkFilter;
use xplory::reading::domain::{MAX_FIELDS, MAX_LABEL_CHARS, MAX_QUERIES, MAX_QUERY_CHARS};

const NOT_BLANK: &str = "\\S";

pub(super) fn describe_request_rules(document: &mut Value) {
    for (place, rules) in rules() {
        let schema = document
            .pointer_mut(&format!("/components/schemas/{place}"))
            .and_then(Value::as_object_mut);
        if let (Some(schema), Value::Object(rules)) = (schema, rules) {
            schema.extend(rules);
        }
    }
}

fn rules() -> Vec<(&'static str, Value)> {
    let name = json!({ "minLength": 1, "maxLength": MAX_LABEL_CHARS, "pattern": NOT_BLANK });
    let fields = json!({
        "minProperties": 1,
        "maxProperties": MAX_FIELDS,
        "propertyNames": name
    });
    let query = json!({
        "type": "string",
        "minLength": 1,
        "maxLength": MAX_QUERY_CHARS,
        "pattern": NOT_BLANK
    });
    let text_options = json!({ "main_content": false, "max_chars": null, "offset": 0 });
    let live = json!({"anyOf":[{"required":["screenshot"]},{"required":["network"]},{"required":["accessibility"]}]});
    let driving = json!({"anyOf":[
        {"required":["wait_for"],"properties":{"wait_for":{"type":"string"}}},
        {"required":["actions"],"properties":{"actions":{"minItems":1}}},
        {"required":["viewport"],"properties":{"viewport":{"type":"object"}}},
        {"required":["profile"],"properties":{"profile":{"type":"string"}}},
        {"required":["block"],"properties":{"block":{"minItems":1}}},
        {"required":["include_frames"],"properties":{"include_frames":{"const":true}}}
    ]});
    let forbidden = json!({"required":["render"],"properties":{"render":{"const":false}}});
    let required =
        json!({"anyOf":[driving,{"required":["render"],"properties":{"render":{"const":true}}}]});
    let combination = json!({"not":{"anyOf":[
        {"required":["page","select"],"properties":{"page":forbidden,"select":live}},
        {"required":["page","select"],"properties":{"page":required,"select":{"required":["file"]}}},
        {"required":["limits","select"],"properties":{
            "limits":{"required":["snapshot_chars"]},
            "select":{"not":{"anyOf":[{"required":["text"]},{"required":["markdown"]},{"required":["html"]}]}}
        }}
    ]}});
    let substring = json!({"maxLength":NetworkFilter::LONGEST_TEXT,"pattern":NOT_BLANK});
    let scope = json!({"pattern":NOT_BLANK});
    vec![
        ("ReadPageRequest", combination.clone()),
        ("BatchReadRequest", combination),
        ("PageOptions", json!({"not":{"allOf":[forbidden,driving]}})),
        (
            "SelectOptions",
            json!({"not":{"required":["file"],"allOf":[live]}}),
        ),
        ("AskedWith_ScopeOptions/oneOf/1", json!({"minProperties":1})),
        (
            "AskedWith_ScopeOptions/oneOf/1/properties/include",
            scope.clone(),
        ),
        (
            "AskedWith_ScopeOptions/oneOf/1/properties/exclude",
            scope.clone(),
        ),
        ("ScopeOptions/properties/include", scope.clone()),
        ("ScopeOptions/properties/exclude", scope.clone()),
        (
            "AskedWith_TextOptions/oneOf/1/properties/include",
            scope.clone(),
        ),
        (
            "AskedWith_TextOptions/oneOf/1/properties/exclude",
            scope.clone(),
        ),
        (
            "AskedWith_HtmlOptions/oneOf/1/properties/include",
            scope.clone(),
        ),
        (
            "AskedWith_HtmlOptions/oneOf/1/properties/exclude",
            scope.clone(),
        ),
        ("MatchesOptions/properties/include", scope.clone()),
        ("MatchesOptions/properties/exclude", scope),
        (
            "AskedWith_TextOptions/oneOf/1",
            says_more_than(&text_options),
        ),
        (
            "AskedWith_HtmlOptions/oneOf/1",
            says_more_than(&json!({ "max_chars": null, "offset": 0 })),
        ),
        (
            "AskedWith_ScreenshotOptions/oneOf/1",
            says_more_than(&json!({ "full_page": false, "inline": false })),
        ),
        (
            "AskedWith_FollowOptions/oneOf/1",
            says_more_than(
                &json!({ "exclude_paths": [], "include_paths": [], "other_sites": false }),
            ),
        ),
        (
            "AskedWith_NetworkOptions/oneOf/1",
            json!({ "dependentRequired": { "body": ["url_contains"] }, "not":{"required":["filters","url_contains"]} }),
        ),
        (
            "AskedWith_NetworkOptions/oneOf/1/properties/filters",
            json!({"minProperties":1,"maxProperties":NetworkFilter::MOST_TOGETHER,"propertyNames":name}),
        ),
        (
            "AskedWith_NetworkOptions/oneOf/1/properties/url_contains/items",
            substring.clone(),
        ),
        (
            "AskedWith_NetworkRuleOptions/oneOf/1/properties/url_contains/items",
            substring,
        ),
        (
            "AskedWith_NetworkRuleOptions/oneOf/1",
            json!({"required":["url_contains"]}),
        ),
        (
            "ReadPagesRequest",
            json!({ "dependentSchemas": { "follow": { "properties": { "reads": { "maxItems": 1 } } } } }),
        ),
        ("SelectOptions/properties/fields", fields.clone()),
        (
            "AskedWith_NetworkBodyOptions/oneOf/1/properties/fields",
            fields.clone(),
        ),
        ("FieldRuleSpec/properties/fields", fields),
        (
            "FieldRuleSpec/properties/selector",
            json!({ "minLength": 1, "pattern": NOT_BLANK }),
        ),
        (
            "FieldRuleSpec",
            json!({
                "anyOf":[{"required":["selector"]},{"required":["fields"],"properties":{"fields":{"type":"object"}},"maxProperties":1}],
                "not": { "anyOf": [
                    {
                        "required": ["fields", "as"],
                        "properties": {
                            "fields": { "type": "object" },
                            "as": { "type": "string" }
                        }
                    },
                    {"required":["max_chars"],"properties":{"max_chars":{"type":"integer"}},"anyOf":[
                        {"required":["fields"],"properties":{"fields":{"type":"object"}}},
                        {"required":["as"],"properties":{"as":{"enum":["number","links","assets"]}}},
                        {"properties":{"selector":{"pattern":"^\\s*\\$"}}}
                    ]},
                    only(&json!({ "as": null, "exclude": null, "fields": null, "optional": false, "max_chars":null }), &["selector"])
                ] }
            }),
        ),
        (
            "FieldSpec/oneOf/0",
            json!({ "minLength": 1, "pattern":NOT_BLANK }),
        ),
        (
            "FieldSpec/oneOf/1",
            json!({ "minItems": 1, "maxItems": 1, "not":{"contains":{"anyOf":[{"type":"array"},{"type":"object","not":{"required":["selector"]}}]}} }),
        ),
        (
            "QuerySpec",
            json!({
                "oneOf": [query, {
                    "type": "object",
                    "additionalProperties": query,
                    "minProperties": 1,
                    "maxProperties": MAX_QUERIES,
                    "propertyNames": name
                }]
            }),
        ),
    ]
}

fn says_more_than(defaults: &Value) -> Value {
    json!({ "not": only(defaults, &[]) })
}

fn only(defaults: &Value, beside: &[&str]) -> Value {
    let mut properties: Map<String, Value> = defaults
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, default)| (name.clone(), json!({ "const": default })))
        .collect();
    properties.extend(beside.iter().map(|name| ((*name).to_owned(), json!(true))));
    json!({ "properties": properties, "additionalProperties": false })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use xplory::reading::application::{DescribeLimits, ReadSettings};

    use super::super::meta::DESCRIPTION;
    use super::*;

    const SET_BY_THE_SERVER: [&str; 5] = [
        "limits.snapshot_chars",
        "reads.content.bytes",
        "select.html.max_chars",
        "select.markdown.max_chars",
        "select.text.max_chars",
    ];
    const SAID_ONLY_IN_THE_ANSWER: [&str; 1] = ["select.network.bytes"];

    #[test]
    fn the_description_states_every_fixed_limit_the_library_keeps() {
        let places = BTreeMap::from([
            (
                "follow.max_depth",
                "AskedWith_FollowOptions/oneOf/1/properties/max_depth/maximum",
            ),
            (
                "follow.max_pages",
                "AskedWith_FollowOptions/oneOf/1/properties/max_pages/maximum",
            ),
            (
                "limits.max_seconds",
                "BatchLimits/properties/max_seconds/maximum",
            ),
            ("page.actions", "PageOptions/properties/actions/maxItems"),
            ("reads", "ReadPagesRequest/properties/reads/maxItems"),
            (
                "select.fields",
                "SelectOptions/properties/fields/maxProperties",
            ),
            (
                "select.fields.max_chars",
                "FieldRuleSpec/properties/max_chars/maximum",
            ),
            (
                "select.matches.limit",
                "MatchesOptions/properties/limit/maximum",
            ),
            (
                "select.matches.max_chars",
                "MatchesOptions/properties/max_chars/maximum",
            ),
            ("select.matches.query", "QuerySpec/oneOf/1/maxProperties"),
            (
                "select.network.filters",
                "AskedWith_NetworkOptions/oneOf/1/properties/filters/maxProperties",
            ),
            (
                "select.network.url_contains",
                "AskedWith_NetworkOptions/oneOf/1/properties/url_contains/maxItems",
            ),
        ]);
        let limits = DescribeLimits::new(ReadSettings::default());
        for (option, most) in limits.of_a_read().into_iter().chain(limits.of_a_batch()) {
            if SET_BY_THE_SERVER.contains(&option) || SAID_ONLY_IN_THE_ANSWER.contains(&option) {
                continue;
            }
            let place = places
                .get(option)
                .unwrap_or_else(|| panic!("no place in the description is known for {option}"));
            let stated = DESCRIPTION
                .pointer(&format!("/components/schemas/{place}"))
                .and_then(Value::as_u64);
            assert_eq!(stated, Some(most), "{option} at {place}");
        }
    }

    #[test]
    fn every_rule_is_in_the_description_as_served() {
        for (place, rules) in rules() {
            let schema = &DESCRIPTION
                .pointer(&format!("/components/schemas/{place}"))
                .unwrap_or_else(|| panic!("{place} is not described"));
            for (keyword, rule) in rules.as_object().unwrap() {
                assert_eq!(&schema[keyword], rule, "{place} {keyword}");
            }
        }
    }
}

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex};

use jsonschema::{Validator, validator_for};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::super::meta::DESCRIPTION;
use super::Server;

const JSON: &str = "application/json";
const PROBLEM: &str = "application/problem+json";

static STRICT: LazyLock<Value> = LazyLock::new(|| {
    let mut components = DESCRIPTION["components"].clone();
    let schemas = components["schemas"].as_object_mut().unwrap();
    let mut composed = BTreeSet::new();
    for schema in schemas.values() {
        composed_in(schema, &mut composed);
    }
    for (name, schema) in schemas.iter_mut() {
        close(schema, composed.contains(name));
    }
    components
});
static VALIDATOR_BY_SCHEMA: LazyLock<Mutex<HashMap<String, Arc<Validator>>>> =
    LazyLock::new(Mutex::default);

fn composed_in(schema: &Value, names: &mut BTreeSet<String>) {
    match schema {
        Value::Object(fields) => {
            for part in fields
                .get("allOf")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(reference) = part["$ref"].as_str() {
                    names.insert(reference.rsplit('/').next().unwrap().to_owned());
                }
            }
            fields.values().for_each(|value| composed_in(value, names));
        }
        Value::Array(items) => items.iter().for_each(|value| composed_in(value, names)),
        _ => {}
    }
}

fn close(schema: &mut Value, is_composed: bool) {
    let Value::Object(fields) = schema else {
        return;
    };
    let is_open = !fields.contains_key("additionalProperties");
    if fields.contains_key("allOf")
        || (fields.contains_key("properties") && is_open && !is_composed)
    {
        fields.insert("unevaluatedProperties".to_owned(), json!(false));
    }
    if let Some(options) = fields.get_mut("oneOf").and_then(Value::as_array_mut) {
        options.iter_mut().for_each(|option| close(option, false));
    }
}

fn violations_as_served(schema: &Value, value: &Value) -> Vec<String> {
    let whole = json!({ "allOf": [schema], "components": &DESCRIPTION["components"] });
    validator_for(&whole)
        .unwrap()
        .iter_errors(value)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect()
}

fn violations(schema: &Value, value: &Value) -> Vec<String> {
    let validator = Arc::clone(
        VALIDATOR_BY_SCHEMA
            .lock()
            .unwrap()
            .entry(schema.to_string())
            .or_insert_with(|| {
                let whole = json!({ "allOf": [schema], "components": &*STRICT });
                Arc::new(validator_for(&whole).unwrap())
            }),
    );
    validator
        .iter_errors(value)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect()
}

fn operation(method: &Method, path: &str) -> Option<&'static Value> {
    let path = path.split('?').next().unwrap();
    let written: Vec<&str> = path.split('/').collect();
    DESCRIPTION["paths"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(template, _)| {
            let template: Vec<&str> = template.split('/').collect();
            template.len() == written.len()
                && template
                    .iter()
                    .zip(&written)
                    .all(|(named, given)| named.starts_with('{') || named == given)
        })
        .min_by_key(|(template, _)| template.matches('{').count())
        .and_then(|(_, operations)| operations.get(method.as_str().to_lowercase()))
}

pub(super) fn check_answer(
    method: &Method,
    path: &str,
    status: StatusCode,
    media_type: Option<&str>,
    body: &[u8],
) {
    if !path.starts_with("/v1/") {
        return;
    }
    let Some(operation) = operation(method, path) else {
        assert!(
            matches!(
                status,
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{method} {path} answers {status} and is not described"
        );
        return;
    };
    let responses = &operation["responses"];
    let described = responses
        .get(status.as_str())
        .or_else(|| (!status.is_success()).then(|| &responses["default"]))
        .unwrap_or_else(|| panic!("{method} {path} answers {status}, which is not described"));
    let Some(content) = described.get("content") else {
        assert!(body.is_empty(), "{method} {path} {status} answers a body");
        return;
    };
    let media_type = media_type.unwrap().split(';').next().unwrap();
    let Some(schema) = content.get(media_type) else {
        assert!(
            content.get("application/octet-stream").is_some(),
            "{method} {path} {status} answers {media_type}"
        );
        return;
    };
    if !matches!(media_type, JSON | PROBLEM) {
        return;
    }
    let value: Value = serde_json::from_slice(body).unwrap();
    let violations = violations(&schema["schema"], &value);
    assert!(
        violations.is_empty(),
        "{method} {path} {status} answers what its schema does not allow: {violations:#?}\n{value:#}"
    );
}

pub(super) fn request_violations(method: &Method, path: &str, body: &Value) -> Vec<String> {
    let schema = &operation(method, path).unwrap()["requestBody"]["content"][JSON]["schema"];
    if schema.is_null() && *body == json!({}) {
        return Vec::new();
    }
    assert!(schema.is_object(), "{method} {path} describes its body");
    violations(schema, body)
}

fn operations() -> impl Iterator<Item = (Method, &'static str, &'static Value)> {
    DESCRIPTION["paths"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(path, operations)| {
            operations
                .as_object()
                .unwrap()
                .iter()
                .map(|(method, operation)| {
                    let method = Method::from_bytes(method.to_uppercase().as_bytes()).unwrap();
                    (method, path.as_str(), operation)
                })
        })
}

#[tokio::test]
async fn every_operation_described_is_served_and_needs_a_key() {
    let server = Server::start(true).await;
    let mut count = 0;
    for (method, path, operation) in operations() {
        count += 1;
        let path = path
            .replace("{id}", "x")
            .replace("{name}", "x")
            .replace("{attachment}", "file");
        let response = server.call(method.clone(), &path, None, None).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        assert_eq!(operation["security"], json!([{ "key": [] }]), "{path}");
        assert_eq!(
            operation["responses"]["default"]["content"][PROBLEM]["schema"]["$ref"],
            "#/components/schemas/ProblemBody",
            "{method} {path}"
        );
        assert!(
            operation["responses"]
                .as_object()
                .unwrap()
                .keys()
                .any(|status| status.starts_with('2')),
            "{method} {path} describes its answer"
        );
    }
    assert_eq!(DESCRIPTION["paths"].as_object().unwrap().len(), 14);
    assert_eq!(count, 24, "an operation was added or removed");
}

#[test]
fn every_schema_is_used_every_reference_resolves_and_every_request_is_closed() {
    fn references(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(fields) => {
                if let Some(Value::String(reference)) = fields.get("$ref") {
                    let name = reference.strip_prefix("#/components/schemas/").unwrap();
                    found.insert(name.to_owned());
                }
                fields.values().for_each(|value| references(value, found));
            }
            Value::Array(items) => items.iter().for_each(|value| references(value, found)),
            _ => {}
        }
    }
    let schemas = DESCRIPTION["components"]["schemas"].as_object().unwrap();
    let mut used = BTreeSet::new();
    references(&DESCRIPTION, &mut used);
    let unused: Vec<&String> = schemas
        .keys()
        .filter(|name| !used.contains(*name) && !schemas.contains_key(&format!("Listed_{name}")))
        .collect();
    assert_eq!(unused, Vec::<&String>::new());
    let undescribed: Vec<&String> = used
        .iter()
        .filter(|name| !schemas.contains_key(*name))
        .collect();
    assert_eq!(undescribed, Vec::<&String>::new());

    let mut reachable = BTreeSet::new();
    for (_, _, operation) in operations() {
        references(&operation["requestBody"], &mut reachable);
    }
    loop {
        let before = reachable.len();
        for name in reachable.clone() {
            references(&schemas[&name], &mut reachable);
        }
        if reachable.len() == before {
            break;
        }
    }
    for name in reachable {
        let schema = &schemas[&name];
        let variants = schema["oneOf"].as_array().cloned();
        for object in variants.unwrap_or_else(|| vec![schema.clone()]) {
            if object.get("properties").is_some() {
                assert_eq!(
                    object["additionalProperties"], false,
                    "{name} takes fields it does not name: {object:#}"
                );
            }
        }
    }
}

#[test]
fn every_parameter_is_described_where_it_is_sent() {
    for (method, path, operation) in operations() {
        let parameters = operation["parameters"].as_array().into_iter().flatten();
        let mut in_the_path = BTreeSet::new();
        for parameter in parameters {
            let name = parameter["name"].as_str().unwrap();
            let is_in_the_path = parameter["in"] == "path";
            assert_eq!(
                parameter["required"], is_in_the_path,
                "{method} {path} {name}"
            );
            assert!(
                parameter["description"].is_string(),
                "{method} {path} {name}"
            );
            if is_in_the_path {
                in_the_path.insert(name);
            }
        }
        let named: BTreeSet<&str> = path
            .split('/')
            .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'))
            .collect();
        assert_eq!(in_the_path, named, "{method} {path}");
    }
}

#[test]
fn every_default_is_a_value_its_own_schema_takes() {
    fn defaults<'a>(place: &str, value: &'a Value, found: &mut Vec<(String, &'a Value)>) {
        match value {
            Value::Object(fields) => {
                let is_a_schema = ["type", "$ref", "oneOf", "anyOf", "allOf"]
                    .iter()
                    .any(|keyword| fields.contains_key(*keyword));
                if is_a_schema && fields.contains_key("default") {
                    found.push((place.to_owned(), value));
                }
                for (name, value) in fields {
                    defaults(&format!("{place}/{name}"), value, found);
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    defaults(&format!("{place}/{index}"), value, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    defaults("", &DESCRIPTION, &mut found);
    assert!(!found.is_empty());
    let refused: Vec<String> = found
        .into_iter()
        .filter(|(_, schema)| !violations_as_served(schema, &schema["default"]).is_empty())
        .map(|(place, schema)| format!("{place}: {}", schema["default"]))
        .collect();
    assert_eq!(refused, Vec::<String>::new());
}

fn examples(document: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = document
        .split("```json\n")
        .skip(1)
        .map(|rest| rest.split("```").next().unwrap())
        .filter(|block| {
            block.trim_start().starts_with(r#"{"url""#)
                || block.contains(r#""reads""#)
                || block.contains(r#""limits""#)
        })
        .map(|block| {
            let path = match block {
                block if block.contains(r#""follow""#) => "/v1/batch",
                block if block.contains(r#""condition""#) => "/v1/watches",
                _ => "/v1/reads",
            };
            (path.to_owned(), block.to_owned())
        })
        .collect();
    for (opening, closing) in [("-d '", "'"), ("<<'JSON'\n", "\nJSON"), ("\ndrive '", "'")] {
        for (start, _) in document.match_indices(opening) {
            let body = document[start + opening.len()..]
                .split(closing)
                .next()
                .unwrap();
            let before = &document[..start];
            let path = before[before.rfind("/v1/").unwrap()..]
                .split(['"', ' ', '\''])
                .next()
                .unwrap()
                .replace("$session", "x");
            found.push((path, body.to_owned()));
        }
    }
    found
}

#[tokio::test]
async fn contradictory_reads_and_malformed_fields_are_refused_by_the_server_and_its_schema() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "render"], 100, 0).await;
    let schema =
        &operation(&Method::POST, "/v1/reads").unwrap()["requestBody"]["content"][JSON]["schema"];
    for mut body in [
        json!({"limits":{"snapshot_chars":0}}),
        json!({"limits":{"snapshot_chars":null}}),
        json!({"limits":{"snapshot_chars":20},"select":{"links":true}}),
        json!({"page":{"render":false},"select":{"screenshot":true}}),
        json!({"page":{"render":false,"actions":[{"do":"reload"}]}}),
        json!({"page":{"render":true},"select":{"file":true}}),
        json!({"select":{"file":true,"network":true}}),
        json!({"select":{"network":{"url_contains":[" "]}}}),
        json!({"select":{"network":{"filters":{}}}}),
        json!({"select":{"network":{"filters":{"x":true},"url_contains":["/"]}}}),
        json!({"select":{"network":{"filters":{"x":{"body":true}}}}}),
        json!({"select":{"links":{}}}),
        json!({"select":{"fields":{"a":[["b"]]}}}),
        json!({"select":{"fields":{"a":[{"fields":{"b":"span"}}]}}}),
        json!({"select":{"fields":{"a":{"selector":"nav","as":"links","max_chars":5}}}}),
        json!({"select":{"fields":{"a":" "}}}),
        json!({"select":{"fields":{"a":{"selector":"b","as":"number","max_chars":3}}}}),
        json!({"select":{"fields":{"a":{"selector":"b","max_chars":0}}}}),
        json!({"select":{"fields":{"a":{"selector":"$.name","max_chars":2}}}}),
    ] {
        body["url"] = json!(format!("{}/app", server.site));
        assert!(
            !violations_as_served(schema, &body).is_empty(),
            "schema allowed {body}"
        );
        let response = server
            .call(Method::POST, "/v1/reads", Some(&key), Some(body.clone()))
            .await;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
        let problem: Value = response.json().await.unwrap();
        assert!(problem["errors"][0]["field"].is_string(), "{problem}");
    }
}

#[test]
fn a_body_the_service_refuses_by_its_shape_is_refused_by_its_schema_too() {
    let url = "https://example.com/";
    let read = |select: Value| json!({ "url": url, "select": select });
    let schema_of = |path: &str| {
        &operation(&Method::POST, path).unwrap()["requestBody"]["content"][JSON]["schema"]
    };
    let read_schema = schema_of("/v1/reads");
    for body in [
        read(json!({ "text": true, "links": true, "metadata": true })),
        read(json!({ "text": { "max_chars": 5 }, "html": { "offset": 5 } })),
        read(json!({ "matches": { "query": "a" } })),
        read(
            json!({"fields":{"menu":{"fields":{"items":{"selector":"nav","as":"links"},"images":{"selector":"main","as":"assets"}}}}}),
        ),
        read(
            json!({"network":{"filters":{"all":true,"items":{"url_contains":["/api"],"body":true}}}}),
        ),
        read(
            json!({"fields":{"a":{"selector":"p","max_chars":3}},"text":{"include":"p"},"links":{"exclude":"nav"}}),
        ),
        read(json!({ "matches": { "query": { "a": "a" }, "limit": 5 } })),
        read(json!({ "network": { "url_contains": ["/a"], "body": true } })),
        read(
            json!({ "network": { "url_contains": ["/a"], "body": { "fields": { "a": "$.a" } } } }),
        ),
        read(json!({ "screenshot": { "inline": true } })),
        read(json!({ "fields": { "a": { "selector": "b", "exclude": "i" } } })),
        read(json!({ "fields": { "a": { "selector": "b", "as": "number", "optional": false } } })),
        read(json!({ "fields": { "a": ["b"], "c": { "selector": "d", "fields": { "e": "f" } } } })),
        read(json!({ "text": { "offset": 0, "max_chars": 5 } })),
        read(json!({ "text": { "main_content": false, "offset": 5 } })),
        read(json!({ "screenshot": { "inline": false, "full_page": true } })),
        json!({ "url": url, "page": { "render": false }, "scope": { "include": "main" } }),
    ] {
        let violations = violations_as_served(read_schema, &body);
        assert!(violations.is_empty(), "{body} {violations:#?}");
    }
    for body in [
        read(json!({ "text": false })),
        read(json!({ "text": null })),
        read(json!({ "text": {} })),
        read(json!({ "metadata": false })),
        read(json!({ "links": { "max_chars": 5 } })),
        read(json!({ "html": { "main_content": true } })),
        read(json!({ "program": true })),
        read(json!({ "matches": true })),
        read(json!({ "matches": { "limit": 1 } })),
        read(json!({ "network": { "body": false } })),
        read(json!({ "network": { "body": true } })),
        read(json!({ "network": { "url_contains": ["a"], "body": { "fields": {} } } })),
        read(json!({ "markdown": { "offset": 0 } })),
        read(json!({ "html": { "offset": 0 } })),
        read(json!({ "text": { "main_content": false } })),
        read(json!({ "screenshot": { "inline": false } })),
        read(json!({ "matches": { "query": "" } })),
        read(json!({ "matches": { "query": " " } })),
        read(json!({ "matches": { "query": {} } })),
        read(json!({ "matches": { "query": { "a": "" } } })),
        read(json!({ "matches": { "query": { " ": "a" } } })),
        read(json!({ "fields": {} })),
        read(json!({ "fields": { "": "a" } })),
        read(json!({ "fields": { "a": "" } })),
        read(json!({ "fields": { "a": [] } })),
        read(json!({ "fields": { "a": ["b", "c"] } })),
        read(json!({ "fields": { "a": { "selector": "b" } } })),
        read(json!({ "fields": { "a": { "selector": "b", "optional": false } } })),
        read(json!({ "fields": { "a": { "selector": "b", "fields": {} } } })),
        read(
            json!({ "fields": { "a": { "selector": "b", "as": "html", "fields": { "c": "d" } } } }),
        ),
        json!({ "url": url, "want": ["text"] }),
        json!({ "url": url, "via": "browser" }),
        json!({ "url": url, "page": { "render": "auto" } }),
        json!({ "url": url, "scope": { "include": ["main"] } }),
        json!({ "url": url, "scope": ["main"] }),
        json!({ "select": { "text": true } }),
    ] {
        let violations = violations_as_served(read_schema, &body);
        assert!(!violations.is_empty(), "{body} fits the schema");
    }
}

#[test]
fn a_batch_and_a_program_name_are_refused_by_the_schema_as_served_too() {
    let schema_of = |path: &str| {
        &operation(&Method::POST, path).unwrap()["requestBody"]["content"][JSON]["schema"]
    };
    let reads = json!([{ "url": "https://example.com/" }]);
    for (path, body, is_valid) in [
        ("/v1/batch", json!({ "reads": reads }), true),
        ("/v1/batch", json!({ "reads": reads, "follow": true }), true),
        (
            "/v1/batch",
            json!({ "reads": reads, "follow": { "max_pages": 5 } }),
            true,
        ),
        ("/v1/batch", json!({ "reads": [] }), false),
        (
            "/v1/batch",
            json!({ "reads": reads, "follow": false }),
            false,
        ),
        ("/v1/batch", json!({ "reads": reads, "follow": {} }), false),
        (
            "/v1/batch",
            json!({ "reads": reads, "follow": { "other_sites": false } }),
            false,
        ),
        (
            "/v1/batch",
            json!({ "reads": [reads[0], reads[0]], "follow": true }),
            false,
        ),
        ("/v1/batch", json!({ "reads": [reads[0], reads[0]] }), true),
        (
            "/v1/batch",
            json!({ "reads": reads, "follow": { "max_pages": 201 } }),
            false,
        ),
        ("/v1/run", json!({ "program": "product-title" }), true),
        ("/v1/run", json!({ "program": "Bad Name" }), false),
    ] {
        let violations = violations_as_served(schema_of(path), &body);
        assert_eq!(
            violations.is_empty(),
            is_valid,
            "{path} {body} {violations:#?}"
        );
    }
}

#[test]
fn the_parts_of_an_answer_are_named_as_the_parts_of_a_selection() {
    let names = |schema: &str| -> BTreeSet<&String> {
        DESCRIPTION["components"]["schemas"][schema]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect()
    };
    assert_eq!(names("SelectOptions"), names("ReadContentDto"));
}

#[test]
fn the_examples_of_the_skill_and_the_readme_are_requests_the_api_takes() {
    let mut count_by_path: BTreeMap<String, usize> = BTreeMap::new();
    for document in [
        include_str!("../../../../../skills/xplory/SKILL.md"),
        include_str!("../../../../../README.md"),
    ] {
        for (path, body) in examples(document) {
            let body: Value = serde_json::from_str(&body)
                .unwrap_or_else(|error| panic!("{path}: {error} in\n{body}"));
            let violations = request_violations(&Method::POST, &path, &body);
            assert!(violations.is_empty(), "{path} {violations:#?}\n{body:#}");
            *count_by_path.entry(path).or_default() += 1;
        }
    }
    for path in [
        "/v1/reads",
        "/v1/batch",
        "/v1/watches",
        "/v1/run",
        "/v1/sessions/x",
    ] {
        assert!(
            count_by_path.contains_key(path),
            "{path} has an example: {count_by_path:?}"
        );
    }
}

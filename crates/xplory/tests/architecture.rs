use std::fs;
use std::path::{Path, PathBuf};

const CONTEXTS: [&str; 6] = [
    "access",
    "reading",
    "search",
    "browsing",
    "scripting",
    "watching",
];
const LAYERS: [&str; 4] = ["contract", "domain", "application", "infrastructure"];
const COMPOSITION: [&str; 2] = ["service", "xplory_builder"];
const FREE_OF_MECHANISM: [&str; 9] = [
    "async_trait",
    "bytes",
    "chrono",
    "eventuary",
    "serde",
    "serde_json",
    "thiserror",
    "utoipa",
    "xplory_address",
];
const FOR_ORCHESTRATION: [&str; 6] = [
    "base64",
    "futures",
    "serde_path_to_error",
    "tokio",
    "tracing",
    "uuid",
];

struct Place<'a> {
    context: &'a str,
    layer: &'a str,
    is_local_adapter: bool,
}

fn violations(place: &Place<'_>, code: &str, dependencies: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for path in paths_after(code, "crate::") {
        let mut names = path.split("::");
        let (first, second) = (names.next().unwrap_or(""), names.next().unwrap_or(""));
        if first.is_empty() {
            found.push("names several modules of the crate in one path".to_owned());
        }
        if COMPOSITION.contains(&first) {
            found.push(format!("names the composition root: crate::{path}"));
        }
        if CONTEXTS.contains(&first) && !admits(place, first, second) {
            found.push(format!("may not name crate::{path}"));
        }
        if let Some(facade) = path.split("::").last().filter(|_| first != place.context)
            && facade.ends_with("Facade")
            && !place.is_local_adapter
        {
            found.push(format!("only a local adapter may name {facade}"));
        }
    }
    if place.layer != "infrastructure" {
        for dependency in dependencies {
            let is_admitted = FREE_OF_MECHANISM.contains(&dependency.as_str())
                || (place.layer != "domain" && FOR_ORCHESTRATION.contains(&dependency.as_str()));
            if !is_admitted && !paths_after(code, &format!("{dependency}::")).is_empty() {
                found.push(format!("may not use the mechanism {dependency}"));
            }
        }
    }
    found
}

fn admits(place: &Place<'_>, context: &str, layer: &str) -> bool {
    if context != place.context {
        return layer == "contract" || (layer == "application" && place.is_local_adapter);
    }
    if layer.is_empty() {
        return true;
    }
    match place.layer {
        "contract" => layer == "contract",
        "domain" => matches!(layer, "contract" | "domain"),
        "application" => layer != "infrastructure",
        _ => layer != "application",
    }
}

fn paths_after(code: &str, start: &str) -> Vec<String> {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(start)
        .filter(|(position, _)| !code[..*position].ends_with(is_name))
        .flat_map(|(position, _)| {
            let rest = &code[position + start.len()..];
            let end = rest
                .find(|c: char| !is_name(c) && c != ':')
                .unwrap_or(rest.len());
            let path = rest[..end].trim_end_matches("::").to_owned();
            let group = rest[end..]
                .strip_prefix('{')
                .and_then(|group| group.split_once('}'))
                .map(|(group, _)| group);
            match group {
                Some(group) if !path.is_empty() => group
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(|name| format!("{path}::{name}"))
                    .collect(),
                _ => vec![path],
            }
        })
        .collect()
}

fn production_code(source: &str) -> &str {
    source
        .split_once("#[cfg(test)]\nmod tests {")
        .map_or(source, |(code, _)| code)
}

fn is_test_file(file: &Path) -> bool {
    file.file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.ends_with("tests") || name.starts_with("test_") || name == "conformance"
        })
}

fn rust_files(directory: &Path) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| match path.is_dir() {
            true => rust_files(&path),
            false => vec![path],
        })
        .filter(|path| path.extension().is_some_and(|kind| kind == "rs") && !is_test_file(path))
        .collect()
}

fn dependencies(manifest: &str) -> Vec<String> {
    manifest
        .split("\n[")
        .find_map(|section| section.strip_prefix("dependencies]\n"))
        .unwrap()
        .lines()
        .filter_map(|line| line.split(['.', ' ', '=']).next())
        .filter(|name| !name.is_empty())
        .map(|name| name.replace('-', "_"))
        .collect()
}

#[test]
fn every_layer_names_only_what_it_may() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dependencies = dependencies(&fs::read_to_string(root.join("Cargo.toml")).unwrap());
    let mut found = Vec::new();
    let mut checked = 0;
    for context in CONTEXTS {
        for layer in LAYERS {
            for file in rust_files(&root.join("src").join(context).join(layer)) {
                let name = file.file_name().unwrap().to_str().unwrap();
                let place = Place {
                    context,
                    layer,
                    is_local_adapter: layer == "infrastructure" && name.starts_with("local_"),
                };
                let source = fs::read_to_string(&file).unwrap();
                checked += 1;
                found.extend(
                    violations(&place, production_code(&source), &dependencies)
                        .into_iter()
                        .map(|violation| format!("{}: {violation}", file.display())),
                );
            }
        }
    }
    assert!(checked > 100, "only {checked} files were found");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

fn comments(code: &str) -> Vec<usize> {
    code.lines()
        .enumerate()
        .filter(|(_, line)| {
            let line = line.trim_start();
            let is_description = line.starts_with("///") || line.starts_with("//!");
            let is_outside_text = |position: usize| line[..position].matches('"').count() % 2 == 0;
            !is_description
                && (line.starts_with("//")
                    || line.starts_with("/*")
                    || line
                        .match_indices(" //")
                        .any(|(position, _)| is_outside_text(position)))
        })
        .map(|(index, _)| index + 1)
        .collect()
}

#[test]
fn production_code_explains_itself_without_comments() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    let mut checked = 0;
    for name in ["xplory", "xplory-address", "xplory-server"] {
        for file in rust_files(&crates.join(name).join("src")) {
            let source = fs::read_to_string(&file).unwrap();
            checked += 1;
            found.extend(
                comments(production_code(&source))
                    .into_iter()
                    .map(|line| format!("{}:{line}", file.display())),
            );
        }
    }
    assert!(checked > 200, "only {checked} files were found");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_comment_is_told_from_a_description_and_an_address() {
    let code = "/// Said in the API.\n// why\nlet a = 1; // one\n    /* old */\nlet b = \"https://a.example // b\";\n    b, // two";
    assert_eq!(comments(code), [2, 3, 4, 6]);
}

#[test]
fn the_kernel_names_no_context() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/kernel");
    for file in rust_files(&root) {
        let source = fs::read_to_string(&file).unwrap();
        for path in paths_after(production_code(&source), "crate::") {
            let first = path.split("::").next().unwrap_or("");
            assert!(!CONTEXTS.contains(&first), "{}: {path}", file.display());
        }
    }
}

#[test]
fn the_api_names_no_implementation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../xplory-server/src/api");
    let files = rust_files(&root);
    assert!(files.len() > 5);
    for file in files
        .iter()
        .filter(|file| !file.components().any(|part| part.as_os_str() == "tests"))
    {
        let source = fs::read_to_string(file).unwrap();
        for path in paths_after(production_code(&source), "xplory::") {
            assert!(
                path.split("::").nth(1) != Some("infrastructure"),
                "{}: {path}",
                file.display()
            );
        }
    }
}

#[test]
fn a_leak_of_every_kind_is_found() {
    let dependencies = vec!["reqwest".to_owned(), "serde".to_owned()];
    let place = |layer, is_local_adapter| Place {
        context: "watching",
        layer,
        is_local_adapter,
    };
    for (layer, code) in [
        ("domain", "use crate::reading::domain::PageSource;"),
        ("domain", "use crate::reading::application::ReadPage;"),
        ("domain", "use crate::watching::application::WatchDto;"),
        ("domain", "use crate::{reading::domain::PageSource};"),
        ("domain", "fn get() -> reqwest::Client {}"),
        ("contract", "use crate::watching::domain::Watch;"),
        (
            "application",
            "use crate::watching::infrastructure::Notifier;",
        ),
        ("application", "use crate::service::Xplory;"),
        (
            "application",
            "use crate::reading::contract::{ReadDto, ReadingFacade};",
        ),
        (
            "infrastructure",
            "use crate::reading::contract::ReadingFacade;",
        ),
        (
            "infrastructure",
            "use crate::watching::application::WatchDto;",
        ),
    ] {
        assert_eq!(
            violations(&place(layer, false), code, &dependencies).len(),
            1,
            "{layer}: {code}"
        );
    }
    let allowed = "use serde::Serialize;\nuse crate::reading::contract::{ReadDto, ReadingFacade};";
    assert!(violations(&place("infrastructure", true), allowed, &dependencies).is_empty());
}

use std::io::sink;

use swc_common::errors::Handler;
use swc_common::sync::Lrc;
use swc_common::{GLOBALS, Globals, SourceMap, SourceMapper};
use swc_ts_fast_strip::{Mode, Options, operate};

use crate::scripting::domain::{
    ProgramSource, RunnableSource, ScriptFailure, ScriptFailureKind, SourceTranslator,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct SwcSourceTranslator;

impl SourceTranslator for SwcSourceTranslator {
    fn translate(&self, source: &ProgramSource) -> Result<RunnableSource, ScriptFailure> {
        let expression = as_expression(source.as_str());
        let source_map: Lrc<SourceMap> = Lrc::default();
        let mapper: Lrc<dyn SourceMapper> = Lrc::<SourceMap>::clone(&source_map);
        let handler = Handler::with_emitter_writer(Box::new(sink()), Some(mapper));
        let stripped = GLOBALS.set(&Globals::new(), || {
            operate(
                &source_map,
                &handler,
                format!("({expression}\n)"),
                Options {
                    module: Some(false),
                    mode: Mode::StripOnly,
                    ..Options::default()
                },
            )
        });
        match stripped {
            Ok(output) => Ok(RunnableSource::new(output.code)),
            Err(error) => Err(ScriptFailure::new(
                ScriptFailureKind::Syntax,
                format!("the script is not one valid function: {}", error.message),
            )),
        }
    }
}

fn as_expression(source: &str) -> &str {
    let trimmed = source.trim();
    let without_export = trimmed
        .strip_prefix("export default")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(trimmed, str::trim_start);
    without_export.trim_end().trim_end_matches(';').trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate(source: &str) -> Result<String, ScriptFailure> {
        SwcSourceTranslator
            .translate(&ProgramSource::new(source).unwrap())
            .map(|runnable| runnable.as_str().to_owned())
    }

    #[test]
    fn types_are_removed_and_the_code_keeps_its_shape() {
        let runnable = translate(
            "async (xplory: Xplory, input: { url: string }): Promise<number> => {\n  const pages: string[] = [];\n  interface Row { price: number }\n  return (pages as unknown[]).length + input.url.length;\n};",
        )
        .unwrap();
        assert!(!runnable.contains("Xplory"), "{runnable}");
        assert!(!runnable.contains("interface"), "{runnable}");
        assert!(!runnable.contains("string"), "{runnable}");
        assert!(runnable.contains("pages"), "{runnable}");
        assert!(runnable.trim_start().starts_with('('), "{runnable}");
    }

    #[test]
    fn plain_javascript_and_an_export_default_are_accepted() {
        assert!(translate("async (x, input) => input").is_ok());
        assert!(translate("export default async function (x, input) { return input; }").is_ok());
        assert!(translate("  async function run() { return 1 }  ;  ").is_ok());
    }

    #[test]
    fn anything_that_is_not_one_expression_is_a_syntax_error() {
        for source in [
            "const a = 1; a",
            "async ( => {",
            "import fs from 'fs'; () => fs",
            "enum Color { Red } () => 1",
        ] {
            let failure = translate(source).unwrap_err();
            assert_eq!(failure.kind(), ScriptFailureKind::Syntax, "{source}");
        }
    }
}

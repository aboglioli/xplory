use std::num::NonZeroUsize;
use std::result::Result as StdResult;

use serde_json::{Value, json};
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::contract::{
    AskedWith, HtmlOptions, MatchesOptions, QuerySpec, ScopeOptions, SelectOptions, TextOptions,
};
use crate::reading::domain::{
    DataPicker, DocumentExtractor, ExtractedParts, ExtractionRequest, FieldRules, PageDocument,
    PageInspector, PagePicture, PageScope, PageTrail, Part, PassageQueries, PassageQuery,
    PassageSearch, ReadFailure, RequestedParts, SelectionGap, TextWindow,
    stands_before_the_content,
};

use super::field_rules_parser::field_rules;
use super::network_selection::NetworkSelection;
use super::read_dto::ReadAnswer;

pub(super) struct Selection {
    pub(super) extraction: ExtractionRequest,
    pub(super) windows: TextWindows,
    pub(super) network: Option<NetworkSelection>,
    pub(super) picture: Option<PagePicture>,
    pub(super) should_inline_screenshot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TextWindows {
    pub(super) snapshot_chars: Option<NonZeroUsize>,
    pub(super) text: TextWindow,
    pub(super) markdown: TextWindow,
    pub(super) html: TextWindow,
}

pub(super) struct SelectionRules<'a> {
    pub(super) extractor: &'a dyn DocumentExtractor,
    pub(super) picker: &'a dyn DataPicker,
    pub(super) max_part_chars: usize,
}

impl SelectionRules<'_> {
    pub(super) fn parse(
        &self,
        scope: ScopeOptions,
        select: &SelectOptions,
        trail: Option<PageTrail>,
    ) -> Result<Selection> {
        let parts = requested_parts(select)?;
        let fields = select
            .fields
            .as_ref()
            .map(|specs| field_rules("select.fields", specs))
            .transpose()?;
        let scope = page_scope(scope, &parts, fields.as_ref())?;
        let extraction = ExtractionRequest {
            regions: regions(select),
            article_parts: article_parts(select),
            passages: select.matches.as_ref().map(passage_search).transpose()?,
            parts,
            scope,
            fields,
            trail,
        };
        self.extractor.check(&extraction)?;
        let network = select
            .network
            .as_ref()
            .map(|asked| NetworkSelection::parse(asked, self.picker))
            .transpose()?;
        let screenshot = select.screenshot.as_ref();
        let screenshot_options = screenshot.and_then(AskedWith::options);
        Ok(Selection {
            extraction,
            windows: self.windows(select)?,
            network,
            picture: screenshot.map(|_| match screenshot_options {
                Some(options) if options.full_page => PagePicture::Whole,
                _ => PagePicture::Visible,
            }),
            should_inline_screenshot: screenshot_options.is_some_and(|options| options.inline),
        })
    }

    fn windows(&self, select: &SelectOptions) -> Result<TextWindows> {
        let of_text = |asked: &Option<AskedWith<TextOptions>>| {
            asked
                .as_ref()
                .and_then(AskedWith::options)
                .map_or((0, None), |options| (options.offset, options.max_chars))
        };
        let html = select
            .html
            .as_ref()
            .and_then(AskedWith::options)
            .map_or((0, None), |options: &HtmlOptions| {
                (options.offset, options.max_chars)
            });
        Ok(TextWindows {
            snapshot_chars: None,
            text: self.window(Part::Text, of_text(&select.text))?,
            markdown: self.window(Part::Markdown, of_text(&select.markdown))?,
            html: self.window(Part::Html, html)?,
        })
    }

    fn window(
        &self,
        part: Part,
        (offset, max_chars): (usize, Option<usize>),
    ) -> Result<TextWindow> {
        TextWindow::new(
            &format!("select.{}.max_chars", part.as_str()),
            offset,
            max_chars
                .unwrap_or(self.max_part_chars)
                .min(self.max_part_chars),
        )
    }
}

impl Selection {
    pub(super) async fn extract(
        &self,
        extractor: &dyn DocumentExtractor,
        inspector: &dyn PageInspector,
        document: &PageDocument,
        is_truncated: bool,
    ) -> StdResult<ExtractedParts, ReadFailure> {
        let parts = extractor.extract(document, &self.extraction).await?;
        let mut parts = self.extraction.admit(parts)?;
        if parts.signals.is_none() {
            parts.signals = Some(inspector.inspect(document).await?);
        }
        if is_truncated {
            parts.note_the_page_was_cut();
        }
        Ok(parts)
    }

    pub(super) fn answer(
        &self,
        asked: &WebAddress,
        landed: &WebAddress,
        parts: ExtractedParts,
    ) -> ReadAnswer {
        let is_gated = stands_before_the_content(asked, landed, &parts);
        let mut answer = ReadAnswer::of(parts, &self.windows);
        if is_gated {
            answer.note("page", SelectionGap::Gated);
        }
        answer
    }

    pub(super) fn parts(&self) -> &RequestedParts {
        &self.extraction.parts
    }

    pub(super) fn body_option(&self) -> Option<&'static str> {
        [
            ("follow", self.extraction.trail.is_some()),
            ("scope", !self.extraction.scope.is_whole_page()),
        ]
        .into_iter()
        .find(|(_, is_given)| *is_given)
        .map(|(option, _)| option)
    }

    pub(super) fn canonical(&self) -> Value {
        let extraction = &self.extraction;
        let windows = [self.windows.text, self.windows.markdown, self.windows.html];
        json!({
            "parts": names(extraction.parts.iter()),
            "include": extraction.scope.include,
            "exclude": extraction.scope.exclude,
            "regions": extraction.regions.iter().map(|(part, scope)| (part.as_str(), &scope.include, &scope.exclude)).collect::<Vec<_>>(),
            "articles": names(extraction.article_parts.iter().copied()),
            "passages": extraction.passages.as_ref().map(PassageSearch::canonical),
            "fields": extraction.fields.as_ref().map(FieldRules::canonical),
            "trail": extraction.trail.as_ref().map(|trail| match trail {
                PageTrail::Links => "",
                PageTrail::Next(selector) => selector,
            }),
            "snapshot_chars": self.windows.snapshot_chars,
            "windows": windows.map(TextWindow::bounds),
            "network": self.network.as_ref().map(NetworkSelection::canonical),
            "whole_picture": self.picture == Some(PagePicture::Whole),
        })
    }
}

fn names(parts: impl Iterator<Item = Part>) -> Vec<&'static str> {
    parts.map(|part| part.as_str()).collect()
}

fn requested_parts(select: &SelectOptions) -> Result<RequestedParts> {
    if select.is_empty() {
        return Ok(RequestedParts::default_parts());
    }
    RequestedParts::new(select.parts().into_iter().map(Part::from))
}

fn page_scope(
    scope: ScopeOptions,
    parts: &RequestedParts,
    fields: Option<&FieldRules>,
) -> Result<PageScope> {
    let scope = PageScope {
        include: scope.include,
        exclude: scope.exclude,
    };
    if scope.is_whole_page()
        || parts.iter().any(|part| part.is_scoped())
        || fields.is_some_and(FieldRules::reads_elements)
    {
        return Ok(scope);
    }
    let scoped = names(Part::ALL.into_iter().filter(Part::is_scoped)).join(", ");
    Err(DomainError::validation(
        "scope",
        format!(
            "applies to {scoped} and the fields taken with a CSS selector, and select asks for none of them"
        ),
    ))
}

fn regions(select: &SelectOptions) -> Vec<(Part, PageScope)> {
    let mut regions = Vec::new();
    let mut add = |part, include: &Option<String>, exclude: &Option<String>| {
        if include.is_some() || exclude.is_some() {
            regions.push((
                part,
                PageScope {
                    include: include.clone(),
                    exclude: exclude.clone(),
                },
            ));
        }
    };
    for (part, asked) in [
        (Part::Text, &select.text),
        (Part::Markdown, &select.markdown),
    ] {
        if let Some(options) = asked.as_ref().and_then(AskedWith::options) {
            add(part, &options.include, &options.exclude);
        }
    }
    for (part, asked) in [(Part::Links, &select.links), (Part::Assets, &select.assets)] {
        if let Some(options) = asked.as_ref().and_then(AskedWith::options) {
            add(part, &options.include, &options.exclude);
        }
    }
    if let Some(options) = select.html.as_ref().and_then(AskedWith::options) {
        add(Part::Html, &options.include, &options.exclude);
    }
    if let Some(options) = &select.matches {
        add(Part::Matches, &options.include, &options.exclude);
    }
    regions
}

fn article_parts(select: &SelectOptions) -> Vec<Part> {
    let in_article = |asked: &Option<AskedWith<TextOptions>>| {
        asked
            .as_ref()
            .and_then(AskedWith::options)
            .is_some_and(|options| options.main_content)
    };
    [
        (Part::Text, in_article(&select.text)),
        (Part::Markdown, in_article(&select.markdown)),
        (
            Part::Matches,
            select
                .matches
                .as_ref()
                .is_some_and(|matches| matches.main_content),
        ),
    ]
    .into_iter()
    .filter(|(_, is_asked)| *is_asked)
    .map(|(part, _)| part)
    .collect()
}

fn passage_search(options: &MatchesOptions) -> Result<PassageSearch> {
    let queries = match &options.query {
        QuerySpec::One(text) => PassageQuery::new(text).map(PassageQueries::One),
        QuerySpec::Named(queries) => queries
            .iter()
            .map(|(name, text)| {
                PassageQuery::new(text)
                    .map(|query| (name.clone(), query))
                    .map_err(|error| error.at(format!("query.{name}")))
            })
            .collect::<Result<Vec<_>>>()
            .and_then(PassageQueries::named),
    };
    queries
        .and_then(|queries| PassageSearch::new(queries, options.limit, options.max_chars))
        .map_err(|error| error.within("select.matches"))
}

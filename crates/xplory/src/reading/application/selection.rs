use serde_json::{Value, json};

use crate::browsing::contract::NetworkFilter;
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    DataPicker, DocumentExtractor, ExtractionRequest, FieldRules, PagePicture, PageScope,
    PageTrail, Part, PassageQueries, PassageQuery, PassageSearch, RequestedParts,
};

use super::asked::AskedWith;
use super::field_spec::field_rules;
use super::select_options::{
    HtmlOptions, MatchesOptions, NetworkOptions, QuerySpec, ScopeOptions, SelectOptions,
    TextOptions,
};

pub(super) const MAX_ADDRESS_TEXTS: usize = 10;
const MAX_ADDRESS_TEXT_CHARS: usize = 200;
const NETWORK_FIELDS: &str = "select.network.body.fields";

pub(super) struct Selection {
    pub(super) extraction: ExtractionRequest,
    pub(super) windows: TextWindows,
    pub(super) network: Option<NetworkSelection>,
    pub(super) picture: Option<PagePicture>,
    pub(super) should_inline_screenshot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TextWindows {
    pub(super) text: TextWindow,
    pub(super) markdown: TextWindow,
    pub(super) html: TextWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TextWindow {
    pub(super) offset: usize,
    pub(super) max_chars: usize,
}

pub(super) struct NetworkSelection {
    pub(super) filter: NetworkFilter,
    pub(super) fields: Option<FieldRules>,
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
            article_parts: article_parts(select),
            passages: select.matches.as_ref().map(passage_search).transpose()?,
            parts,
            scope,
            fields,
            trail,
        };
        self.extractor.check(&extraction)?;
        let network = select.network.as_ref().map(network).transpose()?;
        if let Some(rules) = network.as_ref().and_then(|network| network.fields.as_ref()) {
            self.picker.check_rules(NETWORK_FIELDS, rules)?;
        }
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
        if max_chars == Some(0) {
            return Err(DomainError::validation(
                format!("select.{}.max_chars", part.as_str()),
                "must be at least 1",
            ));
        }
        Ok(TextWindow {
            offset,
            max_chars: max_chars
                .unwrap_or(self.max_part_chars)
                .min(self.max_part_chars),
        })
    }
}

impl Selection {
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
            "articles": names(extraction.article_parts.iter().copied()),
            "passages": extraction.passages.as_ref().map(PassageSearch::canonical),
            "fields": extraction.fields.as_ref().map(FieldRules::canonical),
            "trail": extraction.trail.as_ref().map(|trail| match trail {
                PageTrail::Links => "",
                PageTrail::Next(selector) => selector,
            }),
            "windows": windows.map(|window| (window.offset, window.max_chars)),
            "network": self.network.as_ref().map(|network| json!({
                "filter": network.filter,
                "fields": network.fields.as_ref().map(FieldRules::canonical),
            })),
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
    RequestedParts::new(select.asked_parts())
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
    let scoped = [
        Part::Text,
        Part::Markdown,
        Part::Html,
        Part::Links,
        Part::Assets,
        Part::Matches,
    ];
    if scope.is_whole_page()
        || parts.contains_any(&scoped)
        || fields.is_some_and(FieldRules::reads_elements)
    {
        return Ok(scope);
    }
    Err(DomainError::validation(
        "scope",
        "applies to text, markdown, html, links, assets, matches and the fields taken with a CSS selector, and select asks for none of them",
    ))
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

fn network(asked: &AskedWith<NetworkOptions>) -> Result<NetworkSelection> {
    let Some(options) = asked.options() else {
        return Ok(NetworkSelection {
            filter: NetworkFilter::everything(),
            fields: None,
        });
    };
    if options.url_contains.len() > MAX_ADDRESS_TEXTS {
        return Err(DomainError::validation(
            "select.network.url_contains",
            format!("takes at most {MAX_ADDRESS_TEXTS} texts"),
        ));
    }
    if let Some(index) = options
        .url_contains
        .iter()
        .position(|text| text.trim().is_empty() || text.chars().count() > MAX_ADDRESS_TEXT_CHARS)
    {
        return Err(DomainError::validation(
            format!("select.network.url_contains[{index}]"),
            format!("must hold 1 to {MAX_ADDRESS_TEXT_CHARS} characters of an address"),
        ));
    }
    if options.body.is_some() && options.url_contains.is_empty() {
        return Err(DomainError::validation(
            "select.network.body",
            "needs url_contains: say which addresses to keep the bodies of",
        ));
    }
    let fields = options
        .body
        .as_ref()
        .and_then(AskedWith::options)
        .map(|body| field_rules(NETWORK_FIELDS, &body.fields))
        .transpose()?;
    Ok(NetworkSelection {
        filter: NetworkFilter {
            url_contains: options.url_contains.clone(),
            should_keep_bodies: options.body.is_some(),
        },
        fields,
    })
}

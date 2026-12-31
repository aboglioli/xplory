use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::asked::{Asked, AskedWith, given, given_group};
use super::field_spec::FieldSpec;
use super::read_dto::PartDto;

/// The part of a page to work on. It applies to `text`, `markdown`, `html`, `links`, `assets`, `matches` and the `fields`
/// taken with a CSS selector; `metadata` and `data` always describe the whole page.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScopeOptions {
    /// Work only on what this CSS selector matches; `main, .comments` takes several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
    /// Leave out what this CSS selector matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude: Option<String>,
}

/// What to return, one key per part. `true` asks for a part as it is; an object asks for it with options.
/// `screenshot`, `network` and `accessibility` need a browser.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SelectOptions {
    /// Title, description, image, icon and the like.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub metadata: Option<Asked>,
    /// The content with its structure kept: headings, lists, links, tables.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub markdown: Option<AskedWith<TextOptions>>,
    /// The visible text, without markup.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub text: Option<AskedWith<TextOptions>>,
    /// The markup of the page.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub html: Option<AskedWith<HtmlOptions>>,
    /// The values to take, by the name you give each one; they come back in the same shape.
    /// `"h1"` is the text of the first match, `"a@href"` an attribute, `[".tag"]` every match as a list, and
    /// `{"selector", "fields"}` or `{"selector", "as"}` an object or another kind of value. A place that starts
    /// with `$` is a JSONPath into data instead of a CSS selector: `"$..price"`.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub fields: Option<BTreeMap<String, FieldSpec>>,
    /// The passages where the words of a query appear most.
    #[serde(
        deserialize_with = "given_group",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub matches: Option<MatchesOptions>,
    /// The links of the page.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub links: Option<AskedWith<ScopeOptions>>,
    /// The data the site embeds for machines: JSON-LD, OpenGraph, Twitter cards.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub data: Option<Asked>,
    /// The stylesheets and scripts the page references.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub assets: Option<AskedWith<ScopeOptions>>,
    /// The HTTP facts of the answer: headers, redirects, time.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub http: Option<Asked>,
    /// The answer of the site as it was sent, whatever it is: an image, a PDF, an archive. Not with anything that needs a
    /// browser.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub file: Option<Asked>,
    /// A PNG of the page.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub screenshot: Option<AskedWith<ScreenshotOptions>>,
    /// The requests the page made, and the data it loaded with them.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub network: Option<AskedWith<NetworkOptions>>,
    /// The accessibility tree of the page.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub accessibility: Option<Asked>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(min_properties = 1))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude: Option<String>,
    /// Keep the article and drop menus, sidebars and footers, as the reader view of a browser does, after `scope`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub main_content: bool,
    /// The most characters to return.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(minimum = 1))]
    pub max_chars: Option<usize>,
    /// Characters to skip. To read on, send the `next_offset` of the note that says this part was cut.
    #[serde(skip_serializing_if = "is_zero")]
    pub offset: usize,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(min_properties = 1))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HtmlOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude: Option<String>,
    /// The most characters to return.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(minimum = 1))]
    pub max_chars: Option<usize>,
    /// Characters to skip. To read on, send the `next_offset` of the note that says this part was cut.
    #[serde(skip_serializing_if = "is_zero")]
    pub offset: usize,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchesOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<String>,
    pub query: QuerySpec,
    /// Look only in the article, without menus, sidebars and footers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub main_content: bool,
    /// The most passages for each query. 5 without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 5))]
    pub limit: Option<usize>,
    /// The most characters of each passage. 600 without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 600))]
    pub max_chars: Option<usize>,
}

/// What to look for, in free text of at most 500 characters. One query answers a list of passages; up to ten queries, by the
/// name you give each one, answer a list under each name.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "is text, or an object with a text under each name"
)]
pub enum QuerySpec {
    One(String),
    Named(BTreeMap<String, String>),
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(min_properties = 1))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenshotOptions {
    /// The whole page, instead of what the viewport shows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub full_page: bool,
    /// Return the image inside the answer too, as `base64`. A session always does.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inline: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(min_properties = 1))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkOptions {
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub filters: Option<BTreeMap<String, AskedWith<NetworkRuleOptions>>>,
    /// Only the requests to an address that contains one of these texts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(min_items = 1, max_items = 10))]
    pub url_contains: Vec<String>,
    /// Return the body of each answer too: `true` for its text, or `fields` for values of its JSON. Needs `url_contains`.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub body: Option<AskedWith<NetworkBodyOptions>>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkRuleOptions {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(min_items = 1, max_items = 10))]
    pub url_contains: Vec<String>,
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub body: Option<AskedWith<NetworkBodyOptions>>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkBodyOptions {
    /// Values to take from the JSON of each body, as in `select.fields` but only with JSONPath: `"$.items[*].name"`.
    pub fields: BTreeMap<String, FieldSpec>,
}

fn is_zero(number: &usize) -> bool {
    *number == 0
}

impl SelectOptions {
    pub fn parts(&self) -> Vec<PartDto> {
        let Self {
            metadata,
            markdown,
            text,
            html,
            fields,
            matches,
            links,
            data,
            assets,
            http,
            file,
            screenshot,
            network,
            accessibility,
        } = self;
        [
            (PartDto::Metadata, metadata.is_some()),
            (PartDto::Text, text.is_some()),
            (PartDto::Markdown, markdown.is_some()),
            (PartDto::Html, html.is_some()),
            (PartDto::Links, links.is_some()),
            (PartDto::Data, data.is_some()),
            (PartDto::Assets, assets.is_some()),
            (PartDto::Http, http.is_some()),
            (PartDto::Matches, matches.is_some()),
            (PartDto::Fields, fields.is_some()),
            (PartDto::Screenshot, screenshot.is_some()),
            (PartDto::Network, network.is_some()),
            (PartDto::Accessibility, accessibility.is_some()),
            (PartDto::File, file.is_some()),
        ]
        .into_iter()
        .filter(|(_, is_asked)| *is_asked)
        .map(|(part, _)| part)
        .collect()
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl ScopeOptions {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

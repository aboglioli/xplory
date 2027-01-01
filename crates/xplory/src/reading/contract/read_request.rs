use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::browsing::contract::{
    BlockedResource, MAX_ACTIONS, PageAction, REDACTED, Viewport, check_selector,
};
use crate::kernel::{DomainError, Result};

use super::asked::{given, group};
use super::select_options::{ScopeOptions, SelectOptions};

/// One read: an address, what to take from it and, optionally, how to get it.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPageRequest {
    /// An absolute `http` or `https` address.
    #[cfg_attr(feature = "openapi", schema(example = "https://example.com/article"))]
    pub url: String,
    /// How the site is asked.
    #[serde(default, deserialize_with = "group")]
    pub request: RequestOptions,
    /// A live page to drive. Any option of it but `render: false` means the read needs a browser.
    #[serde(default, deserialize_with = "group")]
    pub page: PageOptions,
    /// The part of the page to work on; the whole page without it.
    #[serde(default, deserialize_with = "group")]
    pub scope: ScopeOptions,
    /// What to return, one key per part; `content` answers with the same keys. Without it, `metadata` and `markdown`.
    #[serde(default, deserialize_with = "group")]
    pub select: SelectOptions,
    #[serde(default, deserialize_with = "group")]
    pub limits: LimitOptions,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RequestOptions {
    /// Sent to the origin of the address (its scheme, host and port). Other origins, reached by a redirect, loaded by the
    /// page or found by a crawl, receive only `accept`, `accept-language` and `user-agent`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Cookies by name, sent only to the origin of the address.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub cookies: BTreeMap<String, String>,
    /// Read the page even when the site's robots.txt forbids it. Needs the `ignore_robots`
    /// capability, and matters only on a server that obeys robots.txt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignore_robots: bool,
    /// Leave through one of the proxies of this server, by name; `GET /v1/capabilities` lists them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PageOptions {
    /// `true` always opens the page in a real browser and `false` never does. Without it the cheapest way that can
    /// answer is tried first, and a browser only when the page needs one.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub render: Option<bool>,
    /// A selector that must appear before the page is read: CSS, `text=<visible text>` or
    /// `role=<role>[name="<name>"]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_for: Option<String>,
    /// Steps performed on the page, in order, before it is read. At most 50.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(max_items = 50))]
    pub actions: Vec<PageAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
    /// A stored browser profile whose cookies the page starts with. Needs the `profile`
    /// capability.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Kinds of resources the page does not load: `image`, `font`, `media`, `stylesheet`. Faster and lighter.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub block: Vec<BlockedResource>,
    /// Read the frames of the page too, each in the place of its `iframe`. Only frames of the same site can be
    /// read; read any other frame by its own address.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub include_frames: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitOptions {
    /// Keep up to this many characters of each `text`, `markdown` and `html` selected, to read on for free with
    /// `GET /v1/reads/{id}?part=...`. It is kept as long as the read, and may hold more than the answer shows.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(minimum = 1, nullable = false))]
    pub snapshot_chars: Option<usize>,
    /// Accept an answer to the same request this old. 0 always asks the site again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_age_seconds: Option<u64>,
    /// The most cost units this read may spend; ways that cost more are skipped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cost: Option<u64>,
    /// The most bytes of the page to read. Without it, or above it, the most this server reads, which
    /// `GET /v1/capabilities` publishes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// How long the read may take, with every way it tries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

impl ReadPageRequest {
    pub fn without_secrets(&self) -> Self {
        let Self {
            url,
            request,
            page,
            scope,
            select,
            limits,
        } = self;
        Self {
            url: url.clone(),
            request: request.without_secrets(),
            page: page.without_secrets(),
            scope: scope.clone(),
            select: select.clone(),
            limits: limits.clone(),
        }
    }
}

impl RequestOptions {
    fn without_secrets(&self) -> Self {
        let Self {
            headers,
            cookies,
            ignore_robots,
            proxy,
        } = self;
        let redacted = |values: &BTreeMap<String, String>| {
            values
                .keys()
                .map(|name| (name.clone(), REDACTED.to_owned()))
                .collect()
        };
        Self {
            headers: redacted(headers),
            cookies: redacted(cookies),
            ignore_robots: *ignore_robots,
            proxy: proxy.clone(),
        }
    }
}

impl PageOptions {
    fn without_secrets(&self) -> Self {
        let Self {
            render,
            wait_for,
            actions,
            viewport,
            profile,
            block,
            include_frames,
        } = self;
        Self {
            render: *render,
            wait_for: wait_for.clone(),
            actions: actions.iter().map(PageAction::without_secrets).collect(),
            viewport: *viewport,
            profile: profile.clone(),
            block: block.clone(),
            include_frames: *include_frames,
        }
    }

    pub(in crate::reading) fn check(&self) -> Result<()> {
        if let Some(selector) = &self.wait_for {
            check_selector("page.wait_for", selector)?;
        }
        if self.actions.len() > MAX_ACTIONS {
            return Err(DomainError::validation(
                "page.actions",
                format!("must be at most {MAX_ACTIONS} actions"),
            ));
        }
        self.actions
            .iter()
            .enumerate()
            .try_for_each(|(index, action)| {
                action
                    .check()
                    .map_err(|error| error.within(&format!("page.actions[{index}]")))
            })
    }

    pub(in crate::reading) fn live_option(&self) -> Option<&'static str> {
        [
            ("page.wait_for", self.wait_for.is_some()),
            ("page.actions", !self.actions.is_empty()),
            ("page.viewport", self.viewport.is_some()),
            ("page.profile", self.profile.is_some()),
            ("page.block", !self.block.is_empty()),
            ("page.include_frames", self.include_frames),
            ("page.render", self.render == Some(true)),
        ]
        .into_iter()
        .find(|(_, is_given)| *is_given)
        .map(|(option, _)| option)
    }
}

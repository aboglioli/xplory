use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{CrawlFrontier, CrawlScope, CrawlTarget, PathPattern};

use super::read_dto::{FailureDto, WantedPart};
use super::read_page::{FieldRuleSpec, FieldSpec, ReadPage, ReadPageRequest};
use super::read_pages::{BatchReadDto, ReadDefaults};

const NEXT_FIELD: &str = "xplory_next_page";
const PAGES_AT_ONCE: usize = 4;
const DEFAULT_SECONDS: u64 = 120;
const MAX_SECONDS: u64 = 600;

/// Reads a page, then the pages it links to, then theirs, within the limits given.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrawlRequest {
    /// The page to start from.
    #[cfg_attr(feature = "openapi", schema(example = "https://example.com/docs/"))]
    pub url: String,
    #[serde(default)]
    pub follow: FollowOptions,
    /// What to ask of every page, as in a batch. Without `want`: `metadata` and `markdown`. Ask
    /// only for `links` to map a site.
    #[serde(default)]
    pub read: ReadDefaults,
    #[serde(default)]
    pub limits: CrawlLimits,
}

/// Which links are followed.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FollowOptions {
    /// The most pages to read, the first included.
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 200))]
    pub max_pages: usize,
    /// How many links away from the first page to go. 0 reads only that page.
    #[cfg_attr(feature = "openapi", schema(maximum = 10))]
    pub max_depth: usize,
    /// Follow only links whose path matches one of these. `*` stands for anything: `/docs/*`.
    pub include: Vec<String>,
    /// Never follow links whose path matches one of these.
    pub exclude: Vec<String>,
    /// Read a list page by page: a CSS selector of the link to the next page, such as `a[rel=next]`. Only the
    /// first link it matches is followed, up to `max_pages`; `max_depth` does not apply.
    pub next: Option<String>,
    /// Also follow links to other sites. Subdomains of the first page's site are the same site.
    pub other_sites: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CrawlLimits {
    /// No page is started once the crawl has spent this much.
    pub max_cost: Option<u64>,
    /// No page is started after this long. 120 without it.
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 600))]
    pub max_seconds: Option<u64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CrawlDto {
    /// Cost units charged for the whole crawl.
    pub cost: u64,
    pub stopped: CrawlStop,
    /// Links found and in scope that were not read because the crawl stopped first.
    pub unread_links: usize,
    /// The pages, nearest to the first one first.
    pub pages: Vec<CrawledPageDto>,
}

/// Why the crawl ended.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CrawlStop {
    /// Every link in scope was read.
    Finished,
    MaxPages,
    MaxCost,
    MaxSeconds,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CrawledPageDto {
    /// Links between the first page and this one.
    pub depth: usize,
    /// The page whose link led here; absent for the first page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found_on: Option<String>,
    #[serde(flatten)]
    pub read: BatchReadDto,
}

pub struct CrawlSite {
    read_page: Arc<ReadPage>,
}

impl Default for FollowOptions {
    fn default() -> Self {
        Self {
            max_pages: 20,
            max_depth: 2,
            include: Vec::new(),
            exclude: Vec::new(),
            next: None,
            other_sites: false,
        }
    }
}

impl CrawlSite {
    pub fn new(read_page: Arc<ReadPage>) -> Self {
        Self { read_page }
    }

    pub async fn execute(&self, caller: Caller, request: CrawlRequest) -> Result<CrawlDto> {
        let start = WebAddress::new(&request.url)
            .map_err(|error| DomainError::validation("url", error.to_string()))?;
        let scope = CrawlScope::new(
            request.follow.max_pages,
            request.follow.max_depth,
            PathPattern::list("follow.include", &request.follow.include)?,
            PathPattern::list("follow.exclude", &request.follow.exclude)?,
            request.follow.other_sites,
        )?;
        let next = request.follow.next.as_deref();
        let scope = match next {
            Some(_) => scope.one_after_another(),
            None => scope,
        };
        let seconds = request.limits.max_seconds.unwrap_or(DEFAULT_SECONDS);
        if !(1..=MAX_SECONDS).contains(&seconds) {
            return Err(DomainError::validation(
                "limits.max_seconds",
                format!("must be between 1 and {MAX_SECONDS}"),
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let mut frontier = CrawlFrontier::new(start, scope);
        let mut crawl = CrawlDto {
            cost: 0,
            stopped: CrawlStop::Finished,
            unread_links: 0,
            pages: Vec::new(),
        };
        loop {
            if frontier.waiting() == 0 {
                break;
            }
            if frontier.has_reached_its_pages() {
                crawl.stopped = CrawlStop::MaxPages;
                break;
            }
            if request
                .limits
                .max_cost
                .is_some_and(|budget| crawl.cost >= budget)
            {
                crawl.stopped = CrawlStop::MaxCost;
                break;
            }
            if Instant::now() >= deadline {
                crawl.stopped = CrawlStop::MaxSeconds;
                break;
            }
            let targets = frontier.take(PAGES_AT_ONCE);
            let reads = targets
                .iter()
                .map(|target| self.visit(&caller, target, &request.read, next));
            for (target, outcome) in targets.iter().zip(join_all(reads).await) {
                let (read, landed_on, links) = match outcome {
                    Ok(visit) => visit,
                    Err(error) if target.depth == 0 => return Err(error),
                    Err(error) => {
                        let url = Some(target.address.to_string());
                        let unread = BatchReadDto::unread(None, url, FailureDto::of(&error));
                        (unread, target.address.clone(), Vec::new())
                    }
                };
                crawl.cost += read.cost;
                frontier.discover(target, &landed_on, &links);
                crawl.pages.push(CrawledPageDto {
                    depth: target.depth,
                    found_on: target.found_on.as_ref().map(ToString::to_string),
                    read,
                });
            }
        }
        crawl.unread_links = frontier.waiting();
        Ok(crawl)
    }

    async fn visit(
        &self,
        caller: &Caller,
        target: &CrawlTarget,
        options: &ReadDefaults,
        next: Option<&str>,
    ) -> Result<(BatchReadDto, WebAddress, Vec<WebAddress>)> {
        let mut want = options.want.clone().unwrap_or_default();
        let has_fields = options
            .select
            .as_ref()
            .is_some_and(|select| select.extract.is_some());
        if want.is_empty() && has_fields {
            want.push(WantedPart::Fields);
        } else if want.is_empty() {
            want.extend([WantedPart::Metadata, WantedPart::Markdown]);
        }
        let mut select = options.select.clone().unwrap_or_default();
        if let Some(selector) = next {
            let rule = FieldRuleSpec {
                selector: Some(selector.to_owned()),
                attribute: Some("href".to_owned()),
                ..FieldRuleSpec::default()
            };
            select
                .extract
                .get_or_insert_default()
                .insert(NEXT_FIELD.to_owned(), FieldSpec::Rule(rule));
        }
        if next.is_some() && !want.contains(&WantedPart::Fields) {
            want.push(WantedPart::Fields);
        }
        let should_return_links = next.is_some() || want.contains(&WantedPart::Links);
        if !should_return_links {
            want.push(WantedPart::Links);
        }
        let request = ReadPageRequest {
            url: target.address.to_string(),
            want,
            via: options.via.clone(),
            request: options.request.clone().unwrap_or_default(),
            page: options.page.clone(),
            select,
            limits: options.limits.clone().unwrap_or_default(),
        };
        let mut read = self
            .read_page
            .execute(request.into_command(caller.clone()))
            .await?;
        let landed_on = read
            .final_url
            .as_deref()
            .and_then(|url| WebAddress::new(url).ok())
            .unwrap_or_else(|| target.address.clone());
        let next_page = next.and_then(|_| {
            let content = read.content.as_mut()?;
            let found = content.fields.as_mut()?.as_object_mut()?.remove(NEXT_FIELD);
            if !has_fields {
                content.fields = None;
            }
            landed_on.join(found?.as_str()?).ok()
        });
        if next.is_some() {
            let links = next_page.into_iter().collect();
            return Ok((BatchReadDto::read(None, read), landed_on, links));
        }
        let links = read
            .content
            .as_mut()
            .and_then(|content| {
                if should_return_links {
                    content.links.clone()
                } else {
                    content.links.take()
                }
            })
            .unwrap_or_default()
            .iter()
            .filter_map(|link| WebAddress::new(&link.url).ok())
            .collect();
        Ok((BatchReadDto::read(None, read), landed_on, links))
    }
}

use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    ContentAllowance, CrawlFrontier, CrawlScope, CrawlTarget, PageTrail, PathPattern,
};

use super::asked::given;
use super::read_dto::FailureDto;
use super::read_page::ReadPage;
use super::read_pages::{BatchLimits, BatchReadDto, ReadBatchDto};
use super::read_request::{ReadPageCommand, ReadPageRequest};

const PAGES_AT_ONCE: usize = 4;
const DEFAULT_PAGES: usize = 20;
const DEFAULT_SECONDS: u64 = 120;
const DEFAULT_DEPTH: usize = 2;

/// Which links are followed.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(min_properties = 1))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FollowOptions {
    /// The most pages to read, the first included. 20 when left out.
    #[cfg_attr(
        feature = "openapi",
        schema(minimum = 1, maximum = 200, nullable = false)
    )]
    #[serde(deserialize_with = "given")]
    pub max_pages: Option<usize>,
    /// How many links away from the first page to go, 2 when left out. 0 reads only that page. Not with `next`.
    #[cfg_attr(feature = "openapi", schema(maximum = 10, nullable = false))]
    #[serde(deserialize_with = "given")]
    pub max_depth: Option<usize>,
    /// Follow only links whose path matches one of these. `*` stands for anything: `/docs/*`.
    pub include_paths: Vec<String>,
    /// Never follow links whose path matches one of these.
    pub exclude_paths: Vec<String>,
    /// Read a list page by page: a CSS selector of the link to the next page, such as `a[rel=next]`. Only the
    /// first link it matches is followed, up to `max_pages`.
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    #[serde(deserialize_with = "given")]
    pub next: Option<String>,
    /// Also follow links to other sites. Subdomains of the first page's site are the same site.
    pub other_sites: bool,
}

/// How far the links were followed.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FollowedDto {
    pub stopped: FollowStop,
    /// Links found and in scope that were not read because the batch stopped first.
    pub unread_links: usize,
}

/// Why no more links were followed.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowStop {
    /// Every link in scope was read.
    Finished,
    MaxPages,
    MaxCost,
    MaxSeconds,
    /// The answer is as large as this server returns.
    MaxBytes,
}

pub(super) struct CrawlStart {
    pub(super) key: Option<String>,
    pub(super) request: ReadPageRequest,
}

pub(super) struct CrawlSite {
    read_page: Arc<ReadPage>,
    max_bytes: u64,
}

impl CrawlSite {
    pub(super) fn new(read_page: Arc<ReadPage>, max_bytes: u64) -> Self {
        Self {
            read_page,
            max_bytes,
        }
    }

    pub(super) async fn execute(
        &self,
        caller: Caller,
        first: CrawlStart,
        follow: &FollowOptions,
        limits: &BatchLimits,
    ) -> Result<ReadBatchDto> {
        let CrawlStart { key, request } = first;
        let start = WebAddress::new(&request.url)
            .map_err(|error| DomainError::validation("reads[0].url", error.to_string()))?;
        if follow.next.is_some() && follow.max_depth.is_some() {
            return Err(DomainError::contradiction(
                "follow.max_depth",
                "follow.next",
                "does not apply with next, which goes page by page; use max_pages",
            ));
        }
        let scope = CrawlScope::new(
            follow.max_pages.unwrap_or(DEFAULT_PAGES),
            follow.max_depth.unwrap_or(DEFAULT_DEPTH),
            PathPattern::list("follow.include_paths", &follow.include_paths)?,
            PathPattern::list("follow.exclude_paths", &follow.exclude_paths)?,
            follow.other_sites,
        )?;
        let next = follow.next.as_deref();
        let scope = match next {
            Some(_) => scope.one_after_another(),
            None => scope,
        };
        let seconds = limits.max_seconds.unwrap_or(DEFAULT_SECONDS);
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let home = start.clone();
        let mut frontier = CrawlFrontier::new(start, scope);
        let mut key = key;
        let mut cost = 0;
        let mut allowance = ContentAllowance::new(self.max_bytes);
        let mut stopped = FollowStop::Finished;
        let mut reads = Vec::new();
        loop {
            if frontier.waiting() == 0 {
                break;
            }
            if frontier.has_reached_its_pages() {
                stopped = FollowStop::MaxPages;
                break;
            }
            if limits.max_cost.is_some_and(|budget| cost >= budget) {
                stopped = FollowStop::MaxCost;
                break;
            }
            if Instant::now() >= deadline {
                stopped = FollowStop::MaxSeconds;
                break;
            }
            if allowance.is_exhausted() {
                stopped = FollowStop::MaxBytes;
                break;
            }
            let targets = frontier.take(PAGES_AT_ONCE);
            let visits = targets
                .iter()
                .map(|target| self.visit(&caller, &home, target, &request, next));
            for (target, outcome) in targets.iter().zip(join_all(visits).await) {
                let (mut read, landed_on, links) = match outcome {
                    Ok(visit) => visit,
                    Err(error) if target.depth == 0 && error.is_about("follow.next") => {
                        return Err(error);
                    }
                    Err(error) if target.depth == 0 => return Err(error.within("reads[0]")),
                    Err(error) => {
                        let url = Some(target.address.to_string());
                        let unread = BatchReadDto::unread(None, url, FailureDto::of(&error));
                        (unread, target.address.clone(), Vec::new())
                    }
                };
                cost += read.cost;
                read.fit(&mut allowance);
                frontier.discover(target, &landed_on, &links);
                reads.push(BatchReadDto {
                    key: key.take(),
                    depth: Some(target.depth),
                    found_on: target.found_on.as_ref().map(ToString::to_string),
                    ..read
                });
            }
        }
        Ok(ReadBatchDto {
            cost,
            reads,
            follow: Some(FollowedDto {
                stopped,
                unread_links: frontier.waiting(),
            }),
        })
    }

    async fn visit(
        &self,
        caller: &Caller,
        home: &WebAddress,
        target: &CrawlTarget,
        request: &ReadPageRequest,
        next: Option<&str>,
    ) -> Result<(BatchReadDto, WebAddress, Vec<WebAddress>)> {
        let command = ReadPageCommand {
            home: Some(home.clone()),
            trail: Some(next.map_or(PageTrail::Links, |selector| {
                PageTrail::Next(selector.to_owned())
            })),
            ..ReadPageRequest {
                url: target.address.to_string(),
                ..request.clone()
            }
            .into_command(caller.clone())
        };
        let read = self.read_page.execute(command).await?;
        let landed_on = read
            .final_url
            .as_deref()
            .and_then(|url| WebAddress::new(url).ok())
            .unwrap_or_else(|| target.address.clone());
        let links = read
            .trail
            .iter()
            .filter_map(|url| WebAddress::new(url).ok())
            .collect();
        Ok((BatchReadDto::read(None, read), landed_on, links))
    }
}

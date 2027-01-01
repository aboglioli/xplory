use std::time::Duration;

use xplory_address::WebAddress;

use crate::access::contract::{Caller, Capability, Cost, ProfileName};
use crate::browsing::contract::NetworkFilter;
use crate::kernel::{DomainError, OriginScope, Result};
use crate::reading::contract::{LimitOptions, PageOptions, RequestOptions};

use super::document_extractor::ExtractionRequest;
use super::document_fetcher::{RequestCookie, RequestHeader, RobotsRule};
use super::open_page_reader::PagePicture;
use super::page_allowance::PageAllowance;
use super::page_source::{LivePage, PageRequest};
use super::read_heuristic::ReadHeuristic;
use super::read_plan::{ReadNeeds, ReadPlan, ReadSources, RenderPolicy};
use super::requested_parts::Part;
use super::site_rules::SiteRules;

pub struct AskedRead<'a> {
    pub caller: &'a Caller,
    pub address: WebAddress,
    pub home: Option<WebAddress>,
    pub request: RequestOptions,
    pub page: PageOptions,
    pub limits: LimitOptions,
    pub extraction: &'a ExtractionRequest,
    pub network: Option<NetworkFilter>,
    pub picture: Option<PagePicture>,
}

pub struct ReadConditions<'a> {
    pub heuristic: &'a dyn ReadHeuristic,
    pub sites: &'a SiteRules,
    pub proxies: &'a [String],
    pub has_browser: bool,
    pub has_site_resolver: bool,
    pub allowance: PageAllowance,
    pub default_max_age: Duration,
}

#[derive(Debug)]
pub struct PreparedRead {
    page: PageRequest,
    plan: ReadPlan,
    max_age: Duration,
    max_cost: Option<Cost>,
}

impl PreparedRead {
    pub fn new(asked: AskedRead<'_>, conditions: &ReadConditions<'_>) -> Result<Self> {
        let AskedRead {
            caller,
            address,
            home,
            request,
            page,
            limits,
            extraction,
            network,
            picture,
        } = asked;
        caller.require(Capability::Read)?;
        page.check()?;
        let allowance = conditions.allowance.asked(limits.max_bytes)?;
        let timeout = timeout(&limits)?;
        let proxy = conditions
            .sites
            .proxy_for(&address, request.proxy, conditions.proxies)?;
        let plan = ReadPlan::for_request(
            &address,
            &ReadNeeds::new(
                extraction.parts.clone(),
                page.live_option(),
                extraction.body_option(),
            ),
            RenderPolicy::asked(page.render),
            conditions.heuristic,
            ReadSources {
                has_browser: conditions.has_browser,
                can_render: caller.can(Capability::Render),
                has_site_resolver: conditions.has_site_resolver,
            },
        )?;
        if plan.only_drives_a_page() {
            caller.require(Capability::Render)?;
        }
        if request.ignore_robots {
            caller.require(Capability::IgnoreRobots)?;
        }
        let live = live_page(caller, page, extraction, network, picture)?;
        let scope = OriginScope::new(home.unwrap_or_else(|| address.clone()));
        let address = if plan.only_drives_a_page() {
            address
        } else {
            address.without_fragment()
        };
        let headers = request
            .headers
            .iter()
            .map(|(name, value)| RequestHeader::new(name, value))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|header| scope.admits_header(header.name(), &address))
            .collect();
        let cookies = request
            .cookies
            .iter()
            .map(|(name, value)| RequestCookie::new(name, value))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|_| scope.is_home(&address))
            .collect();
        Ok(Self {
            page: PageRequest {
                address,
                scope,
                headers,
                cookies,
                timeout,
                allowance,
                robots: if request.ignore_robots {
                    RobotsRule::Ignore
                } else {
                    RobotsRule::Obey
                },
                proxy,
                document: extraction.document_need(),
                should_keep_what_was_sent: extraction.parts.contains(Part::File),
                live,
            },
            plan,
            max_age: limits
                .max_age_seconds
                .map_or(conditions.default_max_age, Duration::from_secs),
            max_cost: limits.max_cost.map(Cost::new),
        })
    }

    pub fn page(&self) -> &PageRequest {
        &self.page
    }

    pub fn plan(&self) -> &ReadPlan {
        &self.plan
    }

    pub fn max_age(&self) -> Duration {
        self.max_age
    }

    pub fn max_cost(&self) -> Option<Cost> {
        self.max_cost
    }

    pub fn is_cacheable(&self) -> bool {
        !self.page.carries_credentials()
            && self.page.live.actions.is_empty()
            && !self.max_age.is_zero()
    }
}

fn timeout(limits: &LimitOptions) -> Result<Option<Duration>> {
    if limits.timeout_ms == Some(0) {
        return Err(DomainError::validation(
            "limits.timeout_ms",
            "must be at least 1",
        ));
    }
    Ok(limits.timeout_ms.map(Duration::from_millis))
}

fn live_page(
    caller: &Caller,
    page: PageOptions,
    extraction: &ExtractionRequest,
    network: Option<NetworkFilter>,
    picture: Option<PagePicture>,
) -> Result<LivePage> {
    let profile = page
        .profile
        .as_deref()
        .map(ProfileName::new)
        .transpose()
        .map_err(|error| error.at("page.profile"))?;
    if let Some(profile) = &profile {
        caller.require_profile(profile)?;
    }
    Ok(LivePage {
        wait_for: page.wait_for,
        actions: page.actions,
        viewport: page.viewport.unwrap_or_default(),
        profile,
        blocked: page.block,
        network,
        picture,
        should_include_frames: page.include_frames,
        should_capture_accessibility: extraction.parts.contains(Part::Accessibility),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{Value, from_value, json};
    use uuid::Uuid;

    use crate::access::contract::KeyId;
    use crate::kernel::ErrorCode;
    use crate::reading::contract::ReadPageRequest;
    use crate::reading::domain::{
        DocumentNeed, Opinion, PageScope, PageTrail, ReadStep, RequestedParts, SiteRule,
    };

    use super::*;

    struct Prefers(RenderPolicy);

    impl ReadHeuristic for Prefers {
        fn preferred_render(&self, _address: &WebAddress) -> Option<Opinion<RenderPolicy>> {
            Some(Opinion::new("test", self.0))
        }
    }

    struct Fixture {
        capabilities: Vec<Capability>,
        home: Option<&'static str>,
        extraction: ExtractionRequest,
        heuristic: Prefers,
        sites: SiteRules,
    }

    fn fixture(capabilities: &[Capability]) -> Fixture {
        Fixture {
            capabilities: capabilities.to_vec(),
            home: None,
            extraction: ExtractionRequest {
                parts: RequestedParts::new([Part::Text]).unwrap(),
                scope: PageScope::default(),
                regions: Vec::new(),
                article_parts: Vec::new(),
                passages: None,
                fields: None,
                trail: None,
            },
            heuristic: Prefers(RenderPolicy::Automatic),
            sites: SiteRules::default(),
        }
    }

    impl Fixture {
        fn prepare(&self, mut asked: Value) -> Result<PreparedRead> {
            asked["url"] = json!("https://shop.example/p/1#price");
            let request: ReadPageRequest = from_value(asked).unwrap();
            let caller = Caller::new(
                KeyId::new(Uuid::nil()),
                "agents".to_owned(),
                self.capabilities.iter().copied().collect(),
                BTreeSet::from([ProfileName::new("shop").unwrap()]),
            );
            PreparedRead::new(
                AskedRead {
                    caller: &caller,
                    address: WebAddress::new(&request.url).unwrap(),
                    home: self.home.map(|home| WebAddress::new(home).unwrap()),
                    request: request.request,
                    page: request.page,
                    limits: request.limits,
                    extraction: &self.extraction,
                    network: None,
                    picture: None,
                },
                &ReadConditions {
                    heuristic: &self.heuristic,
                    sites: &self.sites,
                    proxies: &["eu".to_owned(), "us".to_owned()],
                    has_browser: true,
                    has_site_resolver: false,
                    allowance: PageAllowance::up_to(1 << 20).unwrap(),
                    default_max_age: Duration::from_secs(60),
                },
            )
        }

        fn refusal(&self, asked: Value) -> DomainError {
            self.prepare(asked).unwrap_err()
        }
    }

    #[test]
    fn every_option_that_needs_a_capability_is_refused_without_it() {
        for (held, asked) in [
            (&[][..], json!({})),
            (&[Capability::Read], json!({ "page": { "render": true } })),
            (
                &[Capability::Read],
                json!({ "request": { "ignore_robots": true } }),
            ),
            (
                &[Capability::Read, Capability::Render],
                json!({ "page": { "profile": "shop" } }),
            ),
            (
                &[Capability::Read, Capability::Render, Capability::Profile],
                json!({ "page": { "profile": "other" } }),
            ),
        ] {
            let refused = fixture(held).refusal(asked.clone());
            assert_eq!(refused.code(), ErrorCode::Forbidden, "{asked}");
        }
    }

    #[test]
    fn a_refused_option_is_named() {
        let fixture = fixture(&[Capability::Read, Capability::Render, Capability::Profile]);
        for (asked, option) in [
            (
                json!({ "limits": { "timeout_ms": 0 } }),
                "limits.timeout_ms",
            ),
            (json!({ "limits": { "max_bytes": 0 } }), "limits.max_bytes"),
            (json!({ "request": { "proxy": "far" } }), "request.proxy"),
            (json!({ "page": { "profile": "../shop" } }), "page.profile"),
            (json!({ "page": { "wait_for": " " } }), "page.wait_for"),
        ] {
            let refused = fixture.refusal(asked);
            assert!(refused.is_about(option), "{option}: {refused}");
        }
    }

    #[test]
    fn what_a_caller_sends_stays_at_the_home_of_the_read() {
        let asked = || {
            json!({ "request": {
                "headers": { "authorization": "Bearer x", "accept-language": "es" },
                "cookies": { "session": "a1" }
            } })
        };
        let mut fixture = fixture(&[Capability::Read]);
        let own = fixture.prepare(asked()).unwrap();
        assert_eq!((own.page().headers.len(), own.page().cookies.len()), (2, 1));
        assert!(!own.is_cacheable());

        fixture.home = Some("https://other.example/");
        let away = fixture.prepare(asked()).unwrap();
        let names: Vec<&str> = away
            .page()
            .headers
            .iter()
            .map(RequestHeader::name)
            .collect();
        assert_eq!(names, ["accept-language"]);
        assert!(away.page().cookies.is_empty());
    }

    #[test]
    fn the_heuristic_chooses_the_way_and_only_a_browser_keeps_the_fragment() {
        let mut fixture = fixture(&[Capability::Read, Capability::Render]);
        let fetched = fixture.prepare(json!({})).unwrap();
        assert_eq!(fetched.plan().steps().first(), Some(&ReadStep::Fetch));
        assert_eq!(fetched.page().address.as_str(), "https://shop.example/p/1");

        fixture.heuristic = Prefers(RenderPolicy::Required);
        let rendered = fixture.prepare(json!({})).unwrap();
        assert_eq!(rendered.plan().steps(), [ReadStep::Browser]);
        assert_eq!(rendered.plan().chosen_by(), Some("test"));
        assert_eq!(
            rendered.page().address.as_str(),
            "https://shop.example/p/1#price"
        );
    }

    #[test]
    fn a_proxy_comes_from_the_request_before_the_rule_of_the_site() {
        let mut rule = SiteRule::new("shop.example").unwrap();
        rule.proxy = Some("eu".to_owned());
        let mut fixture = fixture(&[Capability::Read]);
        fixture.sites = SiteRules::new(vec![rule]);
        let proxy = |asked| fixture.prepare(asked).unwrap().page().proxy.clone();
        assert_eq!(proxy(json!({})).as_deref(), Some("eu"));
        assert_eq!(
            proxy(json!({ "request": { "proxy": "us" } })).as_deref(),
            Some("us")
        );
    }

    #[test]
    fn a_read_keeps_its_answer_unless_it_acts_carries_credentials_or_asks_for_a_fresh_one() {
        let fixture = fixture(&[Capability::Read, Capability::Render, Capability::Profile]);
        assert!(fixture.prepare(json!({})).unwrap().is_cacheable());
        for asked in [
            json!({ "limits": { "max_age_seconds": 0 } }),
            json!({ "page": { "profile": "shop" } }),
            json!({ "page": { "actions": [{ "do": "click", "selector": "#go" }] } }),
        ] {
            let read = fixture.prepare(asked.clone()).unwrap();
            assert!(!read.is_cacheable(), "{asked}");
        }
    }

    #[test]
    fn a_document_is_required_only_when_something_is_read_from_it() {
        let mut fixture = fixture(&[Capability::Read, Capability::Render]);
        let need = |fixture: &Fixture| fixture.prepare(json!({})).unwrap().page().document;
        assert_eq!(need(&fixture), DocumentNeed::Required);
        fixture.extraction.parts = RequestedParts::new([Part::Http]).unwrap();
        assert_eq!(need(&fixture), DocumentNeed::Nothing);
        fixture.extraction.trail = Some(PageTrail::Links);
        assert_eq!(need(&fixture), DocumentNeed::IfReadable);
    }
}

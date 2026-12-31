use std::collections::HashSet;
use std::result::Result as StdResult;

use dom_smoothie::Readability;
use ego_tree::NodeId;
use scraper::{ElementRef, Html, Selector};
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{FailureCode, PageScope, ReadFailure, SelectionGap, SelectionNote};

pub(super) struct Selected {
    pub(super) html: Html,
    pub(super) markup: String,
    pub(super) included: Option<Vec<NodeId>>,
    pub(super) notes: Vec<SelectionNote>,
}

impl Selected {
    fn empty(notes: Vec<SelectionNote>) -> Self {
        Self {
            html: Html::parse_document(""),
            markup: String::new(),
            included: Some(Vec::new()),
            notes,
        }
    }

    pub(super) fn copied(&self) -> Self {
        Self {
            html: self.html.clone(),
            markup: String::new(),
            included: self.included.clone(),
            notes: Vec::new(),
        }
    }

    pub(super) fn roots(&self) -> Vec<ElementRef<'_>> {
        match &self.included {
            None => vec![self.html.root_element()],
            Some(ids) => ids
                .iter()
                .filter_map(|id| self.html.tree.get(*id).and_then(ElementRef::wrap))
                .collect(),
        }
    }

    pub(super) fn narrowed(self, scope: &PageScope) -> StdResult<Self, ReadFailure> {
        if scope.is_whole_page() {
            return Ok(self);
        }
        let roots = self.roots();
        let excluded = match &scope.exclude {
            Some(exclude) => matches_in(&roots, &selector(exclude)?)
                .map(|e| e.id())
                .collect(),
            None => Vec::new(),
        };
        let included = match &scope.include {
            Some(include) => {
                let matched = outermost(&roots, &selector(include)?);
                if matched.is_empty() {
                    return Ok(Self::empty(vec![SelectionNote::new(
                        "scope.include",
                        SelectionGap::NoMatch,
                    )]));
                }
                Some(matched)
            }
            None => self.included,
        };
        Ok(select_region(self.html, included, excluded))
    }
}

fn select_region(
    mut html: Html,
    mut included: Option<Vec<NodeId>>,
    excluded: Vec<NodeId>,
) -> Selected {
    let beside = included
        .as_ref()
        .map(|included| outside_of(&html, included))
        .unwrap_or_default();
    for id in excluded.into_iter().chain(beside) {
        if let Some(mut node) = html.tree.get_mut(id) {
            node.detach();
        }
    }
    let has_root = html
        .tree
        .root()
        .children()
        .any(|node| node.value().is_element());
    if !has_root {
        return Selected::empty(Vec::new());
    }
    let markup = match &mut included {
        None => html.html(),
        Some(included) => {
            let root = html.tree.root().id();
            included.retain(|id| {
                html.tree
                    .get(*id)
                    .and_then(|node| node.ancestors().last())
                    .is_some_and(|top| top.id() == root)
            });
            included
                .iter()
                .filter_map(|id| html.tree.get(*id))
                .filter_map(ElementRef::wrap)
                .map(|element| element.html())
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    Selected {
        html,
        markup,
        included,
        notes: Vec::new(),
    }
}

fn outermost(roots: &[ElementRef<'_>], selector: &Selector) -> Vec<NodeId> {
    let matched: Vec<_> = matches_in(roots, selector).collect();
    let ids: HashSet<NodeId> = matched.iter().map(|element| element.id()).collect();
    matched
        .iter()
        .filter(|element| !element.ancestors().any(|above| ids.contains(&above.id())))
        .map(|element| element.id())
        .collect()
}

fn outside_of(html: &Html, included: &[NodeId]) -> Vec<NodeId> {
    let kept: HashSet<NodeId> = included.iter().copied().collect();
    let above: HashSet<NodeId> = included
        .iter()
        .filter_map(|id| html.tree.get(*id))
        .flat_map(|node| node.ancestors().map(|above| above.id()))
        .collect();
    above
        .iter()
        .filter_map(|id| html.tree.get(*id))
        .flat_map(|node| node.children())
        .map(|node| node.id())
        .filter(|id| !kept.contains(id) && !above.contains(id))
        .collect()
}

pub(super) fn matches_in<'a, 's>(
    roots: &'s [ElementRef<'a>],
    selector: &'s Selector,
) -> impl Iterator<Item = ElementRef<'a>> + 's
where
    'a: 's,
{
    roots.iter().copied().flat_map(move |root| {
        Some(root)
            .filter(|node| selector.matches(node))
            .into_iter()
            .chain(root.select(selector))
    })
}

pub(super) fn selector(text: &str) -> StdResult<Selector, ReadFailure> {
    Selector::parse(text).map_err(|_| {
        ReadFailure::new(
            FailureCode::InvalidSelection,
            format!("{text} is not a valid selector"),
        )
    })
}

pub(super) fn fixed_selector(text: &'static str) -> Selector {
    Selector::parse(text).unwrap_or_else(|_| unreachable!("the selector {text} is a constant"))
}

pub(super) fn check_selector(option: &str, selector: &str) -> Result<()> {
    Selector::parse(selector).map(|_| ()).map_err(|_| {
        DomainError::validation(option, format!("is not a valid CSS selector: {selector}"))
    })
}

pub(super) fn base_address(html: &Html, document_address: &WebAddress) -> WebAddress {
    html.select(&fixed_selector("base[href]"))
        .filter_map(|element| element.attr("href"))
        .find_map(|href| document_address.join(href).ok())
        .unwrap_or_else(|| document_address.clone())
}

pub(super) fn main_content(content: &str, address: &WebAddress) -> Option<String> {
    let mut readability = Readability::new(content, Some(address.as_str()), None).ok()?;
    let article = readability.parse().ok()?;
    let main = article.content.to_string();
    (!main.trim().is_empty()).then_some(main)
}

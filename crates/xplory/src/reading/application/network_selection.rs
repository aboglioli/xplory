use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::browsing::contract::NetworkFilter;
use crate::kernel::{DomainError, Result};
use crate::reading::contract::{
    AskedWith, ExchangeDto, NetworkBodyOptions, NetworkDto, NetworkOptions,
};
use crate::reading::domain::{
    ContentAllowance, DataPicker, FieldRules, MAX_LABEL_CHARS, NetworkExchange, Picked,
    SelectionGap, is_label,
};

use super::encoded_size::encoded_size;
use super::field_rules_parser::field_rules;
use super::read_dto::ReadAnswer;

pub(super) const MAX_NETWORK_BYTES: usize = 16 * 1024 * 1024;
const MOST_FILTERS: usize = NetworkFilter::MOST_TOGETHER;
const FILTERS: &str = "select.network.filters";

pub(super) struct NetworkSelection {
    pub(super) filter: NetworkFilter,
    pub(super) outputs: NetworkOutputs,
}

pub(super) enum NetworkOutputs {
    Single(Option<FieldRules>),
    Named(BTreeMap<String, NetworkProjection>),
}

pub(super) struct NetworkProjection {
    pub(super) filter: NetworkFilter,
    pub(super) fields: Option<FieldRules>,
}

impl NetworkSelection {
    pub(super) fn parse(
        asked: &AskedWith<NetworkOptions>,
        picker: &dyn DataPicker,
    ) -> Result<Self> {
        let Some(options) = asked.options() else {
            return Ok(Self {
                filter: NetworkFilter::everything(),
                outputs: NetworkOutputs::Single(None),
            });
        };
        let Some(filters) = &options.filters else {
            let direct = projection(
                "select.network",
                &options.url_contains,
                options.body.as_ref(),
                picker,
            )?;
            return Ok(Self {
                filter: direct.filter,
                outputs: NetworkOutputs::Single(direct.fields),
            });
        };
        if options.body.is_some() || !options.url_contains.is_empty() {
            let other = if options.body.is_some() {
                "select.network.body"
            } else {
                "select.network.url_contains"
            };
            return Err(DomainError::contradiction(
                FILTERS,
                other,
                "put the options inside each named filter",
            ));
        }
        if !(1..=MOST_FILTERS).contains(&filters.len()) {
            return Err(DomainError::validation(
                FILTERS,
                format!("must name between 1 and {MOST_FILTERS} filters"),
            ));
        }
        let mut named = BTreeMap::new();
        let mut has_overview = false;
        for (label, asked) in filters {
            if !is_label(label) {
                return Err(DomainError::validation(
                    FILTERS,
                    format!("each name must have 1 to {MAX_LABEL_CHARS} nonblank characters"),
                ));
            }
            let path = format!("{FILTERS}.{label}");
            let output = match asked.options() {
                Some(rule) => projection(&path, &rule.url_contains, rule.body.as_ref(), picker)?,
                None if has_overview => {
                    return Err(DomainError::validation(
                        path,
                        "only one filter may list every response",
                    ));
                }
                None => {
                    has_overview = true;
                    NetworkProjection {
                        filter: NetworkFilter::everything(),
                        fields: None,
                    }
                }
            };
            named.insert(label.clone(), output);
        }
        Ok(Self {
            filter: NetworkFilter::any_of(named.values().map(|output| &output.filter)),
            outputs: NetworkOutputs::Named(named),
        })
    }

    pub(super) async fn show(
        &self,
        exchanges: &[NetworkExchange],
        picker: &dyn DataPicker,
        answer: &mut ReadAnswer,
    ) -> NetworkDto {
        let mut output = NetworkAnswer {
            exchanges,
            picker,
            answer,
            remaining: ContentAllowance::new(MAX_NETWORK_BYTES as u64),
        };
        match &self.outputs {
            NetworkOutputs::Single(fields) => NetworkDto::Single(
                output
                    .project("select.network", &self.filter, fields.as_ref())
                    .await,
            ),
            NetworkOutputs::Named(filters) => {
                let mut named = BTreeMap::new();
                for (label, projection) in filters {
                    let path = format!("{FILTERS}.{label}");
                    named.insert(
                        label.clone(),
                        output
                            .project(&path, &projection.filter, projection.fields.as_ref())
                            .await,
                    );
                }
                NetworkDto::Named(named)
            }
        }
    }

    pub(super) fn canonical(&self) -> Value {
        let describe = |filter: &NetworkFilter, fields: &Option<FieldRules>| json!({"filter": filter, "fields": fields.as_ref().map(FieldRules::canonical)});
        match &self.outputs {
            NetworkOutputs::Single(fields) => describe(&self.filter, fields),
            NetworkOutputs::Named(outputs) => {
                json!({"filters": outputs.iter().map(|(key, output)| (key, describe(&output.filter, &output.fields))).collect::<BTreeMap<_,_>>()})
            }
        }
    }
}

struct NetworkAnswer<'a> {
    exchanges: &'a [NetworkExchange],
    picker: &'a dyn DataPicker,
    answer: &'a mut ReadAnswer,
    remaining: ContentAllowance,
}

impl NetworkAnswer<'_> {
    async fn project(
        &mut self,
        path: &str,
        filter: &NetworkFilter,
        fields: Option<&FieldRules>,
    ) -> Vec<ExchangeDto> {
        let mut shown = Vec::new();
        let body_path = format!("{path}.body");
        let fields_path = format!("{body_path}.fields");
        for exchange in self
            .exchanges
            .iter()
            .filter(|exchange| filter.admits(&exchange.address))
        {
            if self.remaining.is_exhausted() {
                self.answer.note(path, SelectionGap::Cut);
                break;
            }
            let mut dto = ExchangeDto::from(exchange);
            if filter.keeps_body(&exchange.address) {
                if exchange.body.is_none() {
                    self.answer.note(&body_path, SelectionGap::Unavailable);
                } else if let Some(rules) = fields {
                    if exchange.is_truncated {
                        self.answer.note(&body_path, SelectionGap::Cut);
                    } else if let Some(body) = &exchange.body {
                        let picked = self
                            .picker
                            .pick(vec![body.clone()], rules, &fields_path)
                            .await;
                        match picked.into_iter().next() {
                            Some(Picked::Values(values, notes)) => {
                                dto.body = Some(values);
                                for note in notes {
                                    self.answer.note(&note.option, note.gap);
                                }
                            }
                            _ => self.answer.note(&body_path, SelectionGap::NotJson),
                        }
                    }
                } else {
                    dto.body = exchange.body.clone().map(Value::String);
                    dto.truncated = exchange.is_truncated;
                }
            }
            if !self.remaining.accepts(encoded_size(&dto)) {
                self.answer.note(path, SelectionGap::Cut);
                break;
            }
            shown.push(dto);
        }
        shown
    }
}

fn projection(
    path: &str,
    addresses: &[String],
    body: Option<&AskedWith<NetworkBodyOptions>>,
    picker: &dyn DataPicker,
) -> Result<NetworkProjection> {
    let filter = NetworkFilter::matching(addresses)
        .and_then(|filter| match body {
            Some(_) => filter.with_bodies(),
            None => Ok(filter),
        })
        .map_err(|error| error.within(path))?;
    let field_path = format!("{path}.body.fields");
    let fields = body
        .and_then(AskedWith::options)
        .map(|body| field_rules(&field_path, &body.fields))
        .transpose()?;
    if let Some(rules) = &fields {
        picker.check_rules(&field_path, rules)?;
    }
    Ok(NetworkProjection { filter, fields })
}

//! Project a gateway receipt into display facts. In particular, never keep
//! the vault account key (which may contain a private label) in app state.
use super::{Provider, State};
use crate::{ServingRoute, SessionApiCost, serving};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    #[serde(default, deserialize_with = "served_model")]
    served_model: Option<String>,
    #[serde(default)]
    auth_method: Value,
    #[serde(default, deserialize_with = "serving::optional_cost")]
    session_api_cost: Option<SessionApiCost>,
}

impl Metadata {
    pub(super) fn route(
        self,
        provider: Option<Provider>,
        selected: Option<&str>,
        method: Option<&str>,
        reasoning_effort: Option<String>,
    ) -> ServingRoute {
        ServingRoute {
            provider: provider.map(Provider::name),
            model: self.served_model.or_else(|| selected.and_then(serving::model)),
            auth_method: self.auth_method.as_str().or(method).and_then(serving::method),
            reasoning_effort,
            session_api_cost: self.session_api_cost,
        }
    }
}

fn served_model<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Value::deserialize(d)?.as_str().and_then(serving::model))
}

#[derive(Default)]
enum Account {
    #[default]
    Absent,
    Unknown,
    Known(Provider, &'static str),
}

fn served_account<'de, D: Deserializer<'de>>(d: D) -> Result<Account, D::Error> {
    Ok(match Value::deserialize(d)?.as_str() {
        Some("anthropic-api") => Account::Known(Provider::Anthropic, "api_key"),
        Some("openai-api") => Account::Known(Provider::Openai, "api_key"),
        Some(key) if key == "claude" || key.starts_with("claude:") => Account::Known(Provider::Anthropic, "oauth"),
        Some(key) if key == "openai" || key.starts_with("openai:") => Account::Known(Provider::Openai, "oauth"),
        _ => Account::Unknown,
    })
}

#[derive(Default, Deserialize)]
pub(super) struct Receipt {
    #[serde(default, deserialize_with = "served_model")]
    served_model: Option<String>,
    #[serde(default, deserialize_with = "served_account")]
    served_account: Account,
    #[serde(default, deserialize_with = "serving::optional_cost")]
    session_api_cost: Option<SessionApiCost>,
}

impl State {
    pub(super) fn set_route(&mut self, route: ServingRoute) {
        if self.route != route {
            self.route = route;
            self.route_changed = true;
        }
    }

    pub(super) fn observe(&mut self, receipt: Receipt) {
        if matches!(receipt.served_account, Account::Absent)
            && receipt.served_model.is_none()
            && receipt.session_api_cost.is_none()
        {
            return;
        }
        let mut route = self.route.clone();
        match receipt.served_account {
            Account::Known(provider, method) => {
                if route.provider != Some(provider.name()) {
                    route.model = None;
                }
                route.provider = Some(provider.name());
                route.auth_method = Some(method);
            }
            Account::Unknown => route.auth_method = None,
            // A model-only serving update is not proof the previous key
            // served this inference. Price-only frames keep the identity.
            Account::Absent if receipt.served_model.is_some() => route.auth_method = None,
            Account::Absent => {}
        }
        if let Some(model) = receipt.served_model {
            route.model = Some(model);
        }
        if let Some(cost) = receipt.session_api_cost {
            route.session_api_cost = Some(cost);
        }
        self.set_route(route);
    }
}

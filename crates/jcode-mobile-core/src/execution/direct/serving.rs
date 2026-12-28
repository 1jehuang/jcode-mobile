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
    // Outer None means absent. Even an unrecognized or null receipt must
    // supersede the selected login, but never retain the untrusted value.
    #[serde(default, deserialize_with = "served_model")]
    served_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "served_method")]
    auth_method: Option<Option<&'static str>>,
    #[serde(default, deserialize_with = "selected_mask")]
    selected_account_masked_email: Option<String>,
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
        passive: Option<&ServingRoute>,
    ) -> ServingRoute {
        let provider = provider.map(Provider::name);
        let model = selected.and_then(serving::model);
        // Only GetRuntimeInfo resolves the selected login. A passive poll
        // need not repeat it, but must still attest the exact same route.
        // A cumulative cost alone may predate a switch and proves neither.
        let (selected_auth_method, selected_account_masked_email) = match passive {
            _ if self.auth_method.is_some() || self.served_model.is_some() => (None, None),
            _ if provider.is_none() || model.is_none() => (None, None),
            Some(old) if method.is_none() && old.provider == provider && old.model == model => {
                (old.selected_auth_method, old.selected_account_masked_email.clone())
            }
            Some(_) => (None, None),
            None if method == Some("oauth") => (Some("oauth"), self.selected_account_masked_email),
            None => (method.and_then(serving::method), None),
        };
        ServingRoute {
            provider,
            model: self.served_model.flatten().or(model),
            auth_method: self.auth_method.flatten(),
            selected_auth_method,
            selected_account_masked_email,
            reasoning_effort,
            session_api_cost: self.session_api_cost,
        }
    }
}

fn selected_mask<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = Value::deserialize(d)?;
    Ok(value.as_str().and_then(crate::account_usage::masked_email).map(str::to_owned))
}

fn served_model<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Value::deserialize(d)?.as_str().and_then(serving::model)))
}

fn served_method<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<&'static str>>, D::Error> {
    Ok(Some(Value::deserialize(d)?.as_str().and_then(serving::method)))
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
    served_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "served_account")]
    served_account: Account,
    #[serde(default, deserialize_with = "serving::optional_cost")]
    session_api_cost: Option<SessionApiCost>,
}

impl State {
    pub(super) fn forget_selection(&mut self) {
        if self.route.selected_auth_method.take().is_some() {
            self.route.selected_account_masked_email = None;
            self.route_changed = true;
        }
    }

    pub(super) fn set_route(&mut self, route: ServingRoute) {
        if self.route != route {
            self.route = route;
            self.route_changed = true;
        }
    }

    pub(super) fn observe(&mut self, receipt: Receipt) {
        let identity = !matches!(receipt.served_account, Account::Absent) || receipt.served_model.is_some();
        if !identity && receipt.session_api_cost.is_none() {
            return;
        }
        let mut route = self.route.clone();
        if identity {
            route.selected_auth_method = None;
            route.selected_account_masked_email = None;
        }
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
        if let Some(model) = receipt.served_model.flatten() {
            route.model = Some(model);
        }
        if let Some(cost) = receipt.session_api_cost {
            route.session_api_cost = Some(cost);
        }
        self.set_route(route);
    }
}

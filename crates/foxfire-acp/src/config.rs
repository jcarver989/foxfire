use crate::aether::{ConfigOptionMeta, SelectOptionMeta};
use agent_client_protocol::v2::schema::{self as acp, SessionConfigOptionCategory};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Client-owned configuration state projected from an ACP session schema.
///
/// ACP values are copied at the protocol boundary so optimistic edits and
/// reconciliation never mutate a protocol object borrowed by the UI.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct LocalConfigOption {
    pub id: String,
    pub name: String,
    pub category: Option<SessionConfigOptionCategory>,
    pub kind: LocalConfigKind,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub enum LocalConfigKind {
    Select(LocalConfigSelect),
    Boolean { current_value: bool },
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalConfigSelect {
    pub current_value: String,
    pub values: Vec<LocalConfigValue>,
    pub multi_select: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalConfigValue {
    pub value: String,
    pub name: String,
    pub group: Option<String>,
    pub description: Option<String>,
    pub is_disabled: bool,
    pub meta: SelectOptionMeta,
}

impl LocalConfigOption {
    pub fn from_acp(option: acp::SessionConfigOption) -> Self {
        let kind = match option.kind {
            acp::SessionConfigKind::Select(select) => LocalConfigKind::Select(LocalConfigSelect {
                current_value: select.current_value.0.to_string(),
                values: match select.options {
                    acp::SessionConfigSelectOptions::Ungrouped(options) => {
                        options.into_iter().map(|value| LocalConfigValue::from_acp(value, None)).collect()
                    }
                    acp::SessionConfigSelectOptions::Grouped(groups) => groups
                        .into_iter()
                        .flat_map(|group| {
                            group
                                .options
                                .into_iter()
                                .map(move |value| LocalConfigValue::from_acp(value, Some(group.name.clone())))
                        })
                        .collect(),
                    _ => Vec::new(),
                },
                multi_select: ConfigOptionMeta::from_meta(option.meta.as_ref()).multi_select,
            }),
            acp::SessionConfigKind::Boolean(boolean) => {
                LocalConfigKind::Boolean { current_value: boolean.current_value }
            }
            _ => LocalConfigKind::Boolean { current_value: false },
        };
        Self { id: option.config_id.0.to_string(), name: option.name, category: option.category, kind }
    }

    pub fn select(&self) -> Option<&LocalConfigSelect> {
        match &self.kind {
            LocalConfigKind::Select(select) => Some(select),
            LocalConfigKind::Boolean { .. } => None,
        }
    }

    pub fn display_value(&self) -> Option<&str> {
        let select = self.select()?;
        Some(select.choice(&select.current_value).map_or(&select.current_value, |value| &value.name))
    }

    /// The selected value of a select option, `None` for other kinds.
    pub fn current_value(&self) -> Option<&str> {
        self.select().map(|select| select.current_value.as_str())
    }
}

impl LocalConfigValue {
    fn from_acp(value: acp::SessionConfigSelectOption, group: Option<String>) -> Self {
        Self {
            value: value.value.0.to_string(),
            name: value.name,
            group,
            is_disabled: value.description.as_deref().is_some_and(|text| text.starts_with("Unavailable:")),
            description: value.description,
            meta: SelectOptionMeta::from_meta(value.meta.as_ref()),
        }
    }
}

impl LocalConfigSelect {
    fn choice(&self, id: &str) -> Option<&LocalConfigValue> {
        self.values.iter().find(|value| value.value == id)
    }

    /// Accept only the agent's advertised, enabled choices, including comma-separated multi-selects.
    pub fn accepts(&self, value: &str) -> bool {
        let allowed = |id: &str| self.values.iter().any(|choice| !choice.is_disabled && choice.value == id);
        allowed(value) || (self.multi_select && value.split(',').all(|id| allowed(id.trim())))
    }

    pub fn current_values(&self) -> impl Iterator<Item = &str> {
        self.current_value.split(',').map(str::trim).filter(|value| !value.is_empty())
    }

    pub fn selected(&self) -> impl Iterator<Item = &LocalConfigValue> {
        self.current_values().filter_map(|id| self.choice(id))
    }

    pub fn selected_names(&self) -> Option<String> {
        let names: Vec<_> = self.selected().map(|value| value.name.as_str()).collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

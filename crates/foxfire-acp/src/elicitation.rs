//! Questions and form fields shared by embedded hosts and portable clients.
use crate::artifact_review::{ArtifactReviewElicitationMeta, ArtifactReviewSubmission};
#[cfg(feature = "protocol")]
use agent_client_protocol::v2::schema::{
    ElicitationContentValue, ElicitationPropertySchema, ElicitationSchema, EnumOption, MultiSelectItems,
    MultiSelectPropertySchema, RequestPermissionRequest, StringPropertySchema,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Choose a permission option or answer an elicitation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Choose(String),
    Accept,
    Form(Vec<FieldInput>),
    Review(ArtifactReviewSubmission),
    Decline,
    Cancel,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct FormField {
    pub name: String,
    pub label: String,
    pub description: Option<String>,
    pub required: bool,
    pub kind: FormFieldKind,
    pub default_input: FieldInput,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub enum FormFieldKind {
    Text,
    Integer,
    Number,
    Boolean,
    Single(Vec<SelectOption>),
    Multi(Vec<SelectOption>),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct SelectOption {
    pub value: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub enum FieldInput {
    Text(String),
    Boolean(bool),
    Single(usize),
    Multi(Vec<bool>),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub enum Elicitation {
    Form {
        source: String,
        message: String,
        fields: Vec<FormField>,
    },
    Url {
        source: String,
        message: String,
        url: String,
    },
    ArtifactReview(ArtifactReviewElicitationMeta),
    /// The agent asks before it acts, offering the choices it understands.
    Permission {
        title: String,
        description: Option<String>,
        options: Vec<PermissionChoice>,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PermissionChoice {
    pub id: String,
    pub name: String,
    pub kind: PermissionKind,
}

impl Elicitation {
    pub fn question(&self) -> String {
        match self {
            Self::Form { message, .. } | Self::Url { message, .. } => message.clone(),
            Self::ArtifactReview(review) => format!("Review {}", review.title),
            Self::Permission { title, .. } => title.clone(),
        }
    }

    #[cfg(feature = "protocol")]
    pub fn permission(request: &RequestPermissionRequest) -> Self {
        let options = request
            .options
            .iter()
            .map(|option| PermissionChoice {
                id: option.option_id.to_string(),
                name: option.name.clone(),
                kind: option.kind.clone(),
            })
            .collect();
        Self::Permission { title: request.title.clone(), description: request.description.clone(), options }
    }
}

impl PermissionChoice {
    pub fn allows(&self) -> bool {
        matches!(self.kind, PermissionKind::AllowOnce | PermissionKind::AllowAlways)
    }
}

#[cfg(feature = "protocol")]
pub use agent_client_protocol::v2::schema::PermissionOptionKind as PermissionKind;

/// Approval scope shown by the client; custom choices retain their native name.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[cfg(not(feature = "protocol"))]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FieldError {
    #[error("{label} is required")]
    Required { label: String },
    #[error("{label} must be an integer")]
    NotAnInteger { label: String },
    #[error("{label} must be a number")]
    NotANumber { label: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct FormError {
    pub index: usize,
    pub error: FieldError,
}

#[cfg(feature = "protocol")]
pub fn form_fields(schema: &ElicitationSchema) -> Option<Vec<FormField>> {
    let required = schema.required.as_deref().unwrap_or(&[]);
    schema
        .properties
        .iter()
        .map(|(name, property)| FormField::from_property(name, property, required.contains(name)))
        .collect()
}

impl FormField {
    #[cfg(feature = "protocol")]
    pub fn value(&self, input: &FieldInput) -> Result<Option<ElicitationContentValue>, FieldError> {
        let label = || self.label.clone();
        let value = match (&self.kind, input) {
            (FormFieldKind::Text | FormFieldKind::Integer | FormFieldKind::Number, FieldInput::Text(text))
                if text.is_empty() =>
            {
                None
            }
            (FormFieldKind::Text, FieldInput::Text(text)) => Some(ElicitationContentValue::String(text.clone())),
            (FormFieldKind::Integer, FieldInput::Text(text)) => Some(
                text.parse::<i64>()
                    .map(ElicitationContentValue::Integer)
                    .map_err(|_| FieldError::NotAnInteger { label: label() })?,
            ),
            (FormFieldKind::Number, FieldInput::Text(text)) => Some(
                text.parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .map(ElicitationContentValue::Number)
                    .ok_or_else(|| FieldError::NotANumber { label: label() })?,
            ),
            (FormFieldKind::Boolean, FieldInput::Boolean(value)) => Some(ElicitationContentValue::Boolean(*value)),
            (FormFieldKind::Single(options), FieldInput::Single(selected)) => {
                options.get(*selected).map(|option| ElicitationContentValue::String(option.value.clone()))
            }
            (FormFieldKind::Multi(options), FieldInput::Multi(selected)) => Some(ElicitationContentValue::StringArray(
                checked(options, selected).map(|o| o.value.clone()).collect(),
            )),
            _ => None,
        };
        match value {
            None if self.required => Err(FieldError::Required { label: label() }),
            value => Ok(value),
        }
    }

    pub fn display_value(&self, input: &FieldInput) -> String {
        match (&self.kind, input) {
            (FormFieldKind::Text | FormFieldKind::Integer | FormFieldKind::Number, FieldInput::Text(text)) => {
                text.clone()
            }
            (FormFieldKind::Boolean, FieldInput::Boolean(value)) => if *value { "Yes" } else { "No" }.to_string(),
            (FormFieldKind::Single(options), FieldInput::Single(selected)) => {
                options.get(*selected).map_or_default(|option| option.title.clone())
            }
            (FormFieldKind::Multi(options), FieldInput::Multi(selected)) => {
                checked(options, selected).map(|option| option.title.as_str()).collect::<Vec<_>>().join(", ")
            }
            _ => String::new(),
        }
    }
}

impl FormFieldKind {
    pub fn options(&self) -> &[SelectOption] {
        match self {
            Self::Single(options) | Self::Multi(options) => options,
            _ => &[],
        }
    }
}

impl FieldInput {
    pub fn pick(&mut self, option: usize) {
        match self {
            Self::Boolean(checked) => checked.toggle(),
            Self::Single(chosen) => *chosen = option,
            Self::Multi(checked) => {
                if let Some(checked) = checked.get_mut(option) {
                    checked.toggle();
                }
            }
            Self::Text(_) => {}
        }
    }

    pub fn is_selected(&self, option: usize) -> bool {
        match self {
            Self::Boolean(checked) => *checked,
            Self::Single(chosen) => *chosen == option,
            Self::Multi(checked) => checked.get(option).copied().unwrap_or_default(),
            Self::Text(_) => false,
        }
    }
}

fn checked<'a>(options: &'a [SelectOption], selected: &'a [bool]) -> impl Iterator<Item = &'a SelectOption> {
    options.iter().zip(selected).filter(|(_, selected)| **selected).map(|(option, _)| option)
}

#[cfg(feature = "protocol")]
mod schema {
    use super::{
        ElicitationPropertySchema, EnumOption, FieldInput, FormField, FormFieldKind, MultiSelectItems,
        MultiSelectPropertySchema, SelectOption, StringPropertySchema,
    };
    impl FormField {
        pub(super) fn from_property(name: &str, property: &ElicitationPropertySchema, required: bool) -> Option<Self> {
            let (title, description, (kind, default_input)) = match property {
                ElicitationPropertySchema::Boolean(value) => (
                    &value.title,
                    &value.description,
                    (FormFieldKind::Boolean, FieldInput::Boolean(value.default.unwrap_or(false))),
                ),
                ElicitationPropertySchema::Integer(value) => (
                    &value.title,
                    &value.description,
                    (FormFieldKind::Integer, FieldInput::Text(stringified_default(value.default))),
                ),
                ElicitationPropertySchema::Number(value) => (
                    &value.title,
                    &value.description,
                    (FormFieldKind::Number, FieldInput::Text(stringified_default(value.default))),
                ),
                ElicitationPropertySchema::String(value) => (&value.title, &value.description, string_kind(value)),
                ElicitationPropertySchema::Array(value) => (&value.title, &value.description, multi_kind(value)?),
                _ => return None,
            };
            Some(Self {
                name: name.to_string(),
                label: title.as_deref().unwrap_or(name).to_string(),
                description: description.clone(),
                required,
                kind,
                default_input,
            })
        }
    }

    fn string_kind(schema: &StringPropertySchema) -> (FormFieldKind, FieldInput) {
        if let Some(options) = &schema.one_of {
            single(options_from_enum_options(options), schema.default.as_deref())
        } else if let Some(options) = &schema.enum_values {
            single(options_from_strings(options), schema.default.as_deref())
        } else {
            (FormFieldKind::Text, FieldInput::Text(schema.default.clone().unwrap_or_default()))
        }
    }

    fn multi_kind(schema: &MultiSelectPropertySchema) -> Option<(FormFieldKind, FieldInput)> {
        let options = match &schema.items {
            MultiSelectItems::String(items) => options_from_strings(&items.values),
            MultiSelectItems::Titled(items) => options_from_enum_options(&items.options),
            _ => return None,
        };
        Some(multi(options, schema.default.as_deref()))
    }

    fn single(options: Vec<SelectOption>, default: Option<&str>) -> (FormFieldKind, FieldInput) {
        let selected = default.and_then(|value| options.iter().position(|o| o.value == value)).unwrap_or(0);
        (FormFieldKind::Single(options), FieldInput::Single(selected))
    }

    fn multi(options: Vec<SelectOption>, defaults: Option<&[String]>) -> (FormFieldKind, FieldInput) {
        let defaults = defaults.unwrap_or(&[]);
        let selected = options.iter().map(|o| defaults.contains(&o.value)).collect();
        (FormFieldKind::Multi(options), FieldInput::Multi(selected))
    }

    fn options_from_strings(values: &[String]) -> Vec<SelectOption> {
        values.iter().map(|s| SelectOption { value: s.clone(), title: s.clone() }).collect()
    }

    fn options_from_enum_options(items: &[EnumOption]) -> Vec<SelectOption> {
        items.iter().map(|item| SelectOption { value: item.value.clone(), title: item.title.clone() }).collect()
    }

    fn stringified_default<T: std::fmt::Display>(default: Option<T>) -> String {
        default.map_or_default(|value| value.to_string())
    }
}

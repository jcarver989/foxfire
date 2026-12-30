use super::ElicitationAnswer;
use agent_client_protocol::schema::IndexMap;
use agent_client_protocol::v2::schema::ElicitationContentValue;
pub use foxfire_acp::elicitation::{
    FieldError, FieldInput, FormError, FormField, FormFieldKind, SelectOption, form_fields,
};

pub fn accept_content<'a>(
    answers: impl IntoIterator<Item = (&'a FormField, FieldInput)>,
) -> Result<ElicitationAnswer, FormError> {
    let mut inputs = Vec::new();
    for (index, (field, input)) in answers.into_iter().enumerate() {
        field.value(&input).map_err(|error| FormError { index, error })?;
        inputs.push(input);
    }
    Ok(ElicitationAnswer::Form(inputs))
}

/// Resolves positional inputs against the original request at the ACP boundary.
pub fn form_content(fields: &[FormField], inputs: &[FieldInput]) -> Option<IndexMap<String, ElicitationContentValue>> {
    if fields.len() != inputs.len() {
        return None;
    }
    let mut content = IndexMap::new();
    for (field, input) in fields.iter().zip(inputs) {
        if let Some(value) = field.value(input).ok()? {
            content.insert(field.name.clone(), value);
        }
    }
    Some(content)
}

use super::ElicitationAnswer;
use agent_client_protocol::schema::IndexMap;
pub use foxfire_acp::elicitation::{
    FieldError, FieldInput, FormError, FormField, FormFieldKind, SelectOption, form_fields,
};

pub fn accept_content<'a>(
    answers: impl IntoIterator<Item = (&'a FormField, FieldInput)>,
) -> Result<ElicitationAnswer, FormError> {
    let mut content = IndexMap::new();
    for (index, (field, input)) in answers.into_iter().enumerate() {
        if let Some(value) = field.value(&input).map_err(|error| FormError { index, error })? {
            content.insert(field.name.clone(), value);
        }
    }
    Ok(ElicitationAnswer::Accept(Some(content)))
}

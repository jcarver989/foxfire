use agent_client_protocol::v2::schema::SessionConfigOptionCategory;
use foxfire_acp::ReasoningEffort;
use foxfire_acp::aether::SelectOptionMeta;
pub use foxfire_acp::config::{LocalConfigKind, LocalConfigOption, LocalConfigSelect, LocalConfigValue};

/// A pure view over client-owned configuration state.
pub struct LocalConfigView<'a> {
    options: &'a [LocalConfigOption],
}

impl<'a> LocalConfigView<'a> {
    pub fn new(options: &'a [LocalConfigOption]) -> Self {
        Self { options }
    }

    /// The first select option the agent put in `category`, whatever its id.
    pub fn option(&self, category: &SessionConfigOptionCategory) -> Option<&'a LocalConfigOption> {
        self.options.iter().find(|option| option.category.as_ref() == Some(category) && option.select().is_some())
    }

    pub fn select(&self, category: &SessionConfigOptionCategory) -> Option<&'a LocalConfigSelect> {
        self.option(category).and_then(LocalConfigOption::select)
    }

    pub fn current_display_name(&self, category: &SessionConfigOptionCategory) -> Option<String> {
        self.select(category)?.selected_names()
    }

    pub fn next_mode(&self) -> Option<(&'a str, &'a str)> {
        let option = self.option(&SessionConfigOptionCategory::Mode)?;
        let select = option.select()?;
        let current = select.values.iter().position(|value| value.value == select.current_value).unwrap_or(0);
        let next = select.values.get((current + 1) % select.values.len().max(1))?;
        Some((option.id.as_str(), next.value.as_str()))
    }

    /// The id of the thought level option, which reasoning effort changes are sent to.
    pub fn thought_level_id(&self) -> Option<&'a str> {
        self.option(&SessionConfigOptionCategory::ThoughtLevel).map(|option| option.id.as_str())
    }

    pub fn next_reasoning_effort(&self) -> Option<(&'a str, &'a str)> {
        let levels = self.reasoning_levels();
        if levels.is_empty() {
            return None;
        }
        let next = ReasoningEffort::cycle_within(self.reasoning_effort(), &levels);
        Some((self.thought_level_id()?, ReasoningEffort::config_str(next)))
    }

    /// The thought levels the agent offers that read as reasoning efforts.
    pub fn reasoning_levels(&self) -> Vec<ReasoningEffort> {
        self.flattened_options(&SessionConfigOptionCategory::ThoughtLevel)
            .iter()
            .filter_map(|option| option.value.parse().ok())
            .filter(|effort| *effort != ReasoningEffort::Default)
            .collect()
    }

    pub fn reasoning_effort(&self) -> Option<ReasoningEffort> {
        ReasoningEffort::parse(&self.select(&SessionConfigOptionCategory::ThoughtLevel)?.current_value).unwrap_or(None)
    }

    pub(crate) fn selected_model_metadata(&self) -> Vec<SelectOptionMeta> {
        self.select(&SessionConfigOptionCategory::Model)
            .map_or_default(|select| select.selected().map(|value| value.meta.clone()).collect())
    }

    fn flattened_options(&self, category: &SessionConfigOptionCategory) -> &'a [LocalConfigValue] {
        self.select(category).map_or(&[], |select| &select.values)
    }
}

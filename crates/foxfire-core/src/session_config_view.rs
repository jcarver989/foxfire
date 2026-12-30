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
        self.select_option(category).map(|(option, _)| option)
    }

    pub fn select(&self, category: &SessionConfigOptionCategory) -> Option<&'a LocalConfigSelect> {
        self.select_option(category).map(|(_, select)| select)
    }

    fn select_option(
        &self,
        category: &SessionConfigOptionCategory,
    ) -> Option<(&'a LocalConfigOption, &'a LocalConfigSelect)> {
        self.options
            .iter()
            .filter(|option| option.category.as_ref() == Some(category))
            .find_map(|option| Some((option, option.select()?)))
    }

    pub fn current_display_name(&self, category: &SessionConfigOptionCategory) -> Option<String> {
        self.select(category)?.selected_names()
    }

    pub fn next_mode(&self) -> Option<(&'a str, &'a str)> {
        let (option, select) = self.select_option(&SessionConfigOptionCategory::Mode)?;
        let current = select.values.iter().position(|value| value.value == select.current_value).unwrap_or(0);
        let next = select.values.get(current + 1).or_else(|| select.values.first())?;
        Some((option.id.as_str(), next.value.as_str()))
    }

    /// The id of the thought level option, which reasoning effort changes are sent to.
    pub fn thought_level_id(&self) -> Option<&'a str> {
        self.option(&SessionConfigOptionCategory::ThoughtLevel).map(|option| option.id.as_str())
    }

    pub fn next_reasoning_effort(&self) -> Option<(&'a str, &'a str)> {
        let (option, select) = self.select_option(&SessionConfigOptionCategory::ThoughtLevel)?;
        let levels = reasoning_levels(select);
        if levels.is_empty() {
            return None;
        }
        let next = ReasoningEffort::cycle_within(reasoning_effort(select), &levels);
        Some((&option.id, ReasoningEffort::config_str(next)))
    }

    /// The thought levels the agent offers that read as reasoning efforts.
    pub fn reasoning_levels(&self) -> Vec<ReasoningEffort> {
        self.select(&SessionConfigOptionCategory::ThoughtLevel).map_or_default(reasoning_levels)
    }

    pub fn reasoning_effort(&self) -> Option<ReasoningEffort> {
        self.select(&SessionConfigOptionCategory::ThoughtLevel).and_then(reasoning_effort)
    }

    pub(crate) fn selected_model_metadata(&self) -> Vec<SelectOptionMeta> {
        self.select(&SessionConfigOptionCategory::Model)
            .map_or_default(|select| select.selected().map(|value| value.meta.clone()).collect())
    }
}

fn reasoning_effort(select: &LocalConfigSelect) -> Option<ReasoningEffort> {
    ReasoningEffort::parse(&select.current_value).ok().flatten()
}

fn reasoning_levels(select: &LocalConfigSelect) -> Vec<ReasoningEffort> {
    select
        .values
        .iter()
        .filter_map(|option| option.value.parse().ok())
        .filter(|effort| *effort != ReasoningEffort::Default)
        .collect()
}

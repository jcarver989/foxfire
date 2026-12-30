use foxfire_remote::expand_variables;
use std::env;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VarError {
    #[error("Environment variable '{0}' not found")]
    NotFound(String),
}

/// Values for `$VAR` / `${VAR}` references in agent settings: the agent's workspace, then the process environment.
pub(crate) struct Vars {
    workspace: String,
}

impl Vars {
    pub(crate) fn new(workspace: impl Into<String>) -> Self {
        Self { workspace: workspace.into() }
    }

    /// Expands every reference in `template`; `$$` escapes to a literal `$`.
    pub(crate) fn expand(&self, template: &str) -> Result<String, VarError> {
        expand_variables(template, |name| self.get(name)).map_err(VarError::NotFound)
    }

    fn get(&self, name: &str) -> Option<String> {
        if name == "WORKSPACE" { Some(self.workspace.clone()) } else { env::var(name).ok() }
    }
}

#[cfg(test)]
mod tests {
    use super::{VarError, Vars};

    #[test]
    fn expands_workspace_once_and_reports_the_first_missing_name() -> Result<(), VarError> {
        let vars = Vars::new("$HOME");
        assert_eq!(vars.expand("$WORKSPACE/${WORKSPACE}/$$WORKSPACE/$1/$")?, "$HOME/$HOME/$WORKSPACE/$1/$");
        assert!(
            matches!(vars.expand("${missing-name} $OTHER"), Err(VarError::NotFound(name)) if name == "missing-name")
        );
        Ok(())
    }
}

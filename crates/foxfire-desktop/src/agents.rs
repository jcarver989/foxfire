pub use agent_client_protocol::AcpAgentConfig as CommandLine;

use crate::variables::{VarError, Vars};
use agent_client_protocol::AcpAgent;
use foxfire_acp::websocket::Endpoint;
use foxfire_core::fs::{JsonFileError, read_json};
use foxfire_core::settings::SettingsFile;
use rouge::reactive::{Signal, Stored, signal, stored};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::str::FromStr;

pub const AGENTS_FILE: &str = "acp.json";

pub const AGENTS_SECTION: &str = "agents";

pub const AUTO_ADDED_AGENT: KnownAgent = KnownAgent { name: "aether", command: "aether", args: &["acp"] };

/// ACP agents offered for adding when a project has none.
pub const KNOWN_AGENTS: &[KnownAgent] = &[
    AUTO_ADDED_AGENT,
    KnownAgent { name: "claude-code-acp", command: "claude-code-acp", args: &[] },
    KnownAgent { name: "gemini", command: "gemini", args: &["--experimental-acp"] },
    KnownAgent { name: "codex-acp", command: "codex-acp", args: &[] },
    // `agy` takes HTTP MCP servers, the only way the artifacts host can reach it, only with a process per session.
    KnownAgent { name: "antigravity", command: "agy", args: &["acp", "--process-per-session"] },
];

pub struct Agents {
    extra: Option<CommandLine>,
    settings: Option<SettingsFile>,
    catalogs: HashMap<PathBuf, Rc<AgentCatalog>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownAgent {
    pub name: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
}

#[derive(Debug)]
pub struct AgentCatalog {
    agents: Vec<AgentProfile>,
    problems: Vec<JsonFileError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProfile {
    pub name: String,
    pub workspace: PathBuf,
    pub config: AgentConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AgentConfig {
    #[serde(flatten)]
    pub transport: AgentTransport,
    #[serde(default)]
    pub diff: Option<EndpointSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AgentTransport {
    Stdio(CommandLine),
    WebSocket(EndpointSource),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "EndpointFields")]
pub enum EndpointSource {
    Fixed(Endpoint),
    Command(CommandLine),
}

#[derive(Debug, thiserror::Error)]
pub enum AgentConfigError {
    #[error("a websocket agent or `diff` needs a `url` or an `endpoint` command")]
    MissingEndpoint,
    #[error("a websocket agent or `diff` takes a `url` or an `endpoint` command, not both")]
    ConflictingEndpoints,
    #[error("`headers` go with a `url`, since an `endpoint` command prints its own")]
    HeadersWithoutUrl,
}

#[derive(Debug, thiserror::Error)]
pub enum AddAgentError {
    #[error("there is no home directory to keep the settings file in")]
    NoSettingsFile,
    #[error(transparent)]
    File(#[from] JsonFileError),
}

pub fn project_agents_file(project: &Path) -> PathBuf {
    project.join(".foxfire").join(AGENTS_FILE)
}

impl Agents {
    /// `extra` is offered first in every project, under its program's name.
    pub fn new(extra: Option<CommandLine>, settings: Option<SettingsFile>) -> Self {
        Self { extra, settings, catalogs: HashMap::new() }
    }

    pub fn catalog(&mut self, project: &Path) -> Rc<AgentCatalog> {
        if let Some(catalog) = self.catalogs.get(project) {
            return catalog.clone();
        }
        let catalog = Rc::new(read_catalog(self.extra.as_ref(), self.settings.as_ref(), project));
        self.catalogs.insert(project.to_path_buf(), catalog.clone());
        catalog
    }

    pub fn settings(&self) -> Option<&SettingsFile> {
        self.settings.as_ref()
    }

    pub fn add(&mut self, agent: KnownAgent) -> Result<(), AddAgentError> {
        let settings = self.settings.as_ref().ok_or(AddAgentError::NoSettingsFile)?;
        let mut agents = settings.read::<Map<String, Value>>(AGENTS_SECTION)?;
        if !agents.contains_key(agent.name) {
            let entry = json!({ "type": "stdio", "command": agent.command, "args": agent.args });
            agents.insert(agent.name.to_owned(), entry);
            settings.write(AGENTS_SECTION, &agents)?;
        }
        self.reload();
        Ok(())
    }

    pub fn reload(&mut self) {
        self.catalogs.clear();
    }
}

#[derive(Clone, Copy)]
pub struct Catalogs {
    agents: Stored<Agents>,
    revision: Signal<u64>,
}

impl Catalogs {
    pub fn new(agents: Agents) -> Self {
        Self { agents: stored(agents), revision: signal(0) }
    }

    pub fn catalog(&self, project: &Path) -> Rc<AgentCatalog> {
        self.revision.get();
        self.agents.update(|agents| agents.catalog(project))
    }

    pub fn revision(&self) -> u64 {
        self.revision.get()
    }

    pub fn settings(&self) -> Option<SettingsFile> {
        self.agents.with(|agents| agents.settings().cloned())
    }

    pub fn add(&self, agent: KnownAgent) -> Result<(), AddAgentError> {
        self.agents.update(|agents| agents.add(agent))?;
        self.revision.update(|revision| *revision += 1);
        Ok(())
    }

    pub fn reload(&self) {
        self.agents.update(Agents::reload);
        self.revision.update(|revision| *revision += 1);
    }
}

impl AgentCatalog {
    pub fn agents(&self) -> &[AgentProfile] {
        &self.agents
    }

    pub fn get(&self, name: &str) -> Option<&AgentProfile> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    pub fn default_agent(&self) -> Option<&AgentProfile> {
        self.agents.first()
    }

    pub fn problems(&self) -> &[JsonFileError] {
        &self.problems
    }
}

impl AgentProfile {
    pub(crate) fn vars(&self) -> Vars {
        Vars::new(self.workspace.to_string_lossy())
    }
}

pub fn parse_command_line(command_line: &str) -> Result<CommandLine, agent_client_protocol::Error> {
    Ok(AcpAgent::from_str(command_line)?.into_config())
}

pub(crate) fn expand_command_line(line: &CommandLine, vars: &Vars) -> Result<CommandLine, VarError> {
    let command = vars.expand(&line.command().to_string_lossy())?;
    let args = line.arguments().iter().map(|arg| vars.expand(arg)).collect::<Result<Vec<_>, _>>()?;
    Ok(CommandLine::new(command).args(args).envs(expand_values::<Vec<_>>(line.environment(), vars)?))
}

pub(crate) fn expand_endpoint(endpoint: &Endpoint, vars: &Vars) -> Result<Endpoint, VarError> {
    let headers = expand_values(endpoint.headers.iter().map(|(name, value)| (name, value)), vars)?;
    Ok(Endpoint { url: vars.expand(&endpoint.url)?, headers, ..endpoint.clone() })
}

impl TryFrom<EndpointFields> for EndpointSource {
    type Error = AgentConfigError;

    fn try_from(fields: EndpointFields) -> Result<Self, Self::Error> {
        match (fields.url, fields.endpoint, fields.headers) {
            (Some(url), None, headers) => {
                let headers = headers.unwrap_or_default().into_iter().collect();
                Ok(Self::Fixed(Endpoint { headers, ..Endpoint::new(url) }))
            }
            (None, Some(command), None) => Ok(Self::Command(command)),
            (None, Some(_), Some(_)) => Err(AgentConfigError::HeadersWithoutUrl),
            (Some(_), Some(_), _) => Err(AgentConfigError::ConflictingEndpoints),
            (None, None, _) => Err(AgentConfigError::MissingEndpoint),
        }
    }
}

#[derive(Default, Deserialize)]
struct AcpConfig {
    #[serde(default)]
    agents: BTreeMap<String, AgentConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointFields {
    url: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    endpoint: Option<CommandLine>,
}

fn read_catalog(extra: Option<&CommandLine>, settings: Option<&SettingsFile>, project: &Path) -> AgentCatalog {
    let users = settings.map(|settings| settings.read::<BTreeMap<String, AgentConfig>>(AGENTS_SECTION));
    let projects =
        read_json::<AcpConfig>(&project_agents_file(project)).map(|config| config.unwrap_or_default().agents);
    let mut configs = BTreeMap::new();
    let mut problems = Vec::new();
    for read in users.into_iter().chain([projects]) {
        match read {
            Ok(agents) => configs.extend(agents),
            Err(error) => {
                tracing::warn!(%error, "leaving out agents that cannot be read");
                problems.push(error);
            }
        }
    }
    let extra = extra.map(|line| {
        let name =
            line.command().file_name().map_or_else(|| line.command().to_string_lossy(), |name| name.to_string_lossy());
        configs.remove(name.as_ref());
        (name.into_owned(), AgentConfig { transport: AgentTransport::Stdio(line.clone()), diff: None })
    });
    let agents = extra
        .into_iter()
        .chain(configs)
        .map(|(name, config)| AgentProfile { name, workspace: project.to_path_buf(), config })
        .collect();
    AgentCatalog { agents, problems }
}

fn expand_values<'a, T: FromIterator<(String, String)>>(
    values: impl IntoIterator<Item = (&'a String, &'a String)>,
    vars: &Vars,
) -> Result<T, VarError> {
    values.into_iter().map(|(name, value)| Ok((name.clone(), vars.expand(value)?))).collect()
}

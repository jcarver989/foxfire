use std::any::TypeId;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::marker::PhantomData;
use std::str::FromStr;

use derive_more::Display;
use schemars::{JsonSchema, Schema, SchemaGenerator, generate::SchemaSettings};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value as Json, to_value};
use thiserror::Error;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use uuid::Uuid;
use uuid::fmt::Simple;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use crate::host::Adapters;

/// A value that can cross the runtime boundary or travel directly between local tasks.
pub trait Payload: Serialize + DeserializeOwned + JsonSchema + Send + Sync + 'static {}

impl<T: Serialize + DeserializeOwned + JsonSchema + Send + Sync + 'static> Payload for T {}

/// A versioned block contract independent of its host implementation.
pub trait Block: Sized + Send + Sync + 'static {
    const NAME: &'static str;
    const VERSION: u32;
    type Config: Payload + PartialEq;
    type State: Payload + Clone + PartialEq;

    fn api() -> Api<Self>;

    fn descriptor() -> BlockDescriptor {
        Self::api().into_descriptor()
    }
}

/// A request and its associated success and domain error types.
pub trait Method: Payload {
    type Block: Block;
    type Output: Payload;
    type Error: Payload + Error;
    const NAME: &'static str;
}

/// A named event payload that can be shared across block contracts.
pub trait EventType: Payload + Clone {
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
}

/// Declares that a block can emit events of type `T`.
pub trait Emits<T: EventType>: Block {}

/// A block's declarations, retaining Rust identities for host binding validation.
pub struct Api<T: Block> {
    description: String,
    methods: Vec<(TypeId, MethodDescriptor)>,
    events: Vec<(TypeId, EventDescriptor)>,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    install: Vec<fn(&mut Adapters)>,
    block: PhantomData<T>,
}

impl<T: Block> Api<T> {
    pub fn new(description: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            methods: Vec::new(),
            events: Vec::new(),
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            install: Vec::new(),
            block: PhantomData,
        }
    }

    pub fn method<U: Method<Block = T>>(mut self, description: impl Into<String>) -> Self {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        self.install.push(Adapters::method::<U>);
        self.methods.push((
            TypeId::of::<U>(),
            MethodDescriptor {
                name: U::NAME.into(),
                description: description.into(),
                input: input_schema::<U>(),
                output: output_schema::<U::Output>(),
                error: output_schema::<U::Error>(),
            },
        ));
        self
    }

    pub fn event<U: EventType>(mut self) -> Self
    where
        T: Emits<U>,
    {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        self.install.push(Adapters::event::<T, U>);
        self.events.push((
            TypeId::of::<U>(),
            EventDescriptor { name: U::NAME.into(), description: U::DESCRIPTION.into(), payload: output_schema::<U>() },
        ));
        self
    }

    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn bind<U>(
        self,
        bindings: &HashMap<TypeId, U>,
    ) -> Result<(BlockDescriptor, Adapters, Vec<TypeId>), RuntimeError> {
        let mut names = HashSet::new();
        let mut ids = HashSet::new();
        let methods = self.methods.iter().map(|(id, m)| (id, &m.name));
        let events = self.events.iter().map(|(id, e)| (id, &e.name));
        if T::NAME.is_empty()
            || T::VERSION == 0
            || bindings.len() != self.methods.len()
            || self.methods.iter().any(|(id, _)| !bindings.contains_key(id))
            || methods.chain(events).any(|(id, name)| name.is_empty() || !names.insert(name) || !ids.insert(id))
        {
            return Err(RuntimeError::InvalidDefinition(T::NAME.into()));
        }
        let ids = self.events.iter().map(|(id, _)| *id).collect();
        let mut wire = Adapters::new::<T>();
        for install in self.install {
            install(&mut wire);
        }
        Ok((Self::descriptor(self.description, self.methods, self.events), wire, ids))
    }

    /// Exports the contract in stable wire-name order without Rust type identities.
    pub fn into_descriptor(self) -> BlockDescriptor {
        Self::descriptor(self.description, self.methods, self.events)
    }

    fn descriptor(
        description: String,
        methods: Vec<(TypeId, MethodDescriptor)>,
        events: Vec<(TypeId, EventDescriptor)>,
    ) -> BlockDescriptor {
        let mut methods: Vec<_> = methods.into_iter().map(|(_, method)| method).collect();
        let mut events: Vec<_> = events.into_iter().map(|(_, event)| event).collect();
        methods.sort_by(|a, b| a.name.cmp(&b.name));
        events.sort_by(|a, b| a.name.cmp(&b.name));
        BlockDescriptor {
            name: T::NAME.into(),
            version: T::VERSION,
            description,
            config: input_schema::<T::Config>(),
            state: output_schema::<T::State>(),
            methods,
            events,
        }
    }
}

fn input_schema<T: Payload>() -> Schema {
    SchemaGenerator::new(SchemaSettings::default().for_deserialize()).into_root_schema_for::<T>()
}

fn output_schema<T: Payload>() -> Schema {
    SchemaGenerator::new(SchemaSettings::default().for_serialize()).into_root_schema_for::<T>()
}

/// The block contracts available to a client.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub blocks: Vec<BlockDescriptor>,
}

impl Catalog {
    /// Find a contract by its exact wire name.
    pub fn block(&self, name: &str) -> Option<&BlockDescriptor> {
        self.blocks.iter().find(|b| b.name == name)
    }

    /// Resolve an exact block name, qualified method or event for dynamic clients.
    pub fn lookup(&self, name: &str) -> Option<Json> {
        if let Some(block) = self.block(name) {
            return to_value(block).ok();
        }
        for block in &self.blocks {
            if let Some(short) = name.strip_prefix(&block.name).and_then(|s| s.strip_prefix('.'))
                && let Some(method) = block.methods.iter().find(|m| m.name == short)
            {
                return to_value(method).ok();
            }
            if let Some(event) = block.events.iter().find(|e| e.name == name) {
                return to_value(event).ok();
            }
        }
        None
    }
}

/// A portable block definition with standalone JSON schemas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockDescriptor {
    pub name: String,
    pub version: u32,
    pub description: String,
    pub config: Schema,
    pub state: Schema,
    pub methods: Vec<MethodDescriptor>,
    pub events: Vec<EventDescriptor>,
}

/// The wire contract for a single method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MethodDescriptor {
    pub name: String,
    pub description: String,
    pub input: Schema,
    pub output: Schema,
    pub error: Schema,
}

/// The wire contract for a single event type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventDescriptor {
    pub name: String,
    pub description: String,
    pub payload: Schema,
}

/// Identifies one runtime incarnation.
#[derive(Debug, Display, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct RuntimeId(#[schemars(with = "String")] Simple);

impl RuntimeId {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4().simple())
    }
}

/// Identifies a client session, not an authorization grant.
#[derive(Debug, Display, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ClientId(#[schemars(with = "String")] Simple);

impl ClientId {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4().simple())
    }
}

/// Identifies a single block instance within its originating runtime.
#[derive(Debug, Display, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
#[display("{runtime}:{instance}")]
pub struct BlockId {
    runtime: RuntimeId,
    instance: Simple,
}

impl BlockId {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn new(runtime: RuntimeId) -> Self {
        Self { runtime, instance: Uuid::new_v4().simple() }
    }
}

impl From<BlockId> for String {
    fn from(id: BlockId) -> Self {
        id.to_string()
    }
}

impl FromStr for BlockId {
    type Err = RuntimeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (runtime, instance) = value.split_once(':').ok_or(RuntimeError::InvalidId)?;
        let parse = |s: &str| s.parse::<Simple>().map_err(|_| RuntimeError::InvalidId);
        Ok(Self { runtime: RuntimeId(parse(runtime)?), instance: parse(instance)? })
    }
}

impl TryFrom<String> for BlockId {
    type Error = RuntimeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

/// A logical instance name in a workspace, independent of any particular instance ID.
#[derive(Debug, Display, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
#[schemars(with = "String")]
pub struct BlockKey(String);

impl BlockKey {
    pub fn parse(value: impl Into<String>) -> Result<Self, RuntimeError> {
        let value = value.into();
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(RuntimeError::InvalidKey);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BlockKey {
    type Error = RuntimeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl FromStr for BlockKey {
    type Err = RuntimeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

/// Determines whether a block outlives its creating session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Lifetime {
    #[default]
    Runtime,
    Session,
}

/// The identity, contract, and ownership of a running block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BlockInfo {
    pub id: BlockId,
    pub kind: String,
    pub version: u32,
    pub key: Option<BlockKey>,
    pub lifetime: Lifetime,
}

/// Committed state at a particular revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Snapshot<T> {
    pub revision: u64,
    pub state: T,
}

/// An event stamped with its source, per-type sequence, and committed revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Event<T> {
    pub source: BlockId,
    pub sequence: u64,
    pub revision: u64,
    pub origin: Option<ClientId>,
    pub data: T,
}

/// A runtime failure distinct from a method's declared domain error.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeError {
    #[error("block not found")]
    NotFound,
    #[error("unknown method")]
    UnknownMethod,
    #[error("wrong block type")]
    WrongType,
    #[error("unsupported version: expected {expected}, got {actual}")]
    UnsupportedVersion { expected: u32, actual: u32 },
    #[error("block key conflicts with an existing instance")]
    KeyConflict,
    #[error("session expired")]
    SessionExpired,
    #[error("access forbidden")]
    Forbidden,
    #[error("runtime busy")]
    Busy,
    #[error("runtime limit exceeded")]
    LimitExceeded,
    #[error("request cancelled")]
    Cancelled,
    #[error("block closed")]
    Closed,
    #[error("transport lost; request outcome unknown")]
    #[serde(skip)]
    TransportLost,
    #[error("runtime unavailable")]
    Unavailable,
    #[error("invalid block ID")]
    #[serde(skip)]
    InvalidId,
    #[error("invalid block key")]
    #[serde(skip)]
    InvalidKey,
    #[error("invalid block definition: {0}")]
    #[serde(skip)]
    InvalidDefinition(String),
    #[error("block factory failed: {0}")]
    #[serde(skip)]
    Factory(String),
}

/// A failed call, distinguishing runtime failures from block rejections.
#[derive(Debug, Error)]
pub enum CallError<T: Error> {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("block rejected the request: {0}")]
    Domain(T),
}

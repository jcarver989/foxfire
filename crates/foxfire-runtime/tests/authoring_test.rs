#![cfg(feature = "authoring")]

use foxfire_runtime::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error, Serialize, Deserialize, JsonSchema)]
#[error("invalid selection")]
pub struct InvalidSelection;

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct Select {
    line: u32,
}

/// A contract usable without client or host features.
#[block(name = "test.selector", version = 2, config = (), state = ())]
pub(crate) trait FileSelector {
    /// Select a line.
    #[method(name = "pick")]
    fn select(start_line: Select) -> Result<(), InvalidSelection>;
}

#[test]
fn request_types_resolve_in_the_contract_scope() -> Result<(), serde_json::Error> {
    let request = file_selector_api::Select { start_line: Select { line: 4 } };
    assert_eq!(serde_json::to_value(request)?, json!({"startLine":{"line":4}}));
    assert_eq!(file_selector_api::Select::schema_name(), "Select");
    let descriptor = FileSelector::descriptor();
    assert_eq!(descriptor.version, 2);
    assert_eq!(descriptor.methods[0].name, "pick");
    assert_eq!(descriptor.description, "A contract usable without client or host features.");
    assert_eq!(descriptor.methods[0].description, "Select a line.");
    assert_eq!(descriptor.events, []);
    Ok(())
}

#[test]
fn crate_visible_requests_are_constructible_outside_the_parent_module() {
    let request = contracts::nested::crate_selector_api::Select { value: Select { line: 7 } };
    assert_eq!(request.value.line, 7);
}

pub mod contracts {
    use foxfire_runtime::prelude::*;

    #[block(name = "test.public", version = 1, config = (), state = ())]
    pub trait PublicSelector {
        fn select(line_number: u32) -> Result<(), super::InvalidSelection>;
    }

    #[test]
    fn parent_can_construct_restricted_requests() {
        let request = nested::parent_selector_api::Select { value: super::Select { line: 5 } };
        assert_eq!(request.value.line, 5);
    }

    pub(crate) mod nested {
        use foxfire_runtime::prelude::*;
        use schemars::JsonSchema;
        use serde::{Deserialize, Serialize};

        #[derive(Serialize, Deserialize, JsonSchema)]
        struct Select(u32);

        #[block(name = "test.private", version = 1, config = (), state = ())]
        trait PrivateSelector {
            fn select(values: Vec<self::Select>) -> Result<(), super::super::InvalidSelection>;
        }

        #[block(name = "test.parent", version = 1, config = (), state = ())]
        pub(super) trait ParentSelector {
            fn select(value: super::super::Select) -> Result<(), super::super::InvalidSelection>;
        }

        #[block(name = "test.crate", version = 1, config = (), state = ())]
        pub(crate) trait CrateSelector {
            fn select(value: super::super::Select) -> Result<(), super::super::InvalidSelection>;
        }

        #[test]
        fn private_requests_resolve_nested_self_paths() -> Result<(), serde_json::Error> {
            let request = private_selector_api::Select { values: vec![Select(3)] };
            assert_eq!(serde_json::to_value(request)?, serde_json::json!({"values":[3]}));
            Ok(())
        }
    }
}

pub use contracts::public_selector_api::Select as PublicRequest;

#[test]
fn public_requests_can_be_reexported() -> Result<(), serde_json::Error> {
    let request: PublicRequest = serde_json::from_value(json!({"lineNumber": 6}))?;
    assert_eq!(request.line_number, 6);
    assert_eq!(PublicRequest::schema_name(), "Select");
    Ok(())
}

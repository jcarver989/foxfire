#![cfg(feature = "client")]

#[path = "reference/contract.rs"]
mod contract;
#[path = "reference/error.rs"]
mod error;
#[cfg(feature = "authoring")]
#[path = "reference/generated.rs"]
mod generated;

use contract::{Changed, Counter, CounterExt, Read, Set};
use error::Rejection;
use foxfire_runtime::prelude::*;
#[cfg(feature = "authoring")]
use generated::counter_api;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

type TestResult<T = ()> = Result<T, serde_json::Error>;

#[test]
fn portable_client_and_descriptor() -> TestResult {
    let _ = <BlockHandle<Counter> as CounterExt>::read;
    let catalog = Catalog { blocks: vec![Counter::descriptor()] };
    assert_eq!(serde_json::from_str::<Catalog>(&serde_json::to_string(&catalog)?)?, catalog);
    let expected = serde_json::from_str::<Catalog>(include_str!("reference/catalog.json"))?;
    assert_eq!(catalog, expected);
    assert_eq!(catalog.lookup(Counter::NAME), Some(json!(Counter::descriptor())));
    assert_eq!(catalog.lookup("test.counter.read"), Some(json!(expected.blocks[0].methods[0])));
    assert_eq!(catalog.lookup("test.counter.changed"), Some(json!(expected.blocks[0].events[0])));
    assert_eq!(catalog.lookup("read"), None);
    Ok(())
}

#[test]
fn serialized_payloads_match_the_reference_contract() -> TestResult {
    let descriptor = Counter::descriptor();
    for gated in [false, true] {
        let wire = json!({"gated": gated});
        assert_eq!(check_request(Read { gated }, &wire)?.gated, gated);
        #[cfg(feature = "authoring")]
        assert_eq!(check_request(counter_api::Read { gated }, &wire)?.gated, gated);
    }
    for (background, reject) in [(false, false), (true, false), (true, true)] {
        let wire = json!({"value": 7, "background": background, "reject": reject});
        let decoded = check_request(Set { value: 7, background, reject }, &wire)?;
        assert_eq!((decoded.value, decoded.background, decoded.reject), (7, background, reject));
        #[cfg(feature = "authoring")]
        {
            let decoded = check_request(counter_api::Set { value: 7, background, reject }, &wire)?;
            assert_eq!((decoded.value, decoded.background, decoded.reject), (7, background, reject));
        }
    }
    assert_eq!(serde_json::to_value(())?, Value::Null);
    let variants = serde_json::to_value([Rejection::Rejected, Rejection::Full])?;
    for method in descriptor.methods {
        assert_eq!(method.error.as_value()["enum"], variants);
    }
    assert_eq!(serde_json::to_value(Changed { value: 3 })?, json!({"value":3}));
    Ok(())
}

#[cfg(feature = "authoring")]
#[test]
fn generated_client_matches_the_handwritten_wire_contract() -> TestResult {
    let _ = generated::write_and_read;
    let _ = <BlockHandle<generated::Counter> as generated::CounterExt>::read;
    assert_eq!(generated::Counter::descriptor(), Counter::descriptor());
    assert_eq!(serde_json::to_value(generated::Changed { value: 3 })?, serde_json::to_value(Changed { value: 3 })?);
    Ok(())
}

#[test]
fn keys_and_identifiers_are_validated_on_decode() -> TestResult {
    let id = json!("11111111111111111111111111111111:22222222222222222222222222222222");
    assert_eq!(serde_json::to_value(serde_json::from_value::<BlockId>(id.clone())?)?, id);
    for invalid in ["1:2", "missing-separator"] {
        assert_eq!(invalid.parse::<BlockId>(), Err(RuntimeError::InvalidId));
        assert_eq!(BlockId::try_from(invalid.to_owned()), Err(RuntimeError::InvalidId));
    }
    assert!(serde_json::from_value::<BlockId>(json!("1:2")).is_err());
    let raw = "abcdef00000000000000000000000000";
    assert_eq!(serde_json::from_value::<ClientId>(json!(raw))?.to_string(), raw);
    assert_eq!(serde_json::to_value(serde_json::from_value::<RuntimeId>(json!(raw))?)?, raw);
    assert!(serde_json::from_value::<ClientId>(json!("00000000-0000-0000-0000-000000000000")).is_err());
    let key = serde_json::from_value::<BlockKey>(json!("counter/default"))?;
    assert_eq!(key.as_str(), "counter/default");
    for invalid in ["", " ", "counter\n"] {
        assert!(serde_json::from_value::<BlockKey>(json!(invalid)).is_err());
        assert_eq!(BlockKey::parse(invalid), Err(RuntimeError::InvalidKey));
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
#[test]
fn wasm_callbacks_can_own_local_state() {
    use std::cell::Cell;
    use std::rc::Rc;
    async fn subscribe(client: &Client, source: &BlockHandle<Counter>) -> Result<Subscription, RuntimeError> {
        let state = Rc::new(Cell::new(0));
        client
            .on(source, move |event: Event<Changed>| {
                let state = state.clone();
                async move {
                    state.set(event.data.value);
                    Ok::<_, Rejection>(())
                }
            })
            .await
    }
    let _ = subscribe;
}

fn check_request<T: Serialize + DeserializeOwned>(request: T, expected: &Value) -> TestResult<T> {
    assert_eq!(serde_json::to_value(request)?, *expected);
    let decoded = serde_json::from_value(expected.clone())?;
    let mut extra = expected.clone();
    extra["extra"] = json!(true);
    assert!(serde_json::from_value::<T>(extra).is_err());
    Ok(decoded)
}

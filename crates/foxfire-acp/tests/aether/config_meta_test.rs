use foxfire_acp::ReasoningEffort::{High, Low, Medium};
use foxfire_acp::aether::{ConfigOptionMeta, SelectOptionMeta};
use serde_json::{Error, json};

#[test]
fn metadata_round_trips() {
    let config = ConfigOptionMeta { multi_select: true };
    let meta = config.clone().into_meta();
    assert_eq!(json!(meta), json!({ "multi_select": true }));
    assert_eq!(ConfigOptionMeta::from_meta(meta.as_ref()), config);

    let choice = SelectOptionMeta {
        reasoning_levels: vec![Low, Medium, High],
        supports_image: Some(true),
        supports_audio: Some(false),
    };
    let meta = choice.clone().into_meta();
    assert_eq!(
        json!(meta),
        json!({ "reasoning_levels": ["low", "medium", "high"], "supports_image": true, "supports_audio": false })
    );
    assert_eq!(SelectOptionMeta::from_meta(meta.as_ref()), choice);
}

#[test]
fn defaults_are_left_out_and_read_back_from_nothing() -> Result<(), Error> {
    assert_eq!(serde_json::to_value(ConfigOptionMeta::default())?, json!({}));
    assert_eq!(serde_json::to_value(SelectOptionMeta::default())?, json!({}));
    assert_eq!(ConfigOptionMeta::default().into_meta(), None);
    assert_eq!(SelectOptionMeta::default().into_meta(), None);
    assert_eq!(ConfigOptionMeta::from_meta(None), ConfigOptionMeta::default());
    assert_eq!(SelectOptionMeta::from_meta(None), SelectOptionMeta::default());
    Ok(())
}

#[test]
fn unknown_keys_are_ignored() {
    let meta = json!({ "multi_select": true, "unknown_field": "hello" });
    assert_eq!(ConfigOptionMeta::from_meta(meta.as_object()), ConfigOptionMeta { multi_select: true });
}

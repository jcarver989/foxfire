use foxfire_acp::ReasoningEffort::{self, Default, Disabled, High, Low, Max, Medium, Minimal, Xhigh};
use serde_json::{Error, json};

#[test]
fn every_effort_has_one_name_and_a_place_in_the_order() -> Result<(), Error> {
    let efforts = [
        (Default, "default", false),
        (Disabled, "disabled", false),
        (Minimal, "minimal", true),
        (Low, "low", true),
        (Medium, "medium", true),
        (High, "high", true),
        (Xhigh, "xhigh", true),
        (Max, "max", true),
    ];
    for (effort, name, enabled) in efforts {
        assert_eq!((effort.as_str(), effort.to_string().as_str()), (name, name));
        assert_eq!(name.parse(), Ok(effort));
        assert_eq!(ReasoningEffort::parse(name), Ok(Some(effort)));
        assert_eq!(ReasoningEffort::config_str(Some(effort)), name);
        assert_eq!(serde_json::to_value(effort)?, json!(name));
        assert_eq!(serde_json::from_value::<ReasoningEffort>(json!(name))?, effort);
        assert_eq!(effort.is_enabled(), enabled, "{name}");
    }
    assert_eq!(ReasoningEffort::all(), efforts.map(|(effort, ..)| effort));
    assert!(ReasoningEffort::all().is_sorted_by(|lower, higher| lower < higher));
    Ok(())
}

#[test]
fn only_an_empty_setting_parses_to_no_effort() {
    assert_eq!(ReasoningEffort::parse(""), Ok(None));
    assert_eq!(ReasoningEffort::config_str(None), "default");
    for unknown in ["none", "extreme", "ultra"] {
        assert!(unknown.parse::<ReasoningEffort>().is_err(), "{unknown}");
        assert!(ReasoningEffort::parse(unknown).is_err(), "{unknown}");
    }
}

#[test]
fn cycling_steps_through_the_offered_levels_then_clears() {
    let three: &[_] = &[Low, Medium, High];
    let five: &[_] = &[Low, Medium, High, Xhigh, Max];
    let disableable: &[_] = &[Disabled, Low, High];
    for (current, levels, next, previous) in [
        (None, three, Some(Low), Some(High)),
        (Some(Low), three, Some(Medium), None),
        (Some(Medium), three, Some(High), Some(Low)),
        (Some(High), three, None, Some(Medium)),
        (Some(Xhigh), three, None, None),
        (None, five, Some(Low), Some(Max)),
        (Some(High), five, Some(Xhigh), Some(Medium)),
        (Some(Xhigh), five, Some(Max), Some(High)),
        (Some(Max), five, None, Some(Xhigh)),
        (Some(Default), disableable, Some(Disabled), Some(High)),
        (Some(Disabled), disableable, Some(Low), None),
        (None, &[], None, None),
        (Some(Low), &[], None, None),
    ] {
        assert_eq!(ReasoningEffort::cycle_within(current, levels), next, "{current:?} in {levels:?}");
        assert_eq!(ReasoningEffort::cycle_within_back(current, levels), previous, "{current:?} back in {levels:?}");
    }
}

#[test]
fn clamping_picks_the_highest_enabled_level_not_above_the_effort() {
    let cases: [(ReasoningEffort, &[ReasoningEffort], ReasoningEffort); 9] = [
        (High, &[Low, Medium, High], High),
        (Xhigh, &[Low, Medium, High, Xhigh], Xhigh),
        (Max, &[Low, Medium, High, Xhigh, Max], Max),
        (Max, &[Low, Medium, High, Xhigh], Xhigh),
        (Low, &[Medium, High], Medium),
        (Minimal, &[Disabled, Low], Low),
        (High, &[Disabled], Default),
        (Disabled, &[Low], Disabled),
        (Default, &[Low], Default),
    ];
    for (effort, levels, expected) in cases {
        assert_eq!(effort.clamp_to(levels), expected, "{effort} in {levels:?}");
    }
}

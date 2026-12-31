use super::support::*;
use agent_client_protocol::v2::schema::{ElicitationPropertySchema, EnumOption, MultiSelectPropertySchema};
use foxfire_tui::platform::PlatformError;
use serde_json::json;

const LOGIN: &str = "https://github.com/login";

#[test]
fn unsupported_artifact_review_is_cancelled_without_interrupting_the_composer() {
    let mut ui = TestUi::new();
    ui.type_text("draft");
    let meta = ArtifactReviewElicitationMeta::new(None, "Plan", "# Plan").to_meta();
    let reply = ui.elicit(form_elicitation("review", "Review artifact", ElicitationSchema::new()).meta(meta));

    assert!(matches!(ui.answer_to(reply).action, ElicitationAction::Cancel));
    assert!(!ui.app().has_modal());
    ui.type_text(" more");
    assert_eq!(ui.app().composer().text(), "draft more");
}

#[test]
fn keys_answer_a_form_and_enter_submits_it() {
    use KeyCode::{Char, Down, Tab, Up};
    let notify = || BooleanPropertySchema::new().default_value(false);
    let tags = || form([("tags", MultiSelectPropertySchema::new(strings(&["fast", "reliable", "cheap"])).into())]);
    let urgent = || form([("notify", notify().into()), ("urgency", urgency().into())]);
    let cases = [
        (approval(), &[][..], json!({"decision": "deny"})),
        (urgent(), &[Tab, Down], json!({"notify": false, "urgency": "high"})),
        (urgent(), &[Tab, Down, Up], json!({"notify": false, "urgency": "low"})),
        (form([("notify", notify().into())]), &[Down], json!({"notify": true})),
        (form([("notify", notify().into())]), &[Down, Char('2')], json!({"notify": false})),
        (form([("notify", notify().into())]), &[Char('1')], json!({"notify": true})),
        (
            form([
                ("color", StringPropertySchema::new().enum_values(strings(&["red", "green", "blue"])).into()),
                ("tags", MultiSelectPropertySchema::new(strings(&["fast", "reliable"])).into()),
            ]),
            &[Char('3'), Tab, Char('2')],
            json!({"color": "blue", "tags": ["reliable"]}),
        ),
        (tags(), &[Char(' ')], json!({"tags": ["fast"]})),
        (tags(), &[Up, Char(' ')], json!({"tags": ["fast"]})),
        (tags(), &[Down, Char(' '), Down, Char(' ')], json!({"tags": ["reliable", "cheap"]})),
        (tags(), &[Char('a')], json!({"tags": ["fast", "reliable", "cheap"]})),
        (tags(), &[Char('a'), Char('a')], json!({"tags": []})),
        (form([("name", StringPropertySchema::new().into())]), &[Char('4'), Char('2')], json!({"name": "42"})),
        (
            form([("name", StringPropertySchema::new().into())]),
            &[Char('a'), Char(' '), Char('b')],
            json!({"name": "a b"}),
        ),
    ];
    for (schema, keys, expected) in cases {
        let (mut ui, reply) = ask("", schema);
        press(&mut ui, keys);
        while ui.app().has_modal() {
            ui.key(key(KeyCode::Enter));
        }
        assert_eq!(accepted_content(&ui.answer_to(reply)), expected, "{keys:?}");
    }
}

#[test]
fn enter_walks_pages_and_submits_from_review() {
    let (mut ui, reply) = ask("Help us route this", survey());

    press(&mut ui, &[KeyCode::Down, KeyCode::Enter]);
    ui.assert_viewport_contains("╭");
    ui.type_text("team");
    ui.key(key(KeyCode::Enter));
    ui.assert_viewport_contains("1  Low");
    ui.assert_viewport_contains("2  High");
    press(&mut ui, &[KeyCode::Char('2'), KeyCode::Enter]);
    ui.assert_viewport_contains("Review your answers");
    ui.key(key(KeyCode::Enter));

    let expected = json!({"notify": true, "team": "team", "urgency": "high"});
    assert_eq!(accepted_content(&ui.answer_to(reply)), expected);
}

#[test]
fn tab_and_backtab_walk_pages_without_wraparound() {
    let (mut ui, _reply) = ask("", survey());

    ui.key(key(KeyCode::BackTab));
    ui.assert_viewport_contains("1  Yes");
    press(&mut ui, &[KeyCode::Tab; 3]);
    ui.assert_viewport_contains("Review your answers");
    ui.key(key(KeyCode::Tab));
    ui.assert_viewport_contains("Review your answers");
    ui.assert_viewport_contains("Team");
    ui.assert_viewport_contains("—");
}

#[test]
fn submitting_without_a_required_answer_returns_to_its_question() {
    let one = required([("first", StringPropertySchema::new().into())]);
    let two = required([("first", StringPropertySchema::new().into()), ("second", StringPropertySchema::new().into())]);
    for (schema, keys) in [(one, &[][..]), (two, &[KeyCode::Tab, KeyCode::Tab])] {
        let (mut ui, _reply) = ask("", schema);
        press(&mut ui, keys);
        ui.key(key(KeyCode::Enter));
        ui.assert_viewport_contains("first is required");
        ui.assert_viewport_contains("╭");
    }
}

#[test]
fn moving_a_multi_select_cursor_is_not_an_answer() {
    let (mut ui, _reply) = ask(
        "",
        form([
            ("tags", MultiSelectPropertySchema::new(strings(&["fast", "reliable"])).into()),
            ("urgency", urgency().into()),
        ]),
    );
    for (pressed, progress) in
        [(KeyCode::Down, "0 / 2"), (KeyCode::Char(' '), "1 / 2"), (KeyCode::Tab, "1 / 2"), (KeyCode::Down, "2 / 2")]
    {
        ui.key(key(pressed));
        ui.assert_viewport_contains(progress);
    }
}

#[test]
fn esc_confirms_when_more_than_one_answer_would_be_lost() {
    let (mut ui, reply) = ask("", survey());
    press(&mut ui, &[KeyCode::Down, KeyCode::Tab, KeyCode::Char('t'), KeyCode::Esc]);
    ui.assert_viewport_contains("Discard 2 answers?");

    ui.key(key(KeyCode::Char('n')));
    ui.assert_viewport_not_contains("Discard");
    ui.assert_viewport_contains("╭");

    press(&mut ui, &[KeyCode::Esc, KeyCode::Esc]);
    assert!(matches!(ui.answer_to(reply).action, ElicitationAction::Cancel), "Esc twice discards");

    let (mut ui, reply) = ask("", survey());
    press(&mut ui, &[KeyCode::Down, KeyCode::Esc]);
    assert!(matches!(ui.answer_to(reply).action, ElicitationAction::Cancel), "one answer needs no ceremony");
}

#[test]
fn wizard_pages_show_a_tab_strip_progress_and_the_keys_for_the_page() {
    let (mut ui, _reply) = ask("Help us route this", survey());
    for shown in ["notify", "0 / 3", "✓", "↑↓ choose 1-9 pick Tab next Enter next Esc cancel"] {
        ui.assert_viewport_contains(shown);
    }

    press(&mut ui, &[KeyCode::Down, KeyCode::Tab]);
    for shown in ["1 / 3", "Team *", "  Tab next Enter next Esc cancel"] {
        ui.assert_viewport_contains(shown);
    }

    press(&mut ui, &[KeyCode::Tab, KeyCode::Tab]);
    ui.assert_viewport_contains("  Enter submit Esc cancel");
}

#[test]
fn single_question_forms_skip_the_tab_strip() {
    let (mut ui, _reply) = ask("Allow bash: rm -rf /tmp?", approval());
    ui.assert_viewport_not_contains("/ 1");
    ui.assert_viewport_contains("Allow bash: rm -rf /tmp?");
    ui.assert_viewport_contains("deny");
}

#[test]
fn text_pages_show_the_question_and_place_the_cursor_after_the_typed_text() -> Result<(), &'static str> {
    let name = StringPropertySchema::new().title("Your Name").description("Enter your full name");
    let (mut ui, _reply) = ask("", required([("name", name.into())]));
    ui.assert_viewport_contains("Your Name");
    ui.assert_viewport_contains("Enter your full name");

    ui.type_text("ab");
    ui.draw();

    let screen = ui.backend().buffer();
    let row = row_containing(screen, "│ ab").ok_or("the input shows what was typed")?;
    let text = row_text(screen, row);
    let before = text[..text.find("│ ab").ok_or("the input")?].width();
    assert!(ui.backend().cursor_visible());
    let cursor = ui.backend().cursor_position();
    assert_eq!((usize::from(cursor.x), cursor.y), (before + "│ ab".width(), row));
    Ok(())
}

#[test]
fn clicking_a_tab_or_a_review_row_jumps_to_its_page() {
    let (mut ui, _reply) = ask("", survey());
    ui.click_text("✓");
    ui.assert_viewport_contains("Review your answers");
    ui.click_text("urgency  Low");
    ui.assert_viewport_contains("1  Low");
}

#[test]
fn enter_opens_the_url_once_and_accepts_when_it_opens() {
    let (mut ui, reply) = authorize(LOGIN);

    press(&mut ui, &[KeyCode::Enter, KeyCode::Enter]);
    assert_eq!(ui.opened_urls(), [LOGIN], "the browser is already opening");
    assert!(ui.app().has_modal());

    assert_eq!(ui.answer_url(Ok(())), LOGIN);
    assert!(matches!(ui.answer_to(reply).action, ElicitationAction::Accept(_)));
}

#[test]
fn a_failed_open_shows_the_error_and_keeps_asking() {
    let (mut ui, _reply) = authorize(LOGIN);
    ui.key(key(KeyCode::Enter));

    ui.answer_url(Err(PlatformError::Unsupported("opening URLs")));
    ui.assert_viewport_contains("Failed to open browser: Unsupported platform for opening URLs");
    ui.key(key(KeyCode::Enter));
    assert_eq!(ui.opened_urls(), [LOGIN, LOGIN], "Enter retries");
}

#[test]
fn c_copies_the_url_and_shows_the_outcome() {
    let (mut ui, _reply) = authorize(LOGIN);
    for (result, shown) in [
        (Ok(()), "Copied URL to clipboard."),
        (Err(PlatformError::NoClipboardTool), "Failed to copy URL: No clipboard tool found"),
    ] {
        ui.key(key(KeyCode::Char('c')));
        assert_eq!(ui.answer_url(result), LOGIN);
        ui.assert_viewport_contains(shown);
    }
    assert_eq!(ui.opened_urls(), Vec::<String>::new());
}

#[test]
fn esc_cancels_a_url() {
    let (mut ui, reply) = authorize(LOGIN);
    ui.key(key(KeyCode::Esc));
    assert!(matches!(ui.answer_to(reply).action, ElicitationAction::Cancel));
}

#[test]
fn a_url_shows_its_host_and_what_is_suspicious_about_it() {
    for (url, shown, warnings) in [
        (LOGIN, &["Host: github.com"][..], 0),
        ("http://localhost:3000/auth", &["Host: localhost"], 0),
        ("http://127.0.0.1:8000/api", &["Host: 127.0.0.1"], 0),
        ("http://example.com/form", &["does not use HTTPS"], 1),
        ("not a valid url", &["could not be parsed"], 1),
        ("https://xn--e1afmkfd.xn--p1ai/", &["punycode"], 1),
        ("http://xn--e1afmkfd.xn--p1ai/", &["punycode", "does not use HTTPS"], 2),
        ("https://user:pass@example.com/path", &["embedded credentials"], 1),
    ] {
        let (mut ui, _reply) = authorize(url);
        for text in shown {
            ui.assert_viewport_contains(text);
        }
        let screen = ui.viewport_text();
        assert_eq!(screen.matches("Warning").count(), warnings, "{url}:\n{screen}");
    }
}

fn ask(message: &str, schema: ElicitationSchema) -> (TestUi, ElicitationReply) {
    let mut ui = TestUi::with_dimensions(80, 40);
    let reply = ui.elicit(form_elicitation("survey", message, schema));
    (ui, reply)
}

fn authorize(url: &str) -> (TestUi, ElicitationReply) {
    let mut ui = TestUiBuilder::new().hold_urls().dimensions(100, 40).build();
    let reply = ui.elicit(url_elicitation("GitHub", url, "login"));
    (ui, reply)
}

fn press(ui: &mut TestUi, keys: &[KeyCode]) {
    for &code in keys {
        ui.key(key(code));
    }
}

fn form<const N: usize>(properties: [(&str, ElicitationPropertySchema); N]) -> ElicitationSchema {
    properties.into_iter().fold(ElicitationSchema::new(), |form, (name, schema)| form.property(name, schema, false))
}

fn required<const N: usize>(properties: [(&str, ElicitationPropertySchema); N]) -> ElicitationSchema {
    properties.into_iter().fold(ElicitationSchema::new(), |form, (name, schema)| form.property(name, schema, true))
}

fn approval() -> ElicitationSchema {
    required([(
        "decision",
        StringPropertySchema::new().enum_values(strings(&["allow", "deny"])).default_value("deny").into(),
    )])
}

fn survey() -> ElicitationSchema {
    form([("notify", BooleanPropertySchema::new().default_value(false).into())])
        .property("team", StringPropertySchema::new().title("Team"), true)
        .property("urgency", urgency(), false)
}

fn urgency() -> StringPropertySchema {
    StringPropertySchema::new().one_of(vec![EnumOption::new("low", "Low"), EnumOption::new("high", "High")])
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

use super::support::*;
use clankerdiff_ratatui::theme::ReviewTheme;
use foxfire_acp::ReasoningEffort;
use foxfire_acp::aether::McpRequest;
use foxfire_tui::settings::StatusLineSegmentConfig::{Agent, Cwd, GitRef, Model, Text};
use foxfire_tui::settings::{KeyAction, StatusLineSettings, StatusLineStyle, ThemeFile, ThemeSettings};
use foxfire_tui::theme::{ThemeApplicationError, ThemeLoadError};
use ratatui::layout::Constraint;
use serde_json::json;
use std::collections::BTreeMap;
use std::io;

#[test]
fn settings_modal_header_and_footer_match_the_content_padding() -> Result<(), &'static str> {
    let mut ui = TestUi::new();
    ui.run_command("/settings");

    let buffer = ui.viewport();
    let background = Theme::default().background;
    let modal_rows: Vec<u16> = (0..buffer.area.height)
        .filter(|&y| (0..buffer.area.width).any(|x| buffer.cell((x, y)).is_some_and(|cell| cell.bg == background)))
        .collect();
    let modal_top = modal_rows.first().copied().ok_or("the settings modal should paint its background")?;
    let modal_bottom = modal_rows.last().copied().ok_or("the settings modal should paint its background")?;
    let header_row = row_containing(&buffer, "Configuration").ok_or("settings header")?;
    let first_content_row = row_containing(&buffer, "Theme:").ok_or("first settings row")?;
    let footer_row = row_containing(&buffer, "Esc close").ok_or("settings footer")?;

    assert_eq!(header_row, modal_top + 1);
    assert_eq!(first_content_row, header_row + 2);
    assert_eq!(footer_row, modal_bottom - 1);
    Ok(())
}

#[test]
fn settings_overlay_shows_provider_logins_only_with_auth_methods() {
    for (methods, visible) in [(&[][..], false), (&[("codex", "Codex")][..], true)] {
        let mut ui = provider_ui(methods).build();
        ui.run_command("/settings");
        let text = ui.viewport_text();
        assert_eq!(text.contains("Provider Logins"), visible, "{methods:?}:\n{text}");
    }
}

#[test]
fn mcp_server_status_pane_renders_entries() {
    let mut ui = TestUi::new();

    ui.acp_event(mcp_notification(vec![
        server_status_entry("github", McpServerStatus::Connected { tool_count: 5 }),
        oauth_server("linear", McpServerStatus::NeedsOAuth),
        server_status_entry("slack", McpServerStatus::Failed { error: "timeout".to_string() }),
    ]));

    open_settings_row(&mut ui, "MCP Servers");

    ui.assert_viewport_contains("github");
    ui.assert_viewport_contains("5 tools");
    ui.assert_viewport_contains("linear");
    ui.assert_viewport_contains("needs auth");
    ui.assert_viewport_contains("slack");
    ui.assert_viewport_contains("timeout");
}

#[test]
fn mcp_server_status_empty_shows_placeholder() {
    let mut ui = TestUi::new();

    open_settings_row(&mut ui, "MCP Servers");

    ui.assert_viewport_contains("no MCP servers configured");
}

#[test]
fn authenticate_complete_updates_correct_entry() {
    let mut ui = provider_ui(&[("a", "A"), ("b", "B")]).build();

    open_settings_row(&mut ui, "Provider Logins");
    ui.key(key(KeyCode::Enter));

    assert_eq!(ui.answer::<Login>(Ok(acp::LoginAuthResponse::new())).method_id.0.as_ref(), "a");

    ui.assert_viewport_contains("logged in");
}

#[test]
fn authenticate_failed_shows_the_failure() {
    let mut ui = provider_ui(&[("x", "X")]).build();

    open_settings_row(&mut ui, "Provider Logins");
    ui.key(key(KeyCode::Enter));

    ui.answer::<Login>(Err(agent_error("login failed")));

    ui.assert_viewport_contains("login failed");
}

#[test]
fn settings_show_the_signed_in_accounts_and_follow_auth_status_updates() {
    let mut ui = TestUiBuilder::new()
        .session(|session| session.auth_methods(vec![auth_method("codex", "Codex")]).auth_status(signed_in(&["Codex"])))
        .dimensions(80, 24)
        .build();
    ui.run_command("/settings");
    ui.assert_viewport_contains("signed in: Codex");

    ui.acp_event(AcpEvent::AuthStatusUpdated(
        acp::AuthStatusUpdateNotification::new(acp::AuthState::Authenticated)
            .accounts(vec![acp::AuthAccount::new("ChatGPT")]),
    ));

    ui.assert_viewport_contains("signed in: ChatGPT");
    ui.assert_viewport_not_contains("signed in: Codex");
}

#[test]
fn esc_on_settings_elicitation_cancels_it_and_keeps_the_overlay_open() {
    let mut ui = TestUi::new();

    ui.run_command("/settings");
    assert!(ui.app().has_modal());

    let response_rx = ui.elicit(url_elicitation("test", "https://example.com", "el-1"));

    ui.key(key(KeyCode::Esc));

    let response = ui.answer_to(response_rx);
    assert!(matches!(&response.action, ElicitationAction::Cancel));
    assert!(ui.app().has_modal(), "cancelling the request should leave the settings overlay open");

    ui.key(key(KeyCode::Esc));
    assert!(!ui.app().has_modal(), "the next Esc should close the settings overlay");
}

#[test]
fn oauth_url_prompt_is_shown_in_settings_overlay() {
    let (mut ui, _response_rx) = oauth_prompt(McpServerStatus::NeedsOAuth);

    assert_authenticates_mcp_server(&mut ui, "linear");
    ui.assert_viewport_contains("linear.app");
    ui.assert_viewport_contains("open browser");
    ui.assert_viewport_contains("linear");
}

#[test]
fn url_elicitation_enter_accepts_and_clears_settings_prompt() {
    let (mut ui, response_rx) = oauth_prompt(McpServerStatus::Authenticating);

    ui.key(key(KeyCode::Enter));

    assert_eq!(ui.opened_urls(), vec!["https://linear.app/oauth"], "Enter should open the OAuth URL");

    let response = ui.answer_to(response_rx);
    assert!(matches!(&response.action, ElicitationAction::Accept(_)));

    ui.assert_viewport_contains("Configuration");
    ui.assert_viewport_not_contains("open browser");
}

#[test]
fn form_elicitation_is_answered_inside_the_settings_overlay() {
    let (mut ui, response_rx) = token_prompt();

    ui.assert_viewport_contains("Paste an API token");

    ui.type_text("secret");
    ui.key(key(KeyCode::Enter));

    let response = ui.answer_to(response_rx);
    assert_eq!(accepted_content(&response)["token"], "secret");
    assert!(ui.app().has_modal(), "answering the request should leave the settings overlay open");
}

#[test]
fn form_elicitation_inside_settings_owns_the_terminal_cursor() -> Result<(), io::Error> {
    let (mut ui, _response_rx) = token_prompt();

    ui.type_text("secret");
    ui.draw();

    let buffer = ui.backend().buffer();
    let row = row_containing(buffer, "secret").ok_or_else(|| io::Error::other("token field"))?;
    let text = row_text(buffer, row);
    let column = text[..text.find("secret").ok_or_else(|| io::Error::other("token field"))?].width() + "secret".width();
    assert!(ui.backend().cursor_visible(), "the token field owns the cursor");
    assert_eq!(ui.backend().cursor_position(), Position::new(u16::try_from(column).map_err(io::Error::other)?, row));
    Ok(())
}

#[test]
fn server_status_updated_while_pane_open_refreshes() {
    let mut ui = TestUi::new();

    ui.acp_event(mcp_notification(vec![server_status_entry("a", McpServerStatus::Connected { tool_count: 1 })]));

    open_settings_row(&mut ui, "MCP Servers");

    ui.acp_event(mcp_notification(vec![server_status_entry(
        "a",
        McpServerStatus::Failed { error: "crash".to_string() },
    )]));

    ui.assert_viewport_contains("crash");
}

#[test]
fn provider_login_pane_lists_a_login_action_per_method() {
    let mut ui = provider_ui(&[("codex", "Codex"), ("other", "Other")]).build();

    open_settings_row(&mut ui, "Provider Logins");

    ui.assert_viewport_contains("Codex");
    ui.assert_viewport_contains("Other");
    ui.assert_viewport_contains("log in");
}

#[test]
fn esc_from_server_status_returns_to_menu() {
    let mut ui = TestUi::new();

    ui.acp_event(mcp_notification(vec![server_status_entry("a", McpServerStatus::Connected { tool_count: 1 })]));

    open_settings_row(&mut ui, "MCP Servers");
    ui.key(key(KeyCode::Esc));

    ui.assert_viewport_contains("MCP Servers: 1 connected");
}

#[test]
fn server_status_summary_updates_in_menu() {
    let mut ui = TestUi::with_dimensions(80, 24);

    ui.acp_event(mcp_notification(vec![
        server_status_entry("a", McpServerStatus::Connected { tool_count: 1 }),
        server_status_entry("b", McpServerStatus::Failed { error: "err".to_string() }),
    ]));

    ui.run_command("/settings");

    ui.assert_viewport_contains("MCP Servers: 1 connected, 1 failed");
}

#[test]
fn provider_login_summary_updates_in_menu_after_login() {
    let mut ui = provider_ui(&[("codex", "Codex")]).dimensions(80, 24).build();
    open_settings_row(&mut ui, "Provider Logins");
    ui.key(key(KeyCode::Enter));

    ui.answer::<Login>(Ok(acp::LoginAuthResponse::new()));
    ui.key(key(KeyCode::Esc));

    ui.assert_viewport_contains("Provider Logins: 1 logged in");
}

#[test]
fn server_status_pane_shows_headers_for_deferred_and_mixed_groups() {
    let github = server_status_entry("github", McpServerStatus::Connected { tool_count: 5 });
    let math = deferred_server_entry("math", McpServerStatus::Connected { tool_count: 3 });
    let linear = deferred_oauth_server("linear", McpServerStatus::NeedsOAuth);
    let slack = server_status_entry("slack", McpServerStatus::Failed { error: "err".into() });
    for (servers, headers) in [
        (vec![github.clone(), slack], &[][..]),
        (vec![math.clone(), linear.clone()], &["Deferred"][..]),
        (vec![github, math, linear], &["Model-visible", "Deferred"][..]),
    ] {
        let mut ui = TestUiBuilder::new().dimensions(40, 17).build();
        ui.acp_event(mcp_notification(servers));
        open_settings_row(&mut ui, "MCP Servers");
        let text = ui.viewport_text();
        for header in ["Model-visible", "Deferred"] {
            assert_eq!(text.contains(header), headers.contains(&header), "{header}:\n{text}");
        }
        if headers.len() == 2 {
            for name in ["github", "math", "linear"] {
                ui.assert_viewport_contains(name);
            }
        }
    }
}

#[test]
fn server_status_navigation_skips_headers_and_spacers() {
    let mut ui = TestUi::new();

    ui.acp_event(mcp_notification(vec![
        server_status_entry("github", McpServerStatus::Connected { tool_count: 5 }),
        deferred_server_entry("math", McpServerStatus::Connected { tool_count: 3 }),
        deferred_oauth_server("linear", McpServerStatus::NeedsOAuth),
    ]));

    open_settings_row(&mut ui, "MCP Servers");

    // First server: github (Model-visible section, row index 1)
    ui.key(key(KeyCode::Enter));
    assert_nothing_sent(&mut ui, "github is not OAuth, should be noop");

    // Move down once: should land on math (Deferred section, row index 4 - skipping Model-visible header)
    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Enter));
    assert_nothing_sent(&mut ui, "math is not OAuth, should be noop");

    // Move down once: should land on linear (Deferred section, row index 5)
    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Enter));
    assert_authenticates_mcp_server(&mut ui, "linear");

    // Move up: should go back to math, not land on Deferred header or Spacer
    ui.key(key(KeyCode::Up));
    ui.key(key(KeyCode::Enter));
    assert_nothing_sent(&mut ui, "math is not OAuth after wrap-up");

    // Move up again: should land back on github
    ui.key(key(KeyCode::Up));
    ui.key(key(KeyCode::Enter));
    assert_nothing_sent(&mut ui, "github is not OAuth after wrap-up");
}

#[test]
fn new_session_cancels_the_settings_elicitation_and_closes_the_overlay() {
    let mut ui = TestUi::new();
    ui.run_command("/clear");

    ui.run_command("/settings");
    assert!(ui.app().has_modal());

    let response_rx = ui.elicit(url_elicitation("test", "https://example.com", "el-new-session"));

    new_session_created(&mut ui, "new", vec![]);

    let response = ui.answer_to(response_rx);
    assert!(matches!(&response.action, ElicitationAction::Cancel));
    assert!(!ui.app().has_modal(), "a new session closes the settings overlay");
}

#[test]
fn server_status_update_entries_preserves_selection_across_group_boundaries() {
    let mut ui = TestUi::new();

    ui.acp_event(mcp_notification(vec![
        server_status_entry("github", McpServerStatus::Connected { tool_count: 5 }),
        deferred_oauth_server("linear", McpServerStatus::NeedsOAuth),
    ]));

    open_settings_row(&mut ui, "MCP Servers");

    // Navigate to linear (Deferred section, after header + spacer)
    ui.key(key(KeyCode::Down));

    // Send update that flips the grouping - github becomes deferred too, linear stays OAuth
    ui.acp_event(mcp_notification(vec![
        deferred_oauth_server("linear", McpServerStatus::NeedsOAuth),
        deferred_server_entry("github", McpServerStatus::Connected { tool_count: 5 }),
    ]));

    ui.key(key(KeyCode::Enter));
    assert_authenticates_mcp_server(&mut ui, "linear");
}

#[test]
fn settings_builtin_is_listed_in_command_picker() {
    let mut ui = TestUi::new();

    ui.key(key(KeyCode::Char('/')));
    assert!(ui.app().composer().completion().is_some());

    ui.assert_viewport_contains("/settings");
}

#[test]
fn settings_overlay_renders_borderless_chrome_over_only_the_modal_rectangle() -> Result<(), &'static str> {
    let mut ui = model_ui(select_option("model", "gpt-4o")).dimensions(40, 15).build();
    ui.run_command("/settings");

    let buffer = ui.viewport();
    let modal = buffer.area.centered(Constraint::Percentage(80), Constraint::Percentage(80));
    let covered: String = modal.positions().filter_map(|at| buffer.cell(at)).map(Cell::symbol).collect();
    assert!(!covered.contains(|c| "╭╮╰╯─│".contains(c)), "no border, no composer rule:\n{}", buffer_text(&buffer));
    let rule_row = row_containing(&buffer, "─").ok_or("the composer rule behind the modal")?;
    assert!((modal.top()..modal.bottom()).contains(&rule_row));
    for beside in [modal.x - 1, modal.right()] {
        assert_eq!(buffer.cell((beside, rule_row)).ok_or("beside the modal")?.symbol(), "─");
    }
    for (row, initial) in [(modal.y + 1, "C"), (modal.bottom() - 2, "E")] {
        let column =
            (modal.x..modal.right()).find(|&x| buffer.cell((x, row)).is_some_and(|cell| cell.symbol() == initial));
        assert_eq!(column, Some(modal.x + 2), "modal row {row}");
    }

    let accent = Theme::default().accent;
    let highlighted_row = (modal.top()..modal.bottom())
        .find(|&y| buffer.cell((modal.x + 2, y)).is_some_and(|cell| cell.bg == accent))
        .ok_or("the selected settings row should be highlighted")?;
    for x in [modal.x, modal.x + 1] {
        assert_eq!(buffer.cell((x, highlighted_row)).ok_or("modal cell")?.bg, accent);
    }
    Ok(())
}

#[test]
fn settings_overlay_clears_conversation_content_behind_it() {
    let mut ui = model_ui(select_option("model", "gpt-4o")).build();
    ui.submit("CHAT_CONTENT_MUST_NOT_SHOW_THROUGH_SETTINGS");
    ui.complete_prompt(acp::StopReason::EndTurn);

    ui.draw();

    ui.run_command("/settings");

    ui.assert_viewport_contains("Configuration");
    ui.assert_viewport_not_contains("CHAT_CONTENT_MUST_NOT_SHOW_THROUGH_SETTINGS");
}

#[test]
fn settings_selecting_option_emits_config_option() {
    let mut ui = model_ui(select("model", "Model", "gpt-4o", &[("gpt-4o", "GPT-4o"), ("claude", "Claude")])).build();

    open_settings_row(&mut ui, "Model");
    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Enter));

    assert_sets_config_option(&mut ui, "model", "claude");
}

#[test]
fn settings_multi_select_opens_the_model_selector_and_commits_toggles() {
    let models = choices(&[("anthropic:opus", "Anthropic / Opus"), ("anthropic:sonnet", "Anthropic / Sonnet")]);
    let mut ui = model_ui(model_picker("", models)).build();

    open_settings_row(&mut ui, "Model");
    ui.assert_viewport_contains("Model search");

    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Esc));
    assert_sets_config_option(&mut ui, "model", "anthropic:opus");
}

#[test]
fn model_selector_space_types_into_search_instead_of_toggling() {
    let mut ui =
        model_ui(model_picker("", choices(&[("anthropic:opus", "Opus"), ("anthropic:sonnet", "Sonnet")]))).build();
    open_settings_row(&mut ui, "Model");

    ui.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL));
    ui.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::ALT));
    ui.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::SUPER));

    ui.key(key(KeyCode::Char(' ')));
    let text = overlay_text(&mut ui);
    assert!(text.contains("Model search:  "), "space should enter the search query:\n{text}");
    assert!(!text.contains("[x]"), "space must not toggle a model:\n{text}");

    ui.key(key(KeyCode::Esc));
    assert_nothing_sent(&mut ui, "space only filtered the list, so closing commits nothing");
}

#[test]
fn settings_command_opens_the_overlay_and_keeps_typing_out_of_the_composer() {
    let mut ui = settings_with_model();
    assert!(ui.app().has_modal());

    ui.type_text("hello");

    assert_eq!(ui.app().composer().text(), "");
    assert_nothing_sent(&mut ui, "opening settings sends nothing");
    assert!(!sent_any_prompt(&mut ui), "the command is not a prompt");
}

#[test]
fn theme_picker_shows_the_default_and_returns_to_the_menu_on_selection() {
    let mut ui = settings_with_model();
    ui.key(key(KeyCode::Enter));
    ui.assert_viewport_contains("Theme search:");
    ui.assert_viewport_contains("Sage");

    ui.key(key(KeyCode::Enter));

    assert!(ui.app().has_modal(), "Overlay must stay open after theme selection");
    ui.assert_viewport_contains("Theme: Sage");
}

#[test]
fn listed_themes_appear_in_the_theme_picker() {
    let mut ui = TestUiBuilder::new().themes(&["dracula.json", "kanagawa.json"]).build();
    ui.run_command("/settings");

    ui.key(key(KeyCode::Enter));
    ui.type_text("dracula");
    let text = overlay_text(&mut ui);
    assert!(text.contains("dracula"), "theme picker should list dracula:\n{text}");
    for _ in 0..7 {
        ui.key(key(KeyCode::Backspace));
    }
    ui.type_text("kanagawa");
    let text = overlay_text(&mut ui);
    assert!(text.contains("kanagawa"), "theme picker should list kanagawa:\n{text}");
}

#[test]
fn theme_listing_replaces_the_theme_row_and_offers_files_that_cannot_be_loaded() {
    let mut ui = TestUi::new();
    ui.run_command("/settings");
    ui.deliver_host_result(HostCommandResult::ThemesListed(vec![ThemeFile {
        name: "broken.json".into(),
        theme: None,
    }]));
    let text = overlay_text(&mut ui);
    assert_eq!(text.matches("Theme:").count(), 1, "the theme row must be replaced, not duplicated:\n{text}");

    select_theme(&mut ui, "broken");
    assert_eq!(take_applied_theme(&mut ui).theme.selection_id(), "file:broken.json");
    ui.deliver_host_result(HostCommandResult::ThemeApplied(Err(ThemeApplicationError::Load(ThemeLoadError::Io(
        io::Error::new(io::ErrorKind::InvalidData, "not a theme"),
    )))));
    ui.key(key(KeyCode::Esc));
    ui.assert_conversation_contains("not a theme");
}

#[test]
fn invalid_startup_theme_is_visible_without_overwriting_the_selection() {
    let settings =
        UiSettings { theme: ThemeSettings::File { file: "../invalid.json".into() }, ..UiSettings::default() };
    let mut ui = TestUiBuilder::new().settings(settings).dimensions(120, 15).build();
    ui.assert_viewport_contains("Could not load selected theme");
    assert!(ui.applied_themes().is_empty(), "the unloadable selection must not be replaced and saved");
    assert_eq!(ui.app().theme().review().revision(), Theme::default().review().revision());
}

#[test]
fn failed_queued_theme_retains_the_last_successful_selection() -> Result<(), ThemeLoadError> {
    let mut ui = queued_theme_changes();
    let first = take_applied_theme(&mut ui);
    let theme = Theme::from_review(ReviewTheme::builtin("ayu-dark")?);
    ui.deliver_host_result(HostCommandResult::ThemeApplied(Ok((Box::new(first), theme.clone()))));
    let second = take_applied_theme(&mut ui);
    assert_eq!(second.theme.selection_id(), "file:second.json");
    ui.deliver_host_result(HostCommandResult::ThemeApplied(Err(ThemeApplicationError::Load(ThemeLoadError::Io(
        io::Error::new(io::ErrorKind::NotFound, "theme missing"),
    )))));
    let text = overlay_text(&mut ui);
    assert!(text.contains("Theme: first"), "{text}");
    assert_eq!(ui.app().theme().review().revision(), theme.review().revision());
    Ok(())
}

#[test]
fn malformed_theme_file_selections_are_rejected_during_deserialization() {
    for file in ["../escape.json", "/absolute.json", "old.tmTheme", "", "nested/file.json"] {
        let value = json!({ "source": "file", "file": file });
        assert!(serde_json::from_value::<ThemeSettings>(value).is_err(), "accepted {file:?}");
    }
}

#[test]
fn rapid_theme_changes_settle_on_the_newest_choice() {
    let mut ui = queued_theme_changes();

    settle_theme_tasks_newest_first(&mut ui);

    let text = overlay_text(&mut ui);
    assert!(
        text.contains("Theme: second"),
        "a theme change that finishes late must not undo the one the user made after it:\n{text}"
    );
}

#[test]
fn model_selector_provider_headings_do_not_take_a_step_and_scroll_with_the_focus() {
    let mut ui = model_ui(model_picker(
        "",
        choices(&[
            ("openai:gpt-4o", "OpenAI / GPT-4o"),
            ("openai:gpt-3.5", "OpenAI / GPT-3.5"),
            ("anthropic:opus", "Anthropic / Opus"),
            ("anthropic:sonnet", "Anthropic / Sonnet"),
            ("google:gemini", "Google / Gemini"),
            ("google:palm", "Google / PaLM"),
        ]),
    ))
    .dimensions(40, 20)
    .build();

    open_settings_row(&mut ui, "Model");
    for label in ["OpenAI", "GPT-4o", "GPT-3.5"] {
        ui.assert_viewport_contains(label);
    }

    for (steps, labels) in [(2, &["Anthropic", "Opus"][..]), (1, &["Sonnet"][..]), (2, &["Google", "PaLM"][..])] {
        for _ in 0..steps {
            ui.key(key(KeyCode::Down));
        }
        for label in labels {
            ui.assert_viewport_contains(label);
        }
    }
    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Esc));
    assert_sets_config_option(&mut ui, "model", "google:palm");
}

#[test]
fn model_selector_skips_disabled_models_and_scrolls_to_the_end() {
    let options: Vec<_> = (0..15)
        .map(|index| {
            let option = acp::SessionConfigSelectOption::new(
                format!("provider:model-{index:02}"),
                format!("Provider / Model {index:02}"),
            );
            if index == 5 { option.description("Unavailable: missing credentials") } else { option }
        })
        .collect();
    let mut ui = model_ui(model_picker("", options)).build();

    open_settings_row(&mut ui, "Model");
    for _ in 0..13 {
        ui.key(key(KeyCode::Down));
    }

    ui.assert_viewport_contains("Model 14");

    ui.key(key(KeyCode::Down));
    ui.assert_viewport_contains("Model 14");
}

#[test]
fn settings_menu_lists_the_theme_then_each_option_with_its_current_value() {
    let text = settings_menu_text(vec![
        model_select("claude", &[("gpt-4o", "GPT-4o"), ("claude", "Claude")]),
        mode_select("code", &[("code", "Code"), ("chat", "Chat")]),
    ]);

    assert_eq!(menu_rows(&text), ["Theme: Sage", "Model: Claude", "Mode: Code", "MCP Servers: none"], "{text}");
}

#[test]
fn settings_menu_hides_reasoning_and_empty_options() {
    for (option, hidden) in [
        (thought_level_select("high", &[("low", "Low"), ("high", "High")]), "Reasoning"),
        (select("empty", "Empty", "", &[]), "Empty"),
    ] {
        let text = settings_menu_text(vec![model_select("gpt-4o", &[("gpt-4o", "GPT-4o")]), option]);
        assert!(text.contains("Model"), "menu should still show model:\n{text}");
        assert!(!text.contains(hidden), "{hidden} should not be its own row:\n{text}");
    }
}

#[test]
fn settings_menu_shows_every_selected_model_for_a_multi_select() {
    let text = settings_menu_text(vec![model_picker(
        "anthropic:opus,anthropic:sonnet",
        choices(&[("anthropic:opus", "Opus"), ("anthropic:sonnet", "Sonnet")]),
    )]);

    assert!(text.contains("Opus, Sonnet"), "menu should name both selected models:\n{text}");
}

#[test]
fn settings_menu_derives_the_model_label_after_local_changes() {
    let models = choices(&[("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")]);
    let mut ui = model_ui(model_picker("opus,sonnet", models)).dimensions(80, 24).build();
    ui.run_command("/settings");

    for (toggled, label) in [(&["opus", "haiku"][..], "Model: Haiku, Sonnet"), (&["sonnet"][..], "Model: Haiku")] {
        ui.click_text("Model:");
        for model in toggled {
            ui.type_text(model);
            ui.key(key(KeyCode::Enter));
            for _ in model.chars() {
                ui.key(key(KeyCode::Backspace));
            }
        }
        ui.key(key(KeyCode::Esc));
        let text = ui.viewport_text();
        assert!(menu_rows(&text).contains(&label), "expected {label:?}:\n{text}");
    }
}

#[test]
fn settings_menu_selection_wraps() {
    let mut ui = model_ui(model_select("a", &[("a", "A")])).build();
    ui.run_command("/settings");

    // Rows run Theme, Model, MCP Servers. Up from the first wraps to the last,
    // so Enter opens the server pane rather than the theme picker.
    ui.key(key(KeyCode::Up));
    ui.key(key(KeyCode::Enter));

    let text = overlay_text(&mut ui);
    assert!(text.contains("no MCP servers configured"), "Up from the first row should wrap to the last:\n{text}");
}

#[test]
fn settings_overlay_renders_placeholder_when_the_terminal_is_tiny() {
    let mut ui = model_ui(model_select("a", &[("a", "A")])).build();
    ui.run_command("/settings");

    ui.resize(5, 4);

    ui.assert_viewport_contains("term");
}

#[test]
fn settings_picker_filters_by_typed_query() {
    let mut ui = model_ui(select(
        "model",
        "Model",
        "gpt-4o",
        &[("gpt-4o", "GPT-4o"), ("claude", "Claude"), ("gemini", "Gemini")],
    ))
    .build();
    open_settings_row(&mut ui, "Model");

    ui.type_text("clau");

    let text = overlay_text(&mut ui);
    assert!(text.contains("Claude"), "the match should stay:\n{text}");
    assert!(!text.contains("Gemini"), "non-matches should be filtered out:\n{text}");
}

#[test]
fn settings_picker_shows_unavailable_options_with_their_reason() {
    let unavailable = acp::SessionConfigSelectOption::new("claude", "Claude").description("Unavailable: no API key");
    let option = acp::SessionConfigOption::select(
        "model",
        "Model",
        "gpt-4o",
        vec![acp::SessionConfigSelectOption::new("gpt-4o", "GPT-4o"), unavailable],
    );
    let mut ui = model_ui(option).build();
    open_settings_row(&mut ui, "Model");

    let text = overlay_text(&mut ui);
    assert!(text.contains("Claude"), "an unavailable option is still listed:\n{text}");

    // Down skips it, so confirming cannot select it.
    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Enter));
    assert_nothing_sent(&mut ui, "an unavailable option must not be selectable");
}

#[test]
fn settings_picker_esc_returns_to_the_menu_without_changing_anything() {
    let mut ui = two_model_picker();
    ui.key(key(KeyCode::Down));

    ui.key(key(KeyCode::Esc));

    assert_nothing_sent(&mut ui, "backing out must not commit the focused value");
    assert!(ui.app().has_modal(), "Esc should leave the pane, not the overlay");
    let text = overlay_text(&mut ui);
    assert!(text.contains("Model: A"), "the menu should still show the unchanged value:\n{text}");
}

#[test]
fn settings_picker_confirming_the_current_value_sends_nothing() {
    let mut ui = two_model_picker();

    ui.key(key(KeyCode::Enter));

    assert_nothing_sent(&mut ui, "re-picking the current value is not a change");
}

#[test]
fn settings_picker_confirm_updates_the_menu_immediately() {
    let mut ui = two_model_picker();
    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Enter));

    let text = overlay_text(&mut ui);
    assert!(text.contains("Model: B"), "the menu should not wait for the agent round-trip:\n{text}");
}

#[test]
fn model_selector_shows_capability_tags_and_provider_stripped_names() {
    let option = model_picker(
        "",
        vec![model_choice(
            "anthropic:opus",
            "Anthropic / Opus",
            SelectOptionMeta { supports_image: Some(true), ..Default::default() },
        )],
    );
    let mut ui = model_selector_ui(option);

    let text = overlay_text(&mut ui);
    assert!(text.contains("Anthropic"), "should show the provider heading:\n{text}");
    assert!(text.contains("Opus"), "should list the model:\n{text}");
    assert!(!text.contains("Anthropic / Opus"), "the provider prefix is redundant per row:\n{text}");
    assert!(text.contains("img"), "should tag image support:\n{text}");
}

#[test]
fn model_selector_provider_headings_have_a_blank_row_above() {
    let models = [
        ("openai:gpt-4o", "OpenAI / GPT-4o"),
        ("openai:gpt-3.5", "OpenAI / GPT-3.5"),
        ("anthropic:opus", "Anthropic / Opus"),
    ];
    let mut ui = model_selector_ui(model_picker("", choices(&models)));

    for (query, provider) in [("", "OpenAI"), ("anthropic", "Anthropic")] {
        ui.type_text(query);
        let text = overlay_text(&mut ui);
        let lines: Vec<_> = text.lines().collect();
        let heading = lines.iter().position(|line| line.contains(provider));
        assert!(
            heading.is_some_and(|index| index > 0 && is_blank(lines[index - 1])),
            "expected space above {provider}:\n{text}"
        );
    }
}

#[test]
fn model_selector_groups_collapsed_unavailable_providers_under_one_heading() {
    let collapsed = acp::SessionConfigSelectOption::new("__unavailable:bedrock", "Bedrock (5 models)")
        .description("Unavailable: set AWS_BEARER_TOKEN_BEDROCK");
    let option =
        model_picker("", vec![collapsed, acp::SessionConfigSelectOption::new("openai:gpt-4o", "OpenAI / GPT-4o")]);
    let mut ui = model_selector_ui(option);
    ui.type_text("bedrock");

    let text = overlay_text(&mut ui);
    assert!(text.contains("Unavailable"), "collapsed providers should share an Unavailable heading:\n{text}");
    assert!(!text.contains("_unavailable"), "the value prefix is not a heading:\n{text}");
    assert!(text.contains("Bedrock (5 models)"), "the collapsed row should stay:\n{text}");
}

#[test]
fn model_selector_has_no_column_title_row() {
    let mut ui = model_selector_ui(model_picker("", choices(&[("anthropic:opus", "Anthropic / Opus")])));

    let text = overlay_text(&mut ui);
    for column in ["Effort", "Capabilities", "Status"] {
        assert!(!text.contains(column), "the {column} column title should be gone:\n{text}");
    }
}

#[test]
fn model_selector_header_labels_are_dimmer_than_the_text_they_label() -> Result<(), &'static str> {
    let mut ui = model_selector_ui(model_picker("anthropic:opus", choices(&[("anthropic:opus", "Anthropic / Opus")])));
    ui.type_text("op");
    ui.resize(80, 24);
    ui.draw();

    let buffer = ui.backend().buffer().clone();
    let theme = Theme::default();
    for (label, value) in [("Model search:", "op"), ("Selected:", "Opus")] {
        let row = row_containing(&buffer, label).ok_or(label)?;
        assert_eq!(cell_fg(&buffer, row, label), Some(theme.text_secondary), "{label}");
        assert_eq!(cell_fg(&buffer, row, value), Some(theme.text_primary), "{value}");
    }
    Ok(())
}

#[test]
fn model_selector_strips_colon_separated_provider_prefixes() {
    let mut ui = model_selector_ui(model_picker("", choices(&[("deepseek:v3", "DeepSeek: DeepSeek-V3")])));

    let text = overlay_text(&mut ui);
    assert!(
        text.lines().any(|line| line.trim() == "DeepSeek"),
        "the provider display name should be the heading:\n{text}"
    );
    assert!(text.contains("DeepSeek-V3"), "the model row should keep the model name:\n{text}");
    assert!(!text.contains("DeepSeek: DeepSeek-V3"), "the prefix is redundant under its heading:\n{text}");
}

#[test]
fn model_selector_uses_acp_groups_as_provider_headings() {
    let mut ui = model_selector_ui(model_picker(
        "",
        vec![
            option_group("Anthropic", choices(&[("anthropic:opus", "Opus"), ("anthropic:sonnet", "Sonnet")])),
            option_group("OpenAI", choices(&[("openai:gpt", "GPT")])),
        ],
    ));

    for (query, labels) in [("", &["Anthropic", "Opus", "Sonnet", "OpenAI"][..]), ("openai", &["OpenAI", "GPT"][..])] {
        ui.type_text(query);
        let text = ui.viewport_text();
        let positions: Vec<_> = labels.iter().filter_map(|label| text.find(label)).collect();
        assert_eq!(positions.len(), labels.len(), "expected {labels:?}:\n{text}");
        assert!(positions.is_sorted(), "expected {labels:?} in order:\n{text}");
    }
}

#[test]
fn model_selector_shows_reasoning_bar_on_the_focused_row() -> Result<(), &'static str> {
    let with_reasoning = model_choice(
        "anthropic:opus",
        "Anthropic / Opus",
        SelectOptionMeta {
            reasoning_levels: vec![ReasoningEffort::Low, ReasoningEffort::Medium, ReasoningEffort::High],
            supports_image: Some(true),
            ..Default::default()
        },
    );
    let plain = model_choice(
        "deepseek:chat",
        "DeepSeek / Chat",
        SelectOptionMeta { supports_image: Some(true), ..Default::default() },
    );
    let option = model_picker("", vec![with_reasoning, plain]);
    let mut ui = model_selector_ui(option);

    let text = ui.viewport_text();
    assert!(text.contains("default [···]"), "the focused reasoning model should show the effort bar inline:\n{text}");
    assert_capability_columns_align(&text);
    let capability_column = capability_column_for(&text, "Opus").ok_or("Opus image capability")?;

    ui.key(key(KeyCode::Tab));
    let text = ui.viewport_text();
    assert!(text.contains("low [■··]"), "the bar should track the cycled effort:\n{text}");
    assert_capability_columns_align(&text);
    assert_eq!(
        text.matches("[").count(),
        text.matches("low [■··]").count() + text.matches("[ ] ").count(),
        "only the focused row should carry a reasoning bar:\n{text}"
    );

    ui.key(key(KeyCode::Down));
    let text = ui.viewport_text();
    assert!(!text.contains('■'), "a model without reasoning levels shows no bar:\n{text}");
    assert_eq!(
        capability_column_for(&text, "Opus"),
        Some(capability_column),
        "columns must not move with focus:\n{text}"
    );
    Ok(())
}

#[test]
fn model_selector_requires_explicit_choice_when_disabled_is_incompatible() {
    let off_model = model_choice(
        "anthropic:opus",
        "Anthropic / Opus",
        SelectOptionMeta {
            reasoning_levels: vec![ReasoningEffort::Disabled, ReasoningEffort::High],
            ..Default::default()
        },
    );
    let mandatory = model_choice(
        "codex:gpt",
        "Codex / GPT",
        SelectOptionMeta { reasoning_levels: vec![ReasoningEffort::High], ..Default::default() },
    );
    let mut ui = TestUiBuilder::new()
        .session(|session| {
            session.config_options(vec![
                model_picker("anthropic:opus", vec![off_model, mandatory]),
                reasoning_option("disabled", &["default", "disabled", "high"]),
            ])
        })
        .build();
    open_settings_row(&mut ui, "Model");
    ui.assert_viewport_contains("disabled [·]");
    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Esc));
    assert_nothing_sent(&mut ui, "incompatible Disabled must not commit");
    ui.assert_viewport_contains("Cannot disable reasoning");
    ui.key(key(KeyCode::Tab));
    ui.key(key(KeyCode::Esc));
    assert_sets_config_option(&mut ui, "reasoning_effort", "default");
}

#[test]
fn model_selector_does_not_commit_reasoning_when_only_focus_moves() {
    let reasoning_model = model_choice(
        "anthropic:opus",
        "Anthropic / Opus",
        SelectOptionMeta {
            reasoning_levels: vec![ReasoningEffort::Low, ReasoningEffort::Medium, ReasoningEffort::High],
            ..Default::default()
        },
    );
    let plain_model = model_choice("deepseek:chat", "DeepSeek / Chat", SelectOptionMeta::default());
    let mut ui = TestUiBuilder::new()
        .session(|session| {
            session.config_options(vec![
                model_picker("anthropic:opus", vec![reasoning_model, plain_model]),
                reasoning_option("high", &["low", "medium", "high"]),
            ])
        })
        .build();
    open_settings_row(&mut ui, "Model");

    ui.key(key(KeyCode::Down));
    ui.key(key(KeyCode::Esc));

    assert_nothing_sent(&mut ui, "moving focus without selecting a model must not commit reasoning");
}

#[test]
fn model_selector_toggling_twice_leaves_nothing_to_commit() {
    let mut ui = model_ui(model_picker("", choices(&[("anthropic:opus", "Opus")]))).build();
    open_settings_row(&mut ui, "Model");

    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Esc));

    assert_nothing_sent(&mut ui, "toggling back to the original selection is not a change");
}

#[test]
fn model_selector_preselects_the_current_value() {
    let mut ui = model_ui(model_picker(
        "anthropic:opus,anthropic:sonnet",
        choices(&[("anthropic:opus", "Opus"), ("anthropic:sonnet", "Sonnet")]),
    ))
    .build();
    open_settings_row(&mut ui, "Model");

    ui.key(key(KeyCode::Esc));

    assert_nothing_sent(&mut ui, "closing without edits changes nothing");
}

#[test]
fn model_selector_toggles_only_what_the_query_left_visible() {
    let mut ui = model_ui(model_picker(
        "",
        choices(&[("anthropic:opus", "Opus"), ("openai:gpt-4o", "GPT-4o"), ("google:gemini", "Gemini")]),
    ))
    .build();
    open_settings_row(&mut ui, "Model");

    ui.type_text("gpt");
    ui.key(key(KeyCode::Enter));
    ui.key(key(KeyCode::Esc));

    assert_sets_config_option(&mut ui, "model", "openai:gpt-4o");
}

#[test]
fn config_option_update_refreshes_the_rows_in_place_and_keeps_the_selection() {
    let mut ui = model_ui(model_select("a", &[("a", "A")])).build();
    ui.run_command("/settings");
    ui.key(key(KeyCode::Down));

    ui.acp_event(config_update(vec![
        mode_select("code", &[("code", "Code")]),
        model_select("b", &[("a", "A"), ("b", "B")]),
    ]));

    let text = overlay_text(&mut ui);
    ui.key(key(KeyCode::Enter));
    let opened = overlay_text(&mut ui);
    assert_eq!(
        (menu_rows(&text), opened.contains("Model search:")),
        (vec!["Theme: Sage", "Mode: Code", "Model: B", "MCP Servers: none"], true),
        "{text}\nEnter opened:\n{opened}"
    );
}

#[test]
fn configured_keybinding_replaces_the_default_and_an_unparseable_one_keeps_it() {
    let chord = |code, modifiers| KeyEvent::new(code, modifiers);
    let default = ctrl('g');
    for (text, opens, ignored) in [
        ("ctrl+d", ctrl('d'), default),
        ("Ctrl+Shift+p", chord(KeyCode::Char('p'), KeyModifiers::CONTROL | KeyModifiers::SHIFT), ctrl('p')),
        ("shift+backtab", chord(KeyCode::BackTab, KeyModifiers::SHIFT), default),
        ("esc", key(KeyCode::Esc), chord(KeyCode::Esc, KeyModifiers::ALT)),
        ("f5", key(KeyCode::F(5)), default),
        ("@", key(KeyCode::Char('@')), default),
        ("ctrl+", default, chord(KeyCode::Char('g'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)),
        ("bogus+x", default, key(KeyCode::Char('x'))),
        ("not a key at all", default, key(KeyCode::Char('n'))),
    ] {
        let settings = UiSettings {
            keybindings: BTreeMap::from([(KeyAction::ToggleGitDiff, text.to_string())]),
            ..UiSettings::default()
        };
        let mut ui = TestUiBuilder::new().settings(settings).build();

        ui.key(ignored);
        ui.assert_viewport_not_contains("Git Diff");
        ui.key(opens);
        ui.assert_viewport_contains("Git Diff");
        ui.key(ignored);
        ui.assert_viewport_contains("Git Diff");
        ui.key(opens);
        ui.assert_viewport_not_contains("Git Diff");
    }
}

#[test]
fn configured_picker_bindings_fire_on_chords() {
    let settings = UiSettings {
        keybindings: BTreeMap::from([
            (KeyAction::OpenCommandPicker, "ctrl+p".to_string()),
            (KeyAction::OpenFilePicker, "ctrl+f".to_string()),
        ]),
        ..UiSettings::default()
    };
    let mut ui = TestUiBuilder::new()
        .session(|session| session.working_dir("/workspace"))
        .git(FakeGit::new("/workspace"))
        .settings(settings)
        .build();

    ui.key(ctrl('p'));
    assert!(ui.app().composer().completion().is_some(), "a configured chord must open the command picker");
    ui.key(key(KeyCode::Esc));

    ui.key(ctrl('f'));
    assert!(ui.app().composer().completion().is_some(), "a configured chord must open the file picker");
    ui.assert_viewport_contains("no matching files");
}

#[test]
fn command_picker_still_opens_on_a_typed_slash_with_text_present() {
    let mut ui = TestUi::new();

    ui.type_text("see ");
    ui.key(key(KeyCode::Char('/')));
    assert!(ui.app().composer().completion().is_none(), "a slash inside text must not open the command picker");
    assert_eq!(ui.app().composer().text(), "see /");

    for _ in 0..5 {
        ui.key(key(KeyCode::Backspace));
    }
    ui.key(key(KeyCode::Char('/')));
    assert!(ui.app().composer().completion().is_some(), "a slash on an empty composer must open the command picker");
    assert_eq!(ui.app().composer().text(), "/");
}

#[test]
fn launcher_defaults_fill_only_missing_status_line_fields() {
    let settings = UiSettings {
        status_line: Some(StatusLineSettings {
            separator: Some(" | ".to_string()),
            left: None,
            right: Some(Vec::new()),
        }),
        ..UiSettings::default()
    };
    let defaults =
        StatusLineSettings { separator: Some(" · ".to_string()), left: Some(vec![GitRef]), right: Some(vec![Agent]) };

    assert_eq!(
        settings.with_default_status_line(defaults).status_line,
        Some(StatusLineSettings { separator: Some(" | ".into()), left: Some(vec![GitRef]), right: Some(Vec::new()) })
    );
}

#[test]
fn tagged_and_shorthand_segments_preserve_other_settings() -> serde_json::Result<()> {
    let tagged = json!({
        "left": [{"type": "cwd"}, {"type": "gitRef"}],
        "right": [{"type": "agent"}, {"type": "model", "maxWidth": 32}]
    });
    let mixed = json!({"left": ["cwd", "gitRef"], "right": ["agent", {"type": "model", "maxWidth": 32}]});
    let expected = StatusLineSettings {
        left: Some(vec![Cwd { max_width: None }, GitRef]),
        right: Some(vec![Agent, Model { max_width: Some(32) }]),
        ..Default::default()
    };
    for status_line in [&tagged, &mixed] {
        let settings: UiSettings = serde_json::from_value(json!({
            "contentPadding": 4,
            "theme": {"source": "file", "file": "nord.json"},
            "statusLine": status_line
        }))?;
        assert_eq!(settings.content_padding, Some(4));
        assert_eq!(settings.theme, ThemeSettings::File { file: "nord.json".into() });
        assert_eq!(settings.status_line.as_ref(), Some(&expected), "{status_line}");
        assert_eq!(serde_json::to_value(settings.status_line)?, tagged);
    }
    Ok(())
}

#[test]
fn status_line_preserves_segment_options_and_omits_missing_fields() -> serde_json::Result<()> {
    for (wire, expected) in [
        (
            json!({"left": [{"type": "cwd"}, {"type": "gitRef"}]}),
            StatusLineSettings { left: Some(vec![Cwd { max_width: None }, GitRef]), ..Default::default() },
        ),
        (
            json!({"right": [{"type": "cwd", "maxWidth": 30}]}),
            StatusLineSettings { right: Some(vec![Cwd { max_width: Some(30) }]), ..Default::default() },
        ),
        (
            json!({"left": [{"type": "text", "value": "hello", "style": "warning"}]}),
            StatusLineSettings {
                left: Some(vec![Text { value: "hello".into(), style: Some(StatusLineStyle::Warning) }]),
                ..Default::default()
            },
        ),
    ] {
        let settings: UiSettings = serde_json::from_value(json!({"statusLine": wire}))?;
        assert_eq!(settings.status_line, Some(expected), "{wire}");
        assert_eq!(serde_json::to_value(settings.status_line)?, wire);
    }
    Ok(())
}

#[test]
fn rejects_unknown_status_line_fields_and_invalid_styles() {
    for (wire, expected) in [
        (json!({"left": [{"type": "cwd"}], "unknownField": true}), &["unknown field"][..]),
        (json!({"left": [{"type": "cwd", "maxWidth": 30, "foo": 42}]}), &["unknown field", "did not match"]),
        (
            json!({"left": [{"type": "text", "value": "hi", "style": "notARealStyle"}]}),
            &["unknown variant", "did not match"],
        ),
    ] {
        let Err(error) = serde_json::from_value::<UiSettings>(json!({"statusLine": wire})) else {
            panic!("accepted {wire}");
        };
        let message = error.to_string();
        assert!(expected.iter().any(|part| message.contains(part)), "{wire}: {message}");
    }
}

fn server_status_entry(name: &str, status: McpServerStatus) -> McpServerStatusEntry {
    McpServerStatusEntry::new(name, status)
}

fn oauth_server(name: &str, status: McpServerStatus) -> McpServerStatusEntry {
    McpServerStatusEntry::new(name, status).with_auth_capability(McpServerAuthCapability::OAuth)
}

fn auth_method(id: &str, name: &str) -> acp::AuthMethod {
    acp::AuthMethod::Agent(acp::AuthMethodAgent::new(id.to_string(), name))
}

fn signed_in(labels: &[&str]) -> acp::AuthStatusResponse {
    let accounts = labels.iter().map(|label| acp::AuthAccount::new(*label)).collect();
    acp::AuthStatusResponse::new(acp::AuthState::Authenticated).accounts(accounts)
}

/// Walks settings down to the MCP servers pane and authenticates the selected
/// server: the flow that makes the agent hand back an OAuth URL.
fn authenticate_selected_oauth_server(ui: &mut TestUi) {
    open_settings_row(ui, "MCP Servers");
    ui.key(key(KeyCode::Enter));
}

fn deferred_server_entry(name: &str, status: McpServerStatus) -> McpServerStatusEntry {
    McpServerStatusEntry::new(name, status).with_deferred_tools(true)
}

fn deferred_oauth_server(name: &str, status: McpServerStatus) -> McpServerStatusEntry {
    McpServerStatusEntry::new(name, status)
        .with_deferred_tools(true)
        .with_auth_capability(McpServerAuthCapability::OAuth)
}

/// Opens the settings overlay with `options` and returns what the menu draws.
fn settings_menu_text(options: Vec<acp::SessionConfigOption>) -> String {
    let mut ui = TestUiBuilder::new().session(|session| session.config_options(options)).build();
    ui.run_command("/settings");
    overlay_text(&mut ui)
}

fn menu_rows(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|line| line.contains(": ")).collect()
}

fn assert_nothing_sent(ui: &mut TestUi, message: &str) {
    assert!(
        ui.agent().received::<acp::SetSessionConfigOptionRequest>().try_recv().is_err(),
        "{message}: a setting changed"
    );
    assert!(ui.agent().received::<McpRequest>().try_recv().is_err(), "{message}: a server was authenticated");
    assert!(
        ui.agent().received::<acp::LoginAuthRequest>().try_recv().is_err(),
        "{message}: a provider was authenticated"
    );
    assert!(ui.applied_themes().is_empty(), "{message}: a theme was applied");
}

/// Opens the Theme picker (the first menu entry), filters it down to `name`, and
/// confirms.
fn select_theme(ui: &mut TestUi, name: &str) {
    ui.key(key(KeyCode::Enter));
    ui.type_text(name);
    ui.key(key(KeyCode::Enter));
}

/// Runs the queued theme work, handing each batch of results back newest first —
/// the order two saves racing on the runtime can finish in.
fn settle_theme_tasks_newest_first(ui: &mut TestUi) {
    loop {
        let batch = ui.applied_themes();
        if batch.is_empty() {
            return;
        }
        for settings in batch.into_iter().rev() {
            ui.deliver_host_result(HostCommandResult::ThemeApplied(Ok((Box::new(settings), Theme::default()))));
        }
    }
}

/// Draws the open overlay at a generous size and returns what it renders.
fn overlay_text(ui: &mut TestUi) -> String {
    ui.resize(80, 24);
    ui.viewport_text()
}

fn model_selector_ui(option: acp::SessionConfigOption) -> TestUi {
    let mut ui = model_ui(option).dimensions(100, 40).build();
    open_settings_row(&mut ui, "Model");
    ui
}

fn capability_column_for(text: &str, model: &str) -> Option<usize> {
    let line = text.lines().find(|line| line.contains(model))?;
    Some(line.split_once("img")?.0.chars().count())
}

fn cell_fg(buffer: &Buffer, row: u16, needle: &str) -> Option<Color> {
    row_cells(buffer, row).get(row_text(buffer, row).find(needle)?).map(|cell| cell.fg)
}

fn is_blank(line: &str) -> bool {
    line.trim_matches(|c: char| c.is_whitespace() || "▲▼█│".contains(c)).is_empty()
}

fn assert_capability_columns_align(text: &str) {
    let columns: Vec<usize> =
        text.lines().filter_map(|line| line.split_once("img")).map(|(prefix, _)| prefix.chars().count()).collect();
    assert!(columns.len() >= 2, "expected at least two tagged rows:\n{text}");
    let column = columns[0];
    assert!(columns.iter().all(|&found| found == column), "capability columns should line up across rows:\n{text}");
}

fn settings_with_model() -> TestUi {
    let mut ui = model_ui(select_option("model", "gpt-4o")).build();
    ui.run_command("/settings");
    ui
}

fn two_model_picker() -> TestUi {
    let mut ui = model_ui(model_select("a", &[("a", "A"), ("b", "B")])).build();
    open_settings_row(&mut ui, "Model");
    ui
}

fn model_ui(option: acp::SessionConfigOption) -> TestUiBuilder {
    TestUiBuilder::new().session(|session| session.config_options(vec![option]))
}

fn provider_ui(methods: &[(&str, &str)]) -> TestUiBuilder {
    TestUiBuilder::new()
        .session(|session| session.auth_methods(methods.iter().map(|&(id, name)| auth_method(id, name)).collect()))
}

fn token_prompt() -> (TestUi, ElicitationReply) {
    let mut ui = TestUiBuilder::new().dimensions(80, 30).build();
    ui.run_command("/settings");
    let schema = ElicitationSchema::new().property("token", StringPropertySchema::new(), true);
    let reply = ui.elicit(form_elicitation("linear", "Paste an API token", schema));
    (ui, reply)
}

fn oauth_prompt(status: McpServerStatus) -> (TestUi, ElicitationReply) {
    let mut ui = TestUiBuilder::new().dimensions(80, 30).build();
    ui.acp_event(mcp_notification(vec![oauth_server("linear", status)]));
    authenticate_selected_oauth_server(&mut ui);
    let reply = ui.elicit(url_elicitation("linear", "https://linear.app/oauth", "aether-oauth"));
    (ui, reply)
}

fn queued_theme_changes() -> TestUi {
    let mut ui = TestUiBuilder::new().themes(&["first.json", "second.json"]).build();
    ui.run_command("/settings");
    select_theme(&mut ui, "first");
    select_theme(&mut ui, "second");
    ui
}

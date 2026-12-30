use super::support::*;
use foxfire_acp::aether::PromptSearchParams;
use std::{env, iter};
use tokio::sync::mpsc::error::TryRecvError;

#[test]
fn remote_prompt_search_keeps_server_paths_and_accepts_results() {
    let cwd = env::var_os("HOME").map_or_else(|| "/server".into(), PathBuf::from);
    let mut ui =
        TestUiBuilder::new().session(|session| session.remote_workspace().prompt_search()).dimensions(160, 24).build();
    search(&mut ui, "h", vec![PromptSearchResult { cwd: cwd.clone(), ..prompt_search_hit("hello world", 0, 1) }]);
    ui.assert_viewport_contains(&cwd.display().to_string());
    ui.key(key(KeyCode::Enter));
    assert_eq!(ui.app().composer().text(), "hello world");
    ui.key(key(KeyCode::Enter));
    assert_eq!(prompt_text(&sent_prompt(&mut ui)), Some("hello world"));
}

#[test]
fn ctrl_r_opens_prompt_search_only_when_the_agent_supports_it() {
    for (mut ui, opens) in [(TestUi::new(), false), (searchable(), true)] {
        ui.type_text("draft");
        ui.key(ctrl('r'));
        assert_eq!(ui.app().composer().prompt_search().is_some(), opens);
        assert_eq!(ui.app().composer().text(), "draft");
    }
}

#[test]
fn prompt_search_shows_the_query_and_the_state_of_the_search() {
    for (query, results, shown) in [
        ("", None, "type to search prompt history"),
        ("h", None, "searching"),
        ("ñ", None, "searching"),
        ("h", Some(vec![prompt_search_hit("hello world", 0, 1)]), "hello world"),
        ("zzz", Some(vec![]), "no matching prompts"),
    ] {
        let mut ui = searchable();
        start_search(&mut ui, query);
        if let Some(results) = results {
            answer_search(&mut ui, query, Ok(prompt_search_response(query, results)));
        }

        ui.assert_viewport_contains(&format!("history search: {query}"));
        ui.assert_viewport_contains(shown);
    }
}

#[test]
fn prompt_search_failure_is_shown_in_the_open_picker() {
    let mut ui = TestUiBuilder::new().session(SessionCoreConfigBuilder::prompt_search).dimensions(80, 15).build();
    start_search(&mut ui, "h");
    answer_search(&mut ui, "h", Err(agent_error("connection refused")));

    ui.assert_viewport_contains("error: ACP protocol error: connection refused");
    assert!(ui.app().composer().prompt_search().is_some(), "picker must remain open");
    assert!(ui.app().exit_result().is_none(), "app must remain interactive");
}

#[test]
fn closing_prompt_search_without_a_choice_restores_the_draft() {
    for (draft, found, close) in [
        ("draft", Some(("zzz", vec![])), KeyCode::Enter),
        ("original draft", Some(("h", vec![prompt_search_hit("hello world", 0, 5)])), KeyCode::Esc),
        ("line1\nline2", None, KeyCode::Esc),
    ] {
        let mut ui = searchable();
        ui.paste(draft);
        match found {
            Some((query, results)) => search(&mut ui, query, results),
            None => ui.key(ctrl('r')),
        }

        ui.key(key(close));

        assert!(ui.app().composer().prompt_search().is_none());
        assert_eq!(ui.app().composer().text(), draft);
    }
}

#[test]
fn prompt_search_up_and_down_preview_the_selected_result() {
    let mut ui = searchable();
    search(&mut ui, "h", vec![prompt_search_hit("hello", 0, 1), prompt_search_hit("hey", 0, 1)]);
    assert_eq!(ui.app().composer().text(), "hello");

    ui.key(key(KeyCode::Down));
    assert_eq!(ui.app().composer().text(), "hey");

    ui.key(key(KeyCode::Up));
    assert_eq!(ui.app().composer().text(), "hello");
}

#[test]
fn prompt_search_result_replacement_resets_selection_to_first() {
    let mut app = searchable();
    search(&mut app, "h", vec![prompt_search_hit("first result", 0, 1), prompt_search_hit("second result", 0, 1)]);
    app.key(key(KeyCode::Down));
    app.key(key(KeyCode::Backspace));
    app.type_text("h");

    answer_search(
        &mut app,
        "h",
        Ok(prompt_search_response(
            "h",
            vec![prompt_search_hit("replacement first", 0, 1), prompt_search_hit("replacement second", 0, 1)],
        )),
    );
    app.key(key(KeyCode::Enter));

    assert_eq!(app.app().composer().text(), "replacement first");
}

#[test]
fn prompt_search_previews_then_accepts_a_result_with_the_cursor_at_the_match_end() {
    for (results, steps, prompt, match_end) in [
        (vec![prompt_search_hit("the quick brown fox", 4, 9)], 0, "the quick brown fox", 9),
        (vec![prompt_search_hit("hello", 0, 1), prompt_search_hit("hi there", 0, 1)], 1, "hi there", 1),
    ] {
        let mut ui = searchable();
        ui.type_text("draft");
        search(&mut ui, "q", results);
        for _ in 0..steps {
            ui.key(key(KeyCode::Down));
        }

        ui.assert_viewport_contains(prompt);
        assert_eq!(ui.app().composer().cursor_position(), (0, match_end));

        ui.key(key(KeyCode::Enter));

        assert!(ui.app().composer().prompt_search().is_none());
        assert_eq!(ui.app().composer().text(), prompt);
        assert_eq!(ui.app().composer().cursor_position(), (0, match_end));
    }
}

#[test]
fn prompt_search_paste_sanitizes_query() -> Result<(), TryRecvError> {
    let mut app = searchable();
    app.key(ctrl('r'));

    app.paste("hello\nworld");

    assert_eq!(app.agent().received::<PromptSearchParams>().try_recv()?.query, "helloworld");
    Ok(())
}

#[test]
fn prompt_search_backspace_to_empty_restores_draft_but_keeps_picker_open() {
    let mut ui = searchable();
    ui.type_text("draft");
    search(&mut ui, "h", vec![prompt_search_hit("hello", 0, 1)]);

    ui.key(key(KeyCode::Backspace));

    assert!(ui.app().composer().prompt_search().is_some());
    assert_eq!(ui.app().composer().text(), "draft");

    ui.assert_viewport_contains("type to search prompt history");
}

#[test]
fn prompt_search_ctrl_r_does_not_steal_from_modal() {
    let mut app = searchable();

    app.elicit(form_elicitation("test", "", ElicitationSchema::new()));

    assert!(app.app().has_modal());
    app.key(ctrl('r'));
    assert!(app.app().composer().prompt_search().is_none());
}

#[test]
fn prompt_search_ctrl_r_does_not_open_during_composer_overlay() {
    let mut app = searchable();
    app.key(key(KeyCode::Char('/')));
    assert!(app.app().composer().completion().is_some());

    app.key(ctrl('r'));
    assert!(app.app().composer().prompt_search().is_none());
    assert!(app.app().composer().completion().is_some());
}

#[test]
fn prompt_search_rows_truncate_prompt_and_show_cwd_basename() {
    let mut ui = searchable();
    search(
        &mut ui,
        "quick",
        vec![PromptSearchResult {
            cwd: "/some/deeply/nested/project/repo-name".into(),
            ..prompt_search_hit("the quick brown fox jumps over the lazy dog", 4, 9)
        }],
    );

    ui.assert_viewport_contains("…");
    ui.assert_viewport_contains("repo-name");
}

#[test]
fn prompt_search_query_editing_triggers_multiple_searches() {
    let mut app = searchable();
    app.key(ctrl('r'));
    app.type_text("ab");

    let queries: Vec<_> = iter::from_fn(|| app.agent().received::<PromptSearchParams>().try_recv().ok())
        .map(|params| params.query)
        .collect();
    assert_eq!(queries, ["a", "ab"]);
}

#[test]
fn prompt_search_identical_repeated_query_accepts_any_matching_response() {
    let mut ui = searchable();
    ui.key(ctrl('r'));

    // Search for "xy", clear it, and type the identical query again. A response
    // for "xy" answers both searches identically, so whichever issuance
    // produced it, it is current for the query on screen.
    ui.type_text("xy");
    ui.key(key(KeyCode::Backspace));
    ui.key(key(KeyCode::Backspace));
    ui.type_text("xy");

    answer_search(&mut ui, "xy", Ok(prompt_search_response("xy", vec![prompt_search_hit("xy history hit", 0, 2)])));

    ui.assert_viewport_contains("xy history hit");
}

fn searchable() -> TestUi {
    TestUiBuilder::new().session(SessionCoreConfigBuilder::prompt_search).build()
}

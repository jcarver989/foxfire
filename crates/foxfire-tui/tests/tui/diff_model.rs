use super::support::*;
use clankerdiff_core::FileDiff;
use foxfire_review_ratatui::{DiffPreviewOptions, DiffPreviewState};
use serde_json::json;

const PATCH: &str = "diff --git a/workspace/src/lib.rs b/workspace/src/lib.rs\n--- a/workspace/src/lib.rs\n+++ b/workspace/src/lib.rs\n@@ -1 +1 @@\n-before\n+after\n";

#[test]
fn patchless_diff_lists_all_changes_without_fabricating_sources() {
    let diff = acp::Diff::new(vec![
        acp::DiffChange::add(path("/workspace/new.rs")),
        acp::DiffChange::delete(path("/workspace/old.rs")),
        acp::DiffChange::modify(path("/workspace/changed.rs")),
        acp::DiffChange::move_file(path("/workspace/from.rs"), path("/workspace/to.rs")),
        acp::DiffChange::copy(path("/workspace/source.rs"), path("/workspace/copy.rs")),
    ]);
    let mut ui = ui_with_diff(diff);
    for label in [
        "A /workspace/new.rs",
        "D /workspace/old.rs",
        "M /workspace/changed.rs",
        "R /workspace/from.rs → /workspace/to.rs",
        "C /workspace/source.rs → /workspace/copy.rs",
    ] {
        ui.assert_conversation_contains(label);
    }
}

#[test]
fn unknown_changes_and_patch_formats_are_displayable_without_parsing() -> serde_json::Result<()> {
    let diff = serde_json::from_value(json!({
        "changes": [{"operation": "_future", "path": "/workspace/unknown"}],
        "patch": {"format": "_future", "text": "future patch"}
    }))?;
    let mut ui = ui_with_diff(diff);
    ui.assert_conversation_contains("Unknown file change");
    Ok(())
}

#[test]
fn unknown_patch_format_is_not_rendered_as_a_git_patch() -> serde_json::Result<()> {
    let diff = serde_json::from_value(json!({
        "changes": [{"operation": "modify", "path": "/workspace/src/lib.rs"}],
        "patch": {"format": "_future", "text": PATCH}
    }))?;
    let mut ui = ui_with_diff(diff);
    ui.assert_conversation_contains("M /workspace/src/lib.rs");
    ui.assert_conversation_not_contains("before");
    ui.assert_conversation_not_contains("after");
    Ok(())
}

#[test]
fn inline_preview_renders_a_bounded_prefix_of_canonical_rows() -> Result<(), &'static str> {
    let old: String = (1..=40).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "line {n}");
        text
    });
    let new: String = (1..=40).fold(String::new(), |mut text, n| {
        let _ = if n % 3 == 0 { writeln!(text, "changed {n}") } else { writeln!(text, "line {n}") };
        text
    });
    let file = FileDiff::from_texts("src/main.rs", &old, &new).map_err(|_| "a diff")?;
    let theme = Theme::default();

    for width in [60u16, 120] {
        let mut ui = TestUi::with_dimensions(width, 40);
        ui.submit("edit file");
        ui.acp_event(tool_call("edit", "Edit file"));
        ui.acp_event(tool_completed_with_diff_contents("edit", &old, &new));
        ui.complete_prompt(acp::StopReason::EndTurn);
        let conversation = ui.conversation();
        let start = row_containing(&conversation, "Edit file").ok_or("tool row")? + 1;
        let end = row_containing(&conversation, "more rows").ok_or("bounded preview notice")?;
        let preview: Vec<String> =
            (start..end).map(|row| row_text(&conversation, row).trim_end().to_string()).collect();
        let canonical: Vec<String> = DiffPreviewState::new(file.clone())
            .render(
                width - 4,
                theme.review(),
                DiffPreviewOptions { max_content_rows: usize::MAX, ..DiffPreviewOptions::default() },
            )
            .iter()
            .map(|line| format!("  {}", line_text(line).trim_end()))
            .collect();

        assert_eq!(preview.len(), 20, "conversation previews must remain bounded");
        assert_eq!(
            row_text(&conversation, end).trim_end(),
            format!("  … {} more rows", canonical.len() - preview.len()),
        );
        assert!(preview.len() < canonical.len(), "preview must truncate canonical rows");
        assert_eq!(
            preview,
            canonical[..preview.len()],
            "inline preview at width {width} must be a prefix of the canonical content rows"
        );
    }
    Ok(())
}

fn ui_with_diff(diff: acp::Diff) -> TestUi {
    let mut ui = TestUi::with_dimensions(100, 30);
    ui.acp_event(session_update(acp::SessionUpdate::ToolCallUpdate(
        acp::ToolCallUpdate::new("edit")
            .title("Edit files")
            .status(acp::ToolCallStatus::Completed)
            .content(vec![diff.into()]),
    )));
    ui
}

fn path(value: &str) -> acp::AbsolutePath {
    acp::AbsolutePath::new(value)
}

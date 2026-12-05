use crate::support::Edges;
use crate::support::replying;
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder};
use rouge::core::access::{Action, Role};
use rouge::core::testing::{TestError, TestResult};
use rouge::core::{Point, PointerButton};
use std::path::{Path, PathBuf};

#[test]
fn the_sidebar_lists_projects_and_their_live_threads_without_asking_agents_for_saved_sessions() {
    let (mut harness, _) = DesktopHarnessBuilder::default()
        .session("saved", "/alpha", "2026-01-07T00:00:00Z", "saved prompt")
        .session("gamma-session", "/gamma", "2026-01-07T00:00:00Z", "gamma prompt")
        .agent("/alpha", replying("alpha-session", "hello"))
        .project("/beta")
        .start("/alpha");

    let mut row_top = |selector| harness.bounds(selector).expect("row is painted").top();
    assert!(row_top("project-alpha") < row_top("thread-row-0"), "a live thread sits under its project");
    assert!(row_top("thread-row-0") < row_top("project-beta"), "and above the next project");
    assert!(harness.bounds("project-gamma").is_none(), "a project only an agent knows about is not listed");
    assert!(harness.sessions().asked().is_empty(), "no agent is asked for its saved sessions");
}

#[test]
fn opening_a_thread_in_a_project_adds_the_project_to_the_sidebar() {
    let mut harness = DesktopHarnessBuilder::default().script("/beta", replying("beta-session", "hi")).build();
    assert!(harness.bounds("project-beta").is_none());

    harness.new_thread("/beta");

    assert!(harness.bounds("project-beta").is_some());
    assert_eq!(harness.projects(), [PathBuf::from("/beta")]);
}

#[test]
fn removing_a_project_hides_it() {
    let mut harness = DesktopHarnessBuilder::default().project("/alpha").project("/beta").build();

    harness.hover_and_click("project-alpha-actions").unwrap();
    harness.click("menu-remove-project").unwrap();

    assert!(harness.bounds("project-alpha").is_none());
    assert!(harness.bounds("project-beta").is_some());
    assert_eq!(harness.projects(), [PathBuf::from("/beta")]);
}

#[test]
fn a_removed_project_can_be_put_back_from_its_toast() {
    let mut harness = DesktopHarnessBuilder::default().project("/alpha").project("/beta").build();
    harness.hover_and_click("project-alpha-actions").unwrap();
    harness.click("menu-remove-project").unwrap();
    assert!(harness.bounds("project-alpha").is_none());

    harness.click("toast-0-action").unwrap();

    assert!(harness.bounds("project-alpha").is_some());
    assert_eq!(harness.projects(), [PathBuf::from("/alpha"), PathBuf::from("/beta")]);
    assert!(harness.bounds("toast-0").is_none(), "undoing dismisses the toast");
}

#[test]
fn undoing_a_removal_keeps_subsequent_reorders() -> TestResult {
    let mut harness = DesktopHarnessBuilder::default().project("/alpha").project("/beta").project("/gamma").build();
    harness.hover_and_click("project-alpha-actions")?;
    harness.click("menu-remove-project")?;
    let after_gamma = harness.ui().center_of("project-gamma-grip")? + Point::new(0.0, 2.0);
    harness.drag("project-beta-grip", after_gamma)?;
    harness.click("toast-0-action")?;
    assert_eq!(harness.projects(), [PathBuf::from("/gamma"), PathBuf::from("/alpha"), PathBuf::from("/beta")]);
    Ok(())
}

#[test]
fn a_rows_archive_button_stops_its_thread_and_removes_it_from_the_sidebar() {
    let (mut harness, _) = DesktopHarness::alpha(replying("alpha-session", "hello"));

    harness.hover("thread-row-0").unwrap();
    harness.click("thread-row-0-archive").unwrap();

    harness.run_until(|harness| harness.connector().live_agents("/alpha") == 0);
    assert!(harness.bounds("thread-row-0").is_none());
}

#[test]
fn adding_a_picked_folder_lists_it() {
    let mut harness = DesktopHarnessBuilder::default()
        .session("beta-session", "/beta", "2026-01-02T00:00:00Z", "prompt")
        .project("/alpha")
        .build();

    harness.click("add-project").unwrap();
    let prompt = harness.platform().answer_path_prompt(Some(vec![PathBuf::from("/beta")]));

    assert!(prompt.is_some_and(|prompt| prompt.directories && !prompt.multiple));
    harness.run_until_painted("project-beta");
    assert!(harness.sessions().asked().is_empty(), "an added project's agents are not asked for sessions");
}

#[test]
fn a_project_folds_its_rows_away_and_back() {
    let (mut harness, _) = DesktopHarness::alpha(replying("alpha-session", "hello"));
    assert!(harness.bounds("thread-row-0").is_some(), "a project starts expanded");

    harness.click("project-alpha").unwrap();
    assert!(harness.bounds("thread-row-0").is_none());

    harness.click("project-alpha").unwrap();
    assert!(harness.bounds("thread-row-0").is_some());
}

#[test]
fn a_projects_plus_starts_a_selected_thread_under_it() {
    let mut harness =
        DesktopHarnessBuilder::default().agent("/alpha", replying("alpha-session", "hello")).project("/beta").build();

    harness.hover_and_click("project-alpha-new-thread").unwrap();

    let thread = harness.connected_thread();
    assert_eq!(thread.target().cwd().map(Path::to_path_buf), Some("/alpha".into()));
    let [project, live, next] =
        ["project-alpha", "thread-row-0", "project-beta"].map(|id| harness.bounds(id).expect("painted"));
    assert!(project.top() < live.top() && live.top() < next.top());
}

#[test]
fn clicking_a_live_row_selects_its_thread() {
    let mut harness = alpha_and_beta();
    harness.hover_and_click("project-alpha-new-thread").unwrap();
    harness.hover_and_click("project-beta-new-thread").unwrap();
    assert_eq!(selected_cwd(&harness), Path::new("/beta"));

    harness.click("thread-row-0").unwrap();

    assert_eq!(selected_cwd(&harness), Path::new("/alpha"));
}

#[test]
fn the_new_thread_shortcut_starts_a_thread_in_the_selected_threads_project() {
    let mut harness = DesktopHarnessBuilder::default()
        .agent("/alpha", replying("alpha-session", "hello"))
        .agent("/beta", replying("beta-session", "hello"))
        .agent("/beta", replying("second-beta-session", "hello"))
        .build();
    harness.hover_and_click("project-beta-new-thread").unwrap();

    harness.press("secondary-n");

    let threads = harness.threads();
    let cwds: Vec<Option<PathBuf>> =
        threads.threads().iter().map(|t| t.target().cwd().map(Path::to_path_buf)).collect();
    assert_eq!(cwds, [Some("/beta".into()), Some("/beta".into())]);
}

#[test]
fn the_new_thread_shortcut_uses_the_first_project_when_no_thread_is_selected() {
    let mut harness = alpha_and_beta();

    harness.press("secondary-n");

    assert_eq!(selected_cwd(&harness), Path::new("/alpha"));
}

#[test]
fn a_live_threads_age_counts_from_when_the_app_clock_says_it_opened() {
    let (mut harness, _) = DesktopHarnessBuilder::default()
        .now("2031-06-01T12:00:00Z")
        .agent("/alpha", replying("alpha-session", "hello"))
        .start("/alpha");

    assert!(harness.bounds("thread-row-0-age-now").is_some(), "a thread that just opened is `now` old");
}

#[test]
fn a_sort_grip_reveals_its_dots_only_on_the_hovered_row() -> TestResult {
    let (mut harness, _) = DesktopHarness::alpha(replying("alpha-session", "hello"));
    harness.ui().pointer_left();
    let project = "project-alpha-grip";
    let thread = "thread-row-0-grip";
    let row = harness.ui().rect_of("thread-row-0")?;
    assert_eq!(painted_grip_dots(&mut harness, project)?, 0);
    assert_eq!(painted_grip_dots(&mut harness, thread)?, 0);

    harness.hover("project-alpha")?;
    assert_eq!(painted_grip_dots(&mut harness, project)?, 6);
    assert_eq!(painted_grip_dots(&mut harness, thread)?, 0);

    harness.hover("thread-row-0")?;
    assert_eq!(painted_grip_dots(&mut harness, project)?, 0);
    assert_eq!(painted_grip_dots(&mut harness, thread)?, 6);
    assert_eq!(harness.ui().rect_of("thread-row-0")?, row);

    harness.hover(thread)?;
    assert_eq!(painted_grip_dots(&mut harness, thread)?, 6, "the dots stay visible when reaching for them");

    harness.hover("section-local")?;
    assert_eq!(painted_grip_dots(&mut harness, thread)?, 0);
    assert_eq!(harness.ui().rect_of("thread-row-0")?, row);
    Ok(())
}

#[test]
fn a_sort_grip_reveals_its_dots_for_keyboard_reordering() -> TestResult {
    let mut harness = DesktopHarnessBuilder::default().project("/alpha").project("/beta").build();
    let grip = "project-alpha-grip";
    assert_eq!(painted_grip_dots(&mut harness, grip)?, 0);
    assert!(harness.ui().perform(Role::ListItem, "Reorder project alpha", Action::Focus)?);
    assert_eq!(painted_grip_dots(&mut harness, grip)?, 6);

    assert!(harness.ui().press("alt-down"));
    assert_eq!(harness.projects(), [PathBuf::from("/beta"), PathBuf::from("/alpha")]);
    assert_eq!(painted_grip_dots(&mut harness, grip)?, 6);

    assert!(harness.ui().press("tab"));
    assert_eq!(painted_grip_dots(&mut harness, grip)?, 0);
    Ok(())
}

#[test]
fn dragging_a_project_header_moves_its_section_and_restores_the_order_on_launch() -> TestResult {
    let state = tempfile::tempdir()?;
    let (mut harness, selected) = DesktopHarnessBuilder::default()
        .state_dir(state.path())
        .agent("/alpha", replying("one", "ok"))
        .project("/beta")
        .start("/alpha");
    let drop_at = harness.ui().center_of("project-beta-grip")? + Point::new(0.0, 2.0);
    harness.drag("project-alpha-grip", drop_at)?;
    assert_eq!(harness.projects(), [PathBuf::from("/beta"), PathBuf::from("/alpha")]);
    assert_eq!(harness.selected_thread(), Some(selected));
    assert!(harness.ui().center_of("thread-row-0")?.y > harness.ui().center_of("project-alpha")?.y);
    harness.quit();
    let restored = DesktopHarnessBuilder::default().state_dir(state.path()).build();
    assert_eq!(restored.projects(), [PathBuf::from("/beta"), PathBuf::from("/alpha")]);
    Ok(())
}

#[test]
fn dragging_a_thread_reorders_only_its_projects_slots_on_release() -> TestResult {
    let mut harness = DesktopHarnessBuilder::default()
        .agent("/alpha", replying("first", "ok"))
        .agent("/beta", replying("second", "ok"))
        .agent("/alpha", replying("third", "ok"))
        .build();
    let a = harness.start_thread("/alpha");
    let b = harness.start_thread("/beta");
    let c = harness.start_thread("/alpha");
    let threads = harness.threads();
    let projects = harness.projects();
    let from = harness.ui().center_of("thread-row-0-grip")?;
    let to = harness.ui().center_of("thread-row-2-grip")? + Point::new(0.0, 2.0);
    let other = harness.ui().center_of("thread-row-1-grip")?;
    harness.drag("thread-row-0-grip", other)?;
    assert_eq!(threads.threads(), [a, b, c]);
    for cancel in [true, false] {
        let ui = harness.ui();
        ui.pointer_moved(from);
        ui.pointer_down(PointerButton::Primary);
        ui.pointer_moved(to);
        assert_eq!(threads.threads(), [a, b, c]);
        if cancel {
            ui.press("escape");
        }
        ui.pointer_up(PointerButton::Primary);
        ui.advance(0.0);
        if cancel {
            assert_eq!(threads.threads(), [a, b, c]);
        }
    }
    assert_eq!(threads.threads(), [c, b, a]);
    assert_eq!(threads.selected(), Some(c));
    assert_eq!(harness.projects(), projects);
    assert!(harness.ui().center_of("thread-row-2")?.y < harness.ui().center_of("thread-row-0")?.y);
    Ok(())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "The grip sits inside the window.")]
fn painted_grip_dots(harness: &mut DesktopHarness, id: &str) -> Result<usize, TestError> {
    let ui = harness.ui();
    let center = ui.center_of(id)?;
    let scale = ui.scale();
    let image = ui.render()?;
    let pixel_at = |dx, dy| image.pixel(((center.x + dx) * scale) as u32, ((center.y + dy) * scale) as u32);
    let dots = [-4.0, 0.0, 4.0]
        .into_iter()
        .flat_map(|dy| [-2.0, 2.0].map(|dx| (dx, dy)))
        .filter(|&(dx, dy)| pixel_at(dx, dy) != pixel_at(0.0, dy))
        .count();
    Ok(dots)
}

fn alpha_and_beta() -> DesktopHarness {
    DesktopHarnessBuilder::default()
        .agent("/alpha", replying("alpha-session", "hello"))
        .agent("/beta", replying("beta-session", "hello"))
        .build()
}

fn selected_cwd(harness: &DesktopHarness) -> PathBuf {
    let thread = harness.selected_thread().expect("a thread is selected");
    thread.target().cwd().map(Path::to_path_buf).expect("the thread works locally")
}

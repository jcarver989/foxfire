use crate::{ReviewHandle, ViewerPane, shortcut_label, style};
use clankerdiff_core::{
    BaseHealth, ControlKind, DiffReviewCommand as C, FilesMode, PageLabel, ReviewCommand, Toolbar, ToolbarControl,
    ViewMode,
};
use rouge_core::access::{Role, Toggled};
use rouge_core::{AnyView, Div, Ground, Ink, Styled, Theme, View, anchor, div, dynamic, px, show, text, view};
use rouge_reactive::{Memo, memo, use_context};
use rouge_widgets::{
    ButtonVariant, CODE_FONT, ControlSize, Icon, IconName, InterfaceSize, NoticeTone, Separator, SizeAction, Slotted,
    UiStyles, button, icon_button, list_row, notification, segment, segmented_control, separator, spinner,
    tokens::{self, HAIRLINE, Space},
};
use rouge_widgets::{Hint, display_options};

const COMPACT_TOOLBAR_WIDTH: f32 = 900.0;
const MIN_SPLIT_TOOLBAR_WIDTH: f32 = 640.0;
const MAX_STEPPER_WIDTH: f32 = 360.0;
const MIN_STEPPER_WIDTH: f32 = 160.0;
const MAX_BASE_LABEL_WIDTH: f32 = 112.0;

#[derive(Clone, PartialEq)]
struct Model {
    toolbar: Toolbar,
    enabled: Vec<(C, bool)>,
    files_mode: FilesMode,
    changes: usize,
    split: bool,
    file_title: bool,
    compact: bool,
    flags: Flags,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Flags {
    browsable: bool,
    files_focused: bool,
    pending: bool,
}

impl Model {
    fn enabled(&self, command: &C) -> bool {
        self.enabled.iter().find(|(known, _)| known == command).is_some_and(|(_, enabled)| *enabled)
    }
}

pub(crate) fn toolbar(handle: &ReviewHandle) -> impl View {
    let handle = *handle;
    let status = handle.status();
    let revision = handle.presentation_revision();
    let selection = handle.selection();
    let sidebar = handle.sidebar_width();
    let frame = anchor();
    let model = memo({
        move || {
            let status = status.get();
            revision.get();
            let pane = selection.get().pane;
            let width = frame.size().width;
            let beside = width - sidebar.get();
            let split = !status.sidebar_collapsed && beside >= MIN_SPLIT_TOOLBAR_WIDTH;
            let room = if split { beside } else { width };
            handle.with(|state| {
                let session = state.session();
                let toolbar =
                    Toolbar::new(session, Some(status.sidebar_collapsed), status.context.browsable, shortcut_label);
                let enabled = [&toolbar.files, &toolbar.history, &toolbar.stepper, &toolbar.scopes, &toolbar.layouts]
                    .into_iter()
                    .flatten()
                    .map(|control| control.command.clone())
                    .chain([C::SetFilesMode(FilesMode::Diff), C::SetFilesMode(FilesMode::Browse), C::ToggleWrap])
                    .map(|command| {
                        let enabled = state.command_enabled(&command);
                        (command, enabled)
                    })
                    .collect();
                Model {
                    toolbar,
                    enabled,
                    files_mode: status.files_mode,
                    changes: session.document().files.len(),
                    split,
                    file_title: width >= MIN_SPLIT_TOOLBAR_WIDTH && sidebar.get() >= tokens::COLUMN_WIDTH,
                    compact: room < COMPACT_TOOLBAR_WIDTH,
                    flags: Flags {
                        browsable: status.context.browsable,
                        files_focused: pane == ViewerPane::Files,
                        pending: status.context.repository_pending,
                    },
                    error: status.repository_error.clone(),
                }
            })
        }
    });
    view! {
        <div test_id="diff-toolbar" relative flex col flex_none anchor=frame bg=Ground::Chrome>
            <div h=tokens::BAR_HEIGHT touch={|s| s.h(tokens::CONTROL_HEIGHT_LARGE)} flex_none flex row items_center gap=Space::X1 pr=Space::X2>
                <dynamic>{bar(&handle, &model.get())}</dynamic>
                <show when={move || model.with(|m| m.toolbar.stat.is_some())}>
                    {display_options("diff-display", move |_| preferences(handle, model))}
                </show>
                <icon_button test_id="command-palette-button" icon=IconName::Search label="Commands"
                             on_click={move || { handle.handle_command(ReviewCommand::ShowHelp); }}/>
            </div>
            <dynamic>{model.with(|m| m.error.clone()).map(|error| view! {
                <div px=Space::X2 pb=Space::X2><notification message=error tone=NoticeTone::Error/></div>
            })}</dynamic>
            <div absolute left=0.0 right=0.0 bottom=0.0 h=HAIRLINE bg=Ink::Border pass_through/>
        </div>
    }
}

fn bar(handle: &ReviewHandle, model: &Model) -> Div {
    let theme = Theme::current();
    let sidebar = handle.sidebar_width();
    let focused = model.flags.files_focused;
    let files = model.split.then(|| {
        view! {
            <div test_id="toolbar-files" flex_none w={move || px(sidebar.get())} h_full px=Space::X2 flex row
                 items_center gap=Space::X1 bg=Ground::Surface border_r=HAIRLINE
                 border_color={move || { let c = theme.get(); if focused { c.accent } else { c.border } }}>
                {..files_controls(handle, model)}
            </div>
        }
    });
    view! {
        <div flex_1 min_w=0.0 h_full flex row items_center>
            {files}
            <div flex_1 min_w=0.0 h_full pl=Space::X2 flex row items_center gap=Space::X1>
                {leading(handle, model)}
                {trailing(handle, model)}
            </div>
        </div>
    }
}

fn files_controls(handle: &ReviewHandle, model: &Model) -> Vec<AnyView> {
    let toggle =
        model.toolbar.files.iter().find(|control| matches!(control.kind, ControlKind::Sidebar { .. })).map(|toggle| {
            if model.file_title {
                let control = button("File tree")
                    .icon(IconName::List)
                    .tooltip(toggle.tooltip.clone())
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .selected(toggle.selected)
                    .test_id("toggle-sidebar")
                    .disabled(!model.enabled(&toggle.command))
                    .on_click(run(handle, toggle));
                Styled::selected(control, |style| style.bg(Ground::AccentTint).text_color(Ink::Accent)).into_any()
            } else {
                control(handle, model, toggle, None)
            }
        });
    let switcher = model.flags.browsable.then(|| {
        let segments = [FilesMode::Diff, FilesMode::Browse].map(|mode| {
            let command = C::SetFilesMode(mode);
            let id = format!("files-mode-{}", mode.title().to_lowercase());
            let (icon, label) = match mode {
                FilesMode::Diff => (IconName::FileDiff, "Changed files"),
                FilesMode::Browse => (IconName::Folder, "All files"),
            };
            let detail = (mode == FilesMode::Diff && model.changes > 0).then(|| model.changes.to_string());
            let handle = *handle;
            view! {
                <segment test_id=id label icon=icon detail?=detail selected={model.files_mode == mode}
                         disabled={!model.enabled(&command)}
                         on_click={move || {
                             if handle.status().get_untracked().sidebar_collapsed {
                                 handle.handle_command(C::ToggleSidebar);
                             }
                             handle.handle_command(command.clone());
                         }}/>
            }
        });
        view! { <segmented_control test_id="files-mode">{..segments}</segmented_control> }.into_any()
    });
    toggle.into_iter().chain(switcher).collect()
}

fn leading(handle: &ReviewHandle, model: &Model) -> Div {
    let files = if model.split { Vec::new() } else { files_controls(handle, model) };
    let history: Vec<_> = if model.compact {
        Vec::new()
    } else {
        model.toolbar.history.iter().map(|item| control(handle, model, item, None)).collect()
    };
    let target = review_target(handle, model);
    let (has_files, has_history) = (!files.is_empty(), !history.is_empty());
    view! {
        <div flex_1 min_w=0.0 overflow_hidden flex row items_center gap=Space::X1>
            {..files}
            {(has_files && has_history).then(divider)}
            {..history}
            {(target.is_some() && (has_files || has_history)).then(divider)}
            {target}
        </div>
    }
}

fn review_target(handle: &ReviewHandle, model: &Model) -> Option<Div> {
    let base = base(handle, model);
    let stepper = stepper(handle, model);
    let scopes = (!model.toolbar.scopes.is_empty()).then(|| {
        let segments = model.toolbar.scopes.iter().filter_map(|item| {
            let ControlKind::Scope(scope) = item.kind else {
                return None;
            };
            Some(view! {
                <segment test_id={format!("scope-{scope:?}")} label=scope.title() selected=item.selected
                         disabled={!model.enabled(&item.command)} on_click=run(handle, item)/>
            })
        });
        view! { <segmented_control test_id="scopes">{..segments}</segmented_control> }
    });
    if base.is_none() && stepper.is_none() && scopes.is_none() {
        return None;
    }
    let both = stepper.is_some() && scopes.is_some();
    Some(view! {
        <div test_id="review-target" flex_grow=0.0 flex_shrink=1.0 min_w=0.0 overflow_hidden h=tokens::ROW_HEIGHT flex
             row items_center gap=Space::X1>
            {base}
            {stepper}
            {both.then(divider)}
            {scopes}
        </div>
    })
}

fn base(handle: &ReviewHandle, model: &Model) -> Option<Div> {
    let base = model.toolbar.base.as_ref()?;
    let theme = Theme::current();
    let missing = base.health == BaseHealth::Missing;
    let mode = if base.pinned { "pinned" } else { "auto" };
    let flag = (base.health != BaseHealth::Ok).then(|| {
        view! {
            <div test_id="base-flag" flex_none size=6.0 rounded=tokens::Radius::Full
                 bg={move || { let c = theme.get(); if missing { c.destructive } else { c.warning } }}/>
        }
    });
    let trigger = view! {
        <list_row test_id="choose-base" min_w=0.0
                  on_click=run(handle, &base.control)>
            {Icon::new(IconName::GitBranch, Ink::Muted).size(tokens::ICON_SIZE_SMALL)}
            {(!model.compact).then(|| view! { <text small no_wrap muted>"since"</text> })}
            <div test_id="base-label" flex_none max_w=MAX_BASE_LABEL_WIDTH overflow_hidden>
                <text small truncate font=CODE_FONT
                      color={move || { let c = theme.get(); if missing { c.destructive } else { c.text } }}>
                    {base.label.clone()}
                </text>
            </div>
            {flag}
            <div test_id="base-mode" flex_none><text small no_wrap muted>{mode}</text></div>
            {Icon::new(IconName::ChevronDown, Ink::Muted).size(tokens::ICON_SIZE_SMALL)}
        </list_row>
    };
    Some(view! {
        <div test_id="review-base" flex_none h_full px=Space::X1 flex row
             items_center rounded=tokens::Radius::Control bg=Ground::Surface anchor=handle.base_anchor()>
            {trigger.tooltip(base.control.tooltip.clone()).min_w(0.0)}
        </div>
    })
}

fn stepper(handle: &ReviewHandle, model: &Model) -> Option<Div> {
    let (Some(label), [previous, next, choose]) = (&model.toolbar.page, model.toolbar.stepper.as_slice()) else {
        return None;
    };
    Some(view! {
        <div test_id="commit-stepper" flex_grow=0.0 flex_shrink=1.0 w=MAX_STEPPER_WIDTH min_w=MIN_STEPPER_WIDTH h_full
             px=Space::X1 flex row items_center gap=Space::X1 rounded=tokens::Radius::Control bg=Ground::Surface
             anchor=handle.commit_anchor()>
            {control(handle, model, previous, Some(tokens::ICON_SIZE_SMALL))}
            {commit_trigger(handle, model, label, choose)}
            {control(handle, model, next, Some(tokens::ICON_SIZE_SMALL))}
        </div>
    })
}

fn commit_trigger(handle: &ReviewHandle, model: &Model, label: &PageLabel, choose: &ToolbarControl) -> AnyView {
    let theme = Theme::current();
    let has_subject = label.subject().is_some();
    let run = run(handle, choose);
    let short_id = label.short_id().map(|short_id| {
        view! {
            <div test_id="commit-short-id" flex_none>
                <text small font=CODE_FONT no_wrap
                      color={move || { let c = theme.get(); if has_subject { c.text_muted } else { c.text } }}>
                    {short_id.to_owned()}
                </text>
            </div>
        }
    });
    let subject = label.subject().map(|subject| {
        view! {
            <div test_id="commit-subject" flex_grow=0.0 flex_shrink=1.0 min_w=0.0 overflow_hidden>
                <text body truncate primary>{subject.to_owned()}</text>
            </div>
        }
    });
    let position = label.position_label().filter(|_| !model.compact).map(|position| {
        view! { <div test_id="commit-position"><text small no_wrap muted>{position}</text></div> }
    });
    let trigger = view! {
        <list_row test_id="choose-commit" w_full min_w=0.0 on_click=run>
            {short_id}
            {subject}
            <div flex_1/>
            <div flex_none flex row items_center gap=Space::X2>
                {position}
                {Icon::new(IconName::ChevronDown, Ink::Muted).size(tokens::ICON_SIZE_SMALL)}
            </div>
        </list_row>
    };
    trigger.tooltip(choose.tooltip.clone()).flex_1().min_w(0.0).into_any()
}

fn trailing(handle: &ReviewHandle, model: &Model) -> Div {
    let toolbar = &model.toolbar;
    let stat = toolbar.stat.filter(|_| !model.compact).map(|stat| {
        view! { <div test_id="diff-summary" flex_none px=Space::X1>{style::stat_badges(stat, handle.theme())}</div> }
    });
    let collapse = toolbar
        .files
        .iter()
        .find(|item| matches!(item.kind, ControlKind::AllFiles { .. }))
        .map(|item| control(handle, model, item, None));
    let pending = model.flags.pending.then(|| view! { <div test_id="repository-pending">{spinner()}</div> });
    let separator = stat.is_some().then(divider);
    view! {
        <div flex_none flex row items_center gap=Space::X1>
            <div flex_none size=tokens::ICON_SIZE flex items_center justify_center>{pending}</div>
            {stat}
            {separator}
            {collapse}
        </div>
    }
}

fn preferences(handle: ReviewHandle, model: Memo<Model>) -> Div {
    let status = handle.status();
    let wrap = status.select(|s| s.wrap);
    let layouts = model.with_untracked(|m| m.toolbar.layouts.clone());
    let layout = (!layouts.is_empty()).then(|| {
        let segments = layouts.iter().filter_map(|item| {
            let ControlKind::Layout(mode) = item.kind else { return None; };
            let (id, _) = control_icon(item.kind);
            let label = match mode {
                ViewMode::Auto => "Auto",
                ViewMode::Unified => "Unified",
                ViewMode::Split => "Split",
            };
            Some(view! {
                <segment test_id=id label flex_1 selected={move || status.with(|s| s.view_mode == mode)}
                         disabled={move || !model.with(|m| m.enabled(&C::SetViewMode(mode)))} on_click=run(&handle, item)/>
            })
        });
        view! {
            <div flex col gap=Space::X1>
                <text caption_strong muted px=Space::X1>"Diff layout"</text>
                <segmented_control test_id="view-mode-toggle">{..segments}</segmented_control>
            </div>
        }
    });
    view! {
        <div flex col p=Space::X1 gap=Space::X1>
            {layout}
            <div flex items_center px=Space::X1 min_h=tokens::ROW_HEIGHT touch={|s| s.min_h(tokens::CONTROL_HEIGHT_LARGE)} rounded=tokens::Radius::Inner
                 test_id="toggle-wrap" role=Role::CheckBox access_label="Wrap lines" focusable
                 toggled={move || Toggled::from(wrap.get())} enabled={move || model.with(|m| m.enabled(&C::ToggleWrap))}
                 hover={|s| s.bg(Ground::SurfaceHover)} on_activate={move || { handle.handle_command(C::ToggleWrap); }}>
                <text body primary flex_1>"Wrap lines"</text>
                <show when={move || wrap.get()}>{Icon::new(IconName::Check, Ink::Accent)}</show>
            </div>
            {use_context::<InterfaceSize>().map(size_controls)}
        </div>
    }
}

fn size_controls(size: InterfaceSize) -> Div {
    let step = |id: &str, icon, label: &str, action| {
        view! { <icon_button test_id=id icon=icon label on_click={move || size.apply(action)}/> }
    };
    view! {
        <div test_id="interface-size-menu" pl=Space::X1 flex items_center gap=Space::X1>
            <text body primary flex_1>"Text size"</text>
            {step("decrease-interface-size", IconName::Minus, "Decrease text size", SizeAction::Decrease)}
            <button test_id="reset-interface-size" label={move || format!("{:.0}", size.get())}
                    variant=ButtonVariant::Ghost control_size=ControlSize::Small tooltip="Reset text size"
                    on_click={move || size.apply(SizeAction::Reset)}/>
            {step("increase-interface-size", IconName::Plus, "Increase text size", SizeAction::Increase)}
        </div>
    }
}

fn divider() -> Separator {
    view! { <separator vertical h=tokens::ICON_SIZE mx=Space::X1 border_color=Ink::BorderSubtle/> }
}

fn run(handle: &ReviewHandle, item: &ToolbarControl) -> impl Fn() + Clone + 'static {
    let handle = *handle;
    let command = item.command.clone();
    move || {
        handle.handle_command(command.clone());
    }
}

fn control(handle: &ReviewHandle, model: &Model, item: &ToolbarControl, icon_size: Option<f32>) -> AnyView {
    let (id, icon) = control_icon(item.kind);
    let control = view! {
        <icon_button test_id=id icon=icon label={item.tooltip.clone()} icon_size?=icon_size selected=item.selected
                     disabled={!model.enabled(&item.command)} on_click=run(handle, item)/>
    };
    if matches!(item.kind, ControlKind::Sidebar { .. }) {
        Styled::selected(control, |style| style.bg(Ground::AccentTint).text_color(Ink::Accent)).into_any()
    } else {
        control.into_any()
    }
}

const fn control_icon(kind: ControlKind) -> (&'static str, IconName) {
    match kind {
        ControlKind::Sidebar { .. } => ("toggle-sidebar", IconName::List),
        ControlKind::AllFiles { collapsed: true } => ("toggle-all-files", IconName::ChevronsUpDown),
        ControlKind::AllFiles { collapsed: false } => ("toggle-all-files", IconName::ChevronsDownUp),
        ControlKind::Back => ("navigate-back", IconName::ArrowLeft),
        ControlKind::Forward => ("navigate-forward", IconName::ArrowRight),
        ControlKind::PreviousCommit => ("previous-commit", IconName::ChevronLeft),
        ControlKind::NextCommit => ("next-commit", IconName::ChevronRight),
        ControlKind::Layout(ViewMode::Auto) => ("layout-auto", IconName::MoveHorizontal),
        ControlKind::Layout(ViewMode::Unified) => ("layout-unified", IconName::Rows2),
        ControlKind::Layout(ViewMode::Split) => ("layout-split", IconName::Columns2),
        ControlKind::ChooseCommit | ControlKind::Scope(_) => ("choose-commit", IconName::GitCommit),
        ControlKind::ChooseBase => ("choose-base", IconName::GitBranch),
    }
}

use crate::ReviewHandle;
use rouge_core::{
    Cursor, Div, FocusHandle, Ground, Ink, Styled, Theme, div, dynamic, editable, focus_handle, text, view,
};
use rouge_reactive::{Callback, Memo, effect, memo, provide_context, signal, use_context};
use rouge_widgets::{
    ButtonVariant, ControlSize, Material, MaterialExt, UiStyles, button,
    tokens::{HAIRLINE, Radius, Space},
    typography::BODY,
};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, PartialEq)]
struct DraftFocus {
    handle: FocusHandle,
    opened: Rc<Cell<bool>>,
}

pub(crate) fn install(handle: &ReviewHandle) {
    let draft = handle.draft_placement();
    provide_context(memo(move || {
        draft.with(|draft| {
            draft.as_ref().map(|_| DraftFocus { handle: focus_handle(), opened: Rc::new(Cell::new(false)) })
        })
    }));
}

pub(crate) fn composer(
    title: Option<String>,
    body: String,
    on_change: impl Fn(String) + 'static,
    on_submit: impl Fn(&str) + 'static,
    on_cancel: impl Fn() + 'static,
) -> Div {
    let theme = Theme::current();
    let value = signal(body);
    let submit: Callback<(String,)> = (move |body: String| on_submit(&body)).into();
    effect(move || on_change(value.get()));
    let draft = use_context::<Memo<Option<DraftFocus>>>().and_then(|focus| focus.get_untracked());
    let autofocus = draft.as_ref().is_none_or(|draft| !draft.opened.replace(true));
    let focus = draft.map_or_else(focus_handle, |draft| draft.handle);
    let empty = memo(move || value.with(|body| body.trim().is_empty()));
    let editing = title.is_none();
    let editor = view! {
        <div test_id="comment-composer" flex col gap=Space::X3 p=Space::X3>
            {title.map(|title| view! { <text body_strong primary>{title}</text> })}
            <div min_h=Space::X24 w_full p={Space::X3.px() - HAIRLINE} rounded=Radius::Inner border=HAIRLINE
                 border_color={move || { let c = theme.get(); if focus.is_focused() { c.accent } else { c.border } }}
                 bg=Ground::Canvas cursor=Cursor::Text>
                <editable value test_id="comment-editor" when:autofocus=autofocus track_focus=focus multiline
                          min_rows=3 max_rows=12 typography=BODY color=Ink::Text w_full
                          submit_on_enter=true on_submit={move |body| submit.call(body.to_owned())}/>
            </div>
            <div w_full flex row justify_end items_center gap=Space::X2>
                <button test_id="cancel-comment" label="Cancel" variant=ButtonVariant::Ghost control_size=ControlSize::Small
                        on_click=on_cancel/>
                <dynamic>
                    <button test_id="save-comment" label={if editing { "Save" } else { "Comment" }}
                            control_size=ControlSize::Small variant=ButtonVariant::Primary disabled={empty.get()}
                            on_click={move || submit.call(value.get_untracked())}/>
                </dynamic>
            </div>
        </div>
    };
    if editing { editor.bg(Ground::Surface) } else { editor.material(Material::SeaGlass) }
}

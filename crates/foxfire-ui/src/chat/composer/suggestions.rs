use crate::thread::Thread;
use crate::ui::tokens::Space;
use crate::ui::{ButtonVariant, ControlSize, button};
use rouge::core::{AnyView, Div, Styled, View, div, view};

pub(crate) fn prompt_suggestions(thread: Thread, labels: &[String]) -> Div {
    let buttons: Vec<AnyView> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let send = move || thread.update_core(|core| core.send_suggestion(None, index));
            view! {
                <button test_id={format!("prompt-suggestion-{index}")} label={label.clone()}
                        variant=ButtonVariant::Ghost control_size=ControlSize::Small on_click=send/>
            }
            .into_any()
        })
        .collect();
    view! { <div test_id="prompt-suggestions" px=Space::X1 flex flex_wrap gap=Space::X1>{..buttons}</div> }
}

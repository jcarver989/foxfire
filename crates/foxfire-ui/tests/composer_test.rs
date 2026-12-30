use foxfire_ui::conversation::ChatPane;
use foxfire_ui::driver::drive;
use foxfire_ui::thread::Thread;
use rouge::core::inspect::Missing;
use rouge::core::testing::{TestError, TestUi, assert_near};
use rouge::core::{Color, InputKind, Styled, Theme, div};
use rouge::reactive::{Runtime, set_tokio};
use rouge_widgets::testing::component_test;
use rouge_widgets::{CODE_FONT, Fonts, Materials, Radii, UiStyle};
use std::future::pending;
use std::rc::Rc;
use support::NoPlatform;
use tokio::runtime::Handle;

mod support;

#[tokio::test]
async fn the_same_composer_uses_host_type_shape_and_live_emphasis() -> Result<(), TestError> {
    let _entered = Runtime::new().enter();
    set_tokio(Handle::current());
    let mut widths = Vec::new();
    for solid in [false, true] {
        let (mut ui, theme) = component_test().size(390.0, 780.0).input(InputKind::Touch).build_with(move || {
            if solid {
                UiStyle {
                    fonts: Fonts { ui: CODE_FONT.into(), ..Fonts::default() },
                    radii: Radii::SHARP,
                    materials: Materials::Solid,
                }
                .provide();
            }
            let thread = Thread::connect(0, None, None, |_| drive(|_| pending()));
            let pane = ChatPane::new(thread, Rc::new(NoPlatform), |_| {}, || {});
            let root = div().size_full().bg(Color::RED).p(20.0).child(pane.composer.view());
            (root, Theme::current())
        });
        ui.advance(0.0);
        let panel = ui.rect_of("composer-panel")?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Sample pixels inside the test window."
        )]
        let (x, y, middle) = (panel.origin.x.ceil() as u32, panel.origin.y.ceil() as u32, panel.center().x as u32);
        let palette = theme.get_untracked();
        if solid {
            assert_near(ui.pixel(x + 2, y + 2)?, palette.elevated.to_rgba8(), "opaque square corner");
            assert_near(ui.pixel(middle, y)?, palette.border.to_rgba8(), "resting edge");
        } else {
            assert_ne!(ui.pixel(x + 2, y + 2)?, palette.elevated.to_rgba8());
        }
        ui.tap_on("composer-text")?;
        ui.advance(0.0);
        if solid {
            assert_near(ui.pixel(middle, y)?, palette.accent.to_rgba8(), "focused edge");
        }
        let start = caret(&mut ui)?;
        ui.type_text("iiiiiiiiiiii");
        ui.advance(0.0);
        widths.push(caret(&mut ui)? - start);
    }
    assert!(widths[1] > widths[0] * 1.5, "host monospace and default UI font: {widths:?}");
    Ok(())
}

fn caret(ui: &mut TestUi) -> Result<f32, TestError> {
    let area = ui.text_cursor_area();
    Ok(area.ok_or_else(|| TestError::NoTestId(Missing::new("a focused editor", &[])))?.origin.x)
}

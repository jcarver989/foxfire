use foxfire_ui::relay;
use rouge::{App, AppError, WindowOptions};
use rouge_widgets::bundled_fonts;
use rustls::crypto::ring;
use tokio::runtime::Runtime;

pub(crate) fn run(app: App) -> Result<(), AppError> {
    let _ = ring::default_provider().install_default();
    let runtime = Runtime::new().expect("could not start the relay runtime");
    app.tokio(runtime.handle().clone())
        .fonts(bundled_fonts())
        .window(WindowOptions::default().title("Foxfire"), || relay::connect("ws://127.0.0.1:7777/blocks/v1"))
        .run()
}

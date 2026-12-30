use crate::hosted::single_session_view;
use foxfire_acp::websocket::Endpoint;
use foxfire_ui::backend::Project;
use foxfire_ui::driver::{RuntimeLease, drive, open_runtime};
use foxfire_ui::platform::ChatPlatform;
use rouge::core::View;
use rouge::persist::{Storage, app_storage};
use rouge::platform::open_url;
use std::rc::Rc;

/// Opens the relay's existing session when its row is selected. Reconnects never provision a thread.
pub fn relay_view(endpoint: Endpoint, platform: Rc<dyn ChatPlatform>, storage: Rc<dyn Storage>) -> impl View {
    let project = Project { id: "relay".to_owned(), name: "Relay".to_owned() };
    let lease = RuntimeLease::default();
    single_session_view(project, move |_| drive(|_| open_runtime(endpoint.clone(), lease.clone())), platform, storage)
}

/// Shows a relay session using this host's saved preferences and browser for links.
pub fn connect(url: &str) -> impl View + use<> {
    relay_view(Endpoint::new(url), Rc::new(RelayPlatform), app_storage("foxfire"))
}

struct RelayPlatform;

impl ChatPlatform for RelayPlatform {
    fn open(&self, target: &str) {
        if target.starts_with("https://") || target.starts_with("http://") {
            let _ = open_url(target);
        }
    }
}

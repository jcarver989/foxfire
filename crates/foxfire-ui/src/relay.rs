//! A window onto the one session a `foxfire-relay` serves.

use crate::UNTITLED;
use crate::driver::{OpenedSession, drive};
use crate::platform::ChatPlatform;
use crate::thread::{Thread, ThreadStatus};
use crate::ui::tokens::{BASE_SIZE, Space};
use crate::ui::{
    ActiveReviewTheme, ActivityMotion, FontRole, IconName, InterfaceSize, PanelWidth, Slotted, ThemePreference, Toasts,
    UiStyles, appearance, breadcrumb, list_row, themes, thread_header,
};
use crate::ui::{
    SettingsField, SettingsModel, ThreadShell, cloud_section, settings, settings_button, sidebar_group,
    sidebar_thread_row, thread_status_icon,
};
use crate::workspace::{Header, ThreadTab, Workspace};
use foxfire_acp::websocket::Endpoint;
use foxfire_blocks::session::RuntimeLease;
use rouge::core::{
    AnyView, Div, Ground, Ink, Scrollable, Styled, View, div, dynamic, input, keyboard_inset, scroll, scroll_handle,
    show, text, view, window_focused, window_handle,
};
use rouge::persist::{Storage, app_storage, provide_storage};
use rouge::platform::open_url;
use rouge::reactive::{Memo, Scope, Signal, Stored, effect, memo, signal, spawn, stored, untrack};
use rouge::widgets::{list_group, nav_bar, nav_stack};
use std::rc::Rc;

/// Shows a relay session using this host's saved preferences and browser for links.
pub fn connect(url: &str) -> impl View + use<> {
    relay_view(Endpoint::new(url), Rc::new(RelayPlatform), app_storage("foxfire"))
}

/// Opens the relay's existing session when its row is selected.
pub fn relay_view(endpoint: Endpoint, platform: Rc<dyn ChatPlatform>, storage: Rc<dyn Storage>) -> impl View {
    let toasts = Toasts::install();
    let preference = signal(ThemePreference::default());
    let initial =
        preference.with_untracked(|value| themes::chosen(value, value.appearance(appearance().get_untracked())));
    let theme = ActiveReviewTheme::install(initial);
    effect(move || preference.with(|value| themes::apply(value, theme)));
    let _ = ActivityMotion::install(false);
    InterfaceSize::install(BASE_SIZE);
    provide_storage(storage.clone());

    let ready = signal(false);
    let storage = stored(storage);
    spawn(async move {
        preference.set(themes::load(storage.get().as_ref(), APPEARANCE_KEY).await);
        ready.set(true);
    });
    let settings = SettingsModel {
        appearance: SettingsField::new(memo(move || preference.get()), move |next| {
            themes::save(storage.get().as_ref(), APPEARANCE_KEY, &next);
            preference.set(next);
        }),
        reduced_motion: None,
        interface_size: None,
        edit_file: None,
    };
    let session = RelaySession {
        opened: signal(None),
        source: stored((endpoint, RuntimeLease::default(), platform)),
        scope: Scope::new(),
    };
    show(move || ready.get(), move || RelayApp::new(session, settings, toasts).view())
}

struct RelayPlatform;

impl ChatPlatform for RelayPlatform {
    fn open(&self, target: &str) {
        if target.starts_with("https://") || target.starts_with("http://") {
            let _ = open_url(target);
        }
    }
}

/// The relay's session, which keeps its connection, transcript and draft once it has been opened.
#[derive(Clone, Copy)]
struct RelaySession {
    opened: Signal<Option<(Thread, Workspace)>>,
    source: Stored<(Endpoint, RuntimeLease, Rc<dyn ChatPlatform>)>,
    scope: Scope,
}

impl RelaySession {
    fn open(self) -> (Thread, Workspace) {
        if let Some(opened) = self.opened.get_untracked() {
            return opened;
        }
        let (endpoint, lease, platform) = self.source.get();
        let opened = self.scope.run(|| {
            let thread = Thread::connect(0, None, None, move |_| {
                drive(|_| OpenedSession::connect(endpoint.clone(), lease.clone()))
            });
            let focused = window_focused();
            thread.keep_connected(move || focused.get());
            (thread, Workspace::new(thread, platform))
        });
        self.opened.set(Some(opened));
        opened
    }

    fn is_open(self) -> bool {
        self.opened.with(Option::is_some)
    }

    fn title(self) -> String {
        self.opened.get().and_then(|(thread, _)| thread.title()).unwrap_or_else(|| UNTITLED.to_owned())
    }

    fn row_title(self) -> Div {
        view! {
            <div test_id="thread-relay-title" min_w=0.0 overflow_hidden><text body no_wrap>{move || self.title()}</text></div>
        }
    }

    fn icon(self) -> impl View {
        let status = memo(move || self.opened.get().map_or(ThreadStatus::Idle, |(thread, _)| thread.status()));
        dynamic(move || thread_status_icon("thread-relay", status.get()))
    }
}

#[derive(Clone, Copy)]
struct RelayApp {
    session: RelaySession,
    settings: SettingsModel,
    settings_open: Signal<bool>,
    toasts: Toasts,
    shell: ThreadShell,
    cloud_expanded: Signal<bool>,
    relay_expanded: Signal<bool>,
}

impl RelayApp {
    fn new(session: RelaySession, settings: SettingsModel, toasts: Toasts) -> Self {
        let collapsed = signal(false);
        let width = signal(None);
        Self {
            session,
            settings,
            settings_open: signal(false),
            toasts,
            shell: ThreadShell::new(
                memo(move || collapsed.get()),
                move |value| collapsed.set(value),
                PanelWidth::new(memo(move || width.get()), move |value| width.set(value)),
            ),
            cloud_expanded: signal(true),
            relay_expanded: signal(true),
        }
    }

    fn view(self) -> impl View {
        let root = if input().get_untracked().is_touch() { self.touch_view() } else { self.pointer_view() };
        InterfaceSize::current().bind(root)
    }

    fn overlays(self) -> Vec<AnyView> {
        let close = move || self.settings_open.set(false);
        let settings = show(move || self.settings_open.get(), move || settings(self.settings, close));
        vec![self.toasts.into_any(), settings.into_any()]
    }

    fn settings_button(self) -> impl View {
        settings_button(move || self.settings_open.set(true))
    }

    fn pointer_view(self) -> Div {
        let main = dynamic(move || {
            if self.session.is_open() {
                untrack(|| self.conversation()).into_any()
            } else {
                self.shell.no_thread().into_any()
            }
        });
        self.shell.view("relay", move || self.settings_button(), move || self.sidebar(), main, self.overlays())
    }

    fn sidebar(self) -> impl View {
        let expanded: Memo<bool> = memo(move || self.relay_expanded.get());
        let header = move || {
            dynamic(move || {
                let icon = if expanded.get() { IconName::FolderOpen } else { IconName::Folder };
                sidebar_group(
                    "project-relay".to_owned(),
                    RELAY.to_owned(),
                    ("project-relay-folder".to_owned(), icon),
                    expanded.get(),
                    move || self.relay_expanded.toggle(),
                    (),
                )
            })
        };
        cloud_section(
            memo(move || self.cloud_expanded.get()),
            move || self.cloud_expanded.toggle(),
            move || {
                view! { <div w_full flex col>{header()}<show when={move || expanded.get()}>{self.row()}</show></div> }
            },
        )
    }

    fn row(self) -> impl View {
        let session = self.session;
        sidebar_thread_row(
            "thread-relay".to_owned(),
            move || session.is_open(),
            session.row_title(),
            session.icon(),
            None,
            move || {
                session.open();
            },
        )
    }

    fn conversation(self) -> Div {
        let session = self.session;
        let (thread, workspace) = session.open();
        let gutter = workspace.chat().transcript.gutter();
        let header = thread_header(
            move || if workspace.tab() == ThreadTab::Chat { gutter.get() } else { 0.0 },
            self.shell.reopen(),
            dynamic(move || breadcrumb().test_id("thread-path").min_w(0.0).current(session.title())),
            move || thread.with_core(|core| core.session().agent_name().to_owned()).unwrap_or_default(),
            workspace.switch(),
        );
        view! {
            <div relative size_full>
                {workspace.view(Header::Floating, move |reveal| workspace.dock(reveal))}
                {header}
            </div>
        }
    }

    fn touch_view(self) -> Div {
        let stack = nav_stack()
            .size_full()
            .page("/", move |_| self.threads_screen())
            .page(THREAD_ROUTE, move |_| self.conversation_screen());
        view! {
            <div test_id="relay" relative size_full flex col bg=Ground::Canvas text_color=Ink::Text font=FontRole::Ui body>
                <div relative size_full>{stack}</div>
                {..self.overlays()}
            </div>
        }
    }

    fn threads_screen(self) -> impl View {
        let state = scroll_handle();
        let window = window_handle();
        let header =
            nav_bar("Threads".to_owned()).test_id("threads-nav").large().scroll(state).trailing(self.settings_button());
        let row = list_row()
            .test_id("thread-relay")
            .leading(self.session.icon())
            .chevron()
            .on_click(move || window.navigate(THREAD_ROUTE))
            .child(self.session.row_title().flex_1());
        view! {
            <div test_id="threads-screen" size_full flex col>
                {header}
                <scroll test_id="threads-list" flex_1 min_h=0.0 w_full scroll_handle=state items_center>
                    <div w_full max_w=INBOX_MAX_WIDTH flex col p=Space::X4>
                        {list_group().test_id("project-relay").title(RELAY).child(row)}
                    </div>
                </scroll>
            </div>
        }
    }

    fn conversation_screen(self) -> impl View {
        let (_, workspace) = self.session.open();
        let keyboard = keyboard_inset();
        view! {
            <div test_id="conversation-screen" size_full flex col focus_scope bg=Ground::Canvas>
                {nav_bar(move || self.session.title()).test_id("conversation-nav")}
                <div flex_1 min_h=0.0 pb={move || keyboard.get()} flex col>
                    <div flex_none py=Space::X1 flex justify_center>{workspace.switch()}</div>
                    <div flex_1 min_h=0.0>{workspace.view(Header::Above, move |reveal| workspace.dock(reveal))}</div>
                </div>
            </div>
        }
    }
}

const RELAY: &str = "Relay";
const THREAD_ROUTE: &str = "/thread";
/// Where the user's saved themes are stored.
const APPEARANCE_KEY: &str = "hosted-appearance";
const INBOX_MAX_WIDTH: f32 = 600.0;

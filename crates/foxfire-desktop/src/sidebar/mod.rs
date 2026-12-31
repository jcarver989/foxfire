mod listing;
mod row;

pub(crate) use listing::{SwitcherEntry, project_name};

use crate::agents::{AGENTS_SECTION, AgentProfile, Agents, KNOWN_AGENTS, KnownAgent};
use crate::app::{EditSettingsFile, OpenSettings, OpenThreadSwitcher, SETTINGS_KEYS, SWITCHER_KEYS, chord};
use crate::clock::Clock;
use crate::history::git_root;
use crate::platform::{PathPrompt, Platform};
use crate::registry::{Collapsed, Registry};
use crate::remotes::{Action, Fleet, RemoteSpec};
use crate::sessions::SessionKey;
use crate::threads::{Thread, ThreadManager};
use crate::ui::spawn_in;
use crate::ui::tokens::{HAIRLINE, ICON_SIZE_SMALL, Radius, Space};
use crate::ui::{
    IconName, ListRow, MenuItem, NoticeTone, Slotted, Toasts, UiStyles, cloud_section, context_menu, dispatch,
    icon_button, icon_slot, list_row, section_header, settings_button, sidebar_group, toast,
};
use listing::{Listing, RemoteSection, Row, Section};
use rouge::core::{
    AnyView, Color, Div, DragPhase, Ink, IntoProp, Path as IconPath, Point, PointerButton, Styled, View, div, dynamic,
    each, icon, show, text, view,
};
use rouge::reactive::{Callback, Memo, ReadSignal, Scope, Signal, Stored, memo, signal, stored, untrack};
use rouge::widgets::{SortHandle, sortable_by};
use serde_json::json;
use std::iter::once;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

pub use crate::ui::MIN_MAIN_WIDTH;

#[derive(Clone, Copy)]
pub struct Sidebar {
    threads: ThreadManager,
    registry: Registry,
    agents: Signal<Agents>,
    fleet: Fleet,
    platform: Stored<Rc<dyn Platform>>,
    toasts: Toasts,
    sources: Sources,
    sections: Memo<Vec<Section>>,
    remotes: Memo<Vec<RemoteSection>>,
    scope: Scope,
}

#[derive(Clone, Copy)]
struct Sources {
    threads: ThreadManager,
    registry: Registry,
    fleet: Fleet,
    clock: Stored<Arc<dyn Clock>>,
    rename: Signal<Option<SessionKey>>,
}

impl Sidebar {
    pub(crate) fn new(
        threads: ThreadManager,
        registry: Registry,
        agents: Signal<Agents>,
        fleet: Fleet,
        clock: Arc<dyn Clock>,
        platform: Stored<Rc<dyn Platform>>,
    ) -> Self {
        let sources = Sources { threads, registry, fleet, clock: stored(clock), rename: signal(None) };
        #[allow(
            clippy::redundant_closure_for_method_calls,
            reason = "The method path cannot name the listing's borrowed lifetime."
        )]
        let (sections, remotes) = (
            memo(move || sources.with_listing(|listing| listing.sections())),
            memo(move || sources.with_listing(|listing| listing.remotes())),
        );
        let toasts = Toasts::current();
        Self { threads, registry, agents, fleet, platform, toasts, sources, sections, remotes, scope: Scope::new() }
    }

    pub(crate) fn new_thread(self) {
        if let Some(root) = self.default_project() {
            self.new_thread_in(&root);
        }
    }

    pub(crate) fn new_cloud_thread(self) {
        if let Some(remote) = self.default_remote() {
            self.threads.new_cloud_thread(&remote);
        }
    }

    pub(crate) fn live_order(self) -> Vec<Thread> {
        let listed = self
            .sections
            .with(|sections| sections.iter().flat_map(|section| section.threads.iter().copied()).collect::<Vec<_>>());
        let cloud = self.remotes.with(|remotes| {
            remotes.iter().flat_map(|section| &section.rows).filter_map(|row| row.thread).collect::<Vec<_>>()
        });
        let mut order: Vec<Thread> = listed.into_iter().chain(cloud).collect();
        for thread in self.threads.threads() {
            if !order.contains(&thread) {
                order.push(thread);
            }
        }
        order
    }

    pub(crate) fn switcher_entries(self) -> Vec<SwitcherEntry> {
        let order = self.live_order();
        self.with_listing(|listing| listing.switcher_entries(&order))
    }

    pub(crate) fn controls() -> impl View {
        vec![
            view! {
                <icon_button test_id="search-threads" icon=IconName::Search label="Search threads"
                             shortcut={chord(SWITCHER_KEYS)} on_click={|| dispatch(OpenThreadSwitcher)}/>
            }
            .into_any(),
            settings_button(|| dispatch(OpenSettings)).shortcut(chord(SETTINGS_KEYS)).into_any(),
        ]
    }

    pub(crate) fn sections(self) -> impl View {
        vec![self.local().into_any(), self.cloud().into_any()]
    }

    fn with_listing<T>(self, read: impl FnOnce(&Listing<'_>) -> T) -> T {
        self.sources.with_listing(read)
    }

    fn is_collapsed(self, group: &Collapsed) -> bool {
        self.registry.with(|state| state.collapsed.contains(group))
    }

    fn toggle(self, group: Collapsed) {
        self.registry.update(|state| state.toggle_collapsed(group));
    }

    fn new_thread_in(self, root: &Path) {
        let catalog = self.agents.with(|agents| agents.catalog(root));
        let last = self.registry.with(|state| state.last_agents.get(root).cloned());
        let agent = last.and_then(|name| catalog.get(&name)).or_else(|| catalog.default_agent()).cloned();
        if let Some(agent) = agent {
            self.threads.new_thread(agent);
        }
    }

    fn add_agent(self, root: &Path, agent: KnownAgent) {
        let Some(added) = self.agents.try_update(|agents| agents.add(agent)) else { return };
        match added {
            Ok(()) => self.new_thread_in(root),
            Err(error) => {
                tracing::warn!(%error, agent = agent.name, "could not add an agent");
                self.toasts.show(
                    toast(format!("Couldn't add {}", agent.name)).detail(error.to_string()).tone(NoticeTone::Error),
                );
            }
        }
    }

    fn define_agent(self) {
        let Some(settings) = self.agents.with(|agents| agents.settings().cloned()) else {
            return;
        };
        let added = settings.update(|sections| {
            sections.entry(AGENTS_SECTION).or_insert_with(|| json!({}));
        });
        if let Err(error) = added {
            tracing::warn!(%error, "could not give the settings file a place for agents");
        }
        dispatch(EditSettingsFile);
    }

    fn open_problem(self, file: &Path) {
        if self.agents.with(|agents| agents.settings().cloned()).is_some_and(|settings| settings.path() == file) {
            dispatch(EditSettingsFile);
        } else {
            self.open_path(file);
        }
    }

    fn new_thread_with(self, agent: AgentProfile) {
        self.registry.update(|state| {
            state.last_agents.insert(agent.workspace.clone(), agent.name.clone());
        });
        self.threads.new_thread(agent);
    }

    fn default_project(self) -> Option<PathBuf> {
        let selected = self.threads.selected().and_then(|thread| thread.project());
        selected.or_else(|| self.sections.with(|sections| sections.first().map(|section| section.root.clone())))
    }

    fn default_remote(self) -> Option<RemoteSpec> {
        let selected = self.threads.selected().and_then(|thread| thread.target().remote_name().map(str::to_owned));
        self.fleet.with_inventory(|inventory| {
            selected
                .and_then(|name| inventory.remote(&name))
                .filter(|remote| starts_threads(remote))
                .or_else(|| inventory.remotes().iter().find(|remote| starts_threads(remote)))
                .cloned()
        })
    }

    fn browse_for_project(self) {
        let prompt = PathPrompt { title: "Add project".to_owned(), directories: true, multiple: false };
        let picked = self.platform.with(|platform| platform.pick_paths(prompt));
        let registry = self.registry;
        spawn_in(self.scope, async move {
            let Some(paths) = picked.await else {
                return;
            };
            registry.update(|state| {
                for path in paths {
                    state.add_project(git_root(&path));
                }
            });
        });
    }

    fn remove_project(self, root: &Path) {
        if self.threads.projects().iter().all(|project| project != root) {
            let next = self.registry.with_untracked(|state| {
                let index = state.projects.iter().position(|project| project == root)?;
                state.projects.get(index + 1).cloned()
            });
            self.registry.update(|state| state.projects.retain(|project| project != root));
            let registry = self.registry;
            // The menu that asked for this is closing, and a callback made in its scope would close with it.
            let removed = root.to_owned();
            let undo = self.scope.run(|| {
                Callback::from(move || {
                    registry.update(|state| {
                        if !state.projects.contains(&removed) {
                            let at = next
                                .as_ref()
                                .and_then(|next| state.projects.iter().position(|root| root == next))
                                .unwrap_or(state.projects.len());
                            state.projects.insert(at, removed.clone());
                        }
                    });
                })
            });
            self.toasts.show(toast(format!("Removed {} from the sidebar", project_name(root))).action("Undo", undo));
        }
    }

    fn start_rename(self, session_id: SessionKey) {
        self.sources.rename.set(Some(session_id));
    }

    fn commit_rename(self, title: &str) {
        if let Some(session_id) = self.sources.rename.get_untracked() {
            self.sources.rename.set(None);
            self.registry.update(|state| state.rename(session_id, title));
        }
    }

    fn cancel_rename(self) {
        if self.sources.rename.with_untracked(Option::is_some) {
            self.sources.rename.set(None);
        }
    }

    fn local(self) -> impl View {
        let collapsed = memo(move || self.is_collapsed(&Collapsed::Section(LOCAL.to_owned())));
        let header = move || {
            let add = view! {
                <icon_button test_id="add-project" icon=IconName::FolderPlus label="Add project"
                             on_click={move || self.browse_for_project()}/>
            };
            view! {
                <section_header test_id="section-local" title="Local" expanded={!collapsed.get()}
                                icon=IconName::Laptop
                                action={add.into_any()} actions_always_visible
                                on_toggle={move || self.toggle(Collapsed::Section(LOCAL.to_owned()))}/>
            }
        };
        let sections = self.sections;
        view! {
            <div flex col gap=Space::X1>
                <dynamic>{header()}</dynamic>
                <show when={move || !collapsed.get()}>
                    <div flex col gap=Space::X1>
                        <show when={move || sections.with(Vec::is_empty)}>
                            {placeholder("local-empty", "Add a project to start a thread in it")}
                        </show>
                        <sortable_by items=sections key={|section: &Section| section.root.clone()}
                                     on_reorder={move |change| self.registry.update(|state| { change.apply(&mut state.projects); })}
                                     row={move |section, grip| self.section(section, grip)} gap=Space::X1/>
                    </div>
                </show>
            </div>
        }
    }

    fn cloud(self) -> impl View {
        let expanded = memo(move || !self.is_collapsed(&Collapsed::Section(CLOUD.to_owned())));
        let problem = memo(move || self.fleet.file_problem());
        let remotes = self.remotes;
        let shown = memo(move || !remotes.with(Vec::is_empty) || problem.with(Option::is_some));
        show(
            move || shown.get(),
            move || {
                cloud_section(
                    expanded,
                    move || self.toggle(Collapsed::Section(CLOUD.to_owned())),
                    move || {
                        view! {
                            <dynamic>{problem.get().map(|problem| placeholder("cloud-problem", problem))}</dynamic>
                            <each items={move || remotes.get()} key={|section: &RemoteSection| section.remote.name.clone()} let:section>
                                {self.remote(section)}
                            </each>
                        }
                    },
                )
            },
        )
    }

    fn section(self, section: ReadSignal<Section>, grip: SortHandle) -> impl View {
        let root = section.with_untracked(|section| section.root.clone());
        let name = project_name(&root);
        let id = format!("project-{name}");
        let collapsed = memo(move || section.with(|section| section.collapsed));
        let header = {
            let (root, name, id) = (root.clone(), name.clone(), id.clone());
            move || {
                let collapsed = collapsed.get();
                self.agents.with(|_| ());
                untrack(|| {
                    let folder = if collapsed { IconName::Folder } else { IconName::FolderOpen };
                    let actions_root = root.clone();
                    self.group_header(Header {
                        id: id.clone(),
                        label: name.clone(),
                        icon: (format!("{id}-folder"), folder),
                        group: Collapsed::Project(root.clone()),
                        collapsed,
                        actions: ("Project actions", self.project_actions(&actions_root)),
                        new_thread: self.new_thread_button(&id, &name, &root),
                    })
                })
            }
        };
        let header = gripped(grip, &id, format!("Reorder project {name}"), dynamic(header));
        let rows = sortable_by(
            move || section.with(|section| section.threads.clone()),
            Clone::clone,
            move |change| self.threads.reorder(&root, &change),
            move |thread, grip| {
                let thread = thread.get_untracked();
                let row = memo(move || self.with_listing(|listing| listing.live_row(thread)));
                let id = row.with_untracked(|row| row.key.selector());
                gripped(
                    grip,
                    &id,
                    move || row.with(|row| format!("Reorder thread {}", row.title)),
                    dynamic(move || row::row(&self, &row.get())),
                )
            },
        );
        view! { <div w_full flex col>{header}{rows}</div> }
    }

    fn new_thread_button(self, id: &str, name: &str, root: &Path) -> AnyView {
        let catalog = self.agents.with(|agents| agents.catalog(root));
        let button_id = format!("{id}-new-thread");
        let label = format!("New thread in {name}");
        if catalog.agents().len() == 1 && catalog.problems().is_empty() {
            let root = root.to_path_buf();
            return view! {
                <icon_button test_id=button_id icon=IconName::Plus label on_click={move || self.new_thread_in(&root)}/>
            }
            .into_any();
        }
        let agents = catalog.agents().iter().map(|agent| {
            let agent = agent.clone();
            let id = format!("new-thread-agent-{}", agent.name);
            MenuItem::callback(agent.name.clone(), move || self.new_thread_with(agent.clone())).id(id)
        });
        let discovered = catalog.agents().is_empty().then(|| self.discovered_agents(root)).into_iter().flatten();
        let problems = catalog.problems().iter().enumerate().map(|(index, problem)| {
            let file = problem.path().to_path_buf();
            MenuItem::callback(problem.to_string(), move || self.open_problem(&file))
                .id(format!("new-thread-problem-{index}"))
                .icon(IconName::CircleX)
        });
        let items: Vec<MenuItem> =
            [("Start with", agents.collect()), ("Set up", discovered.collect()), ("Problems", problems.collect())]
                .into_iter()
                .filter(|(_, group): &(_, Vec<MenuItem>)| !group.is_empty())
                .flat_map(|(title, group)| once(MenuItem::label(title)).chain(group))
                .collect();
        view! {
            <context_menu items dropdown><icon_button test_id=button_id icon=IconName::Plus label/></context_menu>
        }
        .into_any()
    }

    /// With no agents to start a thread with, the known ones found on `PATH`, and the file to define others in.
    fn discovered_agents(self, root: &Path) -> Vec<MenuItem> {
        let found = KNOWN_AGENTS
            .iter()
            .filter(|agent| self.platform.with(|platform| platform.find_program(agent.command).is_some()))
            .map(|&agent| {
                let root = root.to_path_buf();
                MenuItem::callback(format!("Add {}", agent.name), move || self.add_agent(&root, agent))
                    .id(format!("new-thread-add-{}", agent.name))
                    .icon(IconName::Plus)
            });
        let edit = self.agents.with(|agents| agents.settings().cloned()).map(|_| {
            MenuItem::callback("Define an agent in settings.json…", move || self.define_agent())
                .id("new-thread-define-agent")
                .icon(IconName::FileText)
        });
        found.chain(edit).collect()
    }

    fn remote(self, section: ReadSignal<RemoteSection>) -> impl View {
        let remote = section.with_untracked(|section| section.remote.clone());
        let id = format!("remote-{}", remote.name);
        let starts = starts_threads(&remote);
        let header = {
            let (remote, id) = (remote.clone(), id.clone());
            move || {
                let collapsed = section.with(|section| section.collapsed);
                let new_thread = {
                    let remote = remote.clone();
                    let label = format!("New thread on {}", remote.name);
                    view! {
                        <icon_button test_id={format!("{id}-new-thread")} icon=IconName::Plus label disabled={!starts}
                                     on_click={move || {
                                         self.threads.new_cloud_thread(&remote);
                                     }}/>
                    }
                    .into_any()
                };
                self.group_header(Header {
                    id: id.clone(),
                    label: remote.name.clone(),
                    icon: (format!("{id}-icon"), IconName::Cpu),
                    group: Collapsed::Remote(remote.name.clone()),
                    collapsed,
                    actions: ("Remote actions", self.remote_actions()),
                    new_thread,
                })
            }
        };
        let body = move || {
            let (collapsed, problem, empty) =
                section.with(|section| (section.collapsed, section.problem.clone(), section.rows.is_empty()));
            if collapsed {
                return None;
            }
            if let Some(problem) = problem {
                return Some(placeholder(format!("{id}-problem"), problem));
            }
            empty.then(|| {
                let text = match (remote.is_static(), starts) {
                    (true, _) => "No threads. Start one…",
                    (false, true) => "Nothing running. Launch one…",
                    (false, false) => "Nothing running",
                };
                let remote = remote.clone();
                let empty = placeholder(format!("{id}-empty"), text);
                if starts {
                    empty.on_click(move || {
                        self.threads.new_cloud_thread(&remote);
                    })
                } else {
                    empty
                }
            })
        };
        view! {
            <div w_full flex col>
                <dynamic>{header()}</dynamic>
                <dynamic>{body()}</dynamic>
                <each items={move || section.with(|section| section.rows.clone())} key={|row: &Row| row.key.clone()}
                      let:row>
                    <dynamic>{row::row(&self, &row.get())}</dynamic>
                </each>
            </div>
        }
    }

    fn group_header(self, header: Header) -> Div {
        let Header { id, label, icon, group, collapsed, actions, new_thread } = header;
        let (actions_label, items) = actions;
        let actions_id = format!("{id}-actions");
        let controls = view! {
            <context_menu items dropdown><icon_button test_id=actions_id icon=IconName::Ellipsis label=actions_label/></context_menu>
            {new_thread}
        };
        sidebar_group(id, label, icon, !collapsed, move || self.toggle(group.clone()), controls)
    }

    fn project_actions(self, root: &Path) -> Vec<MenuItem> {
        let root = root.to_path_buf();
        vec![
            MenuItem::callback("Remove from sidebar", move || self.remove_project(&root))
                .id("menu-remove-project")
                .icon(IconName::X),
        ]
    }

    fn remote_actions(self) -> Vec<MenuItem> {
        let fleet = self.fleet;
        let refresh = MenuItem::callback("Refresh", move || fleet.refresh())
            .id("menu-refresh-instances")
            .icon(IconName::RotateCw);
        let edit = self.agents.with(|agents| agents.settings().cloned()).map(|_| {
            MenuItem::callback("Edit remotes in settings.json…", || dispatch(EditSettingsFile))
                .id("menu-edit-remotes")
                .icon(IconName::Pencil)
        });
        once(refresh).chain(edit).collect()
    }

    fn open_path(self, path: &Path) {
        let target = path.display().to_string();
        self.platform.with(|platform| platform.open(&target));
    }
}

impl Sources {
    fn with_listing<T>(self, read: impl FnOnce(&Listing<'_>) -> T) -> T {
        let now = self.clock.with(|clock| clock.now());
        self.registry.with(|state| {
            self.rename.with(|rename| {
                read(&Listing { state, threads: self.threads, fleet: self.fleet, renaming: rename.as_ref(), now })
            })
        })
    }
}

struct Header {
    id: String,
    label: String,
    icon: (String, IconName),
    group: Collapsed,
    collapsed: bool,
    actions: (&'static str, Vec<MenuItem>),
    new_thread: AnyView,
}

const LOCAL: &str = "local";
const CLOUD: &str = "cloud";

fn starts_threads(remote: &RemoteSpec) -> bool {
    remote.is_static() || remote.can(Action::Launch)
}

fn gripped<T>(handle: SortHandle, id: &str, label: impl IntoProp<String, T>, body: impl View) -> Div {
    const GROUP: &str = "sidebar-sort-row";
    let (focused, dragging) = (signal(false), signal(false));
    let mut path = IconPath::builder();
    for y in [2.0, 6.0, 10.0] {
        for x in [4.0, 8.0] {
            path = path.circle(Point::new(x, y), 1.15);
        }
    }
    let color = move || if dragging.get() { Ink::Accent } else { Ink::Muted };
    let dots = view! {
        <div pass_through size=ICON_SIZE_SMALL invisible group_hover=(GROUP, Styled::visible)
             when=(move || focused.get() || dragging.get(), Styled::visible)>
            <icon path={path.build()} view_box=(12.0, 12.0) color=color size_full/>
        </div>
    };
    let grip = handle.bind(view! {
        <div test_id={format!("{id}-grip")} access_label=label flex flex_none items_center justify_center
             w=Space::X4 rounded=Radius::Inner border=HAIRLINE border_color=Color::TRANSPARENT
             on_focus={move |event| focused.set(event.visible)}
             on_blur={move |_| focused.set(false)}
             on_pointer_down={move |event| {
                 if event.button == PointerButton::Primary {
                     focused.set_if_changed(false);
                 }
             }}
             on_drag={move |event| {
                 if event.phase != DragPhase::Move {
                     dragging.set(event.phase == DragPhase::Start);
                 }
             }}>
            {dots}
        </div>
    });
    view! { <div flex w_full group=GROUP>{grip}<div flex_1 min_w=0.0>{body}</div></div> }
}

fn placeholder(id: impl Into<String>, label: impl Into<String>) -> ListRow {
    let (id, label): (String, String) = (id.into(), label.into());
    view! {
        <list_row test_id=id depth=1>
            {icon_slot()}
            <div flex_1 min_w=0.0 py=Space::X1><text caption muted>{label}</text></div>
        </list_row>
    }
}

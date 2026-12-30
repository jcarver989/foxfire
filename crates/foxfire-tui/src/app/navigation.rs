use super::App;
use super::config::build_theme_entries;
use crate::command::HostCommand;
use crate::renderer::DrawContext;
use crate::screens::artifact_review::ArtifactReviewScreen;
use crate::screens::git_diff::GitDiffScreen;
use crate::settings::overlay::{SettingsChange, SettingsOverlay};
use crate::surfaces::modal::ElicitationModal;
use crate::surfaces::session_picker::SessionPicker;
use crate::surfaces::workspace_picker::WorkspacePicker;
use foxfire_core::elicitation::{ElicitationAnswer, ElicitationId};
use foxfire_core::session_core::SessionView;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

/// The full-screen destinations in the application.
pub enum Route {
    Conversation,
    GitReview(Box<GitDiffScreen>),
    ArtifactReview(Box<ArtifactReviewScreen>),
}

/// The transient destination above the active route. Only one overlay receives
/// normal input at a time.
pub enum Overlay {
    Settings(Box<SettingsOverlay>),
    Sessions(SessionPicker),
    Workspaces(WorkspacePicker),
}

impl Route {
    pub fn is_fullscreen(&self) -> bool {
        !matches!(self, Self::Conversation)
    }
}

impl App {
    pub fn render_route(&mut self, area: Rect, buf: &mut Buffer, cx: &mut DrawContext<'_>) -> Option<Position> {
        match &mut self.route {
            Route::Conversation => None,
            Route::GitReview(screen) => screen.render(area, buf, cx),
            Route::ArtifactReview(screen) => screen.render(area, buf, cx),
        }
    }

    pub fn render_overlay(&mut self, area: Rect, buf: &mut Buffer, cx: &mut DrawContext<'_>) -> Option<Position> {
        let cursor = match self.overlay.as_mut() {
            Some(Overlay::Settings(overlay)) => {
                return overlay.render(area, buf, cx, self.core.session(), self.elicitation.as_mut());
            }
            Some(Overlay::Sessions(picker)) => picker.render(area, buf, cx),
            Some(Overlay::Workspaces(picker)) => picker.render(area, buf, cx),
            None => None,
        };
        match self.elicitation.as_mut() {
            Some(modal) => modal.render(area, buf, cx),
            None => cursor,
        }
    }

    pub fn needs_mouse_capture(&self) -> bool {
        match &self.elicitation {
            Some(modal) => modal.needs_mouse_capture(),
            None => self.overlay.is_some() || self.route.is_fullscreen() || self.composer.has_open_overlay(),
        }
    }

    pub(super) fn open_overlay(&mut self, overlay: Overlay) {
        self.close_overlay();
        self.overlay = Some(overlay);
    }

    pub(super) fn open_route(&mut self, route: Route) {
        match &self.route {
            Route::GitReview(_) => self.update_core(SessionView::close_git_review),
            Route::ArtifactReview(screen) => self.cancel_elicitation(screen.id()),
            Route::Conversation => {}
        }
        if route.is_fullscreen() {
            self.queue(HostCommand::ListThemes);
        }
        self.close_overlay();
        self.route = route;
    }

    pub(super) fn close_active(&mut self) {
        if self.has_modal() {
            self.close_overlay();
        } else {
            self.return_to_conversation();
        }
    }

    /// Closes the overlay along with any question shown over it.
    pub(super) fn close_overlay(&mut self) {
        let closed = self.overlay.take();
        self.dismiss_elicitation();
        if let Some(Overlay::Workspaces(_)) = closed {
            self.update_core(SessionView::cancel_workspace_pick);
        }
    }

    pub(super) fn dismiss_elicitation(&mut self) {
        if let Some(modal) = self.elicitation.take() {
            self.cancel_elicitation(modal.id());
        }
    }

    pub(super) fn cancel_elicitation(&mut self, id: ElicitationId) {
        self.update_core(|core| core.answer_elicitation(id, ElicitationAnswer::Cancel));
    }

    /// Answers `id`, closing the modal that was asking it.
    pub(super) fn answer_elicitation(&mut self, id: ElicitationId, answer: ElicitationAnswer) {
        self.elicitation.take_if(|modal| modal.id() == id);
        self.update_core(|core| core.answer_elicitation(id, answer));
    }

    /// The modal, if it is still asking `id`.
    pub(super) fn elicitation_mut(&mut self, id: ElicitationId) -> Option<&mut ElicitationModal> {
        self.elicitation.as_mut().filter(|modal| modal.id() == id)
    }

    pub(super) fn return_to_conversation(&mut self) {
        self.open_route(Route::Conversation);
    }

    pub(super) fn apply_settings_change(&mut self, change: &SettingsChange) {
        if let Some(Overlay::Settings(overlay)) = self.overlay.as_mut() {
            overlay.apply_change(change);
        }
    }

    pub(super) fn open_settings(&mut self) {
        let overlay = SettingsOverlay::new(self.core.session(), build_theme_entries(&self.ui.settings, &[]));
        self.open_overlay(Overlay::Settings(Box::new(overlay)));
        self.queue(HostCommand::ListThemes);
    }
}

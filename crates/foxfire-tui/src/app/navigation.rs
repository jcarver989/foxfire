use super::App;
use super::config::build_theme_entries;
use crate::command::HostCommand;
use crate::settings::overlay::{SettingsChange, SettingsOverlay};
use crate::surfaces::modal::ElicitationModal;
use crate::surfaces::session_picker::SessionPicker;
use crate::surfaces::workspace_picker::WorkspacePicker;
use crate::theme::Theme;
use foxfire_core::elicitation::{ElicitationAnswer, ElicitationId};
use foxfire_core::session_core::SessionView;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

/// Only one overlay receives normal input at a time.
pub enum Overlay {
    Settings(Box<SettingsOverlay>),
    Sessions(SessionPicker),
    Workspaces(WorkspacePicker),
}

impl App {
    pub fn render_overlay(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<Position> {
        let cursor = match self.overlay.as_mut() {
            Some(Overlay::Settings(overlay)) => {
                return overlay.render(area, buf, theme, self.core.session(), self.elicitation.as_mut());
            }
            Some(Overlay::Sessions(picker)) => picker.render(area, buf, theme),
            Some(Overlay::Workspaces(picker)) => picker.render(area, buf, theme),
            None => None,
        };
        match self.elicitation.as_mut() {
            Some(modal) => modal.render(area, buf, theme),
            None => cursor,
        }
    }

    pub fn needs_mouse_capture(&self) -> bool {
        match &self.elicitation {
            Some(modal) => modal.needs_mouse_capture(),
            None => self.overlay.is_some() || self.composer.has_open_overlay(),
        }
    }

    pub(super) fn open_overlay(&mut self, overlay: Overlay) {
        self.close_overlay();
        self.overlay = Some(overlay);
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

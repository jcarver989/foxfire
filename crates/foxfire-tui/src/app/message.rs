use crate::command::HostCommandResult;
use crossterm::event::Event;
use foxfire_core::session_core::ViewInput;
use std::time::Instant;

pub enum Message {
    Terminal(Event),
    Session(Box<ViewInput>),
    Host(Box<HostCommandResult>),
    Tick(Instant),
}

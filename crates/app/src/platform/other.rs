//! Systems without media keys, screen control or a way to stay awake yet.
use crate::app::Lectern;
use crate::events::Event;
use std::rc::Weak;

pub struct MediaKeys;

impl MediaKeys {
    pub fn new(_app: Weak<Lectern>) -> Self {
        Self
    }

    pub fn on_event(&self, _app: &Lectern, _event: &Event) {}

    pub fn close(&self) {}
}

#[derive(Default)]
pub struct ScreenControl;

impl ScreenControl {
    pub fn available(&self) -> bool {
        false
    }

    pub fn turn_off(self: &std::rc::Rc<Self>) {}

    pub fn restore_now(&self) {}

    pub fn user_active(&self) {}
}

#[derive(Default)]
pub struct StayAwake;

impl StayAwake {
    pub fn set(&self, _on: bool) {}
}

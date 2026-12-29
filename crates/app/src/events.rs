//! What happens in the app, told to everything that wants to know.
use lectern_core::scanner::Stats;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Debug, Clone)]
pub enum Event {
    /// Playing or paused.
    State,
    Position(f64),
    Chapter,
    /// Another book is loaded, or the loaded one looks different now.
    Book,
    BookFinished,
    Rate,
    Seeked(f64),
    /// Playing somewhere else, or here again.
    Casting,
    /// What the "Play On" menu shows is different now.
    Devices,
    PlaybackError(String),
    /// Books came, went or changed.
    Library,
    BookUpdated(i64),
    Bookmarks(i64),
    Sleep,
    SleepTick(f64),
    SleepExpired,
    SleepEndedByPause,
    ScanStarted,
    ScanProgress(usize, usize),
    ScanFinished(Stats),
}

type Handler = Rc<dyn Fn(&Event)>;

#[derive(Default)]
pub struct Events {
    handlers: RefCell<Vec<(u64, Handler)>>,
    next: Cell<u64>,
}

impl Events {
    pub fn connect(&self, f: impl Fn(&Event) + 'static) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        self.handlers.borrow_mut().push((id, Rc::new(f)));
        id
    }

    pub fn disconnect(&self, id: u64) {
        self.handlers.borrow_mut().retain(|h| h.0 != id);
    }

    pub fn emit(&self, event: &Event) {
        // a handler may connect or disconnect others
        let handlers: Vec<Handler> = self.handlers.borrow().iter().map(|h| h.1.clone()).collect();
        for h in handlers {
            h(event);
        }
    }

    /// Lets go of everything the handlers hold.
    pub fn clear(&self) {
        let old = std::mem::take(&mut *self.handlers.borrow_mut());
        drop(old);
    }
}

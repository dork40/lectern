//! Notices new, moved and removed files in the library folders.
use gtk::{gio, gio::prelude::*, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

const WAIT: Duration = Duration::from_millis(2500);
const MAX_FOLDERS: usize = 5000;

pub struct Watcher {
    monitors: RefCell<HashMap<PathBuf, gio::FileMonitor>>,
    timer: RefCell<Option<glib::SourceId>>,
    changed: Box<dyn Fn()>,
}

fn hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b"."))
}

impl Watcher {
    pub fn new(changed: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self { monitors: RefCell::default(), timer: RefCell::default(), changed: Box::new(changed) })
    }

    pub fn watch(self: &Rc<Self>, roots: &[String]) {
        for (_, m) in self.monitors.take() {
            m.cancel();
        }
        let mut todo: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        while let Some(folder) = todo.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            let folders = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path());
            todo.extend(folders.filter(|p| !hidden(p)));
            self.add(&folder);
            if self.monitors.borrow().len() >= MAX_FOLDERS {
                log::warn!("not watching more than {MAX_FOLDERS} folders");
                return;
            }
        }
    }

    fn add(self: &Rc<Self>, folder: &Path) {
        let file = gio::File::for_path(folder);
        match file.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            Ok(m) => {
                let me: Weak<Self> = Rc::downgrade(self);
                m.connect_changed(move |_, file, _, event| {
                    if let Some(me) = me.upgrade() {
                        me.on_change(file, event);
                    }
                });
                self.monitors.borrow_mut().insert(folder.into(), m);
            }
            Err(e) => log::debug!("cannot watch {}: {}", folder.display(), e.message()),
        }
    }

    fn on_change(self: &Rc<Self>, file: &gio::File, event: gio::FileMonitorEvent) {
        use gio::FileMonitorEvent as E;
        let new = matches!(event, E::Created | E::MovedIn);
        if !new && !matches!(event, E::Deleted | E::MovedOut | E::Renamed | E::ChangesDoneHint) {
            return;
        }
        let Some(path) = file.path().filter(|p| !hidden(p)) else { return };
        if new && path.is_dir() {
            self.add(&path);
        }
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        let me = self.clone();
        self.timer.replace(Some(glib::timeout_add_local_once(WAIT, move || {
            me.timer.take();
            log::info!("library folders changed; rescanning");
            (me.changed)();
        })));
    }
}

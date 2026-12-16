use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::config::Config;
use crate::worker::Cmd;

/// Config plus the command channel, shared by the tray menu and the settings window.
pub struct Shared {
    cfg: RefCell<Config>,
    tx: Sender<Cmd>,
}

impl Shared {
    pub fn new(cfg: Config, tx: Sender<Cmd>) -> Rc<Shared> {
        Rc::new(Shared { cfg: RefCell::new(cfg), tx })
    }

    pub fn cfg(&self) -> Config {
        self.cfg.borrow().clone()
    }

    pub fn send(&self, c: Cmd) {
        self.tx.send(c).ok();
    }

    pub fn modify(&self, f: impl FnOnce(&mut Config)) {
        let snapshot = {
            let mut c = self.cfg.borrow_mut();
            f(&mut c);
            c.clone()
        };
        snapshot.save();
        self.send(Cmd::Config(Box::new(snapshot)));
    }
}

/// Collapses a burst of slider events into one call after `ms` of quiet.
#[derive(Clone, Default)]
pub struct Debounce(Rc<Cell<u64>>);

impl Debounce {
    pub fn run(&self, ms: u64, f: impl Fn() + 'static) {
        let token = self.0.get() + 1;
        self.0.set(token);
        let cell = self.0.clone();
        gtk::glib::timeout_add_local(Duration::from_millis(ms), move || {
            if cell.get() == token {
                f();
            }
            gtk::glib::Continue(false)
        });
    }
}

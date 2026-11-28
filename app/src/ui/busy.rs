//! One shared "this is working" indicator for long-running actions.
//!
//! Long operations here (system builds, store scans, availability checks) take
//! minutes and give no progress events, so the honest display is an activity
//! spinner plus how long it has been running. The elapsed count also makes a
//! stuck operation obvious instead of silent.
//!
//! The spinner is libadwaita's: it is the one that matches GNOME's own busy
//! indicator, where the GTK spinner renders differently from the rest of the
//! desktop.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use libadwaita as adw;

/// Spinner plus a message and elapsed time, shown while work runs.
#[derive(Clone)]
pub struct BusyIndicator {
    widget: gtk4::Box,
    spinner: adw::Spinner,
    label: gtk4::Label,
    started: Rc<Cell<Option<Instant>>>,
    ticker: Rc<RefCell<Option<glib::SourceId>>>,
}

impl BusyIndicator {
    pub fn new() -> Self {
        let widget = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        widget.set_visible(false);
        let spinner = adw::Spinner::new();
        widget.append(&spinner);
        let label = gtk4::Label::new(None);
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_xalign(0.0);
        label.add_css_class("dim-label");
        widget.append(&label);
        Self {
            widget,
            spinner,
            label,
            started: Rc::new(Cell::new(None)),
            ticker: Rc::new(RefCell::new(None)),
        }
    }

    /// The widget to place in the page.
    pub fn widget(&self) -> &gtk4::Box {
        &self.widget
    }

    /// Show the indicator and start counting from now.
    pub fn start(&self, message: &str) {
        self.started.set(Some(Instant::now()));
        self.label.set_text(message);
        // An AdwSpinner animates whenever it is visible, so showing it is the
        // whole job (no start call, unlike the GTK spinner).
        self.widget.set_visible(true);
        self.spinner.set_visible(true);
        self.stop_ticker();

        // Tick once a second so the wait is visible and a stall is obvious.
        let label = self.label.clone();
        let message = message.to_string();
        let started = self.started.clone();
        let id = glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(started_at) = started.get() else {
                return glib::ControlFlow::Break;
            };
            let secs = started_at.elapsed().as_secs();
            label.set_text(&format!("{message} — {secs}s"));
            glib::ControlFlow::Continue
        });
        *self.ticker.borrow_mut() = Some(id);
    }

    /// Hide the indicator and stop counting.
    pub fn stop(&self) {
        self.started.set(None);
        self.stop_ticker();
        self.spinner.set_visible(false);
        self.widget.set_visible(false);
        self.label.set_text("");
    }

    fn stop_ticker(&self) {
        if let Some(id) = self.ticker.borrow_mut().take() {
            id.remove();
        }
    }
}

impl Default for BusyIndicator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a display; run under xvfb"]
    fn start_shows_the_row_and_stop_hides_it() {
        let _ = libadwaita::init();
        let indicator = BusyIndicator::new();
        assert!(!indicator.widget().is_visible());
        indicator.start("Checking the changes…");
        assert!(indicator.widget().is_visible());
        assert!(indicator.spinner.is_visible());
        assert_eq!(indicator.label.text().as_str(), "Checking the changes…");
        indicator.stop();
        assert!(!indicator.widget().is_visible());
        assert!(!indicator.spinner.is_visible());
    }
}

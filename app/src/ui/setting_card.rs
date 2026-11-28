//! The unified per-setting card control, shared by the Settings page and the
//! Updates upkeep surface so the same setting renders identically everywhere.
//! One card is a title row (name + info icon carrying `details`), the short
//! summary, and a horizontal control row: the control (switch, dropdown or
//! text entry), an inline capitalised `On`/`Off` for booleans, and an
//! always-visible `Reset to default` button.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

use gtk4::prelude::*;

use crate::config_value::{read_config_value, ConfigValue};
use crate::desired_state::{DesiredDoc, SettingValue};
use crate::settings::{self, Spec, ValueKind};

/// The control a setting renders as.
enum Control {
    Entry(gtk4::Entry),
    Switch(gtk4::Switch),
    /// Product-authored dropdown (settings::ValueKind::Choice).
    Dropdown(gtk4::ComboBoxText),
    /// Frequency dropdown plus a time-of-day entry (ValueKind::Schedule).
    Schedule {
        frequency: gtk4::ComboBoxText,
        time: gtk4::Entry,
    },
}

/// A live-value read result, applied to a card once the read lands.
enum LiveValue {
    Bool(bool),
    Str(String),
    /// The read failed (bad config, no evaluator, timeout). Carries the reason
    /// so the card can say so instead of showing a confident default.
    Failed(String),
}

/// A restored live value used when resetting a card to its system default.
enum RestoredValue {
    Bool(bool),
    Str(String),
}

impl Clone for Control {
    fn clone(&self) -> Self {
        match self {
            Control::Entry(e) => Control::Entry(e.clone()),
            Control::Switch(s) => Control::Switch(s.clone()),
            Control::Dropdown(c) => Control::Dropdown(c.clone()),
            Control::Schedule { frequency, time } => Control::Schedule {
                frequency: frequency.clone(),
                time: time.clone(),
            },
        }
    }
}

/// One setting card rendered with the unified controls (see module doc).
#[derive(Clone)]
pub struct SettingCard {
    card: gtk4::Box,
    /// The settings map key (== NixOS option path).
    pub key: &'static str,
    control: Control,
    /// Authored choices for a dropdown row; empty for other controls.
    choices: &'static [(&'static str, &'static str)],
    /// Inline status: capitalised On/Off beside boolean switches.
    status: Option<gtk4::Label>,
    /// Live system value for boolean rows (mirror-reality).
    live_bool: Cell<Option<bool>>,
    /// Live system value for entry/dropdown rows.
    live_str: RefCell<Option<String>>,
    /// Suppresses a widget handler during a programmatic prefill, so
    /// reflecting the live value never records a choice.
    syncing: Rc<Cell<bool>>,
    /// 'Reset to default': always visible, greyed when no change is stored.
    reset: gtk4::Button,
    /// Optional dim context under the control.
    hint: gtk4::Label,
    /// Dim "(reading the system value…)" note shown until the live read lands.
    reading: gtk4::Label,
    /// Visible while a live read is in flight, so a slow or stuck read shows.
    spinner: gtk4::Spinner,
    /// Another setting this one only applies under, when that is a switch.
    depends_on: Option<&'static str>,
    /// "Only applies when ... is on", shown while the dependency is off.
    depends_note: gtk4::Label,
    /// Whether this card's dependency is currently satisfied.
    dependency_met: Rc<Cell<bool>>,
    /// Whether the card is still awaiting its live value (control insensitive).
    loading: Rc<Cell<bool>>,
}

impl SettingCard {
    /// Build the card widget for `spec`. Call [`wire`] to connect handlers and
    /// [`refresh_live_values`] to preselect the mirror-reality live value.
    pub fn new(spec: &Spec) -> SettingCard {
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        card.add_css_class("card");
        card.set_margin_top(6);
        card.set_margin_start(4);
        card.set_margin_end(4);

        // Title row: heading + info icon carrying the detailed description.
        let title_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        let label = gtk4::Label::new(Some(spec.label));
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.add_css_class("heading");
        label.set_halign(gtk4::Align::Start);
        title_row.append(&label);
        let info = gtk4::Label::new(Some("ⓘ"));
        info.add_css_class("dim-label");
        info.set_halign(gtk4::Align::Start);
        info.set_valign(gtk4::Align::Start);
        info.set_tooltip_text(Some(spec.details));
        title_row.append(&info);
        card.append(&title_row);

        // Short summary, above the control.
        let blurb = gtk4::Label::new(Some(spec.blurb));
        blurb.set_xalign(0.0);
        blurb.set_wrap(true);
        blurb.add_css_class("dim-label");
        card.append(&blurb);

        // One horizontal row: the control, inline status (capitalised On/Off
        // for booleans), and the always-visible Reset button.
        let control_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        control_row.set_margin_top(6);

        let mut status: Option<gtk4::Label> = None;
        let reset = gtk4::Button::with_label("Reset to default");
        reset.set_valign(gtk4::Align::Center);
        reset.set_sensitive(false);

        let control = match spec.kind {
            ValueKind::Boolean => {
                let sw = gtk4::Switch::new();
                sw.set_valign(gtk4::Align::Center);
                // The switch itself carries no text; the setting name as its
                // tooltip gives it an accessible identity (naming the toggle
                // for screen readers and the UI driver).
                sw.set_tooltip_text(Some(spec.label));
                // Await the mirror-reality live read before the control is
                // usable, so a card never appears to change itself on load.
                sw.set_sensitive(false);
                control_row.append(&sw);
                let status_label = gtk4::Label::new(Some("Off"));
                status_label.set_valign(gtk4::Align::Center);
                status_label.add_css_class("dim-label");
                status_label.set_tooltip_text(Some("the value that will apply"));
                // On and Off differ in width; a fixed block keeps the Reset
                // button on the right from shifting when the toggle flips.
                status_label.set_width_chars(3);
                control_row.append(&status_label);
                status = Some(status_label);
                Control::Switch(sw)
            }
            ValueKind::Choice(options) => {
                let combo = gtk4::ComboBoxText::new();
                combo.append(None, "(use the system default)");
                for (value, plain) in options {
                    combo.append(Some(value), plain);
                }
                combo.set_active(Some(0));
                combo.set_hexpand(true);
                combo.set_sensitive(false);
                control_row.append(&combo);
                Control::Dropdown(combo)
            }
            ValueKind::Schedule => {
                let frequency = gtk4::ComboBoxText::new();
                for (value, plain) in settings::SCHEDULE_FREQUENCIES {
                    frequency.append(Some(value), plain);
                }
                frequency.set_active_id(Some("daily"));
                frequency.set_sensitive(false);
                control_row.append(&frequency);
                let time = gtk4::Entry::new();
                time.set_placeholder_text(Some("04:40"));
                time.set_width_chars(6);
                time.set_max_width_chars(6);
                time.set_sensitive(false);
                time.set_tooltip_text(Some("Time of day, 24-hour, like 04:40"));
                control_row.append(&time);
                Control::Schedule { frequency, time }
            }
            ValueKind::String => {
                let entry = gtk4::Entry::new();
                entry.set_placeholder_text(Some("(empty = use the system default)"));
                entry.set_hexpand(true);
                entry.set_sensitive(false);
                control_row.append(&entry);
                Control::Entry(entry)
            }
        };
        control_row.append(&reset);
        card.append(&control_row);

        let reading_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let spinner = gtk4::Spinner::new();
        spinner.set_valign(gtk4::Align::Center);
        spinner.start();
        reading_row.append(&spinner);
        let reading = gtk4::Label::new(Some("(reading the system value…)"));
        reading.set_wrap(true);
        reading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        reading.add_css_class("dim-label");
        reading.set_xalign(0.0);
        reading_row.append(&reading);
        card.append(&reading_row);

        // Optional context under the control (for example the system names a
        // device name is being chosen from).
        let hint = gtk4::Label::new(None);
        hint.add_css_class("dim-label");
        hint.set_xalign(0.0);
        hint.set_wrap(true);
        hint.set_visible(false);
        card.append(&hint);

        let depends_note = gtk4::Label::new(None);
        depends_note.add_css_class("dim-label");
        depends_note.set_xalign(0.0);
        depends_note.set_wrap(true);
        depends_note.set_visible(false);
        card.append(&depends_note);

        let choices = match spec.kind {
            ValueKind::Choice(options) => options,
            _ => &[],
        };

        SettingCard {
            card,
            key: spec.key,
            control,
            choices,
            status,
            live_bool: Cell::new(None),
            live_str: RefCell::new(None),
            syncing: Rc::new(Cell::new(false)),
            reset,
            hint,
            reading,
            spinner,
            depends_on: spec.depends_on,
            depends_note,
            dependency_met: Rc::new(Cell::new(true)),
            loading: Rc::new(Cell::new(true)),
        }
    }

    /// The setting this card only applies under, when it has one.
    pub fn dependency(&self) -> Option<&'static str> {
        self.depends_on
    }

    /// The value this card effectively holds, for a boolean enabler: the
    /// stored choice wins, otherwise the live system value.
    fn effective_bool(&self, desired: &Rc<RefCell<DesiredDoc>>) -> Option<bool> {
        settings::stored_bool(&desired.borrow().settings, self.key).or(self.live_bool.get())
    }

    /// The text this card effectively holds: the stored choice, otherwise the
    /// live system value.
    pub fn effective_str(&self) -> String {
        self.live_str.borrow().clone().unwrap_or_default()
    }

    /// Show (or clear) the dim context line under the control.
    pub fn set_hint(&self, text: Option<&str>) {
        match text {
            Some(text) => {
                self.hint.set_text(text);
                self.hint.set_visible(true);
            }
            None => self.hint.set_visible(false),
        }
    }

    /// Enable or grey this card according to its dependency.
    pub fn set_dependency_met(&self, met: bool, enabler_label: &str) {
        self.dependency_met.set(met);
        self.depends_note.set_visible(!met);
        self.depends_note
            .set_text(&format!("Only applies when {enabler_label} is on."));
        if met {
            if !self.loading.get() {
                self.set_control_sensitive(true);
            }
        } else {
            self.set_control_sensitive(false);
            self.reset.set_sensitive(false);
        }
    }

    fn set_control_sensitive(&self, sensitive: bool) {
        match &self.control {
            Control::Entry(e) => e.set_sensitive(sensitive),
            Control::Switch(s) => s.set_sensitive(sensitive),
            Control::Dropdown(c) => c.set_sensitive(sensitive),
            Control::Schedule { frequency, time } => {
                frequency.set_sensitive(sensitive);
                time.set_sensitive(sensitive);
            }
        }
    }

    /// Stop waiting on the read and let the user act, once.
    fn release_control(&self) {
        if !self.loading.replace(false) {
            return;
        }
        self.spinner.stop();
        self.set_control_sensitive(self.dependency_met.get());
    }

    /// Release the control and drop the reading note: the live value is known.
    fn set_loaded(&self) {
        self.release_control();
        self.reading.set_visible(false);
    }

    /// The built card widget, for appending into a page.
    pub fn card(&self) -> &gtk4::Box {
        &self.card
    }

    /// Whether this card's control is a boolean switch (drives how its live
    /// value is read).
    pub fn is_boolean(&self) -> bool {
        matches!(&self.control, Control::Switch(_))
    }

    /// Apply a freshly-read live system value: record it, preselect the
    /// effective value when nothing is stored, and refresh status/Reset.
    fn apply_live(&self, desired: &Rc<RefCell<DesiredDoc>>, live: LiveValue) {
        match live {
            LiveValue::Bool(b) => {
                self.live_bool.set(Some(b));
                let choice = settings::stored_bool(&desired.borrow().settings, self.key);
                if let Control::Switch(sw) = &self.control {
                    self.syncing.set(true);
                    sw.set_active(settings::bool_effective(b, choice));
                    self.syncing.set(false);
                }
                self.reset.set_sensitive(choice.is_some());
                if let Some(status_label) = &self.status {
                    status_label.set_text(settings::bool_word(choice.unwrap_or(b)));
                }
            }
            LiveValue::Str(raw) => {
                *self.live_str.borrow_mut() = Some(raw.clone());
                // The system default is a real value, so name it on the row
                // instead of leaving a bare "use the system default".
                if let Control::Dropdown(combo) = &self.control {
                    if !desired.borrow().settings.contains_key(self.key) {
                        self.name_default_choice(combo, &raw);
                    }
                }
                // Mirror-reality: preselect the live value when nothing is
                // stored, under the syncing guard so it is never a choice.
                if !desired.borrow().settings.contains_key(self.key) && !raw.is_empty() {
                    self.syncing.set(true);
                    match &self.control {
                        Control::Entry(entry) => entry.set_text(&raw),
                        Control::Dropdown(combo) => {
                            let _ = combo.set_active_id(Some(raw.as_str()));
                        }
                        Control::Schedule { frequency, time } => {
                            let (freq, at) = settings::parse_schedule(&raw);
                            let _ = frequency.set_active_id(Some(freq.as_str()));
                            time.set_text(&at);
                        }
                        Control::Switch(_) => {}
                    }
                    self.syncing.set(false);
                }
            }
            LiveValue::Failed(reason) => {
                // Never show a guessed value as if it were the system's: say
                // the read failed and leave the control usable.
                if let Some(status_label) = &self.status {
                    status_label.set_text("—");
                }
                self.reading
                    .set_text(&format!("Could not read the system value: {reason}"));
                self.reading.add_css_class("warning");
                // Keep the note visible; only the wait is over.
                self.release_control();
                return;
            }
        }
        self.set_loaded();
    }

    /// Label the dropdown's default row with the value it resolves to.
    fn name_default_choice(&self, combo: &gtk4::ComboBoxText, live: &str) {
        let default_row = match self.choices.iter().find(|(value, _)| *value == live) {
            Some((_, plain)) => format!("(use the system default: {plain})"),
            None => "(use the system default)".to_string(),
        };
        // Rebuild keeps the index mapping (0 = default, 1.. = choices).
        self.syncing.set(true);
        combo.remove_all();
        combo.append(None, &default_row);
        for (value, plain) in self.choices {
            combo.append(Some(value), plain);
        }
        combo.set_active(Some(0));
        self.syncing.set(false);
    }

    /// Connect the control and Reset handlers for a desired-state + save pair.
    pub fn wire(&self, desired: &Rc<RefCell<DesiredDoc>>, save: Rc<dyn Fn()>) {
        let key = self.key;
        match &self.control {
            Control::Entry(entry) => {
                if let Some(SettingValue::Str(s)) = desired.borrow().settings.get(key).cloned() {
                    entry.set_text(&s);
                    self.reset.set_sensitive(true);
                }
                let syncing = self.syncing.clone();
                let reset = self.reset.clone();
                let desired = desired.clone();
                let save = save.clone();
                let entry = entry.clone();
                entry.connect_changed(move |e| {
                    // A programmatic prefill must not be a stored choice.
                    if syncing.get() {
                        return;
                    }
                    let text = e.text().to_string();
                    if text.is_empty() {
                        e.remove_css_class("error");
                        e.set_tooltip_text(None);
                        desired.borrow_mut().settings.remove(key);
                        reset.set_sensitive(false);
                        save();
                        return;
                    }
                    match settings::validate(key, &SettingValue::Str(text.clone())) {
                        Ok(()) => {
                            e.remove_css_class("error");
                            e.set_tooltip_text(None);
                            desired
                                .borrow_mut()
                                .settings
                                .insert(key.to_string(), SettingValue::Str(text));
                            reset.set_sensitive(true);
                            save();
                        }
                        Err(reason) => {
                            e.add_css_class("error");
                            e.set_tooltip_text(Some(&reason));
                        }
                    }
                });
            }
            Control::Switch(sw) => {
                // Initial position: a stored choice if any, else the neutral
                // placeholder the live read corrects a moment later.
                let choice_now = settings::stored_bool(&desired.borrow().settings, key);
                sw.set_active(choice_now.unwrap_or(false));
                self.reset.set_sensitive(choice_now.is_some());
                if let Some(status_label) = &self.status {
                    status_label.set_text(settings::bool_word(choice_now.unwrap_or(false)));
                }
                let live_cell = self.live_bool.clone();
                let syncing = self.syncing.clone();
                let reset = self.reset.clone();
                let status = self.status.clone();
                let desired = desired.clone();
                let save = save.clone();
                let sw = sw.clone();
                sw.connect_state_set(move |_, active| {
                    if syncing.get() {
                        return glib::Propagation::Proceed;
                    }
                    let live = live_cell.get().unwrap_or(active);
                    let choice = settings::apply_bool_toggle(live, active);
                    match choice {
                        Some(b) => {
                            desired
                                .borrow_mut()
                                .settings
                                .insert(key.to_string(), SettingValue::Bool(b));
                        }
                        None => {
                            desired.borrow_mut().settings.remove(key);
                        }
                    }
                    reset.set_sensitive(choice.is_some());
                    if let Some(status_label) = &status {
                        status_label.set_text(settings::bool_word(choice.unwrap_or(live)));
                    }
                    save();
                    glib::Propagation::Proceed
                });
            }
            Control::Schedule { frequency, time } => {
                let stored = match desired.borrow().settings.get(key).cloned() {
                    Some(SettingValue::Str(s)) => Some(s),
                    _ => None,
                };
                if let Some(s) = stored {
                    let (freq, at) = settings::parse_schedule(&s);
                    let _ = frequency.set_active_id(Some(freq.as_str()));
                    time.set_text(&at);
                    self.reset.set_sensitive(true);
                }
                let syncing = self.syncing.clone();
                let reset = self.reset.clone();
                let desired = desired.clone();
                let save = save.clone();
                let frequency_c = frequency.clone();
                let time_c = time.clone();
                let store = move || {
                    if syncing.get() {
                        return;
                    }
                    let freq = frequency_c
                        .active_id()
                        .map(|g| g.to_string())
                        .unwrap_or_else(|| "daily".to_string());
                    let at = time_c.text().to_string();
                    if settings::valid_time(&at) {
                        let value = settings::compose_schedule(&freq, &at);
                        desired
                            .borrow_mut()
                            .settings
                            .insert(key.to_string(), SettingValue::Str(value));
                        reset.set_sensitive(true);
                    } else {
                        desired.borrow_mut().settings.remove(key);
                        reset.set_sensitive(false);
                    }
                    save();
                };
                let store_for_freq = store.clone();
                frequency.connect_changed(move |_| store_for_freq());
                time.connect_changed(move |_| store());
            }
            Control::Dropdown(combo) => {
                if let Some(SettingValue::Str(s)) = desired.borrow().settings.get(key).cloned() {
                    combo.set_active_id(Some(&s));
                    self.reset.set_sensitive(true);
                } else {
                    combo.set_active(Some(0));
                }
                let syncing = self.syncing.clone();
                let reset = self.reset.clone();
                let desired = desired.clone();
                let save = save.clone();
                combo.connect_changed(move |c| {
                    if syncing.get() {
                        return;
                    }
                    let chosen = c.active_id().map(|g| g.to_string());
                    match chosen {
                        Some(v) if !v.is_empty() => {
                            desired
                                .borrow_mut()
                                .settings
                                .insert(key.to_string(), SettingValue::Str(v));
                            reset.set_sensitive(true);
                        }
                        _ => {
                            desired.borrow_mut().settings.remove(key);
                            reset.set_sensitive(false);
                        }
                    }
                    save();
                });
            }
        }
        // A stored choice already renders its value, so it needs no live read:
        // release the reading state immediately. Cards without a stored choice
        // wait for their live value (or the read-unavailable fallback).
        if desired.borrow().settings.contains_key(self.key) {
            self.set_loaded();
        }
        self.wire_reset_to_default(desired, save);
    }

    /// Wire the always-visible 'Reset to default' button: point the setting
    /// back at the system value (removing the stored choice), then keep it
    /// greyed until a new choice is stored.
    fn wire_reset_to_default(&self, desired: &Rc<RefCell<DesiredDoc>>, save: Rc<dyn Fn()>) {
        let key = self.key;
        let control = self.control.clone();
        let live_bool = self.live_bool.clone();
        let live_str = self.live_str.clone();
        let syncing = self.syncing.clone();
        let status = self.status.clone();
        let reset = self.reset.clone();
        let hint = self.hint.clone();
        let desired = desired.clone();
        let save = save.clone();
        let button = reset.clone();
        button.connect_clicked(move |_| {
            if syncing.get() {
                return;
            }
            desired.borrow_mut().settings.remove(key);
            syncing.set(true);
            let restored = if matches!(&control, Control::Switch(_)) {
                RestoredValue::Bool(live_bool.get().unwrap_or(false))
            } else {
                RestoredValue::Str(live_str.borrow().clone().unwrap_or_default())
            };
            restore_live(&control, restored);
            syncing.set(false);
            // Show what will actually apply, and say where it comes from:
            // an empty box looks like "no value" when the system has one.
            match live_str.borrow().clone() {
                Some(live) if !live.is_empty() && !matches!(&control, Control::Switch(_)) => {
                    hint.set_text(
                        "This is your system's own value; nix-pilot does not override it.",
                    );
                    hint.set_visible(true);
                }
                _ => hint.set_visible(false),
            }
            if let Some(status_label) = &status {
                let on = settings::stored_bool(&desired.borrow().settings, key)
                    .unwrap_or_else(|| live_bool.get().unwrap_or(false));
                status_label.set_text(settings::bool_word(on));
            }
            reset.set_sensitive(false);
            save();
        });
    }
}

/// Point a card's control at its "no stored change" state (mirror-reality's
/// reset-to-default): the stored choice has already been removed.
fn restore_live(control: &Control, value: RestoredValue) {
    match (control, value) {
        (Control::Switch(sw), RestoredValue::Bool(b)) => sw.set_active(b),
        // The dropdown's first seat is the explicit "use the system default".
        (Control::Dropdown(combo), RestoredValue::Str(_)) => {
            combo.set_active(Some(0));
        }
        (Control::Schedule { frequency, time }, RestoredValue::Str(s)) => {
            let (freq, at) = settings::parse_schedule(&s);
            let _ = frequency.set_active_id(Some(freq.as_str()));
            time.set_text(&at);
        }
        (Control::Entry(entry), RestoredValue::Str(s)) => {
            entry.set_text(&s);
        }
        // Mismatched pairs are programmer errors; they should not occur.
        (Control::Schedule { frequency, time }, RestoredValue::Bool(_)) => {
            let _ = frequency.set_active_id(Some("daily"));
            time.set_text("");
        }
        (Control::Switch(_), RestoredValue::Str(_)) => {
            unreachable!("Switch control passed Str restore value");
        }
        (Control::Dropdown(_) | Control::Entry(_), RestoredValue::Bool(_)) => {
            // Not reachable for these controls; nothing to restore.
            unreachable!("Non-switch control passed Bool restore value");
        }
    }
}

/// Read the live config values for a set of cards on a single background
/// worker and apply them as they land (mirror-reality preselection). No-op
/// when config values cannot be read; non-blocking on the main context.
pub fn refresh_live_values(cards: &[SettingCard], desired: &Rc<RefCell<DesiredDoc>>) {
    if !crate::config_value::is_available() {
        // No live value can ever arrive (non-NixOS): say so once, and keep the
        // controls usable.
        for card in cards {
            card.apply_live(desired, LiveValue::Failed("no live configuration".into()));
        }
        return;
    }
    let (tx, rx) = mpsc::channel::<(String, LiveValue)>();
    // Capture the card specs we need for the single worker thread.
    let specs: Vec<(&'static str, bool)> = cards.iter().map(|c| (c.key, c.is_boolean())).collect();
    std::thread::spawn(move || {
        for (key, is_boolean) in specs {
            let live = match read_config_value(key) {
                Ok(ConfigValue::Bool(b)) => LiveValue::Bool(b),
                Ok(ConfigValue::Str(s)) => LiveValue::Str(s),
                // "null" means "not set"; it must never be preselected as text.
                Ok(ConfigValue::Null) if is_boolean => LiveValue::Bool(false),
                Ok(ConfigValue::Null) => LiveValue::Str(String::new()),
                // An unset open-config subkey is the system default, not a miss.
                Ok(ConfigValue::Unset) if is_boolean => LiveValue::Bool(false),
                Ok(ConfigValue::Unset) => LiveValue::Str(String::new()),
                // Attrsets, lists and functions cannot be edited as text.
                Ok(ConfigValue::Unparsed(raw)) => LiveValue::Failed(format!("it holds {raw}")),
                // Report the reason rather than a guessed default, so a broken
                // config never reads as "off".
                Err(error) => {
                    log::warn!("could not read {key}: {error}");
                    LiveValue::Failed(error.to_string())
                }
            };
            if tx.send((key.to_string(), live)).is_err() {
                // The page went away; stop the reads (and the bottleneck).
                break;
            }
        }
        // Drop tx so the main-loop poll sees Disconnected when done.
        drop(tx);
    });

    let cards = cards.to_vec();
    let desired = desired.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        loop {
            match rx.try_recv() {
                Ok((key, live)) => {
                    if let Some(card) = cards.iter().find(|c| c.key == key) {
                        card.apply_live(&desired, live);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
            }
        }
        glib::ControlFlow::Continue
    });
}

/// Grey out every card whose enabler is off, and say why.
///
/// Called when the values load and after any save, so a toggle updates its
/// dependants immediately.
pub fn apply_dependencies(cards: &[SettingCard], desired: &Rc<RefCell<DesiredDoc>>) {
    for card in cards {
        let Some(enabler) = card.dependency() else {
            continue;
        };
        let met = cards
            .iter()
            .find(|other| other.key == enabler)
            .and_then(|other| other.effective_bool(desired))
            .unwrap_or(false);
        let label = settings::spec(enabler)
            .map(|spec| spec.label)
            .unwrap_or(enabler);
        card.set_dependency_met(met, label);
    }
}

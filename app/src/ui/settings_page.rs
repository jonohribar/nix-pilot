//! Settings page — the product-authored settings surface (settings-schema.md, D14).
//! First-release workflows (settings::SPECS): device name, network
//! connections, time zone, language/region, printing, power, remote access.
//! Plain-language only; a change stores the value in the desired state (the
//! app owns it) and every value renders as an app-wins `mkOverride` line into
//! the generated config. Out-of-scope desktop chrome stays a pointer.
use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::PreferencesGroupExt;

use crate::account::{self, AccountPresence};
use crate::config_source::ConfigRoot;
use crate::desired_state::{AccountProfile, DesiredDoc};
use crate::settings;
use crate::setup;
use crate::ui::setting_card::{apply_dependencies, refresh_live_values, SettingCard};

/// Settings surface containing the profile, category navigation, and controls.
pub struct SettingsPage {
    /// The settings-internal stack: home + one subpage per category.
    pub page: gtk4::Stack,
    /// Unified per-setting cards in SPECS order.
    cards: Vec<SettingCard>,
    /// The system account the per-user workflows operate on.
    account: String,
    /// Buffer backing the SSH authorized-keys editor.
    keys_buffer: gtk4::TextBuffer,
    /// Accounts list container (app-owned user accounts).
    accounts_box: gtk4::Box,
    add_name: gtk4::Entry,
    add_full: gtk4::Entry,
    add_admin: gtk4::Switch,
    add_btn: gtk4::Button,
    accounts_status: gtk4::Label,
    /// Live integration status of the nix-pilot module in the user's config.
    integration_status: gtk4::Label,
    /// Root of the user's configuration, when detected (shared with the
    /// card's action handlers).
    integration_root: Rc<RefCell<Option<ConfigRoot>>>,
}

impl SettingsPage {
    /// Build the settings surface for the account whose user-scoped data it
    /// edits. `open_setup` reopens the first-run setup page in the shell.
    pub fn new(account: &str, open_setup: Rc<dyn Fn()>) -> SettingsPage {
        // Settings is a stack of one page per category, selected from the
        // sidebar's two-column router (the category list lives there, not in
        // a drill-in home page).
        let stack = gtk4::Stack::new();
        stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
        crate::ui::widgets::page_frame(&stack);
        stack.set_vexpand(true);

        let mut cat_pages: std::collections::BTreeMap<&'static str, gtk4::Box> =
            std::collections::BTreeMap::new();
        // One preference group per category: libadwaita draws the card and the
        // row separators, so no page builds its own boxed container.
        let mut cat_groups: std::collections::BTreeMap<&'static str, adw::PreferencesGroup> =
            std::collections::BTreeMap::new();
        // Categories are (label, summary, child-id) triples: the page title
        // is the label and the stack/map key is the id, so the sidebar buttons
        // (which set the visible child by id) and the card appends (which
        // key by spec category id) agree.
        for (title, _summary, child) in settings::SETTINGS_CATEGORIES {
            let page = category_page(title);
            stack.add_named(&page, Some(child));
            cat_pages.insert(child, page);
            let group = adw::PreferencesGroup::new();
            group.set_hexpand(true);
            group.set_halign(gtk4::Align::Fill);
            cat_groups.insert(child, group);
        }

        let mut cards = Vec::new();
        // The upkeep settings (category "updates") render on the Updates page,
        // not here; this surface builds only its own categories.
        for spec in settings::SPECS.iter().filter(|s| s.category != "updates") {
            let card = SettingCard::new(spec);
            cat_groups[spec.category].add(card.row());
            cards.push(card);
        }
        for (_title, _summary, child) in settings::SETTINGS_CATEGORIES {
            cat_pages[child].append(&cat_groups[child]);
        }

        // Integration card (top of System): nix-pilot connection status, setup
        // re-entry, and removal. Ongoing status lives here, not in a nav item.
        let integration_card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        integration_card.add_css_class("card");
        integration_card.set_margin_top(6);
        let integration_label = gtk4::Label::new(Some("nix-pilot connection"));
        integration_label.add_css_class("heading");
        integration_label.set_xalign(0.0);
        let integration_blurb = gtk4::Label::new(Some(
            "This app manages your NixOS system through a small module inside your \
             configuration. The connection is one import line; everything else \
             happens in the app.",
        ));
        integration_blurb.set_xalign(0.0);
        integration_blurb.set_wrap(true);
        integration_blurb.add_css_class("dim-label");
        let integration_status = gtk4::Label::new(None);
        integration_status.set_xalign(0.0);
        integration_status.set_wrap(true);
        let integration_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let integration_steps_btn = gtk4::Button::with_label("Setup steps");
        let integration_open_btn = gtk4::Button::with_label("Open my config");
        let integration_remove_btn = gtk4::Button::with_label("Remove nix-pilot");
        integration_remove_btn.add_css_class("destructive-action");
        integration_actions.append(&integration_steps_btn);
        integration_actions.append(&integration_open_btn);
        integration_actions.append(&integration_remove_btn);
        integration_card.append(&integration_label);
        integration_card.append(&integration_blurb);
        integration_card.append(&integration_status);
        integration_card.append(&integration_actions);
        cat_pages["system"].prepend(&integration_card);

        // Reopen the setup steps, open the config folder, or remove the
        // app-owned files (confirmed).
        let integration_root: Rc<RefCell<Option<ConfigRoot>>> = Rc::new(RefCell::new(None));
        let open_setup_for_steps = open_setup.clone();
        integration_steps_btn.connect_clicked(move |_| open_setup_for_steps());

        let root_for_open = integration_root.clone();
        integration_open_btn.connect_clicked(move |_| {
            if let Some(root) = root_for_open.borrow().clone() {
                if let Err(error) = crate::process::open_folder(&root.path) {
                    log::warn!("could not open the configuration folder: {error}");
                }
            }
        });

        let root_for_remove = integration_root.clone();
        let status_for_remove = integration_status.clone();
        let remove_handler = integration_remove_btn.clone();
        integration_remove_btn.connect_clicked(move |_| {
            let Some(root) = root_for_remove.borrow().clone() else {
                status_for_remove.set_text("No NixOS configuration was found on this computer.");
                return;
            };
            let Some(parent) = remove_handler
                .root()
                .and_then(|root| root.downcast::<gtk4::Window>().ok())
            else {
                return;
            };
            let dialog = gtk4::MessageDialog::builder()
                .transient_for(&parent)
                .modal(true)
                .message_type(gtk4::MessageType::Question)
                .buttons(gtk4::ButtonsType::None)
                .text("Remove nix-pilot from your configuration?")
                .secondary_text(
                    "The app-owned files will be deleted from your configuration. \
                     Your import line stays — you remove that yourself to finish.",
                )
                .build();
            dialog.add_button("Cancel", gtk4::ResponseType::Cancel);
            dialog.add_button("Remove", gtk4::ResponseType::Accept);
            let root_for_work = root.clone();
            let status_for_work = status_for_remove.clone();
            dialog.connect_response(move |dialog, response| {
                dialog.close();
                if response != gtk4::ResponseType::Accept {
                    return;
                }
                match setup::uninstall(&root_for_work) {
                    Ok(instructions) => status_for_work.set_text(&instructions),
                    Err(error) => status_for_work
                        .set_text(&format!("Could not remove the nix-pilot files: {error}")),
                }
            });
            dialog.present();
        });

        let keys_card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        keys_card.add_css_class("card");
        keys_card.set_margin_top(6);
        let keys_label = gtk4::Label::new(Some("Remote access keys (SSH)"));
        keys_label.add_css_class("heading");
        keys_label.set_xalign(0.0);
        let keys_blurb = gtk4::Label::new(Some(
            "The public keys allowed to log into this computer remotely, one per \
             line. Removing a key stops that computer from connecting.",
        ));
        keys_blurb.set_xalign(0.0);
        keys_blurb.set_wrap(true);
        keys_blurb.add_css_class("dim-label");
        let buffer = gtk4::TextBuffer::new(None);
        let view = gtk4::TextView::with_buffer(&buffer);
        view.set_wrap_mode(gtk4::WrapMode::WordChar);
        view.set_height_request(96);
        view.set_margin_top(4);
        view.add_css_class("card");
        keys_card.append(&keys_label);
        keys_card.append(&keys_blurb);
        keys_card.append(&view);
        cat_pages["accounts"].append(&keys_card);

        // App-owned user accounts (user-accounts workflow). The app owns only
        // the accounts it creates; system accounts are never edited here.
        let accounts_card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        accounts_card.add_css_class("card");
        accounts_card.set_margin_top(6);
        let accounts_label = gtk4::Label::new(Some("User accounts"));
        accounts_label.add_css_class("heading");
        accounts_label.set_xalign(0.0);
        let accounts_blurb = gtk4::Label::new(Some(
            "Accounts you create here. Accounts set up by the system stay as they are — \
             this app never changes those.",
        ));
        accounts_blurb.set_xalign(0.0);
        accounts_blurb.set_wrap(true);
        accounts_blurb.add_css_class("dim-label");
        let accounts_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        accounts_box.set_margin_top(6);

        let add_name = gtk4::Entry::new();
        add_name.set_placeholder_text(Some("account name"));
        add_name.set_hexpand(true);
        let add_full = gtk4::Entry::new();
        add_full.set_placeholder_text(Some("full name"));
        add_full.set_hexpand(true);
        // Creating an account can also give it administrator rights — a real
        // boolean property of that new account. Label it with the same
        // capitalised On/Off every other toggle in the app carries, so it
        // reads the same instead of a naked switch.
        let add_admin = gtk4::Switch::new();
        add_admin.set_halign(gtk4::Align::Start);
        add_admin.set_tooltip_text(Some("administrator rights"));
        let admin_label = gtk4::Label::new(Some("Administrator"));
        admin_label.set_halign(gtk4::Align::Start);
        let admin_status = gtk4::Label::new(Some("Off"));
        admin_status.set_width_chars(3);
        admin_status.set_halign(gtk4::Align::Start);
        admin_status.add_css_class("dim-label");
        {
            let status = admin_status.clone();
            let sw = add_admin.clone();
            sw.connect_state_set(move |_, active| {
                status.set_text(settings::bool_word(active));
                glib::Propagation::Proceed
            });
        }
        let admin_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        admin_box.set_valign(gtk4::Align::Center);
        admin_box.append(&admin_label);
        admin_box.append(&add_admin);
        admin_box.append(&admin_status);
        let add_btn = gtk4::Button::with_label("Add account");
        let add_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        add_row.append(&add_name);
        add_row.append(&add_full);
        add_row.append(&admin_box);
        add_row.append(&add_btn);
        let accounts_status = gtk4::Label::new(None);
        accounts_status.set_xalign(0.0);
        accounts_status.set_wrap(true);
        accounts_status.add_css_class("dim-label");
        accounts_status.set_visible(false);
        accounts_card.append(&accounts_label);
        accounts_card.append(&accounts_blurb);
        accounts_card.append(&accounts_box);
        accounts_card.append(&add_row);
        accounts_card.append(&accounts_status);
        cat_pages["accounts"].append(&accounts_card);

        // D14 pointer: desktop chrome is owned by the desktop, never the app
        let pointer = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        pointer.add_css_class("card");
        pointer.set_margin_top(10);
        let p_head = gtk4::Label::new(Some("Appearance"));
        p_head.add_css_class("heading");
        p_head.set_xalign(0.0);
        let p_body = gtk4::Label::new(Some(
            "Wallpaper, themes and how the desktop looks live in your desktop's \
             own settings app — this app does not manage them.",
        ));
        p_body.set_xalign(0.0);
        p_body.set_wrap(true);
        p_body.add_css_class("dim-label");
        pointer.append(&p_head);
        pointer.append(&p_body);
        cat_pages["appearance"].append(&pointer);

        SettingsPage {
            page: stack,
            cards,
            account: account.to_string(),
            keys_buffer: buffer,
            accounts_box,
            add_name,
            add_full,
            add_admin,
            add_btn,
            accounts_status,
            integration_status,
            integration_root,
        }
    }

    /// Show a category subpage, for example after selecting a global-search result.
    pub fn show_category(&self, child_id: &str) {
        self.page.set_visible_child_name(child_id);
    }

    /// Load controls from desired state and persist valid user edits through `save`.
    ///
    /// Invalid setting values remain out of desired state and are marked on
    /// their controls. Account and SSH-key edits are wired here as well.
    pub fn wire(&self, desired: &Rc<RefCell<DesiredDoc>>, save: Rc<dyn Fn()>) {
        // A toggle must grey or ungrey its dependants straight away, so every
        // save also re-applies the dependency state.
        // The device name is not just a preference: NixOS selects the flake's
        // configuration by name, so show which systems exist and flag a name
        // that matches none — the mistake that once broke every read.
        // Listing the flake's systems evaluates the flake. It fills a hint
        // that only matters once the user edits the field, so it is fetched
        // off the GTK thread instead of delaying the window.
        let offered: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let device_card = self
            .cards
            .iter()
            .find(|card| card.key == "networking.hostName")
            .cloned();
        let refresh_device_hint: Rc<dyn Fn()> = Rc::new({
            let offered = offered.clone();
            let desired = desired.clone();
            let device_card = device_card.clone();
            move || {
                let Some(card) = device_card.as_ref() else {
                    return;
                };
                let typed = settings::stored_str(&desired.borrow().settings, card.key)
                    .unwrap_or_else(|| card.effective_str());
                let offered = offered.borrow();
                card.set_hint(crate::config_source::hostname_hint(&typed, &offered).as_deref());
            }
        });
        let cards = Rc::new(self.cards.clone());
        let desired_for_deps = desired.clone();
        let save_outer = save.clone();
        let hint_for_save = refresh_device_hint.clone();
        let save: Rc<dyn Fn()> = Rc::new(move || {
            save_outer();
            apply_dependencies(&cards, &desired_for_deps);
            hint_for_save();
        });
        refresh_device_hint();
        {
            let offered = offered.clone();
            let refresh = refresh_device_hint.clone();
            crate::ui::async_task::run_on_main(
                std::time::Duration::from_millis(100),
                || {
                    crate::config_source::resolve_config_root()
                        .map(|root| match root.kind {
                            crate::config_source::ConfigKind::Flake => {
                                crate::config_source::flake_attributes(&root.path)
                            }
                            crate::config_source::ConfigKind::Classic => Vec::new(),
                        })
                        .unwrap_or_default()
                },
                move |result| {
                    if let Ok(names) = result {
                        *offered.borrow_mut() = names;
                        refresh();
                    }
                },
            );
        }
        for card in &self.cards {
            card.wire(desired, save.clone());
        }
        apply_dependencies(&self.cards, desired);

        // SSH authorized keys: debounced save of the multi-line editor.
        let account = self.account.clone();
        let buffer = self.keys_buffer.clone();
        let current = desired.borrow().authorized_keys_for(&account).join("\n");
        buffer.set_text(&current);
        let desired = desired.clone();
        let save = save.clone();
        let accounts_desired = desired.clone();
        let accounts_save = save.clone();
        let debounce = std::rc::Rc::new(std::cell::Cell::new(None::<glib::SourceId>));
        buffer.connect_changed(move |buffer| {
            // Re-arm the debounce: a fresh timeout replaces the pending one.
            if let Some(id) = debounce.take() {
                id.remove();
            }
            let buffer = buffer.clone();
            let desired = desired.clone();
            let save = save.clone();
            let account = account.clone();
            let pending = debounce.clone();
            pending.set(Some(glib::timeout_add_local(
                std::time::Duration::from_millis(800),
                move || {
                    let (start, end) = buffer.bounds();
                    let keys: Vec<String> = buffer
                        .text(&start, &end, true)
                        .to_string()
                        .lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect();
                    desired.borrow_mut().set_authorized_keys(&account, keys);
                    save();
                    glib::ControlFlow::Break
                },
            )));
        });

        // App-owned accounts: list + add (collision-refusing) + confirmed remove.
        let accounts_box = self.accounts_box.clone();
        let accounts_status = self.accounts_status.clone();
        let add_name = self.add_name.clone();
        let add_full = self.add_full.clone();
        let add_admin = self.add_admin.clone();
        let add_btn = self.add_btn.clone();
        refresh_accounts(&accounts_box, &accounts_desired, accounts_save.clone());
        let finish_add: Rc<dyn Fn(String, String, bool)> = {
            let accounts_box = accounts_box.clone();
            let accounts_desired = accounts_desired.clone();
            let accounts_save = accounts_save.clone();
            let accounts_status = accounts_status.clone();
            let add_name = add_name.clone();
            let add_full = add_full.clone();
            let add_admin = add_admin.clone();
            Rc::new(move |name, full, admin| {
                accounts_desired
                    .borrow_mut()
                    .set_account(&name, AccountProfile::new(full, admin));
                accounts_save();
                add_name.set_text("");
                add_full.set_text("");
                add_admin.set_active(false);
                accounts_status.set_visible(false);
                refresh_accounts(&accounts_box, &accounts_desired, accounts_save.clone());
            })
        };
        let add_btn_for_click = add_btn.clone();
        add_btn.connect_clicked(move |_| {
            let name = add_name.text().to_string().trim().to_string();
            if name.is_empty() {
                accounts_status.set_text("Enter an account name first");
                accounts_status.set_visible(true);
                return;
            }
            let full = add_full.text().to_string();
            let admin = add_admin.is_active();
            // Existing app-owned accounts may be edited without a live lookup.
            let already_owned = accounts_desired.borrow().accounts.contains_key(&name);
            let finish_add = finish_add.clone();
            if already_owned {
                finish_add(name, full, admin);
                return;
            }

            // Account-directory queries run off the GTK thread. A failed
            // lookup blocks creation rather than assuming the name is free.
            add_btn_for_click.set_sensitive(false);
            accounts_status.set_text("Checking whether this account name is available…");
            accounts_status.set_visible(true);
            let checked_name = name.clone();
            let add_btn = add_btn_for_click.clone();
            let add_name = add_name.clone();
            let add_full = add_full.clone();
            let add_admin = add_admin.clone();
            let accounts_status = accounts_status.clone();
            crate::ui::async_task::run_on_main(
                std::time::Duration::from_millis(50),
                move || {
                    let result = account::check_presence(&checked_name);
                    (checked_name, result)
                },
                move |r| {
                    let Ok((checked_name, presence)) = r else {
                        add_btn.set_sensitive(true);
                        accounts_status.set_text(
                            "Could not check this account name. Try again before adding it.",
);
                        return;
                    };
                    add_btn.set_sensitive(true);
                    if add_name.text().trim() != checked_name {
                        accounts_status
.set_text("The account name changed; check it again.");
                        return;
                    }
                    match presence {
                        AccountPresence::Exists => accounts_status.set_text(&format!(
                            "\u{201c}{checked_name}\u{201d} already exists on this system — the app cannot own it."
)),
                        AccountPresence::NotFound => {
                            finish_add(
                                checked_name,
                                add_full.text().to_string(),
                                add_admin.is_active(),
)
                        }
                        AccountPresence::QueryFailed => accounts_status.set_text(
                            "Could not check this account name. Try again before adding it.",
),
                    }
                },
);
        });
    }

    /// Load and display current config values from the live NixOS configuration.
    /// Non-blocking: runs on background threads and updates the UI via the
    /// main context. Only attempts to read if NixOS config is available.
    /// Load and apply the live config values for every card (mirror-reality
    /// preselection), non-blocking, when the Settings page becomes visible.
    pub fn load_current_values(&self, desired: &Rc<RefCell<DesiredDoc>>) {
        refresh_live_values(&self.cards, desired);
        self.refresh_integration();
    }

    /// Re-read the integration status of the nix-pilot module and re-render
    /// the card. Called whenever the Settings page becomes visible.
    pub fn refresh_integration(&self) {
        *self.integration_root.borrow_mut() = setup::resolve_root();
        let root = self.integration_root.borrow().clone();
        let text = match &root {
            Some(root) if setup::is_integrated(root) => {
                "Connected — your configuration imports the nix-pilot module.".into()
            }
            Some(root) => format!(
                "Not connected yet — your configuration at {} does not import \
                 the nix-pilot module yet.",
                root.path.display()
            ),
            None => "No NixOS configuration was found on this computer.".into(),
        };
        self.integration_status.set_text(&text);
    }
}

fn category_page(title: &str) -> gtk4::Box {
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    page.set_vexpand(true);
    // Every category fills the same column. Without this each page is as
    // wide as its own content, so switching category resizes the surface.
    page.set_hexpand(true);
    page.set_halign(gtk4::Align::Fill);
    let heading = gtk4::Label::new(Some(title));
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    heading.add_css_class("title-2");
    heading.set_xalign(0.0);
    page.append(&heading);
    page
}

/// Re-render the app-owned accounts list (name · full name · administrator),
/// each row with a two-step confirmed Remove.
fn refresh_accounts(container: &gtk4::Box, desired: &Rc<RefCell<DesiredDoc>>, save: Rc<dyn Fn()>) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    for (name, profile) in desired.borrow().accounts() {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let mut text = name.to_string();
        if !profile.full_name.is_empty() {
            text.push_str(&format!(" — {}", profile.full_name));
        }
        if profile.admin {
            text.push_str(" (administrator)");
        }
        let label = gtk4::Label::new(Some(&text));
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_hexpand(true);
        label.set_xalign(0.0);
        let remove = gtk4::Button::with_label("Remove");
        remove.add_css_class("destructive-action");
        let confirmed = Rc::new(std::cell::Cell::new(false));
        let confirmed2 = confirmed.clone();
        let name2 = name.to_string();
        let cap_container = container.clone();
        let cap_desired = desired.clone();
        let cap_save = save.clone();
        remove.connect_clicked(move |btn| {
            if !confirmed2.replace(true) {
                // First click: ask in plain words (REQ-3). Resets after 5 s.
                btn.set_label("Confirm removal");
                btn.set_tooltip_text(Some(
                    "Removing stops this account from logging in on the next update; \
                     this app cannot undo a removal.",
                ));
                let btn = btn.clone();
                let confirmed = confirmed2.clone();
                glib::timeout_add_local(std::time::Duration::from_secs(5), move || {
                    btn.set_label("Remove");
                    confirmed.set(false);
                    glib::ControlFlow::Break
                });
                return;
            }
            cap_desired.borrow_mut().remove_account(&name2);
            cap_save();
            confirmed.set(false);
            refresh_accounts(&cap_container, &cap_desired, cap_save.clone());
        });
        row.append(&label);
        row.append(&remove);
        container.append(&row);
    }
}

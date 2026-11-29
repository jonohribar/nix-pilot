//! "Your system" surface: a plain view of what the app is asked to
//! install and set — the desired-state recipe — with remove/clear actions.
//! Read-only in the sense that it never invents content: every row comes from
//! the persisted DesiredDoc (system apps, this account's apps, owned
//! settings). Removing something = editing the desired state and persisting,
//! exactly like the Store's remove; Updates reads the same desired-state model.
use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use crate::desired_state::{DesiredDoc, PackageScope};
use crate::model::PackageNames;
use crate::settings;
use crate::system::release;

/// Readable summary of selected packages and settings with removal actions.
pub struct YourSystemPage {
    /// Root widget for the Your System surface.
    pub page: gtk4::Box,
    list: gtk4::ListBox,
    /// Which NixOS release runs here, with any apps pinned to unstable.
    release: gtk4::Label,
    /// The configuration this app drives in the flake.
    driving: gtk4::Label,
    account: String,
    package_names: Rc<PackageNames>,
}

impl YourSystemPage {
    /// Build the page for the account whose per-user packages are shown.
    pub fn new(account: &str, package_names: Rc<PackageNames>) -> YourSystemPage {
        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        crate::ui::widgets::page_frame(&page);

        let heading = gtk4::Label::new(Some("Your system"));
        heading.set_wrap(true);
        heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        heading.add_css_class("title-2");
        heading.set_xalign(0.0);
        page.append(&heading);

        let blurb = gtk4::Label::new(Some(
            "The packages to install and the settings to apply, in plain words. \
             Nothing here changes this computer until you prepare and apply \
             your changes on the Updates page.",
        ));
        blurb.set_xalign(0.0);
        blurb.set_wrap(true);
        blurb.add_css_class("dim-label");
        page.append(&blurb);

        // Which release this computer runs. Reported, never offered for change:
        // it comes from the configuration the user already has.
        let release = gtk4::Label::new(None);
        release.set_xalign(0.0);
        release.set_wrap(true);
        release.add_css_class("dim-label");
        release.set_visible(false);
        page.append(&release);

        // Which configuration the app drives (see refresh).
        let driving = gtk4::Label::new(None);
        driving.set_xalign(0.0);
        driving.set_wrap(true);
        driving.add_css_class("dim-label");
        driving.set_visible(false);
        page.append(&driving);

        let list = gtk4::ListBox::new();
        page.append(&list);

        YourSystemPage {
            page,
            list,
            release,
            driving,
            account: account.to_string(),
            package_names,
        }
    }

    /// Rebuild the list from the current desired document.
    pub fn refresh(&self, desired: &Rc<RefCell<DesiredDoc>>, on_change: &Rc<dyn Fn()>) {
        // Which configuration the app drives, so the choice is visible rather
        // than implicit in the machine's hostname. Naming it evaluates the
        // flake, which can take seconds on a cold store, so it is asked for
        // off the GTK thread and filled in when it arrives.
        let label = self.driving.clone();
        crate::ui::async_task::run_on_main(
            std::time::Duration::from_millis(100),
            || {
                crate::config_source::resolve_config_root().and_then(|root| match root.kind {
                    crate::config_source::ConfigKind::Flake => {
                        crate::config_source::flake_attribute(&root.path)
                    }
                    crate::config_source::ConfigKind::Classic => None,
                })
            },
            move |result| match result.ok().flatten() {
                Some(name) => {
                    label.set_text(&format!("Driving configuration: {name}"));
                    label.set_visible(true);
                }
                None => label.set_visible(false),
            },
        );
        match release::describe_for(&desired.borrow()) {
            Some(text) => {
                self.release.set_text(&text);
                self.release.set_visible(true);
            }
            None => self.release.set_visible(false),
        }
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let doc = desired.borrow().clone();
        let mut rows: Vec<(String, String, String, Option<bool>)> = Vec::new();

        // System-wide apps.
        for attr in doc.system_packages() {
            rows.push((
                attr.clone(),
                self.package_names.display_name(attr).to_string(),
                "system".to_string(),
                Some(true),
            ));
        }
        // This account's apps.
        for attr in doc.packages_for(&self.account) {
            rows.push((
                attr.clone(),
                self.package_names.display_name(attr).to_string(),
                format!("{} (this account)", self.account),
                Some(false),
            ));
        }
        // Owned settings (SPECS order, labelled plainly; unknown keys shown raw).
        for spec in settings::SPECS {
            if doc.settings.contains_key(spec.key) {
                rows.push((
                    spec.key.to_string(),
                    spec.label.to_string(),
                    "setting".to_string(),
                    None,
                ));
            }
        }
        if rows.is_empty() {
            let l = gtk4::Label::new(Some(
                "Nothing chosen yet — add packages from the store, or change a \
                 setting in Settings.",
            ));
            l.set_wrap(true);
            l.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            l.set_xalign(0.0);
            l.add_css_class("dim-label");
            self.list.append(&l);
            return;
        }
        for (attr, label, scope, package_scope) in rows {
            let row = gtk4::ListBoxRow::new();
            row.set_selectable(false);
            row.set_activatable(false);
            let remove = gtk4::Button::with_label("Remove");
            remove.add_css_class("flat");
            remove.add_css_class("destructive-action");
            remove.set_tooltip_text(Some(&format!(
                "Stop asking for “{label}”. It stays on this computer until a \
                 future clean-up; nothing is removed until you apply a change."
            )));
            if package_scope.is_none() {
                // A stored setting: read like the Settings card (title + info
                // icon carrying details, short summary) with the chosen value
                // worded plainly and Remove as the review action.
                let spec = settings::SPECS.iter().find(|s| s.key == attr);
                let value_text = match spec {
                    Some(s) => doc
                        .settings
                        .get(s.key)
                        .map(|v| crate::settings::value_plain(s, v))
                        .unwrap_or_else(|| "—".to_string()),
                    None => "—".to_string(),
                };
                let boxed = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
                let label_w = gtk4::Label::new(Some(&label));
                label_w.set_wrap(true);
                label_w.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                label_w.add_css_class("heading");
                label_w.set_xalign(0.0);
                head.append(&label_w);
                if let Some(s) = spec {
                    let info = gtk4::Label::new(Some("ⓘ"));
                    info.add_css_class("dim-label");
                    info.set_halign(gtk4::Align::Start);
                    info.set_tooltip_text(Some(s.details));
                    head.append(&info);
                    let value_w = gtk4::Label::new(Some(&value_text));
                    value_w.set_wrap(true);
                    value_w.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                    value_w.set_halign(gtk4::Align::End);
                    value_w.set_hexpand(true);
                    value_w.set_xalign(1.0);
                    value_w.add_css_class("dim-label");
                    head.append(&value_w);
                    let blurb_w = gtk4::Label::new(Some(s.blurb));
                    blurb_w.set_xalign(0.0);
                    blurb_w.set_wrap(true);
                    blurb_w.add_css_class("dim-label");
                    boxed.append(&head);
                    boxed.append(&blurb_w);
                } else {
                    let value_w = gtk4::Label::new(Some(&value_text));
                    value_w.set_wrap(true);
                    value_w.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                    value_w.set_halign(gtk4::Align::End);
                    value_w.set_hexpand(true);
                    value_w.set_xalign(1.0);
                    value_w.add_css_class("dim-label");
                    head.append(&value_w);
                    boxed.append(&head);
                }
                head.append(&remove);
                row.set_child(Some(&boxed));
            } else {
                // Packages: a single-line row (no summary or value wording).
                let boxed = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let label_w = gtk4::Label::new(Some(&label));
                label_w.set_wrap(true);
                label_w.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                label_w.set_xalign(0.0);
                label_w.set_hexpand(true);
                label_w.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                let scope_w = gtk4::Label::new(Some(&scope));
                scope_w.set_wrap(true);
                scope_w.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                scope_w.add_css_class("dim-label");
                boxed.append(&label_w);
                boxed.append(&scope_w);
                boxed.append(&remove);
                row.set_child(Some(&boxed));
            }
            self.list.append(&row);

            let desired = desired.clone();
            let on_change = on_change.clone();
            let account = self.account.clone();
            let attr = attr.clone();
            let row_widget = row.clone();
            let list = self.list.clone();
            remove.connect_clicked(move |_| {
                // Clear from the desired state: an app reverts to not-asked,
                // a setting reverts to the system default (the option is
                // simply no longer emitted). Re-borrow fresh so the check and
                // the edit can never disagree.
                match package_scope {
                    Some(true) => {
                        desired
                            .borrow_mut()
                            .remove_package(&account, &attr, PackageScope::System);
                    }
                    Some(false) => {
                        desired
                            .borrow_mut()
                            .remove_package(&account, &attr, PackageScope::User);
                    }
                    None => {
                        desired.borrow_mut().settings.remove(&attr);
                    }
                }
                on_change();
                list.remove(&row_widget);
            });
        }
    }
}

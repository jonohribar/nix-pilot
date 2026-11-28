//! GTK UI surface: the app shell (window, header, store list + search) and its
//! focused components (detail + install, updates review dialog). Pure logic and
//! the nix adapter live in the sibling non-UI modules; this layer translates
//! user actions into store/updates/install actions and renders their outcomes.
mod async_task;
pub mod busy;
pub mod detail;
mod geom_dump;
mod global_search;
mod setting_card;
pub mod settings_page;
mod setup_page;
mod store_search;
pub mod updates_page;
pub mod widgets;
pub mod your_system;

mod shell;

use crate::model::IndexEntry;

/// Build and present the application window (thin composition entry point).
/// `entries` is the loaded catalogue; `nix` is the resolved client used for
/// install/update checks. The shell owns the window and all widgets.
pub fn run(
    app: &gtk4::Application,
    entries: Vec<IndexEntry>,
    load_error: Option<String>,
    nix: Option<std::path::PathBuf>,
) {
    shell::run(app, entries, load_error, nix);
}

#[cfg(test)]
mod tree_probe {
    //! GUI-contract probe (ignored; run under a display): build the real pages
    //! and walk the widget tree, asserting each shipped feature exists as a
    //! component. The GUI counterpart of the live Nix proofs — it catches a
    //! feature that silently fails to render (like the settings-category key
    //! swap in de027be). Run: xvfb-run cargo test -- --ignored gui_tree_probe
    use gtk4::prelude::*;
    use std::rc::Rc;

    fn collect(w: &impl IsA<gtk4::Widget>, out: &mut Vec<String>) {
        let w = w.upcast_ref::<gtk4::Widget>();
        let mut parts: Vec<String> = Vec::new();
        crate::ui::widgets::widget_text(w, &mut parts);
        if !parts.is_empty() {
            out.push(parts.join(" | "));
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            collect(&c, out);
            child = c.next_sibling();
        }
    }

    fn all_text(page: &impl IsA<gtk4::Widget>) -> Vec<String> {
        let mut out = Vec::new();
        collect(page, &mut out);
        out
    }

    #[test]
    #[ignore = "needs a display; run under xvfb"]
    fn gui_tree_probe() {
        // GTK widgets need an initialised toolkit; libadwaita init brings it
        // up (same as main.rs). The probe never opens a window.
        let _ = libadwaita::init();
        let account = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        let no_op: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(|| {});
        let settings = super::settings_page::SettingsPage::new(&account, no_op);
        let package_names = std::rc::Rc::new(crate::model::PackageNames::default());
        let updates = super::updates_page::UpdatesPage::new(package_names.clone());
        let your_system = super::your_system::YourSystemPage::new(&account, package_names);

        let s = all_text(&settings.page);
        let u = all_text(&updates.root);
        let y = all_text(&your_system.page);

        // Updates is a top-level sidebar surface only: the Settings
        // home must not duplicate it as a category row or an "Open Updates"
        // cross-link card.
        let s_hay = s.join("\n");
        assert!(
            !s_hay.contains("\nUpdates\n") && !s_hay.contains("Open Updates"),
            "settings page must not topline Updates\n---\n{s_hay}"
        );
        assert!(
            s_hay.contains("System") && s_hay.contains("Network & internet"),
            "settings home needs its category rows\n---\n{s_hay}"
        );
        println!("OK [settings] Updates single-topped; category rows present");

        for (page, want) in [
            (
                "settings",
                vec!["Bluetooth", "Bluetooth at startup", "Sound"],
            ),
            (
                "updates",
                vec![
                    "Automatic",
                    "Storage",
                    "System versions",
                    "Check what cleaning would free",
                    "Clean up old versions",
                    "Reclaim storage",
                    "Go back to the previous version",
                ],
            ),
            ("your-system", vec!["Your system"]),
        ] {
            let hay: String = match page {
                "settings" => s.join("\n"),
                "updates" => u.join("\n"),
                _ => y.join("\n"),
            };
            for w in want {
                assert!(
                    hay.contains(w),
                    "{page} page missing component {w:?}\n--- tree ---\n{hay}"
                );
                println!("OK [{page}] {w}");
            }
        }
        // The recipe page must render actual rows when the desired state has
        // content: seed a doc, refresh, and expect the app + a Remove button.
        let desired = Rc::new(std::cell::RefCell::new(
            crate::desired_state::DesiredDoc::current(),
        ));
        desired.borrow_mut().add_package(
            "alice",
            "hello".to_string(),
            crate::desired_state::PackageScope::System,
        );
        desired.borrow_mut().settings.insert(
            "services.pipewire.enable".into(),
            crate::desired_state::SettingValue::Bool(true),
        );
        let on_change: Rc<dyn Fn()> = Rc::new(|| {});
        your_system.refresh(&desired, &on_change);
        let y2 = all_text(&your_system.page);
        let hay = y2.join("\n");
        assert!(
            hay.contains("hello"),
            "your-system missing seeded app row: {hay}"
        );
        assert!(
            hay.contains("Sound"),
            "your-system missing setting row: {hay}"
        );
        assert!(
            hay.contains("Remove"),
            "your-system missing Remove action: {hay}"
        );
        println!("OK [your-system] seeded rows + Remove action");
    }
}

#[cfg(test)]
mod shrink_probe {
    //! The window must be able to shrink to a snapped half-screen, so no page
    //! may demand a large minimum size. GTK reports each widget's minimum via
    //! `measure`; this asserts the pages stay inside a small budget and names
    //! the offender when one does not.

    use gtk4::prelude::*;

    /// Widest minimum a page may demand. Width is what rows and labels leak
    /// into the window; height is handled by the surrounding scroller.
    const MAX_PAGE_MIN_WIDTH: i32 = 520;

    fn page_min(w: &impl IsA<gtk4::Widget>) -> (i32, i32) {
        let (wmin, _, _, _) = w.measure(gtk4::Orientation::Horizontal, -1);
        let (hmin, _, _, _) = w.measure(gtk4::Orientation::Vertical, -1);
        (wmin, hmin)
    }

    #[test]
    #[ignore = "needs a display; run under xvfb"]
    fn pages_can_shrink() {
        let _ = libadwaita::init();
        let account = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        let no_op: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(|| {});
        let package_names = std::rc::Rc::new(crate::model::PackageNames::default());
        let settings = super::settings_page::SettingsPage::new(&account, no_op);
        let updates = super::updates_page::UpdatesPage::new(package_names.clone());
        let your_system = super::your_system::YourSystemPage::new(&account, package_names);

        let pages: Vec<(&str, (i32, i32))> = vec![
            ("updates", page_min(&updates.root)),
            ("settings", page_min(&settings.page)),
            ("your-system", page_min(&your_system.page)),
        ];
        let mut offenders = Vec::new();
        for (name, (w, h)) in &pages {
            println!("PAGE {name}: min {w}x{h}");
            if *w > MAX_PAGE_MIN_WIDTH {
                offenders.push(format!("{name} needs {w}x{h}"));
            }
        }
        assert!(
            offenders.is_empty(),
            "pages too wide to shrink into a snapped window (max {}): {}",
            MAX_PAGE_MIN_WIDTH,
            offenders.join(", ")
        );
    }
}

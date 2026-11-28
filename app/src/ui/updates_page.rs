//! Updates page — review of selected changes: Prepare dry-runs each item and
//! builds the candidate generation. Activation is gated by `activation::can_activate()`
//! (env NIX_PILOT_ALLOW_SWITCH + helper on PATH). When enabled, the Apply button
//! becomes active in BuildCheck after a green candidate build.
use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use crate::desired_state::{DesiredDoc, PackageIntent, PackageScope};
use crate::model::PackageNames;
use crate::system::{activation, build, generation, storage};
use crate::ui::busy;
use crate::ui::setting_card;
use crate::updates::{self, TxEvent, TxStep};

/// How many recent generations the System-versions card shows by default
/// (the rest sit behind the "Show older" expander).
const RECENT_GENERATIONS: usize = 10;

/// One System-versions row: a human day label with the current generation
/// marked, and the nixpkgs revision demoted to a tooltip (never the main
/// content).
fn generation_row(gen: &generation::GenerationInfo, now: u64) -> gtk4::ListBoxRow {
    let day = generation::humanize_day(&gen.date, now);
    let text = if gen.current {
        format!("{day} — this system now")
    } else {
        day
    };
    let l = gtk4::Label::new(Some(&text));
    l.set_wrap(true);
    l.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    l.set_xalign(0.0);
    if gen.current {
        l.add_css_class("heading");
    } else {
        l.add_css_class("dim-label");
    }
    let row = gtk4::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_child(Some(&l));
    if let Some(version) = gen.version.as_deref() {
        row.set_tooltip_text(Some(version));
    }
    row
}

/// The "Show older" expander that reveals every remaining generation, so the
/// card stays a bounded, browsable history instead of an unbounded wall.
fn show_older_rows(older: &[generation::GenerationInfo], now: u64) -> gtk4::ListBoxRow {
    let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    for gen in older {
        inner.append(&generation_row(gen, now));
    }
    let label = format!("Show older — {} more", older.len());
    let expander = gtk4::Expander::new(Some(label.as_str()));
    expander.set_child(Some(&inner));
    let row = gtk4::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_child(Some(&expander));
    row
}

/// Review, prepare, and (when enabled) apply desired system changes.
pub struct UpdatesPage {
    /// Root widget for the Updates surface: scrolling content plus a fixed
    /// action footer.
    pub root: gtk4::Box,
    step_label: gtk4::Label,
    busy: busy::BusyIndicator,
    step: Rc<RefCell<TxStep>>,
    prepared_doc: Rc<RefCell<Option<DesiredDoc>>>,
    /// Set-and-forget upkeep cards (category "updates"), rendered with the
    /// same unified controls as the Settings page.
    auto_cards: Vec<setting_card::SettingCard>,
    /// Storage upkeep: read-only usage readout + run-now buttons.
    storage_usage: gtk4::Label,
    storage_result: gtk4::Label,
    estimate_btn: gtk4::Button,
    cleanup_btn: gtk4::Button,
    optimise_btn: gtk4::Button,
    /// System versions: generations list + rollback surface.
    gens_list: gtk4::ListBox,
    gens_result: gtk4::Label,
    rollback_btn: gtk4::Button,
    queue_list: gtk4::ListBox,
    results_label: gtk4::Label,
    results_list: gtk4::ListBox,
    /// Prominent completion banner (success/failure), shown after Apply/Rollback.
    status_banner: gtk4::Label,
    /// Why Apply is unavailable, in plain words, under the buttons.
    apply_note: gtk4::Label,
    config_view: gtk4::Label,
    build_btn: gtk4::Button,
    apply_btn: gtk4::Button,
    package_names: Rc<PackageNames>,
}

#[derive(Clone)]
struct TxUi {
    step: Rc<RefCell<TxStep>>,
    step_label: gtk4::Label,
    busy: busy::BusyIndicator,
    results_label: gtk4::Label,
    results_list: gtk4::ListBox,
    build_btn: gtk4::Button,
    primary_btn: gtk4::Button,
    /// Prominent completion banner shown after Apply/Rollback completes.
    status_banner: gtk4::Label,
    /// Why Apply is unavailable, in plain words, under the buttons.
    apply_note: gtk4::Label,
}

impl TxUi {
    fn transition(&self, event: TxEvent) -> Option<TxStep> {
        advance_transaction(&self.step, event)
    }

    fn render(&self) {
        let step = *self.step.borrow();
        let view = updates::view_for(step, activation::can_activate());
        self.step_label.set_text(step.label());
        self.build_btn.set_sensitive(view.prepare_enabled);
        // The label is set by set_button_busy below, which keeps it whether or
        // not a spinner is showing.
        self.primary_btn.set_sensitive(view.primary_enabled);
        self.primary_btn.set_tooltip_text(view.primary_tooltip);

        // Show the busy indicator during active phases (Explaining, Applying,
        // RollingBack) so a multi-minute build never looks idle.
        let is_busy = matches!(
            step,
            TxStep::Explaining | TxStep::Applying | TxStep::RollingBack
        );
        if is_busy {
            self.busy.start(step.label());
        } else {
            self.busy.stop();
        }

        // The pressed button shows the spinner too: that is where the eye is.
        let building = step == TxStep::Explaining;
        let applying = matches!(step, TxStep::Applying | TxStep::RollingBack);
        set_button_busy(
            &self.build_btn,
            "Check and build changes",
            "Checking and building…",
            building,
        );
        set_button_busy(&self.primary_btn, view.primary_label, "Working…", applying);

        // Say why Apply cannot be used, instead of leaving it greyed with no
        // stated reason.
        let note = match activation::blocker() {
            Some(reason) => reason,
            None if view.primary_action == updates::PrimaryAction::None => {
                "Check and build the changes first, then they can be applied."
            }
            None => "",
        };
        self.apply_note.set_text(note);
        self.apply_note.set_visible(!note.is_empty());
    }
}

fn advance_transaction(step: &RefCell<TxStep>, event: TxEvent) -> Option<TxStep> {
    let current = *step.borrow();
    let next = updates::advance(current, event)?;
    *step.borrow_mut() = next;
    Some(next)
}

struct PrepareResult {
    report: updates::BuildReport,
    candidate: Option<build::CandidateBuild>,
}

/// Result of an activation attempt on the worker thread.
struct ActivateResult {
    action: activation::ActivateAction,
    result: activation::ActivateResult,
}

/// Verify every selected package, then build only when all checks pass.
///
/// The candidate remains absent if there are no changes, any check fails, or
/// the supported live configuration cannot be discovered. The caller treats
/// an absent candidate as not prepared for application.
fn prepare_changes(
    nix: &std::path::Path,
    changes: &[PackageIntent],
    doc: &DesiredDoc,
) -> PrepareResult {
    let allow_unfree = crate::settings::allow_unfree(&doc.settings);
    let report = updates::verify_package_intents(
        nix,
        changes,
        allow_unfree,
        std::time::Duration::from_secs(60),
    );
    // Stored settings are queueable changes too: a settings-only queue must
    // still build a candidate, otherwise Prepare reports "nothing queued" and
    // Apply can never enable (packages and settings share the same count).
    let settings_queued = !doc.settings.is_empty();
    let candidate = if report.all_ok() && (!changes.is_empty() || settings_queued) {
        crate::config_source::resolve_config_root().map(|root| {
            // The candidate is the user's own config with the app's current
            // state module written in, so the check matches what apply would
            // switch. The state file is app-owned; writing it here is the
            // D33 apply contract (the user's config imports it).
            match crate::system::state_file::write_and_track(&root, doc) {
                Ok(()) => {
                    build::build_user_config(&root, false, std::time::Duration::from_secs(1500))
                }
                Err(error) => build::CandidateBuild {
                    ok: false,
                    note: error.to_string(),
                    log: error.log(),
                },
            }
        })
    } else {
        None
    };
    PrepareResult { report, candidate }
}

/// Wire the Storage card's three run-now buttons: each runs elevated through
/// `storage::cleanup` on a worker thread (only Send values cross the thread
/// boundary; widgets are re-touched on the GTK thread via a short poll).
fn wire_storage_buttons(
    result: &gtk4::Label,
    estimate: &gtk4::Button,
    cleanup: &gtk4::Button,
    optimise: &gtk4::Button,
) {
    let est_r = result.clone();
    let cln_r = result.clone();
    let opt_r = result.clone();

    let (est, cln, opt) = (estimate.clone(), cleanup.clone(), optimise.clone());
    estimate.connect_clicked(move |_| {
        run_storage_action(
            &est_r,
            &est,
            &cln,
            &opt,
            storage::CleanupAction::GcEstimate,
            false,
        )
    });
    let (est, cln, opt) = (estimate.clone(), cleanup.clone(), optimise.clone());
    cleanup.connect_clicked(move |_| {
        run_storage_action(&cln_r, &est, &cln, &opt, storage::CleanupAction::Gc, true)
    });
    let (est, cln, opt) = (estimate.clone(), cleanup.clone(), optimise.clone());
    optimise.connect_clicked(move |_| {
        run_storage_action(
            &opt_r,
            &est,
            &cln,
            &opt,
            storage::CleanupAction::Optimise,
            true,
        )
    });
}

/// Run one storage action: disable the buttons, run elevated on a worker,
/// then post the outcome back on the GTK thread (poll with a short timeout).
fn run_storage_action(
    result: &gtk4::Label,
    estimate: &gtk4::Button,
    cleanup: &gtk4::Button,
    optimise: &gtk4::Button,
    action: storage::CleanupAction,
    busy: bool,
) {
    result.set_text("Running…");
    for b in [estimate, cleanup, optimise] {
        b.set_sensitive(false);
    }
    let result = result.clone();
    let (estimate, cleanup, optimise) = (estimate.clone(), cleanup.clone(), optimise.clone());
    crate::ui::async_task::run_on_main(
        std::time::Duration::from_millis(100),
        move || storage::cleanup(action, std::time::Duration::from_secs(600)),
        move |r| {
            if let Ok(r) = r {
                let text = match r.summary {
                    Some(s) => format!("{s} — {}", r.note),
                    None => r.note,
                };
                let text = if !r.ok && !r.log.is_empty() {
                    format!("{text} ({})", r.log.lines().next().unwrap_or(""))
                } else {
                    text
                };
                result.set_text(&text);
                if !busy {
                    for b in [&estimate, &cleanup, &optimise] {
                        b.set_sensitive(activation::can_activate());
                    }
                }
            }
        },
    );
}

/// Outcome classification for a prepare run (pure, unit-testable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrepareVerdict {
    /// No changes queued — nothing to do.
    NotQueued,
    /// One or more items failed verification or the candidate build failed.
    Blocked,
    /// Everything is green and a candidate was built.
    Ready,
    /// Green report but no candidate: no NixOS system config to build for.
    NoSystemConfig,
}

fn classify_prepare(
    report_ok: bool,
    items_empty: bool,
    settings_queued: bool,
    candidate_ok: Option<bool>,
) -> PrepareVerdict {
    if items_empty && !settings_queued {
        PrepareVerdict::NotQueued
    } else if !report_ok {
        PrepareVerdict::Blocked
    } else {
        match candidate_ok {
            Some(true) => PrepareVerdict::Ready,
            Some(false) => PrepareVerdict::Blocked,
            None => PrepareVerdict::NoSystemConfig,
        }
    }
}

/// Update the page after the worker finishes; this function runs on GTK's thread.
fn render_prepare_result(
    result: PrepareResult,
    snapshot: DesiredDoc,
    ui: &TxUi,
    prepared_doc: &RefCell<Option<DesiredDoc>>,
    package_names: &PackageNames,
) {
    while let Some(child) = ui.results_list.first_child() {
        ui.results_list.remove(&child);
    }
    for item in &result.report.items {
        let text = if item.ok {
            format!("{} — buildable", package_names.display_name(&item.attr))
        } else {
            format!("{} — {}", package_names.display_name(&item.attr), item.note)
        };
        append_result_row(&ui.results_list, &text, false);
    }

    let verdict = result.candidate.as_ref().map(|candidate| {
        append_log_tail(&ui.results_list, &candidate.log);
        candidate.note.clone()
    });

    // A green report with no candidate means there was no NixOS system config
    // to build for — say so instead of claiming everything is ready.
    let classification = classify_prepare(
        result.report.all_ok(),
        result.report.items.is_empty(),
        !snapshot.settings.is_empty(),
        result.candidate.as_ref().map(|c| c.ok),
    );
    let event = match classification {
        PrepareVerdict::Ready => TxEvent::Prepared,
        _ => TxEvent::BuildFailed,
    };
    if ui.transition(event).is_none() {
        *prepared_doc.borrow_mut() = None;
        ui.results_label
            .set_text("The preparation result did not match the current transaction.");
        ui.render();
        return;
    }
    if classification == PrepareVerdict::Ready {
        *prepared_doc.borrow_mut() = Some(snapshot);
    } else {
        *prepared_doc.borrow_mut() = None;
    }
    ui.results_label.set_text(&verdict.unwrap_or_else(|| {
        match classification {
            PrepareVerdict::NotQueued => "Nothing queued to prepare".into(),
            PrepareVerdict::NoSystemConfig => {
                "No managed NixOS system configuration was found — changes can't be \
             built on this computer"
                    .into()
            }
            PrepareVerdict::Blocked => "Some changes cannot be built for this system".into(),
            PrepareVerdict::Ready => "All changes prepare cleanly".into(),
        }
    }));
    ui.render();
}

fn append_result_row(list: &gtk4::ListBox, text: &str, technical: bool) {
    let label = gtk4::Label::new(Some(text));
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    if technical {
        label.add_css_class("monospace");
        label.add_css_class("dim-label");
    }
    let row = gtk4::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_child(Some(&label));
    list.append(&row);
}

fn append_log_tail(list: &gtk4::ListBox, log: &str) {
    for line in log
        .lines()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if !line.trim().is_empty() {
            append_result_row(list, line, true);
        }
    }
}

impl UpdatesPage {
    /// Build the Updates surface and its initially disabled action controls.
    pub fn new(package_names: Rc<PackageNames>) -> UpdatesPage {
        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        crate::ui::widgets::page_frame(&page);

        let heading = gtk4::Label::new(Some("Updates"));
        heading.set_wrap(true);
        heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        heading.add_css_class("title-2");
        heading.set_xalign(0.0);
        page.append(&heading);

        let step = Rc::new(RefCell::new(TxStep::Ready));
        let step_label = gtk4::Label::new(Some(TxStep::Ready.label()));
        step_label.set_wrap(true);
        step_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        step_label.set_xalign(0.0);
        step_label.add_css_class("dim-label");

        // Shown during active phases (checking, applying, rolling back), with
        // elapsed seconds so a long or stuck build is visible.
        let busy = busy::BusyIndicator::new();

        let step_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        step_row.set_halign(gtk4::Align::Start);
        step_row.append(&step_label);
        page.append(&step_row);

        // Automatic upkeep (set-and-forget defaults; category "updates").
        let automatic_card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        automatic_card.add_css_class("card");
        automatic_card.set_margin_top(6);
        let automatic_heading = gtk4::Label::new(Some("Automatic"));
        automatic_heading.add_css_class("heading");
        automatic_heading.set_xalign(0.0);
        let automatic_blurb = gtk4::Label::new(Some(
            "Set-and-forget upkeep. These apply with the rest of your changes \
             when you prepare and apply them.",
        ));
        automatic_blurb.set_xalign(0.0);
        automatic_blurb.set_wrap(true);
        automatic_blurb.add_css_class("dim-label");
        let automatic_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        automatic_box.set_margin_top(4);
        let mut auto_cards = Vec::new();
        for spec in crate::settings::SPECS
            .iter()
            .filter(|s| s.category == "updates")
        {
            let card = setting_card::SettingCard::new(spec);
            automatic_box.append(card.card());
            auto_cards.push(card);
        }
        automatic_card.append(&automatic_heading);
        automatic_card.append(&automatic_blurb);
        automatic_card.append(&automatic_box);
        page.append(&automatic_card);

        // Storage upkeep: read-only usage readout + run-now actions,
        // gated on activation (the cleanup runs elevated through the helper).
        let storage_card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        storage_card.add_css_class("card");
        storage_card.set_margin_top(6);
        let storage_heading = gtk4::Label::new(Some("Storage"));
        storage_heading.add_css_class("heading");
        storage_heading.set_xalign(0.0);
        // Same info affordance as the setting cards, so "cleaning" explains
        // itself instead of being guessed at.
        let storage_info = gtk4::Label::new(Some("ⓘ"));
        storage_info.add_css_class("dim-label");
        storage_info.set_tooltip_text(Some(
            "Every version you build stays on disk so you can go back to it. \
             Cleaning keeps the current version and the few before it, and \
             removes the rest. Nothing you are using now is deleted.",
        ));
        let storage_title_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        storage_title_row.append(&storage_heading);
        storage_title_row.append(&storage_info);
        storage_card.append(&storage_title_row);
        let storage_usage = gtk4::Label::new(Some("Checking how much the store holds…"));
        storage_usage.set_xalign(0.0);
        storage_usage.set_wrap(true);
        storage_usage.add_css_class("dim-label");
        let storage_result = gtk4::Label::new(None);
        storage_result.set_xalign(0.0);
        storage_result.set_wrap(true);
        storage_result.add_css_class("dim-label");
        let storage_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        storage_btns.set_halign(gtk4::Align::Start);
        let estimate_btn = gtk4::Button::with_label("Check what cleaning would free");
        let cleanup_btn = gtk4::Button::with_label("Clean up old versions");
        let optimise_btn = gtk4::Button::with_label("Reclaim storage");
        for b in [&estimate_btn, &cleanup_btn, &optimise_btn] {
            b.set_sensitive(false);
            b.set_tooltip_text(Some(
                "Storage upkeep runs through the nix-pilot system module; activate it \
                 (NIX_PILOT_ALLOW_SWITCH) to enable these.",
            ));
            storage_btns.append(b);
        }
        storage_card.append(&storage_usage);
        storage_card.append(&storage_result);
        storage_card.append(&storage_btns);
        page.append(&storage_card);

        // System versions: read-only generations list + go-back control.
        // Rollback goes to the previous generation; every earlier one stays
        // on the boot menu as the recovery path (REQ-4).
        let gens_card = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        gens_card.add_css_class("card");
        gens_card.set_margin_top(6);
        let gens_heading = gtk4::Label::new(Some("System versions"));
        gens_heading.add_css_class("heading");
        gens_heading.set_xalign(0.0);
        let gens_blurb = gtk4::Label::new(Some(
            "Every change keeps a copy of the way things were. The version \
             you are on now is marked; older ones stay on the start menu \
             until they are cleaned up.",
        ));
        gens_blurb.set_xalign(0.0);
        gens_blurb.set_wrap(true);
        gens_blurb.add_css_class("dim-label");
        let gens_list = gtk4::ListBox::new();
        let gens_result = gtk4::Label::new(None);
        gens_result.set_xalign(0.0);
        gens_result.set_wrap(true);
        gens_result.add_css_class("dim-label");
        let rollback_btn = gtk4::Button::with_label("Go back to the previous version");
        rollback_btn.set_halign(gtk4::Align::Start);
        gens_card.append(&gens_heading);
        gens_card.append(&gens_blurb);
        gens_card.append(&gens_list);
        gens_card.append(&gens_result);
        gens_card.append(&rollback_btn);
        page.append(&gens_card);

        let queue_list = gtk4::ListBox::new();
        page.append(&queue_list);

        // Wraps: this shows build errors and command output. Without wrapping a
        // long line widens the window and pushes the buttons off screen.
        let results_label = gtk4::Label::new(None);
        results_label.set_xalign(0.0);
        results_label.set_wrap(true);
        results_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        results_label.set_selectable(true);
        results_label.add_css_class("dim-label");
        page.append(&results_label);

        let results_list = gtk4::ListBox::new();
        page.append(&results_list);

        // Prominent completion banner (success/failure), shown after Apply/Rollback.
        let status_banner = gtk4::Label::new(None);
        status_banner.set_xalign(0.0);
        status_banner.set_wrap(true);
        status_banner.set_visible(false);
        status_banner.add_css_class("dim-label");
        page.append(&status_banner);

        // developer diagnostic (constraint C8): the config the desired-state
        // renderer would hand to nixos-rebuild. Hidden until prepared.
        let config_expander = gtk4::Expander::new(Some("Generated configuration (developer)"));
        config_expander.set_vexpand(false);
        let config_view = gtk4::Label::new(None);
        config_view.set_xalign(0.0);
        // Wrapped and scrolled: generated config lines are long, and they must
        // never widen the window.
        config_view.set_wrap(true);
        config_view.set_wrap_mode(gtk4::pango::WrapMode::Char);
        config_view.set_selectable(true);
        config_view.add_css_class("monospace");
        config_view.add_css_class("dim-label");
        let config_scroll = gtk4::ScrolledWindow::builder()
            .child(&config_view)
            .min_content_height(120)
            .max_content_height(280)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        config_expander.set_child(Some(&config_scroll));
        page.append(&config_expander);

        let build_btn = gtk4::Button::with_label("Check and build changes");
        let apply_btn = gtk4::Button::with_label("Apply changes");
        apply_btn.add_css_class("suggested-action");
        apply_btn.set_sensitive(false);
        apply_btn.set_tooltip_text(Some(
            "Activation requires NIX_PILOT_ALLOW_SWITCH=1 and the nix-pilot-apply helper installed (nixos-module).",
        ));
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        buttons.append(&build_btn);
        buttons.append(&apply_btn);
        // Stated reason when Apply cannot be used, so a greyed button is never
        // unexplained.
        let apply_note = gtk4::Label::new(None);
        apply_note.set_xalign(1.0);
        apply_note.set_wrap(true);
        apply_note.add_css_class("dim-label");
        apply_note.set_visible(false);

        // The buttons sit in a footer, outside the scrolling column, so they
        // stay reachable whatever the window size or scroll position.
        let footer = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        footer.set_margin_top(8);
        footer.set_margin_bottom(12);
        crate::ui::widgets::page_side_inset(&footer);
        // Pinned with the buttons, never inside the scrolling column: feedback
        // that scrolls away is feedback the user never sees.
        footer.append(busy.widget());
        footer.append(&apply_note);
        footer.append(&buttons);

        let scroll = gtk4::ScrolledWindow::builder()
            .child(&page)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .build();
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.append(&scroll);
        root.append(&footer);

        // boot-recovery help (failure-and-recovery.md): ships before any failure
        let recover_card = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        recover_card.add_css_class("card");
        recover_card.set_margin_top(10);
        let rec_heading = gtk4::Label::new(Some("If your computer will not start after a change"));
        rec_heading.add_css_class("heading");
        rec_heading.set_xalign(0.0);
        let rec_body = gtk4::Label::new(Some(
            "Every change keeps a copy of the way things were. If the computer will not start, the start menu offers earlier systems in plain words — pick \u{201c}Start with yesterday's system\u{201d}. If no earlier system appears, ask for help.",
        ));
        rec_body.set_xalign(0.0);
        rec_body.set_wrap(true);
        rec_body.add_css_class("dim-label");
        recover_card.append(&rec_heading);
        recover_card.append(&rec_body);
        page.append(&recover_card);

        UpdatesPage {
            root,
            step_label,
            busy,
            step,
            prepared_doc: Rc::new(RefCell::new(None)),
            auto_cards,
            storage_usage,
            storage_result,
            estimate_btn,
            cleanup_btn,
            optimise_btn,
            gens_list,
            gens_result,
            rollback_btn,
            queue_list,
            results_label,
            results_list,
            status_banner,
            config_view,
            build_btn,
            apply_btn,
            apply_note,
            package_names,
        }
    }

    fn transaction_ui(&self) -> TxUi {
        TxUi {
            step: self.step.clone(),
            step_label: self.step_label.clone(),
            busy: self.busy.clone(),
            results_label: self.results_label.clone(),
            results_list: self.results_list.clone(),
            build_btn: self.build_btn.clone(),
            primary_btn: self.apply_btn.clone(),
            status_banner: self.status_banner.clone(),
            apply_note: self.apply_note.clone(),
        }
    }

    /// Read the store size on a worker thread and show it (read-only).
    /// The widget never crosses the thread boundary: the worker sends a plain
    /// String back and the GTK thread polls for it.
    fn refresh_storage_usage(&self) {
        let label = self.storage_usage.clone();
        crate::ui::async_task::run_on_main(
            std::time::Duration::from_millis(100),
            move || match storage::store_usage() {
                Some(usage) if usage.exact => format!(
                    "The package store holds {} on this computer.",
                    storage::human_bytes(usage.bytes)
                ),
                // Summed from Nix's own records, which runs a little high.
                Some(usage) => format!(
                    "The package store holds about {} on this computer.",
                    storage::human_bytes(usage.bytes)
                ),
                None => "Could not read the store size on this computer.".to_string(),
            },
            move |r| {
                if let Ok(text) = r {
                    label.set_text(&text);
                }
            },
        );
    }

    /// Repopulate the System-versions card (read-only, shown when the page
    /// opens). Runs on the GTK thread; the listing is a cheap read of
    /// world-readable profile symlinks. Shows the newest few generations with
    /// the rest behind a "Show older" expander, per the recovery spec.
    fn refresh_generations(&self) {
        while let Some(child) = self.gens_list.first_child() {
            self.gens_list.remove(&child);
        }
        let gens = generation::list_generations();
        if gens.is_empty() {
            let l = gtk4::Label::new(Some("No system versions could be read on this computer."));
            l.set_wrap(true);
            l.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            l.set_xalign(0.0);
            l.add_css_class("dim-label");
            self.gens_list.append(&l);
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut by_number = gens.into_iter();
        let recent: Vec<_> = by_number.by_ref().take(RECENT_GENERATIONS).collect();
        let older: Vec<_> = by_number.collect();
        for gen in &recent {
            self.gens_list.append(&generation_row(gen, now));
        }
        if !older.is_empty() {
            self.gens_list.append(&show_older_rows(&older, now));
        }
    }

    /// Reset then repopulate the queued-change list (call when shown).
    pub fn refresh(&self, desired: &Rc<RefCell<DesiredDoc>>, account: &str) {
        setting_card::refresh_live_values(&self.auto_cards, desired);
        self.refresh_storage_usage();
        self.storage_result.set_text("");
        self.refresh_generations();
        self.gens_result.set_text("");
        while let Some(child) = self.queue_list.first_child() {
            self.queue_list.remove(&child);
        }
        let document = desired.borrow().clone();
        let intents = document.package_intents_for(account);
        if *self.step.borrow() == TxStep::BuildCheck
            && self.prepared_doc.borrow().as_ref() != Some(&document)
        {
            self.prepared_doc.borrow_mut().take();
            let ui = self.transaction_ui();
            let _ = ui.transition(TxEvent::InputsChanged);
            self.results_label
                .set_text("Your changes have changed since preparation. Prepare them again.");
            while let Some(child) = self.results_list.first_child() {
                self.results_list.remove(&child);
            }
        }
        let queued = document.pending_change_count(account);
        let ui = self.transaction_ui();
        ui.render();
        if *self.step.borrow() == TxStep::Ready && queued == 0 {
            // Apply disabled at zero: with nothing queued neither action does
            // anything, so both stay greyed until a change is stored.
            ui.build_btn.set_sensitive(false);
            ui.primary_btn.set_sensitive(false);
        }
        // Desired-state-driven status: the Ready label must not claim changes
        // are ready when none are (packages + settings share the count).
        if *self.step.borrow() == TxStep::Ready {
            let label = if queued == 0 {
                "No changes waiting.".to_string()
            } else {
                let suffix = if queued == 1 { "" } else { "s" };
                format!("{queued} change{suffix} ready — nothing has been applied yet")
            };
            self.step_label.set_text(&label);
        }
        if intents.is_empty() {
            let message = if queued == 0 {
                "Nothing ready to change yet — add packages from the store, or \
                 change a setting in Settings."
            } else {
                "No package changes — your stored settings apply with the next update."
            };
            let l = gtk4::Label::new(Some(message));
            l.set_wrap(true);
            l.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            l.set_xalign(0.0);
            l.add_css_class("dim-label");
            self.queue_list.append(&l);
            return;
        }
        for intent in intents {
            let l = gtk4::Label::new(Some(&format!(
                "{} · {}",
                self.package_names.display_name(&intent.attr),
                match intent.scope {
                    PackageScope::System => "system",
                    PackageScope::User => "user",
                }
            )));
            l.set_wrap(true);
            l.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            l.set_xalign(0.0);
            let row = gtk4::ListBoxRow::new();
            row.set_selectable(false);
            row.set_activatable(false);
            row.set_child(Some(&l));
            self.queue_list.append(&row);
        }
    }

    /// Wire Prepare and Apply on worker threads.
    pub fn wire(
        &self,
        desired: &Rc<RefCell<DesiredDoc>>,
        account: &str,
        nix: &Option<std::path::PathBuf>,
        save: Rc<dyn Fn()>,
    ) {
        // Automatic upkeep cards: unified controls, wired like the Settings
        // page (mirror-reality preselection, always-visible Reset, validation).
        // A toggle also re-applies the dependency greying on save.
        let auto_cards = Rc::new(self.auto_cards.clone());
        let desired_for_deps = desired.clone();
        let save_outer = save.clone();
        let save: Rc<dyn Fn()> = Rc::new(move || {
            save_outer();
            setting_card::apply_dependencies(&auto_cards, &desired_for_deps);
        });
        for card in &self.auto_cards {
            card.wire(desired, save.clone());
        }
        setting_card::apply_dependencies(&self.auto_cards, desired);

        // Storage upkeep: the run-now actions route through the sanctioned
        // helper, so they are enabled only when activation is (module+flag).
        let storage_result = self.storage_result.clone();
        let estimate_btn = self.estimate_btn.clone();
        let cleanup_btn = self.cleanup_btn.clone();
        let optimise_btn = self.optimise_btn.clone();
        let activate = activation::can_activate();
        for b in [&estimate_btn, &cleanup_btn, &optimise_btn] {
            b.set_sensitive(activate);
            b.set_tooltip_text(Some(match activate {
                true => "Runs through the nix-pilot-apply helper (root).",
                false => {
                    "Storage upkeep runs through the nix-pilot system module; \
                     activate it (NIX_PILOT_ALLOW_SWITCH) to enable these."
                }
            }));
        }
        wire_storage_buttons(&storage_result, &estimate_btn, &cleanup_btn, &optimise_btn);

        // System versions: the canonical revert lives on the primary action button
        // (Updates page header). The rollback button here is disabled with a clear
        // explanation so users aren't presented with two competing controls.
        let gens_result = self.gens_result.clone();
        let gens_rollback = self.rollback_btn.clone();
        let activate = activation::can_activate();
        gens_rollback.set_sensitive(false);
        gens_rollback.set_tooltip_text(Some(
            "Use the \"Go back to the previous system\" button above to restore the previous generation. \
             This button is a duplicate kept for context; it cannot be activated separately.",
        ));
        if !activate {
            // Even if this were enabled, the reason would be the activation gate.
            // We leave it disabled with the duplicate explanation regardless.
        }
        gens_rollback.connect_clicked(move |_| {
            // This button is intentionally disabled; the handler is a no-op.
            // It exists only for context in the System versions card.
            gens_result.set_text(
                "Use the primary \"Go back to the previous system\" button in the action bar to restore the previous generation.",
            );
        });

        let ui = self.transaction_ui();
        let prepared_doc = self.prepared_doc.clone();
        let desired_for_prepare = desired.clone();
        let account_for_prepare = account.to_string();
        let nix = nix.clone();
        let config_view = self.config_view.clone();
        let package_names = self.package_names.clone();

        // --- Prepare (Build) ---
        let prepare_ui = ui.clone();
        self.build_btn.connect_clicked(move |_| {
            if prepare_ui.transition(TxEvent::Prepare).is_none() {
                return;
            }
            *prepared_doc.borrow_mut() = None;
            while let Some(child) = prepare_ui.results_list.first_child() {
                prepare_ui.results_list.remove(&child);
            }
            prepare_ui.results_label.set_text("");
            prepare_ui.status_banner.set_visible(false);
            prepare_ui.render();

            let Some(nixp) = nix.clone() else {
                fail_prepare(
                    &prepare_ui,
                    &prepared_doc,
                    "The package checker is not available on this system.",
                );
                return;
            };

            let doc = desired_for_prepare.borrow().clone();
            match doc.render_module(build::detect_user_backend()) {
                Ok(config) => config_view.set_text(&config),
                Err(error) => {
                    config_view
                        .set_text(&format!("Cannot render the desired state safely: {error}"));
                    fail_prepare(
                        &prepare_ui,
                        &prepared_doc,
                        "The desired state could not be rendered safely.",
                    );
                    return;
                }
            }
            let snapshot = doc.clone();
            let changes = doc.package_intents_for(&account_for_prepare);
            let result_ui = prepare_ui.clone();
            let result_snapshot = snapshot.clone();
            let result_prepared_doc = prepared_doc.clone();
            let result_package_names = package_names.clone();
            crate::ui::async_task::run_on_main(
                std::time::Duration::from_millis(100),
                move || prepare_changes(&nixp, &changes, &doc),
                move |r| match r {
                    Ok(result) => render_prepare_result(
                        result,
                        result_snapshot.clone(),
                        &result_ui,
                        &result_prepared_doc,
                        &result_package_names,
                    ),
                    Err(()) => fail_prepare(
                        &result_ui,
                        &result_prepared_doc,
                        "Preparation ended before a result was received.",
                    ),
                },
            );
        });

        // One stable handler dispatches Apply or confirmed rollback according
        // to the current transaction state; it is never reconnected.
        let action_ui = ui.clone();
        let action_desired = desired.clone();
        let action_prepared_doc = self.prepared_doc.clone();
        self.apply_btn.connect_clicked(move |_| {
            let view = updates::view_for(*action_ui.step.borrow(), activation::can_activate());
            if !view.primary_enabled {
                return;
            }
            match view.primary_action {
                updates::PrimaryAction::Apply => start_apply(
                    action_ui.clone(),
                    action_desired.clone(),
                    action_prepared_doc.clone(),
                ),
                updates::PrimaryAction::Rollback => {
                    show_rollback_confirmation(action_ui.clone(), action_desired.clone())
                }
                updates::PrimaryAction::None => {}
            }
        });
    }
}

fn fail_prepare(ui: &TxUi, prepared_doc: &RefCell<Option<DesiredDoc>>, message: &str) {
    *prepared_doc.borrow_mut() = None;
    if ui.transition(TxEvent::BuildFailed).is_some() {
        ui.results_label.set_text(message);
    } else {
        ui.results_label
            .set_text("The preparation result did not match the current transaction.");
    }
    ui.render();
}

fn start_apply(
    ui: TxUi,
    desired: Rc<RefCell<DesiredDoc>>,
    prepared_doc: Rc<RefCell<Option<DesiredDoc>>>,
) {
    if !activation::can_activate() {
        ui.render();
        return;
    }
    let doc = desired.borrow().clone();
    if prepared_doc.borrow().as_ref() != Some(&doc) {
        if ui.transition(TxEvent::InputsChanged).is_some() {
            *prepared_doc.borrow_mut() = None;
            ui.results_label
                .set_text("Your changes have changed since preparation. Prepare them again.");
            while let Some(child) = ui.results_list.first_child() {
                ui.results_list.remove(&child);
            }
        }
        ui.render();
        return;
    }
    if ui.transition(TxEvent::Apply).is_none() {
        return;
    }
    *prepared_doc.borrow_mut() = None;
    ui.results_label.set_text("Applying the change…");
    ui.status_banner.set_visible(false);
    ui.render();
    start_activation(ui, activation::ActivateAction::Switch, doc, 1800);
}

fn show_rollback_confirmation(ui: TxUi, desired: Rc<RefCell<DesiredDoc>>) {
    let Some(parent) = ui
        .primary_btn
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
        .text("Go back to the previous system?")
        .secondary_text(
            "This will undo the change and restart the previous system generation. \
             You can re-apply the change later from the Updates page.",
        )
        .build();
    dialog.add_button("Cancel", gtk4::ResponseType::Cancel);
    dialog.add_button("Go back", gtk4::ResponseType::Accept);
    dialog.set_default_response(gtk4::ResponseType::Cancel);
    dialog.connect_response(move |dialog, response| {
        dialog.close();
        if response != gtk4::ResponseType::Accept {
            return;
        }
        let view = updates::view_for(*ui.step.borrow(), activation::can_activate());
        if view.primary_action != updates::PrimaryAction::Rollback || !view.primary_enabled {
            return;
        }
        if ui.transition(TxEvent::Rollback).is_none() {
            return;
        }
        ui.results_label.set_text("Restoring the previous system…");
        ui.status_banner.set_visible(false);
        ui.render();
        start_activation(
            ui.clone(),
            activation::ActivateAction::Rollback,
            desired.borrow().clone(),
            600,
        );
    });
    dialog.present();
}

/// Run activation or rollback off the GTK thread and handle completion on it.
fn start_activation(
    ui: TxUi,
    action: activation::ActivateAction,
    doc: DesiredDoc,
    timeout_secs: u64,
) {
    crate::ui::async_task::run_on_main(
        std::time::Duration::from_millis(100),
        move || {
            let result =
                activation::activate(action, &doc, std::time::Duration::from_secs(timeout_secs));
            ActivateResult { action, result }
        },
        move |r| match r {
            Ok(result) => {
                handle_activate_result(result, &ui);
            }
            Err(()) => {
                handle_activate_result(
                    ActivateResult {
                        action,
                        result: activation::ActivateResult {
                            ok: false,
                            note: "The operation ended before a result was received.".into(),
                            activated: false,
                            log: "activation worker disconnected before reporting its result"
                                .into(),
                        },
                    },
                    &ui,
                );
            }
        },
    );
}

/// Apply operation results through the transaction reducer on the GTK thread.
fn handle_activate_result(ar: ActivateResult, ui: &TxUi) {
    let event = match (ar.action, ar.result.ok) {
        (activation::ActivateAction::Switch, true) => TxEvent::ApplyOk,
        (activation::ActivateAction::Switch, false) if ar.result.activated => TxEvent::ApplyFailed,
        (activation::ActivateAction::Switch, false) => TxEvent::ApplyNotActivated,
        (activation::ActivateAction::Rollback, true) => TxEvent::RollbackOk,
        (activation::ActivateAction::Rollback, false) => TxEvent::RollbackFailed,
    };
    if ui.transition(event).is_none() {
        ui.results_label
            .set_text("The operation result did not match the current transaction.");
        ui.render();
        return;
    }

    while let Some(child) = ui.results_list.first_child() {
        ui.results_list.remove(&child);
    }
    if !ar.result.log.is_empty() {
        append_log_tail(&ui.results_list, &ar.result.log);
    }
    let note = if ar.action == activation::ActivateAction::Rollback && !ar.result.ok {
        format!("Rollback failed: {}", ar.result.note)
    } else {
        ar.result.note
    };
    ui.results_label.set_text(&note);

    // Prominent completion banner with color-coded class.
    ui.status_banner.set_text(&note);
    ui.status_banner.set_visible(true);
    if ar.result.ok {
        ui.status_banner.remove_css_class("dim-label");
        ui.status_banner.add_css_class("success");
    } else {
        ui.status_banner.remove_css_class("success");
        ui.status_banner.add_css_class("error");
    }

    ui.render();
}

/// Give a button a spinner and a working label while it is the one being
/// worked, and its normal label otherwise.
///
/// The child is built once and then toggled: GtkButton::set_label cannot put a
/// label back after the child has been replaced with another widget, so
/// swapping children would strand the button on its old text.
fn set_button_busy(button: &gtk4::Button, idle: &str, working: &str, busy: bool) {
    let row = match button.child().and_then(|c| c.downcast::<gtk4::Box>().ok()) {
        Some(row) => row,
        None => {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let spinner = libadwaita::Spinner::new();
            spinner.set_visible(false);
            let label = gtk4::Label::new(Some(idle));
            row.append(&spinner);
            row.append(&label);
            button.set_child(Some(&row));
            row
        }
    };
    if let Some(spinner) = row.first_child() {
        spinner.set_visible(busy);
    }
    if let Some(label) = row
        .last_child()
        .and_then(|c| c.downcast::<gtk4::Label>().ok())
    {
        label.set_text(if busy { working } else { idle });
    }
}

#[cfg(test)]
mod button_busy_tests {
    use gtk4::prelude::*;

    /// The pressed button must show a spinner and a working label, and must
    /// return to its normal label afterwards. It also has to keep an
    /// accessible name, which a custom child would otherwise hide.
    #[test]
    #[ignore = "needs a display; run under xvfb"]
    fn busy_button_shows_a_spinner_then_restores_its_label() {
        let _ = libadwaita::init();
        let button = gtk4::Button::with_label("Check and build changes");
        super::set_button_busy(&button, "Check and build changes", "Checking…", true);

        let row = button
            .child()
            .and_then(|c| c.downcast::<gtk4::Box>().ok())
            .expect("busy button needs a spinner row");
        let spinner = row.first_child().expect("spinner");
        assert!(
            spinner.is_visible(),
            "spinner must be visible while working"
        );
        let label = row
            .last_child()
            .and_then(|c| c.downcast::<gtk4::Label>().ok())
            .expect("label");
        assert_eq!(label.text(), "Checking…");

        super::set_button_busy(&button, "Check and build changes", "Checking…", false);
        let label = row
            .last_child()
            .and_then(|c| c.downcast::<gtk4::Label>().ok())
            .expect("label");
        assert_eq!(label.text(), "Check and build changes");
        assert!(
            !spinner.is_visible(),
            "spinner must hide when the work ends"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::classify_prepare;
    use super::PrepareVerdict;

    #[test]
    fn classify_prepare_ready_needs_a_green_candidate() {
        // packages green: ready
        assert_eq!(
            classify_prepare(true, false, false, Some(true)),
            PrepareVerdict::Ready
        );
        // settings-only queue, green build: also ready (settings share the queue)
        assert_eq!(
            classify_prepare(true, true, true, Some(true)),
            PrepareVerdict::Ready
        );
        // truly nothing queued (no items and no settings): not queued
        assert_eq!(
            classify_prepare(true, true, false, Some(true)),
            PrepareVerdict::NotQueued
        );
    }

    #[test]
    fn classify_prepare_blocked_when_checks_or_build_fail() {
        assert_eq!(
            classify_prepare(false, false, false, Some(true)),
            PrepareVerdict::Blocked
        );
        assert_eq!(
            classify_prepare(true, false, false, Some(false)),
            PrepareVerdict::Blocked
        );
        // settings-only queue whose candidate build failed is blocked
        assert_eq!(
            classify_prepare(true, true, true, Some(false)),
            PrepareVerdict::Blocked
        );
    }

    #[test]
    fn classify_prepare_without_system_config_is_honest() {
        // green checks but no candidate (non-NixOS / no config) must never read
        // as "ready" — the page must not claim nothing can be built is fine
        assert_eq!(
            classify_prepare(true, false, false, None),
            PrepareVerdict::NoSystemConfig
        );
        // settings-only queue with no config to build for is equally honest
        assert_eq!(
            classify_prepare(true, true, true, None),
            PrepareVerdict::NoSystemConfig
        );
    }
}

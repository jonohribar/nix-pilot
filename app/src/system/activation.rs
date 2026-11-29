//! Candidate activation and rollback through the fixed privileged helper.
//!
//! Under D33 the app writes its `nix-pilot/state.nix` module into the user's
//! config tree and the helper switches that same config — one config, one
//! pure rebuild. The helper remains the only root-capable entry point.

use std::path::Path;
use std::time::Duration;

use super::helper::{self, HelperAction};
use super::state_file;
use crate::config_source;
use crate::desired_state::DesiredDoc;
use crate::process;

/// Activation action requested by the Updates page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivateAction {
    /// Activate the newly generated system configuration.
    Switch,
    /// Return to the previous system generation.
    Rollback,
}

impl ActivateAction {
    fn helper_action(self) -> HelperAction {
        match self {
            Self::Switch => HelperAction::Switch,
            Self::Rollback => HelperAction::Rollback,
        }
    }
}

/// Result of an activation or rollback attempt.
#[derive(Debug, Clone)]
pub struct ActivateResult {
    /// Whether activation or rollback completed successfully.
    pub ok: bool,
    /// Short plain-language outcome.
    pub note: String,
    /// Technical command output or failure detail.
    pub log: String,
    /// Whether the running system actually changed. A switch that fails while
    /// building or evaluating never activates anything, so there is nothing to
    /// roll back and the built change is still ready to apply.
    pub activated: bool,
}

/// Whether activation is explicitly enabled and its helper is available.
pub fn can_activate() -> bool {
    helper::can_activate()
}

/// Why system changes are unavailable, when they are.
pub fn blocker() -> Option<&'static str> {
    helper::blocker()
}

/// Apply the desired state to the user's configuration and switch, or return
/// to the previous system generation.
pub fn activate(action: ActivateAction, doc: &DesiredDoc, timeout: Duration) -> ActivateResult {
    if !can_activate() {
        return ActivateResult {
            ok: false,
            note: "System changes need the nix-pilot system module enabled".into(),
            activated: false,
            log: String::new(),
        };
    }
    match action {
        ActivateAction::Switch => activate_switch(doc, timeout),
        ActivateAction::Rollback => run_via_helper(action, None, None, timeout),
    }
}

fn activate_switch(doc: &DesiredDoc, timeout: Duration) -> ActivateResult {
    let Some(root) = config_source::resolve_config_root() else {
        return ActivateResult {
            ok: false,
            note: "could not find your NixOS configuration".into(),
            activated: false,
            log: String::new(),
        };
    };
    if let Err(error) = state_file::write_and_track(&root, doc) {
        return ActivateResult {
            ok: false,
            note: error.to_string(),
            activated: false,
            log: error.log(),
        };
    }
    let attribute = match root.kind {
        crate::config_source::ConfigKind::Flake => {
            crate::config_source::flake_attribute(&root.path)
        }
        crate::config_source::ConfigKind::Classic => None,
    };
    let before = running_system();
    let helper_is_current = helper::supports_flake_attribute();
    let named = attribute.as_deref().filter(|_| helper_is_current);
    let mut result = run_via_helper(ActivateAction::Switch, Some(&root.path), named, timeout);
    // `activated` means the running-system link points at the new generation.
    // A failed switch whose link is unchanged does not prove nothing ran:
    // switch-to-configuration stops units before it switches the link, so an
    // interruption in between leaves a partly-changed system. The UI keeps the
    // change ready and words this as "did not report activation" rather than
    // "nothing was activated", and a rollback stays one click away.
    result.activated = result.ok || running_system() != before;
    if !result.ok && attribute.is_some() && !helper_is_current {
        result.note = format!(
            "the installed nix-pilot helper is older than this app, so the \
             configuration could not be chosen — switch once with your usual \
             command to update it ({})",
            result.note
        );
    }
    result
}

/// The store path the running system points at, used to tell a failed build
/// (nothing activated) from a failed activation (the system may have changed).
fn running_system() -> Option<std::path::PathBuf> {
    std::fs::read_link(crate::test_hooks::system_link()).ok()
}

fn run_via_helper(
    action: ActivateAction,
    config_dir: Option<&Path>,
    flake_attribute: Option<&str>,
    timeout: Duration,
) -> ActivateResult {
    match helper::run_action(action.helper_action(), config_dir, flake_attribute, timeout) {
        Ok(output) => {
            let ok = output.status.success();
            let note = if ok {
                match action {
                    ActivateAction::Switch => "the change was applied",
                    ActivateAction::Rollback => "the previous system was restored",
                }
            } else {
                match action {
                    ActivateAction::Switch => "applying the change failed",
                    ActivateAction::Rollback => "rollback failed",
                }
            };
            ActivateResult {
                ok,
                note: note.into(),
                log: process::tail(&format!("{}\n{}", output.stdout, output.stderr), 12),
                activated: false,
            }
        }
        Err(error) => ActivateResult {
            ok: false,
            note: match action {
                ActivateAction::Switch => "applying the change failed".into(),
                ActivateAction::Rollback => "rollback failed".into(),
            },
            log: error.to_string(),
            activated: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activate_action_maps_only_to_fixed_subcommands() {
        assert_eq!(
            ActivateAction::Switch.helper_action().subcommand(),
            "switch"
        );
        assert_eq!(
            ActivateAction::Rollback.helper_action().subcommand(),
            "rollback"
        );
    }

    #[test]
    fn activation_fails_closed_when_not_enabled() {
        std::env::remove_var("NIX_PILOT_ALLOW_SWITCH");
        let result = activate(
            ActivateAction::Switch,
            &DesiredDoc::current(),
            Duration::from_secs(5),
        );
        assert!(!result.ok);
        assert_eq!(
            result.note,
            "System changes need the nix-pilot system module enabled"
        );
    }
}

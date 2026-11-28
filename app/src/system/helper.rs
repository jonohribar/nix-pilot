//! Fixed-action interface to the installed privileged helper.
//!
//! This module owns helper discovery, the explicit activation gate, and
//! bounded pkexec invocation. Callers select only a closed action enum; no
//! caller-provided command or argument string reaches the helper.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::process::{self, Output};

#[derive(Debug, Clone, Copy)]
pub(super) enum HelperAction {
    Switch,
    Rollback,
    Gc,
    Optimise,
    GcEstimate,
}

impl HelperAction {
    pub(super) fn subcommand(self) -> &'static str {
        match self {
            Self::Switch => "switch",
            Self::Rollback => "rollback",
            Self::Gc => "gc",
            Self::Optimise => "optimise",
            Self::GcEstimate => "gc-estimate",
        }
    }
}

#[derive(Debug)]
pub(super) enum HelperError {
    Disabled,
    MissingHelper,
    Process(process::Error),
}

impl fmt::Display for HelperError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => {
                f.write_str("System changes need the nix-pilot system module enabled")
            }
            Self::MissingHelper => f.write_str("nix-pilot-apply helper not found"),
            Self::Process(error) => error.fmt(f),
        }
    }
}

/// Whether privileged operations are explicitly enabled and the helper exists.
pub(super) fn can_activate() -> bool {
    blocker().is_none()
}

/// Which precondition is missing, in words the user can act on.
pub(super) fn blocker() -> Option<&'static str> {
    if std::env::var_os("NIX_PILOT_ALLOW_SWITCH").is_none() {
        return Some(
            "Changes to this computer are switched off. Start nix-pilot with \
             NIX_PILOT_ALLOW_SWITCH=1 to allow them.",
        );
    }
    if find_helper().is_none() {
        return Some(
            "The nix-pilot system part is not active yet. Switch to your \
             configuration once (nixos-rebuild switch), then restart nix-pilot.",
        );
    }
    None
}

/// Ordered candidate locations for the helper, PATH first then the two
/// well-known locations. The /etc/nix-pilot self-copy survives generation
/// switches that drop the module, so the app can still revert after an apply
/// that removed it (nix-pilot-r3j).
fn helper_candidates() -> Vec<PathBuf> {
    // A test may point the app at a stub helper; nothing else is consulted
    // then, so the stub is provably the one that ran.
    if let Some(path) = crate::test_hooks::helper_path() {
        return vec![path];
    }
    let mut candidates: Vec<PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join("nix-pilot-apply"))
            .collect();
    candidates.push(PathBuf::from("/run/current-system/sw/bin/nix-pilot-apply"));
    candidates.push(PathBuf::from("/etc/nix-pilot/nix-pilot-apply"));
    candidates
}

/// Whether the installed helper understands which configuration to switch.
///
/// The helper ships inside a system generation, so after an app update the
/// installed copy can be older than the app. Knowing that turns a baffling
/// failure into an instruction.
pub(super) fn supports_flake_attribute() -> bool {
    let Some(path) = find_helper() else {
        return false;
    };
    std::fs::read_to_string(path)
        .map(|text| text.contains("nix-pilot-helper-api: 2"))
        .unwrap_or(false)
}

fn find_helper() -> Option<PathBuf> {
    helper_candidates().into_iter().find(|path| path.is_file())
}

/// Run a fixed helper action, optionally naming the user's configuration
/// directory. Only `Switch` passes a directory; every other action passes
/// `None`.
pub(super) fn run_action(
    action: HelperAction,
    config_dir: Option<&Path>,
    flake_attribute: Option<&str>,
    timeout: Duration,
) -> Result<Output, HelperError> {
    if std::env::var_os("NIX_PILOT_ALLOW_SWITCH").is_none() {
        return Err(HelperError::Disabled);
    }
    let helper = find_helper().ok_or(HelperError::MissingHelper)?;
    let mut command = Command::new("pkexec");
    command.arg(helper).arg(action.subcommand());
    if let Some(dir) = config_dir {
        command.arg(dir);
    }
    // The configuration name travels with the switch so a renamed machine
    // still switches the right one.
    if let Some(attribute) = flake_attribute {
        command.arg(attribute);
    }
    process::run(&mut command, timeout).map_err(HelperError::Process)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_actions_have_only_fixed_subcommands() {
        assert_eq!(HelperAction::Switch.subcommand(), "switch");
        assert_eq!(HelperAction::Rollback.subcommand(), "rollback");
        assert_eq!(HelperAction::Gc.subcommand(), "gc");
        assert_eq!(HelperAction::Optimise.subcommand(), "optimise");
        assert_eq!(HelperAction::GcEstimate.subcommand(), "gc-estimate");
    }

    #[test]
    fn helper_candidates_include_the_persistent_self_copy() {
        // The /etc/nix-pilot copy must be a fallback, so the app can still
        // revert after a switch that dropped the module (nix-pilot-r3j).
        let candidates = helper_candidates();
        assert!(candidates
            .iter()
            .any(|c| c.as_path() == std::path::Path::new("/etc/nix-pilot/nix-pilot-apply")));
        assert!(candidates
            .iter()
            .any(|c| c.as_path()
                == std::path::Path::new("/run/current-system/sw/bin/nix-pilot-apply")));
    }

    #[test]
    fn blocker_names_the_missing_precondition() {
        std::env::remove_var("NIX_PILOT_ALLOW_SWITCH");
        assert!(blocker().unwrap().contains("NIX_PILOT_ALLOW_SWITCH"));
    }

    #[test]
    fn activation_gate_requires_explicit_enablement() {
        std::env::remove_var("NIX_PILOT_ALLOW_SWITCH");
        assert!(!can_activate());
        assert!(matches!(
            run_action(HelperAction::Switch, None, None, Duration::from_secs(1)),
            Err(HelperError::Disabled)
        ));
    }
}

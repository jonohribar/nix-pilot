//! Storage measurement and upkeep operations.
//!
//! Store-size queries are read-only and unprivileged. Cleanup actions use the
//! fixed-action helper adapter and retain operation-specific user summaries.

use std::process::Command;
use std::time::Duration;

use super::helper::{self, HelperAction, HelperError};
use crate::process;

/// Storage upkeep action requested by the Updates page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupAction {
    /// Delete old generations and garbage-collect while retaining recent ones.
    Gc,
    /// Hard-link identical store files to save space.
    Optimise,
    /// Report what garbage collection would remove without changing anything.
    GcEstimate,
}

impl CleanupAction {
    fn helper_action(self) -> HelperAction {
        match self {
            Self::Gc => HelperAction::Gc,
            Self::Optimise => HelperAction::Optimise,
            Self::GcEstimate => HelperAction::GcEstimate,
        }
    }
}

/// Outcome of one storage-upkeep operation.
#[derive(Debug, Clone)]
pub struct CleanupResult {
    /// Whether the requested storage operation succeeded.
    pub ok: bool,
    /// Short outcome suitable for a user-facing summary.
    pub note: String,
    /// Technical command output or failure detail.
    pub log: String,
    /// Parsed dry-run summary when available.
    pub summary: Option<String>,
}

/// Run a fixed storage action through the privileged helper.
pub fn cleanup(action: CleanupAction, timeout: Duration) -> CleanupResult {
    match helper::run_action(action.helper_action(), None, None, timeout) {
        Ok(output) => {
            let combined = format!("{}\n{}", output.stdout, output.stderr);
            let ok = output.status.success();
            CleanupResult {
                ok,
                note: if ok {
                    match action {
                        CleanupAction::Gc => "old versions were cleaned up".into(),
                        CleanupAction::Optimise => "storage was reclaimed".into(),
                        CleanupAction::GcEstimate => "here is what cleaning would free".into(),
                    }
                } else {
                    "storage upkeep failed".into()
                },
                log: process::tail(&combined, 12),
                summary: parse_gc_estimate(&combined)
                    .map(|(count, bytes)| format!("{count}; {bytes}")),
            }
        }
        Err(error) => CleanupResult {
            ok: false,
            note: match &error {
                HelperError::Disabled => "storage upkeep is not enabled on this system".into(),
                HelperError::MissingHelper => "nix-pilot-apply helper not found".into(),
                HelperError::Process(_) => "storage upkeep failed".into(),
            },
            log: match &error {
                HelperError::Disabled => {
                    "set NIX_PILOT_ALLOW_SWITCH only with the nix-pilot system module installed."
                        .into()
                }
                HelperError::MissingHelper => String::new(),
                HelperError::Process(error) => error.to_string(),
            },
            summary: None,
        },
    }
}

/// How much the package store holds, and how the figure was obtained.
pub struct StoreUsage {
    pub bytes: u64,
    /// `du` measured the disk; otherwise the total is summed from Nix's own
    /// recorded package sizes, which runs slightly high.
    pub exact: bool,
}

/// Read the Nix store size without privilege; `None` when both routes fail.
///
/// `du` walks every file, which takes minutes on a large store, so it is given
/// a short budget and the Nix metadata total is the fallback.
pub fn store_usage() -> Option<StoreUsage> {
    if let Some(bytes) = du_store_bytes(Duration::from_secs(25)) {
        return Some(StoreUsage { bytes, exact: true });
    }
    recorded_store_bytes().map(|bytes| StoreUsage {
        bytes,
        exact: false,
    })
}

fn du_store_bytes(budget: Duration) -> Option<u64> {
    let output = process::run(Command::new("du").args(["-s", "-b", "/nix/store"]), budget).ok()?;
    if !output.status.success() {
        return None;
    }
    output.stdout.split_whitespace().next()?.parse().ok()
}

/// Sum the sizes Nix records for every store path (fast; no filesystem walk).
fn recorded_store_bytes() -> Option<u64> {
    let output = process::run(
        Command::new("nix").args([
            "--extra-experimental-features",
            "nix-command",
            "path-info",
            "--all",
            "--json",
        ]),
        Duration::from_secs(120),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let paths: serde_json::Value = serde_json::from_str(&output.stdout).ok()?;
    // Both shapes occur: an array of objects, and an object keyed by store
    // path. Missing the second reported no usage on large stores.
    let nar_size =
        |path: &serde_json::Value| path.get("narSize").and_then(serde_json::Value::as_u64);
    let total: u64 = match &paths {
        serde_json::Value::Array(entries) => entries.iter().filter_map(nar_size).sum(),
        serde_json::Value::Object(entries) => entries.values().filter_map(nar_size).sum(),
        _ => return None,
    };
    (total > 0).then_some(total)
}

/// Format a byte count in a short human unit (B, KiB, MiB, or GiB).
pub fn human_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Extract the summary from `gc-estimate` helper output.
/// Returns a tuple of (count_line, approximate_bytes_line) when both are present.
pub fn parse_gc_estimate(output: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    let count_line = lines.iter().find(|l| l.ends_with("would be deleted"))?;
    let bytes_line = lines.iter().find(|l| l.contains("bytes would be freed"))?;
    Some((count_line.to_string(), bytes_line.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gc_estimate_summary() {
        let output = "removing stale link...\n1056 store paths would be deleted\n~2147483648 bytes would be freed (approximate, all dead paths)";
        assert_eq!(
            parse_gc_estimate(output),
            Some((
                "1056 store paths would be deleted".into(),
                "~2147483648 bytes would be freed (approximate, all dead paths)".into()
            ))
        );
        let output = "determining live/dead paths...\n0 store paths would be deleted\n~0 bytes would be freed (approximate, all dead paths)";
        assert_eq!(
            parse_gc_estimate(output),
            Some((
                "0 store paths would be deleted".into(),
                "~0 bytes would be freed (approximate, all dead paths)".into()
            ))
        );
        assert_eq!(parse_gc_estimate("nothing here"), None);
        assert_eq!(parse_gc_estimate(""), None);
        // Missing bytes line returns None
        assert_eq!(parse_gc_estimate("1056 store paths would be deleted"), None);
    }

    #[test]
    fn cleanup_actions_have_fixed_subcommands() {
        assert_eq!(CleanupAction::Gc.helper_action().subcommand(), "gc");
        assert_eq!(
            CleanupAction::Optimise.helper_action().subcommand(),
            "optimise"
        );
        assert_eq!(
            CleanupAction::GcEstimate.helper_action().subcommand(),
            "gc-estimate"
        );
    }

    #[test]
    fn formats_human_bytes() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(human_bytes(2 * 1024 * 1024 * 1024), "2.0 GiB");
    }
}

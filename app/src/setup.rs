//! First-run integration engine (config-authority.md, "Install and first
//! run"): detect the user's config, write the app-owned `nix-pilot/` files,
//! show the copy-paste snippet, parse-verify, and remove the app's footprint.
//! Pure and unit-testable; the GUI and any future CLI share it.
//!
//! The module travels as a copy in the config tree (embedded in the app), so
//! flake and classic layouts import the same `./nix-pilot/module.nix` and the
//! module version always matches the app.

use std::path::{Path, PathBuf};

use crate::config_source::{self, ConfigKind, ConfigRoot};
use crate::desired_state::DesiredDoc;
use crate::system::state_file;

/// The embedded NixOS module source shipped with this app.
pub const MODULE_TEXT: &str = include_str!("../nixos-module/nix-pilot.nix");

/// File name of the module copy inside the app-owned directory.
pub const MODULE_FILE: &str = "module.nix";

/// The reference that proves D33 integration: the config imports the app's
/// generated state module. Deliberately narrower than any `nix-pilot`
/// mention, so stale wiring (a pinned module input, `services.nix-pilot`
/// enablement) never counts as integrated.
const INTEGRATION_MARKER: &str = "nix-pilot/state.nix";

/// Resolve the user's configuration root, if any (see
/// [`config_source::resolve_config_root`]).
pub fn resolve_root() -> Option<ConfigRoot> {
    config_source::resolve_config_root()
}

/// Write the app-owned `nix-pilot/` files into the config tree: the module
/// copy and the rendered state module. Returns the state module path.
///
/// # Errors
/// Returns an I/O error for directory or file operations, or an
/// `InvalidData` I/O error if the desired state cannot be rendered.
pub fn write_app_files(root: &ConfigRoot, doc: &DesiredDoc) -> std::io::Result<PathBuf> {
    // The state write creates the directory; the module copy must follow.
    // (fs::write does not create parent directories.)
    let state = state_file::write_state_file(&root.path, doc)?;
    let directory = root.path.join(state_file::STATE_DIR);
    std::fs::write(directory.join(MODULE_FILE), MODULE_TEXT)?;
    Ok(state)
}

/// Whether the user's configuration already references nix-pilot. Scans the
/// `.nix` files under the root (excluding the app-owned directory) for the
/// integration marker, so the app's own files never count as a reference.
pub fn is_integrated(root: &ConfigRoot) -> bool {
    walk_nix_files(&root.path).into_iter().any(|file| {
        std::fs::read_to_string(&file)
            .map(|text| text.contains(INTEGRATION_MARKER))
            .unwrap_or(false)
    })
}

/// The copy-paste snippet connecting the user's config to nix-pilot.
///
/// Each line names the file it goes into: the earlier wording said "your host
/// configuration", which reads like `flake.nix` and led users to paste
/// `services.nix-pilot.enable` into the flake's argument set.
pub fn snippet_for(root: &ConfigRoot) -> String {
    match root.kind {
        ConfigKind::Flake => flake_snippet(root),
        ConfigKind::Classic => format!(
            "# File: {}\n\
             # Add the two module imports inside the existing `imports = [ ... ]` list:\n\
             imports = [ ./nix-pilot/module.nix ./nix-pilot/state.nix ];\n\n\
             # In the same file, with the other top-level settings:\n\
             services.nix-pilot.enable = true;",
            root.path.join("configuration.nix").display()
        ),
    }
}

/// The flake snippet, naming the two files the lines belong in.
///
/// A flake is free to build its host module from any file, or to define it
/// inline, so the second half names a file only when one can be found: telling
/// someone to edit a file that does not exist is worse than saying where the
/// line belongs.
fn flake_snippet(root: &ConfigRoot) -> String {
    let flake = root.path.join("flake.nix").display().to_string();
    let modules = format!(
        "# File: {flake}\n\
         # Add these two lines to the existing `modules = [ ... ]` list:\n\
         ./nix-pilot/module.nix\n\
         ./nix-pilot/state.nix"
    );
    let enable = match host_module_path(root) {
        Some(module) => {
            let module = module.display().to_string();
            format!(
                "# File: {module}\n\
                 # Add this line to the module body, next to `networking.hostName`:\n\
                 services.nix-pilot.enable = true;"
            )
        }
        None => "# In the module that defines this host (wherever your flake keeps it):\n\
                 services.nix-pilot.enable = true;"
            .to_string(),
    };
    format!("{modules}\n\n{enable}")
}

/// Where the flake's host module is, when its location can be established.
///
/// The conventional `hosts/<hostname>/default.nix` is checked on disk; a
/// classic layout always has `configuration.nix`. Anything else returns
/// nothing, because guessing a file name sends the user to edit a file that
/// may not exist.
fn host_module_path(root: &ConfigRoot) -> Option<std::path::PathBuf> {
    let conventional = root
        .path
        .join("hosts")
        .join(machine_hostname())
        .join("default.nix");
    if conventional.is_file() {
        return Some(conventional);
    }
    let classic = root.path.join("configuration.nix");
    match root.kind {
        crate::config_source::ConfigKind::Classic => Some(classic),
        crate::config_source::ConfigKind::Flake => None,
    }
}

/// Hostname used to name the flake's host module, matching the flake attribute
/// nixos-rebuild selects.
fn machine_hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "default".to_string())
}

/// Parse-check the root's entry file without evaluating anything. A flake
/// root parses `flake.nix`; a classic root parses `configuration.nix`.
///
/// # Errors
/// Returns an error string when `nix-instantiate` is unavailable or the file
/// does not parse.
pub fn verify_parse(root: &ConfigRoot) -> Result<(), String> {
    let entry = match root.kind {
        ConfigKind::Flake => root.path.join("flake.nix"),
        ConfigKind::Classic => root.path.join("configuration.nix"),
    };
    let output = std::process::Command::new("nix-instantiate")
        .arg("--parse")
        .arg(&entry)
        .output()
        .map_err(|_| "nix-instantiate is not available on this system".to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} does not parse: {}",
            entry.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Remove the app-owned `nix-pilot/` directory (module, state, overlay). The
/// user's import line and `services.nix-pilot.enable` stay in their config —
/// the returned text tells them exactly what to remove.
///
/// # Errors
/// Returns an I/O error when the directory cannot be removed.
pub fn uninstall(root: &ConfigRoot) -> std::io::Result<String> {
    let directory = root.path.join(state_file::STATE_DIR);
    if directory.exists() {
        std::fs::remove_dir_all(&directory)?;
    }
    Ok("\
nix-pilot files were removed from your configuration.

To finish removing nix-pilot, delete these lines from your configuration:
  - the import or module entry for ./nix-pilot/module.nix (and ./nix-pilot/state.nix)
  - services.nix-pilot.enable = true;"
        .into())
}

/// All `.nix` files under `root`, excluding the app-owned directory and git
/// metadata, in walk order (bounded: a configuration repo is small).
fn walk_nix_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git" || name == state_file::STATE_DIR {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if name.ends_with(".nix") {
                files.push(path);
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desired_state::PackageScope;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("nix-pilot-setup-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn module_text_is_the_shipped_module() {
        assert!(MODULE_TEXT.starts_with("# nix-pilot NixOS module"));
        assert!(MODULE_TEXT.contains("services.nix-pilot"));
        // Brace balance is a cheap sanity proxy; the verify gate parses Nix.
        assert_eq!(
            MODULE_TEXT.matches('{').count(),
            MODULE_TEXT.matches('}').count()
        );
    }

    #[test]
    fn snippet_matches_the_owned_file_names() {
        let fixture = Fixture::new("snippet");
        let flake_root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Flake,
        };
        let flake = snippet_for(&flake_root);
        assert!(flake.contains("./nix-pilot/module.nix"));
        assert!(flake.contains("./nix-pilot/state.nix"));
        assert!(flake.contains("services.nix-pilot.enable = true;"));

        let classic_root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Classic,
        };
        let classic = snippet_for(&classic_root);
        assert!(classic.contains("imports = [ ./nix-pilot/module.nix ./nix-pilot/state.nix ];"));
        assert!(classic.contains("services.nix-pilot.enable = true;"));
    }

    #[test]
    fn snippet_names_the_file_each_line_belongs_in() {
        let fixture = Fixture::new("snippet-files");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Flake,
        };
        let snippet = snippet_for(&root);
        // The flake file holds the module list; the enable line goes in a module.
        assert!(
            snippet.contains(&format!(
                "# File: {}",
                fixture.0.join("flake.nix").display()
            )),
            "{snippet}"
        );
        assert!(snippet.contains("modules = "), "{snippet}");
        // A flake may define its host module anywhere, so with no
        // hosts/<hostname>/default.nix the snippet must not invent a file name.
        assert!(
            !snippet.contains("configuration.nix"),
            "invented a file name: {snippet}"
        );
        assert!(
            snippet.contains("wherever your flake keeps it"),
            "{snippet}"
        );
        assert!(
            snippet.contains("services.nix-pilot.enable = true;"),
            "{snippet}"
        );
    }

    #[test]
    fn a_classic_root_snippet_names_configuration_nix() {
        let fixture = Fixture::new("snippet-classic");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Classic,
        };
        let snippet = snippet_for(&root);
        assert!(
            snippet.contains("configuration.nix"),
            "a classic config always has one: {snippet}"
        );
    }

    #[test]
    fn write_app_files_places_module_and_state_side_by_side() {
        let fixture = Fixture::new("files");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Classic,
        };
        let mut doc = DesiredDoc::current();
        doc.add_package("alice", "hello".into(), PackageScope::System);

        let state_path = write_app_files(&root, &doc).unwrap();
        assert!(state_path.ends_with("nix-pilot/state.nix"));
        let module = fixture.0.join(state_file::STATE_DIR).join(MODULE_FILE);
        assert_eq!(std::fs::read_to_string(&module).unwrap(), MODULE_TEXT);
    }

    #[test]
    fn integration_detection_ignores_the_app_owned_directory() {
        let fixture = Fixture::new("integrated");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Classic,
        };
        fixture.write(
            "configuration.nix",
            "{ ... }: { imports = [ ./nix-pilot/state.nix ]; }",
        );
        assert!(is_integrated(&root));

        // The app's own files must not count as a reference.
        let mut doc = DesiredDoc::current();
        doc.add_package("alice", "hello".into(), PackageScope::System);
        write_app_files(&root, &doc).unwrap();
        std::fs::write(fixture.0.join("configuration.nix"), "{ ... }: { }").unwrap();
        assert!(!is_integrated(&root));
    }

    #[test]
    fn stale_wiring_never_counts_as_integrated() {
        // The old module model left a pinned input and an enable flag in the
        // config; only the D33 state-module import proves integration.
        let fixture = Fixture::new("stale-wiring");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Flake,
        };
        fixture.write(
            "flake.nix",
            "{ inputs = { nix-pilot.url = \"github:jonohribar/nix-pilot/5f5791c?dir=app/nixos-module\"; }; outputs = { ... }: { }; }",
        );
        fixture.write("host.nix", "{ ... }: { services.nix-pilot.enable = true; }");
        assert!(!is_integrated(&root));

        // The real import flips it to integrated.
        fixture.write(
            "flake.nix",
            "{ modules = [ ./nix-pilot/module.nix ./nix-pilot/state.nix ]; }",
        );
        assert!(is_integrated(&root));
    }

    #[test]
    fn uninstall_removes_the_app_owned_directory() {
        let fixture = Fixture::new("uninstall");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Classic,
        };
        let mut doc = DesiredDoc::current();
        doc.add_package("alice", "hello".into(), PackageScope::System);
        write_app_files(&root, &doc).unwrap();
        let directory = fixture.0.join(state_file::STATE_DIR);
        assert!(directory.is_dir());

        let text = uninstall(&root).unwrap();
        assert!(!directory.exists());
        assert!(text.contains("./nix-pilot/module.nix"));
        assert!(text.contains("services.nix-pilot.enable = true;"));
    }

    #[test]
    fn verify_parse_checks_the_entry_file_only() {
        let fixture = Fixture::new("verify");
        fixture.write("configuration.nix", "{ config, pkgs, ... }: { }");
        let root = ConfigRoot {
            path: fixture.0.clone(),
            kind: ConfigKind::Classic,
        };
        match verify_parse(&root) {
            Ok(()) => {}
            Err(message) if message.contains("nix-instantiate is not available") => {}
            Err(message) => panic!("unexpected verify failure: {message}"),
        }
    }
}

#[cfg(test)]
mod helper_script_tests {
    //! The apply helper is generated shell inside this module's text, so it is
    //! not compiled and its mistakes only appear at the worst moment — during
    //! a switch. These tests run the real script against a stub
    //! `nixos-rebuild`, which catches undefined functions (rollback once called
    //! one that never existed) and argument-shape regressions.

    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    /// The `writeShellApplication` text from the module, de-indented.
    fn helper_script() -> String {
        let module = super::MODULE_TEXT;
        let marker = "text = ''";
        let start = module.find(marker).expect("helper text in the module") + marker.len();
        let rest = &module[start..];
        let end = rest.find("'';").expect("end of helper text");
        let text = rest[..end]
            .lines()
            .map(|line| line.strip_prefix("      ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        // The helper copies itself into /etc/nix-pilot on every run. A test
        // must not do that: as root it would overwrite the real recovery copy
        // with this temporary, unwrapped script.
        text.replace("self_preserve || true", "true")
    }

    /// Run the helper with `nixos-rebuild` stubbed and self-preservation off,
    /// returning what the stub was
    /// asked to do.
    fn run_helper(name: &str, args: &[&str]) -> String {
        let base = std::env::temp_dir().join(format!("np-helper-{}-{name}", std::process::id()));
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).expect("stub bin dir");
        let stub = bin.join("nixos-rebuild");
        let mut file = std::fs::File::create(&stub).expect("stub");
        file.write_all(b"#!/bin/sh\necho \"$@\" >> \"$NP_STUB_LOG\"\nexit 0\n")
            .expect("write stub");
        drop(file);
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let helper = base.join("nix-pilot-apply");
        std::fs::write(&helper, helper_script()).expect("write helper");
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let log = base.join("log");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = std::process::Command::new("bash")
            .arg(&helper)
            .args(args)
            .env("PATH", path)
            .env("NP_STUB_LOG", &log)
            .output()
            .expect("run helper");
        let called = std::fs::read_to_string(&log).unwrap_or_default();
        if called.is_empty() {
            eprintln!(
                "helper exit {:?}\nstdout: {}\nstderr: {}\nscript head:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
                helper_script()
                    .lines()
                    .take(6)
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        called
    }

    #[test]
    fn rollback_reaches_the_real_command() {
        // Rollback used to call `ensure_area`, which does not exist, so every
        // rollback failed with "command not found". It must also name the
        // action: with no subcommand, nixos-rebuild prints its help and exits
        // zero, which the app would report as a successful rollback.
        let args = run_helper("rollback", &["rollback"]);
        assert!(args.contains("--rollback"), "rollback args: {args:?}");
        assert!(
            args.contains("switch"),
            "rollback needs an action, got: {args:?}"
        );
    }

    #[test]
    fn switch_names_the_configuration_it_was_given() {
        let dir = std::env::temp_dir().join(format!("np-helper-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("config dir");
        std::fs::write(dir.join("flake.nix"), "{ }").expect("flake");
        let dir = dir.display().to_string();
        let named = run_helper("switch-named", &["switch", &dir, "jono-laptop"]);
        assert!(named.contains("#jono-laptop"), "switch args: {named:?}");
        // An older caller passes no name: the switch still runs.
        let legacy = run_helper("switch-legacy", &["switch", &dir]);
        assert!(legacy.contains("--flake"), "switch args: {legacy:?}");
        assert!(!legacy.contains('#'), "legacy switch args: {legacy:?}");
    }
}

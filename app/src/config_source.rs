//! Discovery of the user's NixOS configuration root.
//!
//! Read-only: it locates the configuration (flake or classic) and never
//! builds, evaluates, or modifies it.

use std::path::{Path, PathBuf};

/// The user's NixOS configuration root and how to rebuild it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRoot {
    /// Directory holding the configuration (flake or classic layout).
    pub path: PathBuf,
    /// Whether the root is a flake or a classic `configuration.nix` layout.
    pub kind: ConfigKind,
}

/// How a configuration root is rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKind {
    /// A `flake.nix` layout; rebuilt with `--flake`.
    Flake,
    /// A classic `configuration.nix` layout; rebuilt with `-I nixos-config`.
    Classic,
}

/// Environment override naming the user's configuration root (dev/test hook).
pub const CONFIG_ROOT_ENV: &str = "NIX_PILOT_CONFIG_DIR";

/// Resolve the user's configuration root: the env override first (when it
/// names a real config), then the conventional locations.
pub fn resolve_config_root() -> Option<ConfigRoot> {
    if let Some(dir) = std::env::var_os(CONFIG_ROOT_ENV) {
        if let Some(root) = classify_root(&PathBuf::from(dir)) {
            return Some(root);
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    resolve_in(conventional_candidates(home.as_deref()))
}

/// Conventional configuration locations: well-known home flake directories,
/// then the system path. A flake is an actively-maintained config, while a
/// classic `/etc/nixos` on a flake-driven machine is usually a stale copy a
/// rebuild ignores — so a flake anywhere wins over a classic `/etc/nixos`.
fn conventional_candidates(home: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = home {
        for relative in ["nixos-config", "Projects/nixos-config", "dotfiles", "nixos"] {
            candidates.push(home.join(relative));
        }
    }
    candidates.push(PathBuf::from("/etc/nixos"));
    candidates
}

/// First flake wins (home dirs are scanned first), else the first classic.
fn resolve_in(candidates: Vec<PathBuf>) -> Option<ConfigRoot> {
    let mut classic = None;
    for candidate in candidates {
        if let Some(root) = classify_root(&candidate) {
            match root.kind {
                ConfigKind::Flake => return Some(root),
                ConfigKind::Classic if classic.is_none() => classic = Some(root),
                ConfigKind::Classic => {}
            }
        }
    }
    classic
}

/// Classify a directory as a configuration root, or `None` when it is not one.
fn classify_root(path: &Path) -> Option<ConfigRoot> {
    if !path.is_dir() {
        return None;
    }
    if path.join("flake.nix").is_file() {
        return Some(ConfigRoot {
            path: path.to_path_buf(),
            kind: ConfigKind::Flake,
        });
    }
    path.join("configuration.nix")
        .is_file()
        .then(|| ConfigRoot {
            path: path.to_path_buf(),
            kind: ConfigKind::Classic,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "nix-pilot-config-source-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str) {
            std::fs::write(self.0.join(name), "{}").unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn classifies_flake_and_classic_roots() {
        let flake = Fixture::new("root-flake");
        flake.write("flake.nix");
        assert_eq!(
            classify_root(&flake.0),
            Some(ConfigRoot {
                path: flake.0.clone(),
                kind: ConfigKind::Flake,
            })
        );

        let classic = Fixture::new("root-classic");
        classic.write("configuration.nix");
        assert_eq!(
            classify_root(&classic.0),
            Some(ConfigRoot {
                path: classic.0.clone(),
                kind: ConfigKind::Classic,
            })
        );

        let empty = Fixture::new("root-empty");
        assert_eq!(classify_root(&empty.0), None);
        assert_eq!(classify_root(Path::new("/definitely/not/here")), None);
    }

    #[test]
    fn conventional_candidates_scan_home_before_the_system_path() {
        let home =
            std::env::temp_dir().join(format!("nix-pilot-candidates-{}", std::process::id()));
        let candidates = conventional_candidates(Some(&home));
        assert_eq!(candidates.last(), Some(&PathBuf::from("/etc/nixos")));
        assert_eq!(candidates[0], home.join("nixos-config"));
    }

    #[test]
    fn resolve_in_prefers_a_flake_over_an_earlier_classic() {
        let classic = Fixture::new("classic-first");
        classic.write("configuration.nix");
        let flake = Fixture::new("flake-second");
        flake.write("flake.nix");
        assert_eq!(
            resolve_in(vec![classic.0.clone(), flake.0.clone()]),
            Some(ConfigRoot {
                path: flake.0.clone(),
                kind: ConfigKind::Flake,
            })
        );
    }

    #[test]
    fn resolve_in_takes_the_first_classic_without_a_flake() {
        let first = Fixture::new("classic-a");
        first.write("configuration.nix");
        let second = Fixture::new("classic-b");
        second.write("configuration.nix");
        assert_eq!(
            resolve_in(vec![first.0.clone(), second.0.clone()]),
            Some(ConfigRoot {
                path: first.0.clone(),
                kind: ConfigKind::Classic,
            })
        );
    }

    #[test]
    fn resolve_config_root_honours_the_override() {
        let flake = Fixture::new("resolve-flake");
        flake.write("flake.nix");
        std::env::set_var(CONFIG_ROOT_ENV, &flake.0);
        assert_eq!(
            resolve_config_root(),
            Some(ConfigRoot {
                path: flake.0.clone(),
                kind: ConfigKind::Flake,
            })
        );

        let classic = Fixture::new("resolve-classic");
        classic.write("configuration.nix");
        std::env::set_var(CONFIG_ROOT_ENV, &classic.0);
        assert_eq!(
            resolve_config_root(),
            Some(ConfigRoot {
                path: classic.0.clone(),
                kind: ConfigKind::Classic,
            })
        );
        std::env::remove_var(CONFIG_ROOT_ENV);
    }
}

/// Pick the `nixosConfigurations` attribute to drive.
///
/// NixOS selects by machine hostname, which breaks as soon as the machine is
/// renamed — and this app can rename it, through the device-name setting that
/// writes `networking.hostName`. Prefer the hostname when it exists, and
/// otherwise fall back to the only configuration, which covers the normal
/// one-machine flake. Several configurations with no matching name is
/// genuinely ambiguous, so it reports nothing and the caller explains it.
pub fn choose_attribute(hostname: &str, attributes: &[String]) -> Option<String> {
    if attributes.iter().any(|name| name == hostname) {
        return Some(hostname.to_string());
    }
    match attributes {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// Every name under the flake's `nixosConfigurations`.
pub fn flake_attributes(root: &Path) -> Vec<String> {
    query_flake_attributes(root).unwrap_or_default()
}

/// Note shown beside a device name, naming the systems the configuration
/// offers. `None` when the configuration names nothing.
pub fn hostname_hint(current: &str, names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let listed = names.join(", ");
    Some(if names.iter().any(|name| name == current) {
        format!("Your configuration defines: {listed}")
    } else {
        format!("No system named \"{current}\" — your configuration defines: {listed}")
    })
}

/// The flake's configuration attribute, resolved once per root per process.
pub fn flake_attribute(root: &Path) -> Option<String> {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(std::path::PathBuf, Option<String>)>> = Mutex::new(None);
    if let Ok(cache) = CACHE.lock() {
        if let Some((cached_root, name)) = cache.as_ref() {
            if cached_root == root {
                return name.clone();
            }
        }
    }
    let name = query_flake_attributes(root)
        .and_then(|attributes| choose_attribute(&machine_hostname(), &attributes));
    // A failed query is not cached: the user may be repairing the flake while
    // the app is open, and a cached failure would outlive the repair.
    if name.is_some() {
        if let Ok(mut cache) = CACHE.lock() {
            *cache = Some((root.to_path_buf(), name.clone()));
        }
    }
    name
}

/// The names under the flake's `nixosConfigurations`, if it evaluates.
fn query_flake_attributes(root: &Path) -> Option<Vec<String>> {
    let expr = format!(
        r#"builtins.attrNames (builtins.getFlake "{}").nixosConfigurations"#,
        root.display()
    );
    let output = crate::process::run(
        std::process::Command::new("nix-instantiate")
            .args(["--eval", "--strict", "--json", "-E", &expr]),
        std::time::Duration::from_secs(120),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_str::<Vec<String>>(&output.stdout).ok()
}

/// Machine hostname as the kernel reports it.
pub fn machine_hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "default".to_string())
}

#[cfg(test)]
mod attribute_tests {
    use super::*;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_renamed_machine_still_selects_the_single_configuration() {
        // The regression: the machine was renamed to jono-laptop-pilot while
        // the flake still defined jono-laptop, so nothing resolved.
        assert_eq!(
            choose_attribute("jono-laptop-pilot", &names(&["jono-laptop"])),
            Some("jono-laptop".to_string())
        );
    }

    #[test]
    fn a_matching_hostname_wins_when_several_exist() {
        assert_eq!(
            choose_attribute("work", &names(&["home", "work"])),
            Some("work".to_string())
        );
    }

    #[test]
    fn the_hint_names_the_systems_and_flags_a_mismatch() {
        let offered = names(&["jono-laptop"]);
        assert_eq!(
            hostname_hint("jono-laptop", &offered).unwrap(),
            "Your configuration defines: jono-laptop"
        );
        assert_eq!(
            hostname_hint("jono-laptop-pilot", &offered).unwrap(),
            "No system named \"jono-laptop-pilot\" — your configuration defines: jono-laptop"
        );
        assert_eq!(hostname_hint("anything", &names(&[])), None);
    }

    #[test]
    fn several_configurations_and_no_match_is_ambiguous() {
        assert_eq!(choose_attribute("laptop", &names(&["home", "work"])), None);
        assert_eq!(choose_attribute("laptop", &names(&[])), None);
    }
}

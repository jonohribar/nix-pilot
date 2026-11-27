//! Which NixOS release this computer runs, read from the system release file.

use crate::desired_state::DesiredDoc;

/// Compose the line from the release name and how many apps are pinned to a
/// newer source.
pub fn describe_with(release: Option<&str>, unstable_apps: usize) -> Option<String> {
    let release = release?.trim();
    if release.is_empty() {
        return None;
    }
    Some(match unstable_apps {
        0 => release.to_string(),
        1 => format!("{release} · 1 app from unstable"),
        n => format!("{release} · {n} apps from unstable"),
    })
}

/// The line for a desired document: its release plus its per-app pins.
pub fn describe_for(desired: &DesiredDoc) -> Option<String> {
    describe_with(release_name().as_deref(), desired.sources.len())
}

fn release_name() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))?
        .trim()
        .trim_matches('"');
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_with_names_the_release_and_any_unstable_apps() {
        assert_eq!(
            describe_with(Some("NixOS 26.05 (Yarara)"), 0).unwrap(),
            "NixOS 26.05 (Yarara)"
        );
        assert_eq!(
            describe_with(Some("NixOS 26.05 (Yarara)"), 1).unwrap(),
            "NixOS 26.05 (Yarara) · 1 app from unstable"
        );
        assert_eq!(
            describe_with(Some("NixOS 26.05 (Yarara)"), 3).unwrap(),
            "NixOS 26.05 (Yarara) · 3 apps from unstable"
        );
    }

    #[test]
    fn describe_with_hides_when_the_release_is_unknown() {
        assert!(describe_with(None, 0).is_none());
        assert!(describe_with(Some("   "), 2).is_none());
    }
}

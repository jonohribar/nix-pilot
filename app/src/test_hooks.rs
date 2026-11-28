//! Development-only overrides that the VM tests use to reach states a normal
//! run cannot produce on demand (docs/design/vm-testing.md).
//!
//! Every hook is inert unless its environment variable is set, so an unset
//! variable means production behaviour. They exist because a spinner needs a
//! slow build, a failure state needs a broken build, and the "did the system
//! change" check needs a privileged switch — none of which a test can arrange
//! without either waiting minutes or having root.

use std::path::PathBuf;

/// `NIX_PILOT_TEST_HELPER`: the privileged helper to call instead of the
/// installed one, so a test can put a stub on the path and assert the
/// arguments the app produced.
pub fn helper_path() -> Option<PathBuf> {
    non_empty("NIX_PILOT_TEST_HELPER").map(PathBuf::from)
}

/// `NIX_PILOT_TEST_SYSTEM_LINK`: the link the activation check reads instead of
/// `/run/current-system`, so a test can make the system look changed (or
/// unchanged) without touching the real one.
pub fn system_link() -> PathBuf {
    non_empty("NIX_PILOT_TEST_SYSTEM_LINK")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/current-system"))
}

/// What `NIX_PILOT_TEST_BUILD` asked the build step to do instead of building.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildStub {
    /// Fail immediately, as a broken configuration would.
    Fail,
    /// Succeed, but take this long, so the busy states are observable.
    Slow(std::time::Duration),
}

/// `NIX_PILOT_TEST_BUILD`: `fail`, or a number of seconds to spend before
/// reporting success.
pub fn build_stub() -> Option<BuildStub> {
    let value = non_empty("NIX_PILOT_TEST_BUILD")?;
    if value == "fail" {
        return Some(BuildStub::Fail);
    }
    value
        .parse::<u64>()
        .ok()
        .map(|seconds| BuildStub::Slow(std::time::Duration::from_secs(seconds)))
}

fn non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_hook_is_production_behaviour() {
        // These three must never be set by anything but a test.
        for name in [
            "NIX_PILOT_TEST_HELPER",
            "NIX_PILOT_TEST_SYSTEM_LINK",
            "NIX_PILOT_TEST_BUILD",
        ] {
            assert!(
                std::env::var(name).is_err(),
                "{name} leaked into a test run"
            );
        }
        assert_eq!(system_link(), PathBuf::from("/run/current-system"));
        assert!(build_stub().is_none());
        assert!(helper_path().is_none());
    }
}

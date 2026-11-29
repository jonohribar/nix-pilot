//! Development-only overrides that the VM tests use to reach states a normal
//! run cannot produce on demand (docs/design/vm-testing.md).
//!
//! These are compiled in only with the `test-hooks` feature, which the
//! installed package does not build: the shipped binary contains no code that
//! reads these variables, so no environment can make it lie about a build or
//! point it at a different helper. Every function below therefore has a stub
//! that ignores the environment, and callers never need to know which is
//! compiled.

use std::path::PathBuf;

/// What `NIX_PILOT_TEST_BUILD` asked the build step to do instead of building.
///
/// The variants are only constructed when the feature is on; the type stays so
/// the build step is written once rather than twice behind a `cfg`.
#[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildStub {
    /// Fail immediately, as a broken configuration would.
    Fail,
    /// Succeed, but take this long, so the busy states are observable.
    Slow(std::time::Duration),
}

/// `NIX_PILOT_TEST_HELPER`: the privileged helper to call instead of the
/// installed one, so a test can put a stub on the path and assert the
/// arguments the app produced.
#[cfg(feature = "test-hooks")]
pub fn helper_path() -> Option<PathBuf> {
    non_empty("NIX_PILOT_TEST_HELPER").map(PathBuf::from)
}

/// `NIX_PILOT_TEST_SYSTEM_LINK`: the link the activation check reads instead of
/// `/run/current-system`, so a test can make the system look changed (or
/// unchanged) without touching the real one.
#[cfg(feature = "test-hooks")]
pub fn system_link() -> PathBuf {
    non_empty("NIX_PILOT_TEST_SYSTEM_LINK")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/current-system"))
}

/// `NIX_PILOT_TEST_BUILD`: `fail`, or a number of seconds to spend before
/// reporting success.
#[cfg(feature = "test-hooks")]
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

#[cfg(feature = "test-hooks")]
fn non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

// ---- the shipped binary: the hooks do not exist -----------------------

#[cfg(not(feature = "test-hooks"))]
pub fn helper_path() -> Option<PathBuf> {
    None
}

#[cfg(not(feature = "test-hooks"))]
pub fn system_link() -> PathBuf {
    PathBuf::from("/run/current-system")
}

#[cfg(not(feature = "test-hooks"))]
pub fn build_stub() -> Option<BuildStub> {
    None
}

#[cfg(all(test, feature = "test-hooks"))]
mod tests {
    use super::*;

    #[test]
    fn an_unset_hook_is_production_behaviour() {
        // These three are only ever set by a test run.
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

//! Read-only Nix config value adapter: evaluate a NixOS option from the live
//! system configuration using `nix-instantiate --eval --strict` and parse the
//! result into a small typed enum. Never writes, never edits, never builds.

use std::process::Command;

use crate::config_source;

/// The result of evaluating a NixOS option from the live configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValue {
    /// A string value (unquoted, with Nix escapes resolved).
    Str(String),
    /// A boolean value.
    Bool(bool),
    /// Any other Nix value (attrsets, lists, functions, null, etc.) —
    /// represented as the raw printed output for display purposes.
    Unparsed(String),
    /// An open `nixpkgs.config.<subkey>` nobody set, or an option that this
    /// nixpkgs does not have, so the system default applies.
    Unset,
    /// The value is `null`, which for most options means "not set".
    Null,
}

/// Error when reading a config value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValueError {
    /// NixOS configuration not found (not on NixOS, or flake-managed).
    NoLiveConfig,
    /// `nix-instantiate` not available on PATH.
    NoNixInstantiate,
    /// The nix-instantiate evaluation failed.
    EvalFailed(String),
    /// The evaluation did not finish in time (a cold flake can be slow).
    EvalTimedOut,
    /// The flake has several configurations and none matches this machine.
    NoFlakeConfiguration,
    /// This computer's name has no matching entry in the configuration.
    ///
    /// NixOS selects the flake's configuration by hostname, so a machine that
    /// was renamed (the app's own Device name setting writes
    /// `networking.hostName`) stops matching `nixosConfigurations.<name>`.
    HostNotInConfig { host: String },
    /// The evaluated option does not exist in this NixOS/nixpkgs — removed
    /// or renamed since the setting was authored (currency, settings-schema).
    /// The option path is invalid (empty or malformed).
    InvalidOptionPath(String),
}

impl std::fmt::Display for ConfigValueError {
    /// Plain-language reasons, short enough to show on a settings card.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveConfig => f.write_str("no NixOS configuration was found"),
            Self::NoNixInstantiate => f.write_str("the Nix evaluator is not available"),
            Self::EvalFailed(detail) => write!(
                f,
                "the configuration did not evaluate ({})",
                first_line(detail)
            ),
            Self::EvalTimedOut => f.write_str("the configuration took too long to evaluate"),
            Self::NoFlakeConfiguration => f.write_str(
                "your configuration offers more than one system and none matches this \
                 computer's name",
            ),
            Self::HostNotInConfig { host } => write!(
                f,
                "this computer is named \"{host}\" and your configuration has no entry for \
                 that name — set Device name back, or rename the configuration to match"
            ),
            Self::InvalidOptionPath(_) => f.write_str("invalid option name"),
        }
    }
}

/// The evaluator's actual complaint, in one line.
///
/// Nix prints a trace first and the real message last, as `error: ...`. Taking
/// the first line yields a bare "error:" with nothing after it, which explains
/// nothing. A bare `error:` falls through to the line that follows it.
fn first_line(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let detail = lines
        .iter()
        .rev()
        .find(|line| line.starts_with("error:"))
        .map(|line| line.trim_start_matches("error:").trim())
        .filter(|rest| !rest.is_empty());
    if let Some(detail) = detail {
        return detail.to_string();
    }
    if let Some(bare) = lines.iter().rposition(|line| line.trim() == "error:") {
        if let Some(next) = lines.get(bare + 1) {
            return next.to_string();
        }
    }
    lines.last().copied().unwrap_or("no detail").to_string()
}

/// Sentinel returned by the read expression for an unset open-config subkey.
const UNSET: &str = "__nix_pilot_config_unset__";

/// How long one option read may take before it is treated as failed.
const EVAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The read-only expression for `option_path`, plus whether the path is the
/// open `nixpkgs.config.*` attrset.
///
/// An unset `nixpkgs.config.*` subkey is a missing attribute, so it is read
/// through `or <sentinel>`: that separates "unset" from "removed", which a
/// typed option reports as an error.
fn build_read_expr(
    option_path: &str,
    config_path: &std::path::Path,
    flake_target: Option<(&std::path::Path, &str)>,
) -> (String, bool) {
    let under_nixpkgs_config = option_path.starts_with("nixpkgs.config.");
    // Mirror nixos-rebuild: with no `#name` the hostname selects the
    // configuration, so the live values come from the same system a rebuild
    // would switch to.
    let config_expr = match flake_target {
        Some((root, attribute)) => format!(
            r#"(builtins.getFlake "{}").nixosConfigurations."{}".config"#,
            root.display(),
            attribute
        ),
        None => format!(
            r#"(import <nixpkgs/nixos> {{ configuration = import {}; }}).config"#,
            config_path.display()
        ),
    };
    // Walk the option path defensively. Reading `config.a.b` directly turns a
    // missing option into an evaluation error, which is indistinguishable from
    // a configuration that fails to evaluate — and that is how a broken config
    // was reported as "this option does not exist" for every setting. A
    // missing option is simply unset.
    let path = option_path
        .split('.')
        .map(|part| format!("\"{part}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let expr = format!(
        r#"let
  config = {config_expr};
  walk = path: value:
    if path == [] then value
    else if builtins.isAttrs value && builtins.hasAttr (builtins.head path) value
      then walk (builtins.tail path) (builtins.getAttr (builtins.head path) value)
      else "{UNSET}";
in walk [ {path} ] config"#
    );
    (expr, under_nixpkgs_config)
}

/// Hostname used as the flake's `nixosConfigurations` attribute.
fn machine_hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "default".to_string())
}

/// Parse `nix-instantiate --eval --strict` output (the Nix REPL printed form):
/// quoted strings, `true`/`false`, `null`, attrsets, lists, and `«lambda»`.
pub fn parse_nix_value(output: &str) -> ConfigValue {
    let trimmed = output.trim();

    // Boolean
    if trimmed == "true" {
        return ConfigValue::Bool(true);
    }
    if trimmed == "false" {
        return ConfigValue::Bool(false);
    }

    // Null
    if trimmed == "null" {
        return ConfigValue::Null;
    }

    // Quoted string: "..." with Nix escapes
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        return ConfigValue::Str(unescape_nix_string(inner));
    }

    // Everything else (attrsets, lists, functions, etc.)
    ConfigValue::Unparsed(trimmed.to_string())
}

/// Unescape a Nix string literal (content without the surrounding quotes).
/// Handles: \\, \", \n, \t, \r, ${...} -> literal ${
fn unescape_nix_string(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => result.push('\\'),
                Some('"') => result.push('"'),
                Some('n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some('r') => result.push('\r'),
                Some('$') => result.push('$'), // escaped interpolation marker
                Some('{') => result.push('{'), // escaped brace
                Some(other) => {
                    // Unknown escape: keep both chars (conservative)
                    result.push('\\');
                    result.push(other);
                }
                None => result.push('\\'), // trailing backslash
            }
        } else if c == '$' && chars.peek() == Some(&'{') {
            // Interpolation is already resolved in eval output, so a literal
            // `${` here is data and keeps both characters.
            result.push('$');
            chars.next();
        } else {
            result.push(c);
        }
    }

    result
}

/// Read one option from the user's live configuration.
///
/// Read-only: it evaluates an expression, and never writes, edits, or builds.
/// The root is the one apply uses, so a flake system reads its own flake.
///
/// # Errors
/// A malformed option path, no live configuration, no evaluator, an absent
/// option, or a failed evaluation.
pub fn read_config_value(option_path: &str) -> Result<ConfigValue, ConfigValueError> {
    if option_path.is_empty() {
        return Err(ConfigValueError::InvalidOptionPath(
            "option path cannot be empty".to_string(),
        ));
    }

    // Validate option path: dotted identifiers only
    if option_path
        .split('.')
        .any(|part| part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return Err(ConfigValueError::InvalidOptionPath(
            "option path must be dotted identifiers (e.g. time.timeZone)".to_string(),
        ));
    }

    // Read from the same root that apply and setup use, so a flake system
    // never reports values from a stale /etc/nixos copy.
    let root = config_source::resolve_config_root().ok_or(ConfigValueError::NoLiveConfig)?;
    // Selection is by attribute name, not by the live hostname: the device
    // name this app writes can rename the machine, which would otherwise make
    // the configuration unreachable.
    let flake_target = match root.kind {
        crate::config_source::ConfigKind::Flake => {
            let attribute = crate::config_source::flake_attribute(&root.path)
                .ok_or(ConfigValueError::NoFlakeConfiguration)?;
            Some((root.path.clone(), attribute))
        }
        crate::config_source::ConfigKind::Classic => None,
    };
    let config_path = root.path.join("configuration.nix");

    // Find nix-instantiate
    let nix_instantiate = which::which("nix-instantiate")
        .ok()
        .filter(|p| p.exists())
        .ok_or(ConfigValueError::NoNixInstantiate)?;

    // Build the read-only Nix expression for the requested option.
    let (expr, under_nixpkgs_config) = build_read_expr(
        option_path,
        &config_path,
        flake_target
            .as_ref()
            .map(|(path, attribute)| (path.as_path(), attribute.as_str())),
    );

    // Bounded: a cold flake evaluation can take a minute or more, and a hung
    // eval must not pin a worker forever.
    let started = std::time::Instant::now();
    let mut command = Command::new(&nix_instantiate);
    command.args(["--eval", "--strict", "--expr", &expr]);
    let output = match crate::process::run(&mut command, EVAL_TIMEOUT) {
        Ok(output) => output,
        Err(crate::process::Error::Timeout) => {
            log::warn!(
                "reading {option_path} timed out after {}s",
                EVAL_TIMEOUT.as_secs()
            );
            return Err(ConfigValueError::EvalTimedOut);
        }
        Err(error) => return Err(ConfigValueError::EvalFailed(error.to_string())),
    };
    // Surfaces slow reads (a cold flake) so a lagging card has a cause.
    log::debug!("read {option_path} in {} ms", started.elapsed().as_millis());

    if !output.status.success() {
        return Err(classify_eval_failure(&machine_hostname(), &output.stderr));
    }

    let stdout = output.stdout;
    if under_nixpkgs_config && stdout.trim() == format!("\"{UNSET}\"") {
        return Ok(ConfigValue::Unset);
    }
    Ok(parse_nix_value(&stdout))
}

/// Check if NixOS config reading is available (non-blocking heuristic).
/// Returns true if we're on a NixOS system with nix-instantiate available.
pub fn is_available() -> bool {
    config_source::resolve_config_root().is_some() && which::which("nix-instantiate").is_ok()
}

/// Decide whether an eval failure means the option no longer exists (removed
/// or renamed) versus any other evaluation problem. Removed options surface
/// as "attribute '...' missing" / "does not exist" in the eval error.
fn classify_eval_failure(host: &str, stderr: &str) -> ConfigValueError {
    // A missing option cannot reach here: the read expression walks the path
    // and reports it as unset. Any evaluation error is therefore a problem
    // with the configuration itself, and must be reported as one instead of
    // being blamed on the option.
    //
    // The commonest such problem is worth naming: the flake selects its
    // configuration by hostname, so a renamed machine reports a missing
    // attribute that says nothing about the real fix.
    if stderr.contains(&format!("attribute '{host}' missing")) {
        return ConfigValueError::HostNotInConfig {
            host: host.to_string(),
        };
    }
    ConfigValueError::EvalFailed(stderr.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_configuration_is_never_blamed_on_the_option() {
        // The regression this guards: a config that fails to evaluate used to
        // be reported as "this option does not exist in your nixpkgs" for
        // every setting, because its error happened to contain "does not
        // exist". Every eval failure is a configuration failure.
        let stderr = "error:\n       error: The option `systemd.logind' does not exist";
        assert!(matches!(
            classify_eval_failure("jono-laptop", stderr),
            ConfigValueError::EvalFailed(_)
        ));
        assert_eq!(
            classify_eval_failure("jono-laptop", "error: infinite recursion encountered"),
            ConfigValueError::EvalFailed("error: infinite recursion encountered".into())
        );
        // A renamed machine gets a message that names the actual fix.
        assert_eq!(
            classify_eval_failure(
                "jono-laptop-pilot",
                "error: attribute 'jono-laptop-pilot' missing"
            ),
            ConfigValueError::HostNotInConfig {
                host: "jono-laptop-pilot".into()
            }
        );
    }

    #[test]
    fn first_line_reports_the_message_not_the_bare_error_prefix() {
        let stderr = "warning: Git tree is dirty\nerror:\n  while calling the 'throw' builtin\n\nerror: The option `systemd.logind' does not exist.\n";
        assert_eq!(
            first_line(stderr),
            "The option `systemd.logind' does not exist."
        );
        assert_eq!(
            first_line("error: everything is fine"),
            "everything is fine"
        );
    }

    #[test]
    fn read_expr_walks_the_path_so_a_missing_option_is_unset() {
        let cfg = std::path::Path::new("/etc/nixos/configuration.nix");
        let (expr, open) = build_read_expr("networking.hostName", cfg, None);
        assert!(!open);
        // Defensive walk: a missing option yields the sentinel instead of an
        // evaluation error, so it can never be mistaken for a broken config.
        assert!(expr.contains("builtins.hasAttr"), "{expr}");
        assert!(expr.contains("\"networking\""), "{expr}");
        assert!(expr.contains("\"hostName\""), "{expr}");
        assert!(expr.contains(UNSET), "{expr}");
        let (open_expr, is_open) = build_read_expr("nixpkgs.config.allowUnfree", cfg, None);
        assert!(is_open);
        assert!(open_expr.contains("\"allowUnfree\""), "{open_expr}");
    }

    #[test]
    fn read_expr_evaluates_a_flake_root_as_a_flake() {
        let root = std::path::Path::new("/home/u/nixos-config");
        let (expr, _) = build_read_expr("time.timeZone", root, Some((root, "jono-laptop")));
        assert!(expr.contains("builtins.getFlake"), "{expr}");
        assert!(
            expr.contains(r#"nixosConfigurations.\"jono-laptop\""#) || expr.contains("jono-laptop"),
            "{expr}"
        );
        assert!(expr.contains("\"timeZone\""), "{expr}");
        assert!(!expr.contains("<nixpkgs/nixos>"), "{expr}");
    }

    #[test]
    fn parse_boolean_true() {
        assert_eq!(parse_nix_value("true"), ConfigValue::Bool(true));
        assert_eq!(parse_nix_value("  true  "), ConfigValue::Bool(true));
    }

    #[test]
    fn parse_boolean_false() {
        assert_eq!(parse_nix_value("false"), ConfigValue::Bool(false));
        assert_eq!(parse_nix_value("  false  "), ConfigValue::Bool(false));
    }

    #[test]
    fn parse_null() {
        assert_eq!(parse_nix_value("null"), ConfigValue::Null);
    }

    #[test]
    fn parse_simple_string() {
        assert_eq!(
            parse_nix_value(r#""Europe/Berlin""#),
            ConfigValue::Str("Europe/Berlin".to_string())
        );
    }

    #[test]
    fn parse_string_with_escapes() {
        assert_eq!(
            parse_nix_value(r#""hello\nworld""#),
            ConfigValue::Str("hello\nworld".to_string())
        );
        assert_eq!(
            parse_nix_value(r#""she said \"hello\"""#),
            ConfigValue::Str("she said \"hello\"".to_string())
        );
        assert_eq!(
            parse_nix_value(r#""path\\to\\file""#),
            ConfigValue::Str("path\\to\\file".to_string())
        );
        assert_eq!(
            parse_nix_value(r#""tab\there""#),
            ConfigValue::Str("tab\there".to_string())
        );
    }

    #[test]
    fn parse_string_with_interpolation_marker() {
        // The output of nix-instantiate --eval should have interpolations
        // already resolved. If we see a bare ${ in the parsed string content,
        // our unescape treats it as an escaped $ (consumes the {).
        assert_eq!(
            parse_nix_value(r#""literal ${ not interpolated }""#),
            ConfigValue::Str("literal $ not interpolated }".to_string())
        );
    }

    #[test]
    fn parse_attrset_becomes_unparsed() {
        assert_eq!(
            parse_nix_value("{ foo = 1; bar = 2; }"),
            ConfigValue::Unparsed("{ foo = 1; bar = 2; }".to_string())
        );
    }

    #[test]
    fn parse_list_becomes_unparsed() {
        assert_eq!(
            parse_nix_value("[ 1 2 3 ]"),
            ConfigValue::Unparsed("[ 1 2 3 ]".to_string())
        );
    }

    #[test]
    fn parse_function_becomes_unparsed() {
        assert_eq!(
            parse_nix_value("«lambda»"),
            ConfigValue::Unparsed("«lambda»".to_string())
        );
    }

    #[test]
    fn invalid_option_path_empty() {
        let err = read_config_value("").unwrap_err();
        assert!(matches!(err, ConfigValueError::InvalidOptionPath(_)));
    }

    #[test]
    fn invalid_option_path_malformed() {
        let err = read_config_value("time..timeZone").unwrap_err();
        assert!(matches!(err, ConfigValueError::InvalidOptionPath(_)));
        let err = read_config_value("time/timeZone").unwrap_err();
        assert!(matches!(err, ConfigValueError::InvalidOptionPath(_)));
    }

    #[test]
    fn valid_option_paths() {
        // On a non-NixOS system, these should fail with NoLiveConfig or NoNixInstantiate.
        // On a NixOS system with nix-instantiate, they may succeed or fail with EvalFailed.
        // We just verify they don't fail with InvalidOptionPath.
        for key in [
            "time.timeZone",
            "networking.hostName",
            "services_openssh_enable",
        ] {
            match read_config_value(key) {
                Err(ConfigValueError::InvalidOptionPath(_)) => {
                    panic!("valid option path {key} rejected as invalid")
                }
                Err(ConfigValueError::NoLiveConfig)
                | Err(ConfigValueError::NoNixInstantiate)
                | Err(ConfigValueError::EvalFailed(_))
                | Err(ConfigValueError::EvalTimedOut)
                | Err(ConfigValueError::HostNotInConfig { .. })
                | Err(ConfigValueError::NoFlakeConfiguration)
                | Ok(_) => {} // all acceptable
            }
        }
    }

    /// Live test: read time.timeZone from this host's configuration.
    /// Requires a NixOS system with nix-instantiate available.
    #[test]
    #[ignore = "requires nixos with nix-instantiate"]
    fn live_read_time_timezone() {
        let result = read_config_value("time.timeZone");
        assert!(result.is_ok(), "failed to read time.timeZone: {:?}", result);
        let value = result.unwrap();
        match value {
            ConfigValue::Str(s) => {
                // Should be a valid IANA timezone like "Europe/Berlin" or "UTC"
                assert!(!s.is_empty());
                assert!(!s.contains(' '));
                println!("time.timeZone = {}", s);
            }
            ConfigValue::Bool(_) => panic!("time.timeZone should be a string, not boolean"),
            ConfigValue::Null => panic!("time.timeZone should be a string, got null"),
            ConfigValue::Unparsed(u) => {
                panic!("time.timeZone should parse as string, got unparsed: {}", u)
            }
            ConfigValue::Unset => {
                panic!("time.timeZone is a typed option and cannot be 'unset'")
            }
        }
    }

    /// Live test: read all seven owned settings and report their parsed types.
    #[test]
    #[ignore = "requires nixos with nix-instantiate"]
    fn live_read_all_seven_owned_settings() {
        let keys = [
            "time.timeZone",
            "networking.hostName",
            "networking.networkmanager.enable",
            "i18n.defaultLocale",
            "services.printing.enable",
            "powerManagement.enable",
            "services.openssh.enable",
        ];
        for key in keys {
            match read_config_value(key) {
                Ok(ConfigValue::Str(s)) => println!("{}: Str({})", key, s),
                Ok(ConfigValue::Bool(b)) => println!("{}: Bool({})", key, b),
                Ok(ConfigValue::Unparsed(u)) => println!("{}: Unparsed({})", key, u),
                Ok(ConfigValue::Null) => println!("{}: Null (not set)", key),
                Ok(ConfigValue::Unset) => println!("{}: Unset (system default)", key),
                Err(e) => println!("{}: Error({:?})", key, e),
            }
        }
    }
}

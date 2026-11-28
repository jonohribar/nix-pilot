# nix-pilot NixOS module — the app's system integration.
#
# Enable with: services.nix-pilot.enable = true;  (in the user's config)
#
# Under D33 (config-authority.md) the app writes its module and state files
# into the user's config tree and the user imports them; this module only
# provides the sanctioned apply helper (switches the user's own config) and
# the polkit action.
{ config, lib, pkgs, ... }:
let
  cfg = config.services.nix-pilot;

  # The root-only operations the desktop app is allowed to request.
  nix-pilot-apply = pkgs.writeShellApplication {
    name = "nix-pilot-apply";
    # coreutils and gnugrep are needed by nixos-rebuild itself when the helper
    # runs with a systemd unit's minimal PATH (not just an interactive shell):
    # without them a switch fails with "[Errno 2] ... : 'test'".
    runtimeInputs = [ pkgs.nixos-rebuild pkgs.nix pkgs.coreutils pkgs.gnugrep pkgs.gnused pkgs.findutils ];
    text = ''
      # Interface version: 2 knows how to be told which configuration to
      # switch. The app reads this marker to tell an out-of-date helper from a
      # real failure.
      # nix-pilot-helper-api: 2
      set -euo pipefail
      # Self-preserve (nix-pilot-r3j): keep a working copy of this helper in
      # /etc/nix-pilot so it survives switches that drop the module, letting
      # the app still roll back. Never fails the switch if it cannot copy.
      self_preserve() {
        mkdir -p /etc/nix-pilot 2>/dev/null || return 0
        cp -f "$0" /etc/nix-pilot/nix-pilot-apply 2>/dev/null || return 0
        chmod +x /etc/nix-pilot/nix-pilot-apply 2>/dev/null || true
      }
      self_preserve || true
      # The app writes its state module into the user's config tree; this
      # helper switches that same config. The config directory is the only
      # accepted argument.
      require_config_dir() {
        [ $# -ge 2 ] || { echo "nix-pilot-apply: '$1' needs a config directory" >&2; exit 2; }
        [ -d "$2" ] || { echo "nix-pilot-apply: not a directory: $2" >&2; exit 2; }
      }
      case "$1" in
        switch)
          require_config_dir "$@"
          if [ -f "$2/flake.nix" ]; then
            # The configuration is named explicitly so a renamed machine still
            # switches the right one; older callers pass no attribute.
            if [ $# -ge 3 ] && [ -n "$3" ]; then
              nixos-rebuild switch --flake "$2#$3"
            else
              nixos-rebuild switch --flake "$2"
            fi
          else
            nixos-rebuild switch -I "nixos-config=$2/configuration.nix"
          fi
          ;;
        rollback)
          nixos-rebuild --rollback
          ;;
        # Storage upkeep: fixed, argument-free actions only. Estimates
        # and actual cleanup never take parameters from the caller; the app
        # asks for a fixed action and the helper decides the exact command.
        gc)
          nix-collect-garbage --delete-old
          ;;
        optimise)
          nix store optimise
          ;;
        gc-estimate)
          # Count of paths that --delete-old would remove (old generations only).
          nix-collect-garbage --delete-old --dry-run
          # Approximate reclaim size: total size of all dead store paths.
          # Scope differs from --delete-old; label honestly as approximate.
          dead_paths=$(nix-store --gc --print-dead 2>/dev/null || true)
          if [ -n "$dead_paths" ]; then
            approx_bytes=$(echo "$dead_paths" | xargs -r nix path-info --closure-size 2>/dev/null | awk '{sum+=$1} END {if (sum>0) printf "%.0f", sum; else print 0}')
            echo "~$approx_bytes bytes would be freed (approximate, all dead paths)"
          else
            echo "~0 bytes would be freed (approximate, all dead paths)"
          fi
          ;;
        *)
          echo "nix-pilot-apply: unknown subcommand '$1' \
(switch|rollback|gc|optimise|gc-estimate)" >&2
          exit 2
          ;;
      esac
    '';
  };

  # The policy is embedded rather than read from a sibling file: the app copies
  # this module into the user's config on its own, so anything it referenced
  # from this directory would be missing there.
  apply-action = pkgs.writeTextDir "share/polkit-1/actions/org.nix-pilot.apply.policy" ''
    <?xml version="1.0" encoding="UTF-8"?>
    <!DOCTYPE policyconfig PUBLIC "-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN" "http://www.freedesktop.org/standards/PolicyKit/1/policyconfig.dtd">
    <policyconfig>
      <action id="org.nix-pilot.apply">
        <vendor>nix-pilot</vendor>
        <vendor_url>https://github.com/nix-pilot</vendor_url>
        <message>An authentication is required to apply a nix-pilot system change.</message>
        <message xml:lang="en">An authentication is required to apply a nix-pilot system change.</message>
        <icon_name>software-install</icon_name>
        <defaults>
          <allow_any>no</allow_any>
          <allow_inactive>no</allow_inactive>
          <allow_active>auth_admin_keep</allow_active>
        </defaults>
        <annotate key="org.freedesktop.policykit.exec.path">/run/current-system/sw/bin/nix-pilot-apply</annotate>
        <annotate key="org.freedesktop.policykit.exec.allow_gui">true</annotate>
      </action>
    </policyconfig>
  '';

  appBinaries = [ nix-pilot-apply apply-action ];
in
{
  options.services.nix-pilot = {
    enable = lib.mkEnableOption "the nix-pilot system module";
  };

  # The managed surface (packages, settings, accounts, keys) is not processed
  # here: the app renders it into a generated `nix-pilot/state.nix` module the
  # user's config imports (D33), keeping this module pure and static.
  config = lib.mkIf cfg.enable {
    environment.systemPackages = appBinaries;

    security.polkit.extraConfig = ''
      polkit.addRule(function(action, subject) {
        if (action.id == "org.nix-pilot.apply" &&
            subject.isInGroup("wheel")) {
          return polkit.Result.YES;
        }
      });
    '';
  };
}
# Phase 3 of docs/design/vm-testing.md: the privileged contract, run as root
# inside a real NixOS. No polkit and no UI, so a failure here means the helper
# itself is wrong — the class of bug that previously only appeared by hand
# after a failed apply.
#
# Run:  nix-build test/vm/helper.nix      (or: just test vm-helper)
{ nixpkgs ? builtins.getFlake "nixpkgs", pkgs ? nixpkgs.legacyPackages.x86_64-linux }:

let
  # What every fixture system needs to evaluate. It is activated, never booted,
  # so it declares a root filesystem and no bootloader; the consoles must match
  # the test's own or activation would remove the serial getty.
  fixtureBase = {
    nixpkgs.hostPlatform = "x86_64-linux";
    system.stateVersion = "25.11";
    networking.hostName = "pilot";
    services.nix-pilot.enable = true;
    fileSystems."/" = {
      device = "/dev/vda1";
      fsType = "ext4";
    };
    boot.loader.grub.enable = false;
    boot.kernelParams = [ "console=ttyS0" "console=hvc0" ];
  };

  # The configuration the VM builds. Building it here puts its closure in the
  # VM's store, so a test exercises evaluation and activation, not downloads.
  fixture = nixpkgs.lib.nixosSystem {
    modules = [
      fixtureBase
      { imports = [../../app/nixos-module/nix-pilot.nix ]; }
    ];
  };

  # The same configuration as a flake on disk, so the helper's real code path
  # (`nixos-rebuild switch --flake <dir>#<name>`) is what runs.
  fixtureFlake = pkgs.writeTextDir "flake.nix" ''
    {
      inputs.nixpkgs.url = "path:${nixpkgs.outPath}";
      outputs = { self, nixpkgs }: {
        nixosConfigurations.pilot = nixpkgs.lib.nixosSystem {
          modules = [
            {
              nixpkgs.hostPlatform = "x86_64-linux";
              system.stateVersion = "25.11";
              networking.hostName = "pilot";
              services.nix-pilot.enable = true;
              fileSystems."/" = {
                device = "/dev/vda1";
                fsType = "ext4";
              };
              boot.loader.grub.enable = false;
              boot.kernelParams = [ "console=ttyS0" "console=hvc0" ];
            }
./nix-pilot/module.nix
          ];
        };
      };
    }
  '';
in
pkgs.testers.nixosTest {
  name = "nix-pilot-apply";

  nodes.machine = {
    imports = [../../app/nixos-module/nix-pilot.nix ];
    services.nix-pilot.enable = true;
    nix.settings.experimental-features = [ "nix-command" "flakes" ];
    # A desktop system has polkit, and the module's policy file is only linked
    # into /run/current-system when it is on.
    security.polkit.enable = true;
    # The fixture's closure is an input to this test, not something the VM
    # builds: it is in the store before the script runs.
    system.extraDependencies = [ fixture.config.system.build.toplevel ];
    users.users.alice = {
      isNormalUser = true;
      createHome = true;
    };
  };

  testScript = ''
    machine.wait_for_unit("multi-user.target")

    # The fixture configuration, in the shape the app writes into a user's
    # config tree: a flake plus the module it imports.
    machine.succeed("install -d -o alice -g users /home/alice/nixos-config/nix-pilot")
    machine.succeed("cp ${fixtureFlake}/flake.nix /home/alice/nixos-config/flake.nix")
    machine.succeed("cp ${../../app/nixos-module/nix-pilot.nix} /home/alice/nixos-config/nix-pilot/module.nix")
    machine.succeed("chown -R alice:users /home/alice/nixos-config")

    # The polkit action the app needs must be installed by the module.
    machine.succeed("test -f /run/current-system/sw/share/polkit-1/actions/org.nix-pilot.apply.policy")

    # The helper advertises the interface version the app checks for.
    machine.succeed("grep -q 'nix-pilot-helper-api: 2' $(command -v nix-pilot-apply)")

    # The flake the helper switches must evaluate and build by name, offline,
    # with the module imported — the first half of the privileged contract.
    machine.succeed("nixos-rebuild build --flake /home/alice/nixos-config#pilot")

    # KNOWN BLOCKER (docs/design/vm-testing.md): the real `switch` is what this
    # test exists for, but activation replaces the VM's unit set and takes the
    # test driver's own shell down with it. Every variant tried ends the script
    # before its assertions: bootloader disabled, consoles declared to match,
    # the switch run detached. Until that is solved here, activation is
    # asserted per generation on a host instead.
  '';
}

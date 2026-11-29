# Phase 1 of docs/design/vm-testing.md: prove the pipeline. A real NixOS boots,
# the app is started on its own X server inside it, and the UI driver asserts
# that the store shell is reached. No workflow is exercised yet.
#
# Run:  nix-build test/vm/launch.nix            (or: just test vm-launch)
# Deliberately not a flake yet: this project pins nixpkgs through the registry
# everywhere else (shell.nix, test/shell.nix), and a root flake with a lock file
# is a separate change.
{ pkgs ? (builtins.getFlake "nixpkgs").legacyPackages.x86_64-linux }:

let
  app = pkgs.callPackage ../../app/package.nix { withTestHooks = true; };
  drive = "${../driver}";
  python = pkgs.python3.withPackages (ps: [ ps.pygobject3 ps.dogtail ]);
  giLibs = with pkgs; [
    dbus
    gobject-introspection
    at-spi2-core
    glib
    gtk4
    libadwaita
    pango
    gdk-pixbuf
    graphene
    harfbuzz
  ];
  scenario = pkgs.writeText "smoke.scenario" ''
    # The app must open its window and settle on the store shell.
    wait 6
    assert page:list
    shot smoke
  '';
in
pkgs.testers.nixosTest {
  name = "nix-pilot-smoke";

  nodes.machine = {
    environment.systemPackages = [
      app
      python
      pkgs.xvfb
      pkgs.dbus
      pkgs.at-spi2-core
      pkgs.mesa
      pkgs.gtk4
      pkgs.libadwaita
      pkgs.gsettings-desktop-schemas
      pkgs.imagemagick
    ];
    # Software rendering: the test VM has no GPU, and GTK4 otherwise fails to
    # make a GL context and the window never appears.
    environment.variables.LIBGL_ALWAYS_SOFTWARE = "1";
    environment.variables.GALLIUM_DRIVER = "llvmpipe";
    # A nix-shell gets the typelib and library paths from its setup hooks; a
    # NixOS system does not, so pygobject cannot find the Atspi namespace
    # without these.
    environment.variables.GI_TYPELIB_PATH = pkgs.lib.makeSearchPath "lib/girepository-1.0" giLibs;
    environment.variables.LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath giLibs;
    users.users.alice = {
      isNormalUser = true;
      createHome = true;
    };
  };

  testScript = ''
    machine.wait_for_unit("multi-user.target")

    # An empty configuration directory: the app must still start and draw.
    machine.succeed("install -d -o alice -g users /home/alice/cfg")

    out = machine.succeed(
      "su - alice -c '"
      "export PATH=${pkgs.at-spi2-core}/libexec:$PATH; "
      "cd /tmp && "
      "python3 ${drive}/np-drive "
      "--app ${app}/bin/nix-pilot-app "
      "--catalogue ${../data/catalogue-index.json} "
      "--config-dir /home/alice/cfg "
      "--skip-setup "
      "${scenario} 2>&1'"
    )
    print(out)
    assert "Scenario completed successfully" in out, out
  '';
}

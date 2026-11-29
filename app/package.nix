# The desktop client as a derivation, for the VM tests and for installing it
# on a real system. The cargo build is the same one `nix-shell app/dev-shell.nix`
# runs;
# this only pins it so a test can depend on the result instead of a developer's
# working tree.
{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  gtk4,
  libadwaita,
  glib,
  gsettings-desktop-schemas,
  # The virtual-machine tests need the NIX_PILOT_TEST_* overrides compiled
  # in; the installed package keeps them out.
  withTestHooks ? false,
}:

rustPlatform.buildRustPackage {
  pname = "nix-pilot-app";
  version = "0.1.0";
  # Source only. The build cache, virtual-machine disks and captured pictures
  # are not inputs, and `cleanSource` alone does not exclude them: a stray
  # target/ would be hashed and copied into the store on every build.
  src = lib.cleanSourceWith {
    src = ./.;
    filter = path: type:
      let base = baseNameOf path;
      in lib.cleanSourceFilter path type
      && !(builtins.elem base [ "target" "result" "shots" "__pycache__" ])
      && !(lib.hasSuffix ".qcow2" base);
  };

  cargoLock.lockFile = ./Cargo.lock;

  buildFeatures = lib.optional withTestHooks "test-hooks";

  nativeBuildInputs = [ pkg-config wrapGAppsHook4 ];
  buildInputs = [ gtk4 libadwaita glib gsettings-desktop-schemas ];

  # GTK and libadwaita load their settings schemas at runtime; without them the
  # app aborts before it draws a window, which a smoke test only notices on a
  # machine that has no desktop installation to borrow from.
  preFixup = ''
    gappsWrapperArgs+=(--prefix XDG_DATA_DIRS : "$GSETTINGS_SCHEMAS_PATH")
  '';

  # The binary opens a window; there is nothing to run at check time.
  doCheck = false;

  meta = {
    description = "nix-pilot desktop client (Settings, Software Store, Updates)";
    license = lib.licenses.mit;
    mainProgram = "nix-pilot-app";
    platforms = lib.platforms.linux;
  };
}

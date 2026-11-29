# nix-pilot desktop client — development shell.
# Provides the Rust toolchain + GTK4 + libadwaita for gtk4-rs/libadwaita-rs.
# Uses the same pinned Nixpkgs snapshot as the rest of the project
# (`flake:nixpkgs` on this machine); a production flake pin comes later.
#
# Usage:  nix-shell app/dev-shell.nix          (from the repo root)
#         then: cd app && cargo build && cargo run
{
  pkgs ? (builtins.getFlake "nixpkgs").legacyPackages.x86_64-linux,
}: with pkgs.lib;
let
  # One definition of the schema path, shared with the test shell.
  common = import ../nix/shell-common.nix { inherit pkgs; };
in
pkgs.mkShell {
  name = "nix-pilot-app-dev";

  GSETTINGS_SCHEMAS_PATH = common.GSETTINGS_SCHEMAS_PATH;

  packages = with pkgs; [
    cargo
    rustc
    rustfmt
    clippy
    rust-analyzer
    pkg-config
    gtk4
    libadwaita
    glib
    gdk-pixbuf
    xvfb-run # headless smoke tests (no display needed)
    openbox # minimal WM so GTK4 frame clock ticks under Xvfb (wireframe captures)
    blueprint-compiler # wireframe source (.blp) -> GTK.ui
    imagemagick # capture Xvfb screenshots of wireframes
    xwininfo # diagnose which X windows are mapped
    xwd # raster dump of an X window
  ];

  # gtk4-rs builds need to find the C libraries via pkg-config; nixpkgs'
  # dev outputs put the.pc files on PKG_CONFIG_PATH through propagation.
  RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
}

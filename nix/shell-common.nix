# The GSettings schema path both shells need, written once.
#
# Every GUI package in a shell ships its own schema directory, and libadwaita's
# own schema (org.gnome.Adw) must be on the path or adw_init fails and the app
# exits before it draws a window. On a machine with a desktop installation the
# system schemas hide that; on a bare CI runner they do not.
{ pkgs }:
let
  schemas-dir = p:
    let dir = "${p}/share/gsettings-schemas";
    in if builtins.pathExists dir then
      let dirs = builtins.attrNames (builtins.readDir dir);
      in "${dir}/${builtins.head dirs}"
    else null;
  GSETTINGS_SCHEMAS_PATH = pkgs.lib.concatStringsSep ":"
    (builtins.filter (x: x != null)
      (builtins.map schemas-dir
        [ pkgs.gsettings-desktop-schemas pkgs.gtk4 pkgs.libadwaita pkgs.gtk3 ]));
in
{ inherit GSETTINGS_SCHEMAS_PATH; }

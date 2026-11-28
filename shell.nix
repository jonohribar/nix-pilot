# The repository's development shell. It lives in app/ with the toolchain it
# provides; this file exists so `nix-shell` works from the repository root.
{ ... }@args:
import ./app/dev-shell.nix args

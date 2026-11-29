# nix-pilot command hub. Nothing runs by accident: every command is named
# with a plain-language explanation. Run `just` to see them all.

# List every command with its explanation.
default:
    @just --list

# Build and run the desktop app.
mod app 'app/justfile'

# Check that it works: unit, screen-reader, UI driving, virtual machines.
mod test 'test/justfile'

# Development tools: the clickable prototype and its pictures.
mod tools 'tools/justfile'

# Catalogue research and experiments.
mod experiments 'experiments/catalogue/justfile'

# Run cargo in app/, inside the development shell unless this shell already
# has the toolkit: a plain cargo on PATH is not enough, because the GTK
# development files are what the build actually needs.
# Modules call this so the shell dance is written once.
[private]
_cargo *args:
    @if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists gtk4 2>/dev/null; then cd app && cargo {{args}}; else nix-shell ./shell.nix --run 'cd app && cargo {{args}}'; fi

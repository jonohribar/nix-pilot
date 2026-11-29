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

# Delete everything generated: build outputs, screenshots, VM disks, bytecode.
clean:
    rm -rf _build _shots
    # Paths the repository used before the layout change, so an older clone is
    # cleaned by the same command instead of keeping gigabytes around.
    rm -rf app/target app/result app/shots tools/wireframes/build app/nixos.qcow2
    find . -name __pycache__ -type d -not -path './.git/*' -prune -exec rm -rf {} +
    @echo "deleted _build, _shots and Python bytecode"


# Run cargo in app/, inside the development shell unless this shell already
# has the toolkit: a plain cargo on PATH is not enough, because the GTK
# development files are what the build actually needs.
# Modules call this so the shell dance is written once.
[private]
_cargo *args:
    @if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists gtk4 2>/dev/null; then cd app && cargo {{args}}; else nix-shell ./shell.nix --run 'cd app && cargo {{args}}'; fi

# nix-pilot

A consumer desktop application for managing NixOS (Settings, Software Store, Updates) without writing or reading Nix.

The product does not have a public name yet; nix-pilot is the project name.

Status: concept / research. The project plan and risk register live in `docs/design/plan.md` and `docs/design/risks.md`; research findings in `docs/research/`.

## Where things live

| Path | What it holds |
|---|---|
| `app/` | the product: Rust sources, its Nix package, the system module it installs |
| `test/` | everything that checks the product: screen-reader tests, the UI driver, virtual-machine tests |
| `tools/` | development-only tools: the clickable prototype and the wireframe sources |
| `nix/` | Nix code shared by more than one shell or test |
| `docs/` | requirements, research, design and specifications |
| `experiments/` | research prototypes, kept apart from the product |
| `_build/` | generated: build outputs, virtual-machine disks, Nix results (safe to delete) |
| `_shots/` | generated: screenshots and rendered pictures (evidence, not a cache) |

Commands: `just` lists everything with an explanation. `just app build`, `just app run`,
`just test` (the fast checks), `just test vm-launch` (in a real NixOS), and `just clean`
to delete the two generated folders.

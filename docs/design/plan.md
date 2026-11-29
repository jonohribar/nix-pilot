# nix-pilot — Project Plan

> Living document · created 2026-11-16 · Status: current This file is the navigation hub for the whole project. It explains the plan structure (user needs, risks, requirements, architecture, specifications, verification, validation, application internals) and maps every plan section to its destination document.

## Purpose

Each plan section has one destination under `docs/` that folds in the review findings recorded in `docs/research/`. This plan file is the index that keeps every piece findable.

Working rules:

- Any bug, idea, feature or question is recorded and curated later. Nothing is decided on the spot.
- Decisions are recorded in the decision log in `docs/research/04-recommendations.md`.
- nix-pilot is the project name; the product has no public name yet. Do not invent a product name.
- A plan section may exist before its content is gathered; sections are written bit by bit.
- Engineering documents carry substance only (what, why, how). Governance stays in this file; the short rule set lives in `AGENTS.md` at the repo root. The project becomes open source if it proves out; governance-heavy files are rewritten at that point, not converted.

## Plan structure

The plan has twelve sections. Each section has one destination under `docs/` and a status.

| # | Section | Content | Destination | Status |
|---|---|---|---|---|---|
| 1 | User needs | Who the product is for; primary user, destinations, example journeys | `docs/requirements/user-needs.md` | Written |
| 2 | Risks | Uncertain events with likelihood, impact, mitigation, owner | `docs/design/risks.md` | Written (12 risks, R01–R12) |
| 3 | Requirements | What the product must do: constraints, functional needs, explicit non-goals | `docs/requirements/requirements.md` | Written |
| 4 | Architecture | How the product is built: UI, product model, backend, catalogue service | `docs/design/architecture.md` | Written |
| 5 | Specifications | Precise engineering specifications per subsystem | `docs/design/specifications/*.md` | Written (failure-and-recovery, catalogue-pipeline, settings-schema) |
| 6 | Verification | How we prove requirements: phase gates, acceptance criteria, measurement | `docs/design/verification.md` | Written (Phase 0 measurement plan) |
| 7 | Validation | How we confirm the product meets user needs: usability, user testing | `docs/design/validation.md` | Not started | Deliberately empty; content is added when that work starts |
| 8 | Desired-state ownership | Ownership of package intent, setting values, persistence, and validation boundaries | `docs/design/refactor-plan.md#desired-state-and-setting-ownership` | Implemented |
| 9 | System-query boundaries | Isolation of account and live-system queries from GTK surfaces | `docs/design/refactor-plan.md#system-and-account-query-boundary` | Implemented |
| 10 | UI transaction lifecycle | Transaction state, Apply/rollback actions, and background-work lifecycle | `docs/design/refactor-plan.md#ui-transaction-and-background-work-lifecycle` | Implemented |
| 11 | System backend cohesion | Candidate build, activation, storage, generations, and process boundaries | `docs/design/refactor-plan.md#system-backend-cohesion` | Implemented |
| 12 | Shell and search presentation | Shell composition, search UI isolation, and derived search-cache ownership | `docs/design/refactor-plan.md#shell-and-search-presentation` | Implemented |

## Document tree

```text
.
├── AGENTS.md
├── docs
│   ├── design
│   │   ├── architecture.md
│   │   ├── plan.md
│   │   ├── risks.md
│   │   ├── refactor-plan.md
│   │   ├── specifications
│   │   │   ├── catalogue-pipeline.md
│   │   │   ├── failure-and-recovery.md
│   │   │   └── settings-schema.md
│   │   └── verification.md
│   ├── requirements
│   │   ├── requirements.md
│   │   └── user-needs.md
│   └── research
│       ├── 00-README.md
│       ├── 01-prior-art.md
│       ├── 02-catalogue-feasibility.md
│       ├── 03-failure-modes-and-risks.md
│       ├── 04-recommendations.md
│       └── 05-phase0-findings.md
├── experiments
│   └── phase0
├── LICENSE
└── README.md
```

The tree lists actual files. Planned destinations not yet written — `validation.md` — are tracked in the tables below.

## Destination map

Each destination document folds in the review changes recorded in `docs/research/04-recommendations.md`.

| Destination | Review change folded in |
|---|---|---|
| Condensed into this plan file | None (superseded by plan) | — |
| `docs/requirements/user-needs.md` | Outcome language; curated settings, not option trees |
| `docs/requirements/requirements.md` | Precise no-curation statement (decision D4); settings surface carried as a maintained product surface |
| `docs/design/specifications/catalogue-pipeline.md` | No hand-maintained per-package content (D4); unfree-package policy (D1); confidence tiers enforced |
| `docs/requirements/requirements.md` + `docs/design/specifications/settings-schema.md` | Search requirements separated from settings workflow schema |
| `docs/requirements/requirements.md` | Ranking as a separate signal; transparent labels; no telemetry by default |
| `docs/design/architecture.md` | Settings lifecycle as a maintained surface; catalogue pipeline as a product |
| `docs/design/architecture.md` + `docs/design/specifications/failure-and-recovery.md` | Transaction guarantee (failed build never leaves partial state) specified and tested |
| `docs/design/risks.md` (merged into register) | Risk register format with likelihood/impact/owner/status | Done at creation; open decisions are recorded in the decision log |
| `docs/design/verification.md` (phase gates) | Negative Phase 0 result is a scope change, not a defect |
| `docs/design/verification.md` | Phase 1 criterion tightened: recover without a terminal |
| Preserved as links inside translated documents | Links kept with their source claim | — |


## Decisions

All product decisions D1–D15 are resolved; their outcomes are maintained in one place, the [decision log](docs/research/04-recommendations.md#decision-log). This section links rather than restates them so decisions are not kept in two places.

## Status (current)

- Research + decisions D1–D30 complete; risk register live.
- Product code: a working Rust + GTK4 desktop app (browse/search a real 27k-package catalogue, install-intent queue, 'Your system' recipe view with remove actions).
- Settings is a two-column router: its categories live in the left sidebar (System, Software, Network & internet, Accounts, Time & language, Personalisation, Privacy & security) and are always visible beside the cards, with no drill-in home page or profile header inside the surface; Updates stays a top-level sidebar row, not a category (D28), and sound + bluetooth are single-value workflows beside SSH keys and app-owned accounts.
- Every setting renders through one shared card, used by both the Settings page and the Updates Automatic upkeep card: title + info icon (detailed description on hover), short summary, inline capitalised On/Off for toggles, always-visible Reset to default, and mirror-reality live preselection (settings schema: [settings-schema.md](specifications/settings-schema.md)).
- The app-wide search sits at the top of the sidebar and searches packages + settings (D28, fyq); the store's local search + Hide non-free filter live inside the Packages tab (D29).
- The Updates page drives the transaction machine and carries an Automatic upkeep card (GC, store optimisation, system auto-upgrade), a Storage card (read-only usage + run-now cleanup through the helper) and a System-versions card (generations list + rollback).
- The app builds a candidate generation from a persisted desired-state doc (D20/D21) and ships the activation module + polkit helper (D24–D26) with the added `gc`/`optimise`/`gc-estimate` fixed actions. Activation was verified on an installed host in the 2026-11-25 system test, which found that applying a change could drop the module and strand the user; a persistent helper copy now keeps revert available, and the full fix is folded into the D31 module-in-config direction.
- Configuration authority direction (D31): the app module lives inside the user's own config, desired-state is the single source of truth for packages + app-owned settings, and overrides make the app authoritative over a pre-filled base without a clean config. Full direction in the spec: [config-authority.md](specifications/config-authority.md).
- The 2026-11-25 laptop system test ran install / prepare / apply / revert manually and exposed several Store-to-Apply blockers (catalogue linuxOK, restricted-licence-aware check, settings-only prepare, Apply wording, unscrollable detail page) now fixed on main; the headless AT-SPI GUI gate and `just verify` now run those GUI checks in CI.
- The app-internals review identified ownership and dependency crossings, concentrated UI composition, a possible Apply/rollback callback lifecycle defect, and backend responsibility overlap. The scoped refactor is planned in sections 8–12; implementation order and boundary rules are in [refactor-plan.md](refactor-plan.md).
- All destinations under `docs/` are written except `validation.md` (planned placeholder).

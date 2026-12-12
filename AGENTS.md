# AGENTS.md — Contributor & Agent Guidelines

This file defines the repository policies, workflows, and engineering conventions for human contributors and AI coding agents working on `vmsensors`.

## 1. Git & Branching Policy

1. **Always work on a dedicated branch**:
   - New features: `feature/<name>` (e.g., `feature/mvp`, `feature/host-daemon`)
   - Bug fixes: `bugfix/<name>` (e.g., `bugfix/reconnect-backoff`)
   - Releases: `release/<version>` (e.g., `release/v0.1.0`)
2. **Never commit or push directly to `main`**:
   - All changes must be committed on a feature/bugfix/release branch and merged via a Pull Request after review.
3. **Keep commits focused and atomic**:
   - Write clear commit messages describing *what* changed and *why*.
   - Do not commit generated build artifacts (`target/`), local secrets, or temporary scratch files.

## 2. Documentation & Context Organization

This repository separates internal engineering context, public documentation, and end-user entry points:

- **`.memory/` (Internal Developer & Agent Context — tracked in git)**:
  - Stores architectural decisions (ADRs), known pitfalls, hardware/OS quirks, protocol trade-offs, and debugging findings.
  - Whenever you make a non-obvious design choice, encounter a subtle OS/driver/hardware pitfall, or change an architectural assumption, record it in `.memory/` so any new developer or agent can recreate full context quickly.
- **`docs/` (Public Documentation)**:
  - Stores public-facing technical docs: implementation plans (`docs/PLAN.md`), setup tutorials, configuration references, and release notes.
- **`README.md` (End-User Entry Point)**:
  - Keep concise, up-to-date, and targeted at end users: overview, key features, quickstart, and links into `docs/`.

## 3. Architecture & Workspace Conventions

- **Cargo workspace (`Cargo.toml`)**:
  - `crates/protocol`: Pure, OS-agnostic Rust library defining wire schema (`v1`) and NDJSON framing. Must compile and pass tests on macOS, Linux, and Windows.
  - `crates/host`: Linux-only hypervisor daemon (`vmsensors-host`). Keep OS-specific `/proc`, `/sys`, and Unix socket code isolated here.
  - `crates/guest-win`: Windows 11 guest service (`vmsensors-win`) exporting Perflib v2 counters and optional HWiNFO64 Custom Sensors.
- **Graceful degradation**:
  - Optional telemetry fields in `protocol` must remain `Option<T>` so collectors can degrade cleanly when a sensor source (e.g., `zensmu`, specific `hwmon` chips) is unavailable.
- **Zero interference with isolated VM cores**:
  - Host collectors must be lightweight, bounded in execution time, and designed to run on housekeeping CPU cores (`CPUAffinity=` in systemd).

## 4. Code Quality & Verification

Before opening or updating a Pull Request:

1. Format check: `cargo fmt --all -- --check`
2. Lint check: `cargo clippy --workspace --all-targets -- -D warnings`
3. Tests: `cargo test --workspace`
4. Update `.memory/` if new decisions or pitfalls were discovered, and update `README.md` / `docs/` if user-facing behavior changed.

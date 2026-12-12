# `.memory/` — Engineering Context & Knowledge Base

This directory captures internal engineering context so any new developer or AI agent can quickly understand *why* `vmsensors` is built the way it is and avoid repeating past investigations.

## Contents

- [`decisions.md`](./decisions.md) — Key architectural and protocol design decisions (and alternatives considered).
- [`pitfalls.md`](./pitfalls.md) — OS, hypervisor, driver, and hardware pitfalls to watch out for.

## Maintenance Guidelines

- **Keep notes concise and actionable**: Link to relevant code or `docs/PLAN.md` sections instead of duplicating large specs.
- **Record the "why"**: Capture trade-offs, constraints (e.g., KVM isolation, Windows Service Session 0), and empirical findings from real Linux hypervisor / Windows 11 guest hardware.
- **Update alongside PRs**: When a decision changes or a new pitfall is discovered, update the relevant note in the same branch.

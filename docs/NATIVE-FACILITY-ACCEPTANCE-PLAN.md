# Native facility acceptance plan

This is a prospective release checklist, not an assertion of current production capabilities. Preserve the existing verified legacy/headless tests and rerun only impacted paths. Until accepted, no clinical deployment, real resident data, or network exposure. Use a disposable facility and invented records.

## Architecture and migration gates
- Document the shared Rust domain, native host, client/device adapters and eventual CLI/MCP access. Distinguish completed, in progress, and planned features.
- Reconcile local work through a reviewed, isolated source snapshot before building; retain existing verified artifact identities and rollback paths. Keep legacy and native service/profile data separate.
- Bind each API/CLI/MCP operation to explicit capabilities, authenticated facility and appropriate unit scope; use minimal output for each role. Default deny unavailable features. No alternate authorization path.

## Repeatable synthetic acceptance matrix
| Area | Acceptance |
|---|---|
| Setup and login | Create disposable facility, assigned users and units; complete onboarding, login, logout and role changes; deny stale or absent sessions. |
| Role, facility and unit isolation | Each staff role accesses only authorized records and operations; different fictional units and facilities cannot cross boundaries. Verify list, detail, search, updates, exports, audit, and print paths. |
| Meal planning and paper flow | Use synthetic residents and versioned menu/recipe/diet fixtures. Verify prep, tray, print, returned choices, authorized review and release against current inputs. If source data changes before release, hold and require explicit reconsideration. Preserve history and costs against approved snapshots. |
| Save, edit, delete, reopen | Confirm persistence across restart, safe validation, concurrency, retry after lost response, and distinguish pending/confirmed/conflict states. |
| Multi-device | Test distinct enrolled devices, independent role-scoped sessions, revocation, secure transport and shared host identity; no production network setup as part of QA. |
| CLI/MCP | Confirm least privilege and policy parity with the native client, no mock or alternate executor assumed. Unfinished operations remain unavailable. |
| Visual/UI | Test real installed review app with synthetic data at desktop/tablet/mobile sizes and keyboard navigation, checking clear status, form errors, readable print previews and every changed workflow. |
| Release | Link exact source and dependency versions to artifact hash, test results, known gaps and safe launch shortcut. Do not present an earlier verified package as current native acceptance. |

No clinical procedure or policy is changed by this plan. Any clinical policy decisions need authorized professional review. Validation must precede release. Use automated tests for data invariants and actual computer-use review for changed UI, preserving evidence from unchanged passing tests.

## CI gate observed Dec 24 UTC
[Security Audit](https://github.com/ShadowWalkerNC/ShorelineOps/actions/runs/51495324204) failed the server production dependency audit. The workflow reported one high-severity dependency advisory group and one moderate group; the root-package audit job was cancelled, not passed. Review targeted lockfile updates with compatibility tests on the legacy adapter and rerun the affected audit only. Do not blanket-force dependency upgrades, suppress findings, or interpret the native architecture plan as a remedy for legacy dependency findings.

## Isolated native candidate checkpoint (Dec 24, 2026)
The owner approved a focused local acceptance repair. Six changed-path checks passed, including synthetic unit-scope, workflow revision, and database migration checks. The packaged native host passed eight separate loopback smoke checks using a disposable fictional facility. Historical failure evidence and the original source snapshot are retained privately. These results apply only to the local candidate, not the code currently in this pull request. No clinical policy or real facility data was changed. Native client visual acceptance, multi-device security, physical printing, and production migration remain release gates. This pull request remains a review-only checklist and is not a release authorization.

Native desktop checkpoint: the paired native client built offline and launched with the isolated synthetic host. A dedicated review shortcut was verified. Subsequent interactive GUI acceptance used three fictional staff roles and verified the scoped review and tally workflow, including a renewed review after changed input. These are limited local-candidate observations, not full application or production acceptance. The existing legacy review build and release holds remain separate.

## Native desktop presentation acceptance (separate scoped plan)
- Render navigation and enabled actions according to the current user's role and unit/facility capabilities; retain the server-side permission checks. Explain unavailable actions rather than making the entire screen appear unusable.
- Use one readable design system with visible form controls, accessible text/contrast, clear spacing, responsive stacking, and an understandable state for each screen. Maximize, restore, keyboard focus, narrow viewport and high-DPI behavior require actual rendered acceptance.
- Bind form drafts explicitly to selected records; show saving, saved, conflict, review-required and error states in context. Retain history and avoid stale status across navigation. Expose a meaningful workflow hold with next action rather than raw internal identifiers.
- Show clarification/review requirements explicitly. Any change to clinical eligibility, review dispositions or safety policy requires separate authorized professional review; do not infer it from GUI findings.
- Retest the modified presentation and role behavior with a disposable synthetic facility. Keep prior approved native safeguards intact, and verify actual package identity. No new implementation or release claim in this docs-only PR.

Presentation candidate checkpoint: a strictly client-only local revision passed two targeted presentation/state tests and built against the unchanged, already-verified native host. A separate paired review launcher was verified; the previously accepted native package remains available. Rendered retest of the changed controls and layout is outstanding. No clinical policy, server authorization or schema change is part of this presentation checkpoint.

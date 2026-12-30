# Licensing summary

Short version for contributors and packagers. The full discussion with alternatives and sources is kept in the project's design docs ("Licensing and Contributions: Complete Summary"). Not legal advice; the CLA text and the Charm exception still need lawyer review.

## Principle
Livspeil is free software in the sense of the four freedoms (run, study and change, redistribute, share changes). The core stays under strong copyleft so it cannot be closed; the pieces that other people build on (SDK, UI toolkit) use weak copyleft so scenes, Rooms and Charms can be published under whatever free license their authors choose. The commitments behind this are the pledge below.

## The free software pledge

Livspeil follows the free-software tradition begun by Richard Stallman and the GNU project, and adds modern safeguards where history showed gaps.

### Commitments

1. **Four freedoms.** Every release of Livspeil is distributed so that you can run it for any purpose, study and change it, redistribute copies, and share your changes.
2. **Strong copyleft where it protects users.** The OS components are GPL-3.0-or-later (patent grant, anti-tivoization). Network services we may run in the future use AGPL-3.0.
3. **Weak copyleft where it helps sharing.** The SDK and UI toolkit use MPL-2.0 so published scenes and Charms can use any free license.
4. **No proprietary relicensing.** The CLA allows relicensing only under open-source licenses. Contributors keep their copyright. This closes the "open core, then closed" path that hurt other projects.
5. **Patent peace.** Our licenses and the CLA include patent grants.
6. **Free by default.** The default install ships no proprietary software; anything non-free (firmware, drivers) is opt-in and clearly labeled.
7. **Open store.** The official Room/Charm store accepts free licenses only and shows each item's license.
8. **Transparent provenance.** SPDX/REUSE headers and `assets.lock` make every file's origin and license machine-readable.
9. **Name is not code.** Forks may use all the code, but not the Livspeil names and logos to imply endorsement.

### Where this differs from a strict GNU approach

- Copyright assignment to a foundation (the traditional FSF model) is replaced by a license-grant CLA with an open-source lock, a lighter-weight, contributor-friendly variant. A fiduciary license agreement (FLA, as used by FSFE) is an option if a foundation is created.
- Provenance comes from the CLA, git history and a sign-off on every commit (the Developer Certificate of Origin; D110).
- MPL-2.0 instead of the LGPL for libraries, because the LGPL's relinking model fits Rust poorly.

This pledge is a statement of intent, not a legal contract. Binding terms are in the licenses and the CLA.

## Who gets which license

| Area | License |
|---|---|
| Floor, Shell, World, Dream Mode, Settings, Launcher, kernel crates | GPL-3.0-or-later |
| `livspeil-node-api`, Charm SDK (Python module, IPC/WASM interface files) | MPL-2.0 |
| Livspeil UI (toolkit and design system, formerly Livkit; crates `livspeil-ui-*`, npm scope `@livspeil/ui`) | MPL-2.0 |
| Future server components (store, sync) | AGPL-3.0 (not yet used) |
| Docs and specs | CC BY 4.0 |
| Inter font | SIL OFL 1.1 |
| Boxicons icons (`@boxicons/core` 3.0.0) | MIT (kept in `assets/icons/boxicons-core/` with its license) |
| Livspeil's own icons: its marks (the manta, the Pad, the clover), their one-colour forms and the apps' pictures (`assets/icons/livspeil/`, `brand/`, `apps/`; D124) | MPL-2.0 for the files, like Livspeil UI; using the marks to identify the project is governed by `TRADEMARKS.md` |
| Livspeil's own cursors, Pad and Smoked Glass (`assets/cursors/`) | MPL-2.0 for the files, like Livspeil's icons; Pad's waiting cursor shows the Pad, a mark governed by `TRADEMARKS.md` |
| Sample assets | CC0 preferred; provenance recorded in `assets.lock` |
| Examples' assets and config files in this repository | CC0-1.0, annotated in `REUSE.toml` |
| Third-party Rust dependencies | MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, Unicode, CC0, BSL-1.0 (D53); enforced by `cargo-deny` |
| Using the names and marks to identify the project | Not licensed; see `TRADEMARKS.md` |

MPL-2.0 is file-level copyleft: changes to MPL files stay open, but larger works that use them may carry any license. It is FSF-approved and GPL-compatible, and it avoids the Rust static-linking problems of the LGPL. If a stronger or looser choice proves necessary later, the CLA's open-source lock allows relicensing within free licenses.

## Third-party attribution

**Boxicons** (the core set, npm `@boxicons/core` 3.0.0), Copyright 2026 Boxicons, <https://boxicons.com>, licensed under the MIT License. The 4,063 SVG files in [`assets/icons/boxicons-core/`](../assets/icons/boxicons-core/README.md) are byte-for-byte as published; the ones named in `livspeil-ui-icons`' registry are embedded in Livspeil UI binaries, which rasterize them and tint them at draw time. Anything that ships those binaries must include the MIT copyright notice and permission notice (`assets/icons/boxicons-core/LICENSE`); an in-app credits screen does not exist yet. Brand logos in `brands/` are trademarks of their owners.

## Scenes, Rooms and Charms (published by others)
A Room package (`*.room`) can ship its own Charms, assets and scripts, and authors choose their licenses. Rules:
- Charms talk to the core through the MPL-2.0 SDK or protocol, out of process or as WASM components, so any license is possible, including proprietary for private use.
- A GPLv3 section 7 "Charm exception" (to be drafted by a lawyer) states that Charms using only the documented SDK/protocol are not derivative works of Livspeil.
- Every asset in a Room declares source and license in `assets.lock`.
- The official store accepts free licenses only (OSI/FSF-approved for code, CC BY / CC BY-SA / CC0 and similar for content). Recommended defaults: CC BY-SA 4.0 for Rooms, MIT or MPL-2.0 for Charms.

## `assets.lock`
Each Room package records its assets in `assets.lock` (KDL, next to `room.kdl`): per file the path (`assets/<sha256>.<ext>`), SHA-256, size, source (`"original"` or a URL), SPDX license expression and author/attribution. `livspeil assets add` writes entries and `livspeil validate` / `livspeil assets check` verify them: files must match their hashes and sizes, every file in `assets/` must be listed, and the license must be a well-formed SPDX expression. Licenses outside the allow-list (CC0-1.0, CC-BY-4.0, CC-BY-SA-4.0, OFL-1.1, MIT, Apache-2.0, MPL-2.0, GPL-3.0-or-later, LGPL-3.0-or-later) are warnings, since the official store will not accept them; a missing author for a license that requires attribution is a warning too. In this repository asset files are additionally annotated in `REUSE.toml`.

## Contributions
- CLA with an open-source lock (required once the reviewed text exists; the CI check is off until then).
- Details in [CONTRIBUTING.md](../CONTRIBUTING.md).

## Tooling
`reuse lint` (SPDX headers, or annotations in `REUSE.toml`, and the texts in `LICENSES/`) and `cargo deny check` (dependency licenses, sources, advisories and bans) run in `cargo xtask check` when installed, and in CI once it is enabled again (D77). Advisories `deny.toml` ignores are listed there by id and explained in [upstream-issues.md](upstream-issues.md). Room assets carry their provenance in `assets.lock` (above).

## Open items
1. Lawyer review of the CLA and the Charm exception.
2. CLA counterparty (you personally or a future legal entity).
3. Trademark search for Livspeil, Livspeil UI and Charms.

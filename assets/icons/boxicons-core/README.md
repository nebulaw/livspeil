<!-- SPDX-FileCopyrightText: 2026 Livspeil contributors -->
<!-- SPDX-License-Identifier: CC-BY-4.0 -->

# Boxicons core (full set)

All 4,063 icons of the npm package `@boxicons/core` 3.0.0, in its three
styles: `basic/` (1,884 outlines), `filled/` (1,884) and `brands/` (295
logos). The whole set is here so any icon can be used without vendoring
again.

- Copyright 2026 Boxicons, <https://boxicons.com>
- Licensed under the MIT License: `LICENSE` here, as published in the
  package (SPDX text in `LICENSES/MIT.txt`).
- Source: <https://registry.npmjs.org/@boxicons/core/-/core-3.0.0.tgz>,
  integrity `sha512-DbJoiCDB8DCc2RwsY65pgRsyAOIvqiuy/PcIF0bgUCJwGWnF64jCXbvDIZmLJpWu3Rt3s2IxRcn2BmwfMLWefw==`
  (sha256 of the tarball
  `a8c642b4e8ba571b59444a9be5e81bb7feb8409f7596aab6b58744301a7e559b`).
- Brand logos are trademarks of their owners; the MIT license covers the
  drawings, not the marks.

## Modifications

None. The SVG files and `LICENSE` are byte-for-byte as in the package's
`package/svg/` and `package/LICENSE`; the package's fonts, `index.js`,
`icons.json` and `SKILL.md` are not included.

`../boxicons/` holds the 49 icons vendored earlier from the Boxicons
website (v3.0.8, CC BY 4.0); same shapes, different source and license.

## Using them

`crates/livspeil-ui-icons` embeds only the icons named in its registry, so
the binary does not carry the whole set. To use an icon, add its path to
that list. The crate's tests parse every file here; the two that its
SVG subset cannot draw (`brands/bx-github`, `brands/bx-whatsapp`, which
need the even-odd fill rule) are listed there.

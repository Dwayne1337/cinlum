# Third-party notices and project origins

Velorra project code is distributed under GPL-3.0-only. The complete project
license is in [LICENSE](LICENSE), with the project notice in [COPYRIGHT](COPYRIGHT).
Third-party components retain the licenses and copyright notices identified below.

## Project origins and earlier releases

Dwayne1337 developed the toolkit as `gpui-kit` and extracted it from a Rust
desktop client on 9 December 2026. The client was derived from GPLv3 code by
[edde746](https://github.com/edde746) and contributors.

The earlier toolkit manifest declared `MIT OR Apache-2.0`. Velorra 0.3.0 adopts
GPL-3.0-only for the project author's contributions in this release. Any valid
license grants already made for earlier versions continue to apply to those
versions. Renaming the project or consolidating its Git history does not revoke
those grants or remove third-party obligations.

## Lucide and Feather icon artwork

`src/assets.rs` embeds SVG artwork from [Lucide](https://lucide.dev/), including
icons derived from [Feather](https://feathericons.com/). Local changes include
SVG formatting, dimensions, and stroke widths. The Rust loading and catalog
wrapper is project code; the artwork retains its original license terms.

- Lucide artwork: ISC License; copyright (c) 2026 Lucide Icons and Contributors.
- Feather-derived artwork: MIT License; copyright (c) 2013-present Cole Bemis.

The complete, unmodified upstream notices, including the list of Feather-derived
icons, are included in [licenses/LUCIDE-LICENSE](licenses/LUCIDE-LICENSE).
Source: [Lucide LICENSE](https://github.com/lucide-icons/lucide/blob/main/LICENSE),
retrieved 11 December 2026. The corresponding upstream
[license page](https://lucide.dev/license) describes both licenses.

Keep these notices with distributions containing the embedded icon artwork.

## GPUI and the GPUI snapshot packages

Velorra builds on [GPUI](https://www.gpui.rs/) from
[Zed Industries](https://github.com/zed-industries/zed). Its Cargo dependencies
`gpui-pre` and `gpui-pre-platform` 0.3.16 are published snapshots of Zed commit
`344bcda06a42124147911e689684d48a8853ef6b`, and retain Apache-2.0 licensing.

The pinned GPUI license, including its original copyright notice for
Zed Industries, Inc., is included in
[licenses/GPUI-LICENSE-APACHE](licenses/GPUI-LICENSE-APACHE). The exact upstream
source is [the GPUI license at the pinned Zed revision](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/gpui/LICENSE-APACHE).
GPUI types, macros, and examples informed the toolkit's integration with the
framework, including native text input. Velorra is independent of Zed Industries
and does not claim ownership of GPUI.

## Other dependencies

The remaining Rust dependencies are identified in `Cargo.toml` and pinned in
`Cargo.lock`; their source distributions contain their own licenses and notices.
Those licenses remain in effect. Distributors of compiled applications should
include the notices required by the dependencies actually included in their build,
in addition to this project's GPL requirements. This file does not relicense
third-party dependencies or replace their full notices.

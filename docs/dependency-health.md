# Dependency health

Cinlum keeps known-vulnerability checks, upstream-maintenance signals, and
license evidence visible. A successful CI run means its configured checks passed
for that source and the advisory data available at the time. It does not resolve
the maintenance follow-ups recorded below.

## What the checks mean

| Check | Policy and evidence |
| --- | --- |
| GitHub dependency review | Newly added dependencies with known vulnerabilities of moderate severity or higher fail the check in `runtime`, `development`, and `unknown` scopes. Vulnerability and license checks remain enabled; `warn-only` is false. |
| OpenSSF Scorecard | The dependency-review action reports upstream repository security practices and warns below 3/10. These warnings remain enabled. Read the individual checks before choosing an upgrade, replacement, or upstream follow-up. |
| RustSec | `cargo audit` checks the complete Rust lockfile and fails on vulnerability findings. Informational unmaintained-package advisories remain visible in its log. |
| Android OSV | The exact resolved Maven inventory is checked for known vulnerabilities. API failures and incomplete responses fail the audit. |
| Credits and notices | The source-quality checks verify the committed inventories and preserved notice bytes. GitHub's ability to detect a license does not replace these records or assess every distribution obligation. |

The [security workflow](../.github/workflows/security.yml) uses the pinned
[dependency-review action](https://github.com/actions/dependency-review-action/tree/bbc44d14a204704ccc493733616cd1e93a0321ec).
Its [configuration](https://github.com/actions/dependency-review-action/blob/bbc44d14a204704ccc493733616cd1e93a0321ec/README.md)
separates vulnerability failures from Scorecard warnings. The current workflow
explicitly includes all three supported scopes, extending the action's
runtime-only default. No advisory or dependency is exempted by this policy.

[Scorecard](https://github.com/ossf/scorecard#what-is-scorecard) measures heuristics
such as maintenance, review practices, protected branches, workflow permissions,
and security policies at the dependency's source repository. A low aggregate score
is a reason to inspect those signals; it is not itself a count of CVEs in Cinlum.
Changing Cinlum's own workflow cannot repair another project's repository settings.

### Reading the complete results

Open the CI run, select **Review dependency changes** under its dependency/security
jobs, and expand **Review vulnerabilities, licenses and upstream health**. Older
runs use the action name instead of that step title. The dependency-review job
summary also contains the Scorecard table and detailed checks.

[GitHub limits each step to ten warning annotations](https://docs.github.com/en/rest/checks/runs#create-a-check-run).
The run's annotation list can therefore omit additional warnings present in the
full log and summary. Infrastructure notices, missing-report warnings, failed
tests, and dependency findings must be read separately. The explanatory summary
is written even when dependency review fails; it does not change the job outcome.

## Initial public-release review: 13 December 2026

This section records a historical observation, not a live status badge or an
exception list. Its source is PR #1 at commit
[`c5dc68774fa8595e671705a01a3d73dfdaa8c7f3`](https://github.com/Dwayne1337/cinlum/commit/c5dc68774fa8595e671705a01a3d73dfdaa8c7f3)
and [CI run 49071504910, attempt 1](https://github.com/Dwayne1337/cinlum/actions/runs/49071504910/attempts/1).
That run used the dependency-review action's runtime-only scope default.

The 18 nonfailure annotations shown on that run break down as follows:

| Annotation | Count | Meaning |
| --- | ---: | --- |
| OpenSSF Scorecard warnings | 10 | The first ten warnings surfaced from [dependency-review check 150946794109](https://github.com/Dwayne1337/cinlum/actions/runs/49071504910/job/150946794109). |
| macOS ARM64 capacity notices | 7 | GitHub reported that these runners could queue longer. All seven affected jobs passed. |
| Missing Android test-report warning | 1 | [API 26 job 150946991326](https://github.com/Dwayne1337/cinlum/actions/runs/49071504910/job/150946991326) stopped during Gradle plugin resolution before test reports existed. |
| **Nonfailure annotations** | **18** | **This is not a vulnerability total.** |

There were also two failure annotations: the API 26 job and its dependent
aggregate check. [Attempt 2](https://github.com/Dwayne1337/cinlum/actions/runs/49071504910/attempts/2)
retried the failed jobs on the same commit, produced the Android test reports,
and finished with all 21 required workflow jobs successful. GitHub's carried-forward
successful checks in that attempt have new check IDs without their original
annotations; that does not mean the upstream Scorecard findings disappeared.

The full dependency-review log emitted **52 below-threshold package/version
warnings across 51 distinct Cargo package names**. `r-efi` appeared at two versions.
The ten surfaced annotations are only a truncated view of those 52 rows.

PR #1 added the complete initial lockfile to the bootstrap main branch. The
[dependency comparison](https://api.github.com/repos/Dwayne1337/cinlum/dependency-graph/compare/066ac1e1832cbed3dabfedde13bdb27f57579a4b...c5dc68774fa8595e671705a01a3d73dfdaa8c7f3)
reported 787 additions and no removals: 773 lockfile entries, 11 Cargo-manifest
entries, and three recognized action entries. These are graph entries, not 787
unique runtime libraries. Later PRs compare against their base revision and do
not add this entire initial inventory again.

At that observation, dependency review reported no vulnerable additions at
moderate severity or higher; the comparison API returned no vulnerable entries.
The [Rust audit](https://github.com/Dwayne1337/cinlum/actions/runs/49071504910/job/150946794389)
passed its scan of 776 crate dependencies with the six unmaintained advisories
below. The [Android audit](https://github.com/Dwayne1337/cinlum/actions/runs/49071504910/job/150946794345)
reported no known vulnerabilities in 142 exact Maven versions. Use a fresh run
for current advisory results.

<details>
<summary>All 52 low-score rows in the captured dependency-review log</summary>

| Package | Version | Score |
| --- | --- | ---: |
| allocator-api2 | 0.2.22 | 2.6 |
| arg_enum_proc_macro | 0.3.4 | 2.1 |
| as-slice | 0.2.1 | 2.3 |
| av-scenechange | 0.14.1 | 2.9 |
| avif-serialize | 0.8.9 | 2.9 |
| bit-set | 0.10.0 | 1.9 |
| block | 0.1.6 | 1.6 |
| cfg_aliases | 0.2.2 | 2.3 |
| codespan-reporting | 0.13.1 | 2.0 |
| console_error_panic_hook | 0.1.7 | 2.6 |
| convert_case | 0.10.0 | 2.0 |
| core_detect | 1.0.0 | 2.8 |
| core_maths | 0.1.1 | 2.8 |
| dirs | 5.0.1 | 2.9 |
| dispatch | 0.2.0 | 1.6 |
| fallible-streaming-iterator | 0.1.9 | 2.0 |
| float-cmp | 0.9.0 | 2.3 |
| float-ord | 0.3.2 | 2.8 |
| fs_extra | 1.3.0 | 2.9 |
| generic-array | 0.14.7 | 2.9 |
| interpolate_name | 0.2.4 | 2.0 |
| ipnet | 2.12.3 | 2.9 |
| lebe | 0.5.3 | 2.8 |
| malloc_buf | 0.0.6 | 2.0 |
| new_debug_unreachable | 1.0.6 | 2.0 |
| noop_proc_macro | 0.3.0 | 2.1 |
| ntapi | 0.4.3 | 2.7 |
| objc | 0.2.7 | 2.1 |
| objc-foundation | 0.1.1 | 1.5 |
| objc_exception | 0.1.2 | 1.5 |
| objc_id | 0.1.1 | 1.5 |
| plain | 0.2.3 | 2.1 |
| quick-error | 2.0.1 | 2.8 |
| r-efi | 5.3.0 | 2.8 |
| r-efi | 7.2.0 | 2.8 |
| ravif | 0.13.0 | 2.8 |
| security-framework | 3.7.0 | 2.8 |
| security-framework-sys | 2.17.0 | 2.8 |
| sha1_smol | 1.0.1 | 2.9 |
| simd_helpers | 0.1.1 | 2.5 |
| tagptr | 0.2.0 | 2.8 |
| unicode-linebreak | 0.1.5 | 2.9 |
| unicode-vo | 0.1.0 | 2.0 |
| version_check | 0.9.5 | 2.8 |
| vswhom | 0.1.0 | 1.7 |
| vswhom-sys | 0.1.3 | 1.7 |
| want | 0.3.2 | 2.3 |
| winapi | 0.3.9 | 2.5 |
| winapi-i686-pc-windows-gnu | 0.4.0 | 2.5 |
| winapi-x86_64-pc-windows-gnu | 0.4.0 | 2.5 |
| winreg | 0.56.0 | 2.8 |
| wio | 0.2.2 | 2.0 |

</details>

## Unmaintained Rust dependencies and follow-up

All six observed RustSec advisories are informational maintenance advisories
with no patched version in the affected crate. No ignore entry was added.
The ownership below was checked against the same locked graph using
`cargo tree --locked --offline --workspace --target all --invert <package>`,
the workspace manifests, and Cargo metadata. These are dependency paths, not a
claim that every locked crate ships in every platform binary.

| Package and advisory | Direct or transitive ownership | Follow-up |
| --- | --- | --- |
| `basic-toml 0.1.10` — [RUSTSEC-2026-0374](https://rustsec.org/advisories/RUSTSEC-2026-0374) | Transitive binding-generation dependency: workspace `uniffi-bindgen` enables UniFFI's CLI; `uniffi → uniffi_bindgen → askama → askama_macros → askama_derive → basic-toml`. Workspace feature unification also shows this under `cinlum-core`. | Update the coupled UniFFI/Askama stack when its template parser migrates to the advisory's suggested `toml` crate. Verify regenerated Swift/Kotlin bindings and the mobile builds. |
| `paste 1.0.15` — [RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436) | Lockfile path `image → ravif 0.13.0 → rav1e 0.8.1 → paste`. The current all-target workspace tree, including all workspace features, has no active path to `paste`, `rav1e`, or `ravif`; image's AVIF encoder feature is not active. The complete lockfile audit still reports it. | Track rav1e's migration to a maintained macro crate such as the advisory's `pastey` alternative. Recheck reachability whenever image features change; retain the advisory until the locked graph no longer contains it. |
| `ttf-parser 0.25.1` — [RUSTSEC-2026-0192](https://rustsec.org/advisories/RUSTSEC-2026-0192) | Transitive desktop dependency through the pinned `gpui-pre 0.3.16` family and `gpui-pre-wgpu → cosmic-text → fontdb`. Cinlum desktop and Velorra both depend on that GPUI snapshot. | Coordinate a GPUI/Velorra/font-stack update that migrates the remaining parsers to a maintained implementation such as the advisory's `skrifa` alternative. Verify font discovery, shaping, rendering and all desktop targets. |
| `zbus_names 4.3.5` — [RUSTSEC-2026-0371](https://rustsec.org/advisories/RUSTSEC-2026-0371) | Transitive Linux desktop dependency under `gpui-pre-platform → gpui-pre-linux`: AccessKit/AT-SPI, `ashpd`, and `oo7` retain the zbus 5 stack. | Update those consumers together to zbus 6, where name types moved into `zbus::names`. Verify Linux accessibility, portals and keyring integration. |
| `zvariant 5.15.1` — [RUSTSEC-2026-0370](https://rustsec.org/advisories/RUSTSEC-2026-0370) | Same Linux stack, including `zbus 5.19.0`, its macros, AT-SPI and `oo7`. | Follow the advisory's move to `zbus::wire`; consumers of GVariant need `zgvariant`. This requires consumer API changes, not a forced same-crate version bump. |
| `zvariant_derive 5.15.1` — [RUSTSEC-2026-0372](https://rustsec.org/advisories/RUSTSEC-2026-0372) | Transitive derive macros used by the same `zvariant 5.15.1` consumers. | Migrate their derives with the zbus 6 API update and repeat the Linux integration checks. |

These are tracked migration needs, not completed fixes. For a dependency update,
re-run the inverse tree on the new lockfile, refresh credits, and run the affected
platform gates. A passing vulnerability audit does not close an unmaintained
advisory. Keep image/codec and GPUI feature changes under review because they can
change which portions of the lockfile are actually built.

The captured Rust audit log also warned about yanked versions while installing
the pinned `cargo-audit 0.23.0` tool. Those lines precede the application's
lockfile scan and belong to that tool's installation graph; they must not be
mistaken for findings about Cinlum's locked packages.

## Reconciled license metadata gaps

The captured dependency-review log could not detect licenses for three packages.
Their exact cached Cargo manifests agree with the committed
[Rust inventory](../licenses/rust-dependencies.json), and the existing notice
files match the SHA-256 values in that inventory:

| Package | Recorded license | Preserved evidence |
| --- | --- | --- |
| `gpui-pre-d3d11 0.3.16` | Apache-2.0 | [Zed's copyright and Apache text](../licenses/rust/gpui-pre-d3d11-0.3.16/LICENSE-APACHE), preserved from the exact published package. |
| `uniffi_parse_rs 0.33.0` | MPL-2.0 | [Mozilla license text](../licenses/upstream/uniffi_parse_rs-0.33.0/LICENSE), recovered from UniFFI revision `98a29231317036ab3c228a8e4c05b88e40d6e439`; the URL and hash are recorded in [upstream sources](../licenses/upstream-sources.json). |
| `velorra 0.3.0` | GPL-3.0-only | Pinned source revision `b4a292ec669583d6a643e47f16d1c6d056979ee8`, [project copyright](../licenses/rust/velorra-0.3.0/COPYRIGHT), [GPL text](../licenses/rust/velorra-0.3.0/LICENSE), and [original third-party notices](../licenses/rust/velorra-0.3.0/THIRD_PARTY_NOTICES.md). |

This reconciles these three metadata gaps for the recorded versions. It does not
add license exclusions or grant new licenses. Dependency review remains enabled;
the existing `python3 scripts/credits.py --check` gate continues to verify the
complete source/notice inventory. The action has no configured license
allow-list, so its successful result must not be described as a complete GPL
compatibility assessment.

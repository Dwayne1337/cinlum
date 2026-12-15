# CodeRabbit reviews

Cinlum uses [CodeRabbit](https://www.coderabbit.ai/oss) for automatic pull-request
reviews alongside the required GitHub Actions checks. The repository policy is
[`.coderabbit.yaml`](../.coderabbit.yaml), using the supported
[V2 configuration schema](https://coderabbit.ai/integrations/schema.v2.json).
CodeRabbit is a hosted development service, not an application dependency.

The approach is inspired by
[T3 Code's configuration at `103f224`](https://github.com/pingdotgg/t3code/blob/103f22442cd8c9c3d5eec3b5b74547450c584a48/.coderabbit.config.ts):
automatic reviews, limited summary noise, and repository documentation applied
to the relevant paths. Cinlum's configuration is independently written for its
Rust, Swift and Kotlin code, native playback, release process, and contributor
policy. T3's TypeScript/Effect-specific rules and author approval exceptions do
not apply here.

## What runs

Ready-for-review PRs targeting any branch are eligible for an assertive review.
Each new push requests an incremental review, with no configured commit-count
auto-pause. Drafts wait until they are marked ready. No vouch label is required;
`vouch:*`, size and takeover labels remain owned by
[Cinlum's triage workflows](TRIAGE.md).

Reviews include changed-file context, related local issues/PRs, review effort,
and the available static-analysis integrations: Clippy, SwiftLint, Detekt, Ruff,
ShellCheck, actionlint, zizmor, YAML/Markdown checks, secret detection, Semgrep,
OSV Scanner, and GitHub check results. Enabled integrations still depend on
CodeRabbit's support for the changed files, environment and current plan. They
do not replace [native builds and tests](CI.md). CodeRabbit
[skips its own Clippy run](https://docs.coderabbit.ai/tools/clippy) when Clippy
already runs in GitHub workflows, as it does in Cinlum's required CI.

Findings and explicit review details stay visible. A successful CodeRabbit
status alone does **not** prove that the entire PR was reviewed: rate limits,
file limits and other skips can still finish without a failed status. Check
the latest reviewed commit, skipped-file details, and actual review outcome
before relying on it. Review errors are configured to report failure.

Automatic approvals, author approval commands, automatic label/reviewer
assignment, Agent fixes, CI fixes, generated test commits, conflict-resolution
commits, custom recipes and post-merge actions are disabled. Automatic issue
planning and cross-repository linking are also disabled. The bot may explain
findings in chat; maintainers decide how to fix them and whether to merge.

## Free OSS behavior and manual requests

CodeRabbit advertises free PR reviews for public open-source repositories, but
[plan limits](https://docs.coderabbit.ai/management/plans) still apply. In
particular, public repositories with fewer than **10 stars** may need an
explicit review request even when automatic review is enabled. Hourly limits,
file limits and feature availability depend on the active account and can
change. The documented OSS file allowance is currently 100–300 files; a
separate 500-selected-file ceiling was observed on Cinlum's initial review.
Being below 300 is useful preparation, not a guarantee of review eligibility.

If the bot is installed but reports a manual trigger or a skipped initial
review, leave one of these comments on the pull request:

```text
@coderabbitai review
```

This requests the latest changes. To request all changes in the PR, use:

```text
@coderabbitai full review
```

The bot's review-status comment can also offer **Trigger review**. Read its
response before retrying; repeated requests do not remove plan limits.

`enable_free_tier: true` enables available free-tier functionality. It is **not
a spending cap**, a plan change, or a guarantee that every account action is
free. Paid subscriptions, Carrots, overages and account-level integrations must
be managed separately in CodeRabbit's dashboard. This file does not purchase
or authorize them.

## Review scope and generated files

The repository adds seven narrow exclusion groups to CodeRabbit's built-in
filters:

| Paths | Reason |
| --- | --- |
| `licenses/rust/**` | Verbatim license/copyright copies from locked Rust packages |
| `licenses/upstream/**` | Recovered verbatim upstream notice copies |
| `licenses/android/{notices,poms}/**` | Generated archived notices and POM attribution copies |
| `licenses/assets/**` | Verbatim bundled font/shader notice copies |
| `assets/*.{png,ico}` | Binary artwork outputs |
| `assets/typography/res/font/*.ttf` | Binary font assets |
| `apps/apple/**/Assets.xcassets/**/*.png` | Binary app artwork outputs |

These are review filters, not packaging exclusions or permission to delete
notices. The [license inventory checks](../licenses/README.md) still verify
the copied material. The archived Android POMs are attribution snapshots,
not the active Gradle build manifests.

CodeRabbit's [built-in exclusions](https://docs.coderabbit.ai/pr-reviews/which-files)
also skip `*.lock` and SVG files. The exact positive patterns `**/*.lock` and
`**/*.svg` remove those two defaults, keeping `Cargo.lock` and editable Cinlum
artwork in review. These exact overrides do not create an allowlist. Narrower
patterns such as `Cargo.lock` leave the built-in exclusion active and restrict
review to the positive patterns, so do not substitute them. The current Gradle
`gradle.lockfile` already matches none of the published default lock patterns.

Every application and test source file, shader, build/release script, workflow,
dependency manifest and lockfile remains eligible. So do all provenance JSON
files, immutable source URLs and hashes, `licenses/credits-header.md`,
`CREDITS.md`, `THIRD_PARTY_NOTICES.md`, and license/source policy documentation.
Do not broaden exclusions to application source to work around a service limit;
split future large changes into coherent PRs when necessary.

For the initial PR at configuration commit
`031ff3c9b798b81feeca7cd9615600cf1397fac8`, the Git diff against
`066ac1e1832cbed3dabfedde13bdb27f57579a4b` contains 1,861 paths. Applying the
seven repository exclusion groups with `minimatch` 11.0.13 leaves **297** paths.
Applying the 151 published built-in patterns as well, with the exact lock/SVG
overrides above, leaves **296**: the additional skipped file is the binary
`apps/android/gradle/wrapper/gradle-wrapper.jar`. Its wrapper properties and
scripts remain included. Matching is case-insensitive and includes dotfiles.
These are path-filter counts, not a guarantee that every selected file receives
review feedback; check CodeRabbit's actual review scope and service limits.

## Installation, configuration and security scans

The GitHub App needs repository access and reviews enabled in CodeRabbit's
dashboard. Repository files override corresponding dashboard settings. For
production policy, use **Configuration source: Default branch** in the
repository settings, turn **Allow configuration changes from trusted PRs**
**off**, and protect config changes through review. That exception is on by
default even with Default branch selected; leaving it on lets a trusted
same-repository PR that changes the configuration use its proposed policy
before merge. CodeRabbit's
[configuration-source rules](https://docs.coderabbit.ai/configuration/branch)
define trusted authors and separate handling for forks. Check the configuration
shown in each review rather than assuming a proposed file is already active.

PR review and [Security Deep Scan](https://docs.coderabbit.ai/security/deep-scan)
are separate operations. This configuration does not schedule or trigger Deep
Scan, paid Verify, runtime vulnerability reproduction, or remediation agents.
An explicitly requested static scan still needs the account's live free
allowance and overage settings checked before it starts; a displayed credit
balance is not an unlimited spending authorization. Recheck the allowance
before another scan rather than assuming a previous balance still applies.

When editing this configuration, validate it against the current official
schema and recheck the selected file count. Settings and limits are documented
in CodeRabbit's [configuration reference](https://docs.coderabbit.ai/reference/configuration)
and [OSS page](https://www.coderabbit.ai/oss).

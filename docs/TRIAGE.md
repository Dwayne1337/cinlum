# Pull-request triage and contributor trust

Cinlum uses T3 Code's public PR-size and vouch conventions, with a maintainer
takeover queue and decisions routed to **Dwayne1337**. The reviewed label
definitions live in [.github/labels.json](../.github/labels.json).
[CONTRIBUTING.md](../CONTRIBUTING.md) remains the contribution policy.

## Automatic PR size

Every open PR receives exactly one size label:

| Label | Effective additions + deletions |
| --- | ---: |
| `size:XS` | 0–9 |
| `size:S` | 10–29 |
| `size:M` | 30–99 |
| `size:L` | 100–499 |
| `size:XL` | 500–999 |
| `size:XXL` | 1,000 or more |

The calculation uses the PR's three-dot Git diff against its base, ignoring
whitespace-only changes and hunks that change only blank lines. Git counts
blank lines within a hunk that also changes text. Binary entries contribute zero.
A mixed PR excludes test-file changes; a test-only PR counts its tests.
Lockfiles, generated files, notices, and documentation otherwise count normally.

Test recognition includes T3's test directories and `.test.`, `.spec.`,
`.browser.`, and `.integration.` filenames, plus Cinlum's Android test source
sets and Apple test files/directories. Rust integration-test directories and
standalone `*_test.rs`/`*_tests.rs` files count as tests; tests embedded inside
an ordinary production Rust source file count with that
file. This is a review-size indicator, not an estimate of correctness or effort.

Size is refreshed when a PR opens, reopens, changes its head or base, or changes
draft status. Each branch push also refreshes open PRs targeting that branch.
Sizing starts once the workflow and helper are installed on the default
branch. Before that, a push introducing both files on a work branch reports
a notice. The job never runs the work branch's copy of the helper.
A maintainer can run the **PR Size** workflow from the Actions tab
with `pr_number: 0` to refresh every open PR, or specify one PR number. Labels
are replaced only within the size family; bug,
feature, dependency, and other labels are preserved.

## Vouched contributors

[.github/VOUCHED.td](../.github/VOUCHED.td) is the reviewed trust registry.
Only the file from a frozen revision of the repository's **default branch** is
used. A contributor editing the file in their PR cannot grant themselves trust.

| Label | Meaning |
| --- | --- |
| `vouch:trusted` | A GitHub bot, a collaborator with write/admin access, or a vouched contributor |
| `vouch:unvouched` | No matching trust entry or elevated repository permission |
| `vouch:denounced` | An explicit negative entry for a contributor without the preceding privileges |

The resolution order matches vouch: bot, then write/admin collaborator, then the
registry. A negative entry does not override a bot or write-capable collaborator;
repository permissions must be removed separately if that is intended.

The interoperable registry format is:

~~~text
# Keep entries alphabetically sorted. These are illustrative accounts.
github:trusted-contributor
-github:blocked-contributor reason
~~~

Submit a PR to change the real registry. Dwayne owns the policy and workflow
files through CODEOWNERS. CODEOWNERS requests the owner's review where applicable;
repository branch rules determine which approvals GitHub actually requires.
It does not let the author approve their own PR.

A PR update refreshes its classification. A main-branch registry/policy change
rechecks open PRs; a maintainer can also run **PR Vouch** manually with
`pr_number: 0` for all open PRs or a specific PR number. Anyone can post
`/recheck-vouch` on its own comment line in a PR to request a refresh of the existing trusted policy.
There is no comment command that grants trust or directly rewrites main.

Unvouched contributors can open PRs and run ordinary CI. A trust label does not
approve a PR, close it, skip tests, expose signing secrets, or grant merge
permissions. A denouncement is visible for maintainer review; it is not an
automatic account ban or an automatic PR closure. Missing or malformed trusted
policy fails the metadata check rather than silently inventing trust.

## Takeover and Dwayne routing

A takeover means a maintainer continues an existing contribution. It preserves
the contributor's authorship and credit while finishing the work.

Use the **Labels** control in the PR sidebar:

| Label | Maintainer action / meaning |
| --- | --- |
| `takeover` | Put the PR in the continuation queue; work has not necessarily started |
| `takeover:in-progress` | A maintainer has started continuing the PR |
| `takeover:blocked` | Record the blocker and next step in the PR description |
| `takeover:needs-dwayne` | A takeover decision needs Dwayne; assign the PR to Dwayne1337 |
| `takeover:ready` | Work is ready for Dwayne's review and merge after required checks |
| `needs-dwayne` | Route any issue or PR needing a maintainer decision to Dwayne1337 |

Adding a takeover status keeps the `takeover` umbrella label and removes other
takeover statuses. If multiple state changes arrive close together, the latest
label event in GitHub's live history wins. Removing the umbrella label cancels
the takeover and clears its statuses. Removing just the active status returns
the PR to the queue. Takeover statuses apply to PRs; the general
`needs-dwayne` label also works on issues.

Routing adds Dwayne as an assignee while preserving other assignees. It does not
request a self-review on his own PRs. Remove a decision label when its question
is resolved. Assignees remain until a maintainer changes them, preserving the
record of responsibility. The general and takeover-specific decision labels
are independent, so resolving one does not erase another outstanding question.

The **Maintainer triage** workflow can reconcile one issue/PR number or every
open triage item. It also synchronizes label descriptions and colors after
changes to the catalog. Reopening an item reconciles its current labels and
assignees. Both catalog and item writers use the original
`cinlum-maintainer-triage` queue. This lets a previous version finish any
pending label removal before the next writer checks for a requeue. Catalog
synchronization reads and validates the current default branch’s label
definitions while holding the same lock.
This also applies to reruns that include this helper. If the read or
validation fails, the job stops before changing any definitions. Each issue or PR
has its own reconciliation job, so pending PR refreshes cannot replace an
issue-routing job. After each label change, the workflow reads the current
decision again. If cleanup removed a newly
reapplied status, the next pass restores it unless a later decision supersedes
it. A full retry checks every open PR, including those with no remaining
triage labels. If routing changes during assignment, review the reported
conflict manually. The workflow preserves independent assignments.
Existing unrelated labels are never deleted.

### Continuing a contribution

1. Read the original PR and make the continuation scope clear in its description.
2. Keep the original commits and author identities. Add fixes as new commits.
   Continue on the contributor's branch only with permission to do so.
3. If a replacement PR is necessary, link the original and retain the original
   commits or appropriate `Co-authored-by` trailers.
4. Verify the resulting behavior and the required CI on the actual final commit.
5. Before a squash merge, preserve contributor credit in its commit message and
   the release-note attribution.

A label organizes the queue; it does not itself start an agent, edit code, or
merge a PR. T3's public repository supplies the label conventions, but its
takeover/landing service is not published there. Cinlum therefore implements the
visible states and routing explicitly. `takeover:ready` means ready for review;
normal merge permissions and required checks remain authoritative.

## Dependency updates

Dependabot has weekly version-update schedules for:

| Ecosystem | Directory | Labels |
| --- | --- | --- |
| Cargo | `/` | `dependencies`, `rust` |
| GitHub Actions | `/` | `dependencies`, `github_actions` |
| Gradle / Android | `/apps/android` | `dependencies`, `java` |

Minor/patch version updates are grouped per ecosystem; major updates remain
separate. Each ecosystem permits five open version-update PRs. Security updates
are independent of these version-update groups. No dependency PR is automatically
approved or merged.

The schedules become active when `.github/dependabot.yml` reaches default
`main`. Repository **Dependabot alerts** and **Dependabot security updates**
must also be enabled in **Settings → Advanced Security** (or GitHub's current
equivalent security settings page). Both settings are separate from the YAML.

Gradle alert coverage requires dependency submission. **Android dependency
graph** publishes the exact committed Maven inventory only after successful
scheduled nightly checks or a successful manual CI run for the current main SHA. The helper validates the inventory
against all three recorded Gradle classpaths and includes runtime and test-only
packages. The snapshot reports known versions and scope; it does not invent
direct/transitive edges that the inventory does not contain. If main advances,
an older completion cannot replace its graph. Dispatching the graph workflow directly requires
a successful manual CI run for that exact current main commit.

Dependabot can propose supported fixes; not every transitive Gradle issue can
be fixed automatically. The independent RustSec and Android OSV checks continue
to run on PRs and weekly. The Apple MPVKit revision in `project.yml` needs a
reviewed manual update: the archived MPVKit `Package.swift` under `licenses/`
is provenance, not a live Swift package manifest for Dependabot to rewrite.

### Reviewing dependency PRs

For a Rust update, refresh notices with:

~~~bash
python3 scripts/credits.py --write
~~~

For an Android update:

~~~bash
python3 scripts/android-credits.py --write --write-locks
python3 scripts/credits.py --write
python3 scripts/android-source.py --check
~~~

If the source check reports changed runtime components, refresh and verify their
pinned source-bundle provenance as documented under `licenses/`. An Actions
update also requires regenerating credits so the recorded action revision stays
current. Commit these changes to the dependency PR and let the existing CI
verify them. The write-token metadata workflows never run dependency PR build
scripts to regenerate files.

Read [dependency health](dependency-health.md) for Scorecard interpretation and
the initial dependency-maintenance follow-ups. A low upstream Scorecard is not
silently suppressed, and a passing known-vulnerability scan is not a guarantee
that every dependency is risk-free.

## Automation boundary and activation

Automatic event handling starts after these workflows and policy files are
merged into the default branch. Before that, labels can be created and applied
manually, but adding a workflow only on a feature branch does not deploy its
default-branch event handlers.

GitHub restricts `pull_request_target` on public repositories by default.
**PR metadata event** listens for PR changes with no token permissions or
checkout. GitHub reads this workflow from the proposed merge. A PR that
renames, removes or changes it can delay its own refresh, as can a merge
conflict. The manual and daily workflows run independently on the default
branch. To refresh immediately, run **PR Size** and **PR Vouch** with the
PR number in `pr_number`, and **Maintainer triage** with it in `number`.

**PR Size** and **PR Vouch** process every notification. Reopens and changes
to `takeover`, `takeover:*` or `needs-dwayne` also request **Maintainer triage**.
Triage skips the fixed run title `PR metadata only` so routine edits and
pushes stay out of the shared queue. Missing or unfamiliar titles still
request triage. The title is an untrusted scheduling hint. It cannot select
an item, set a label or assign a maintainer.

The requested workflows independently read current PRs from the repository API.
They match the head repository, branch and commit, including for fork runs
where GitHub omits the associated PR number. An outdated notification for a
superseded commit cannot select the new head.

A read-only job resolves matching item numbers before any writer is queued.
If a page of open PRs fails to load during a notification, matches from
earlier pages still proceed. **Report incomplete PR discovery** marks that
run failed. Choose **Re-run all jobs** to repeat the scan. Rerunning only
the failed report reuses the original scan. A manual refresh with a specific
PR number bypasses the listing.

If several PRs share a head, each gets a separate job. Size, Vouch and triage
each serialize writes by item number across event, manual and scheduled runs.
A newer pending refresh for the same item and label family can replace an older
pending refresh. Active writers finish and read current state under the lock.
For a triage notification, every matching PR enters the queue, even when
its labels already look correct.
The numbered job combines repeated requests for that item before calling
the single-item workflow. Only one call per item can enter the shared writer
queue at a time. This serializes triage writes across items during rollout,
normal operation and reverts. Size and Vouch keep independent queues.

An earlier writer may still be removing a label that a maintainer just
reapplied. The single-item workflow holds the shared lock from its first
read through the final recheck. A read failure or ambiguous
takeover history fails that PR’s job while the other jobs continue. Check
the failed item numbers and retry them individually with **Maintainer triage**.

GitHub allows 256 jobs per matrix. If a refresh exceeds this limit, selection
fails before item writes or catalog synchronization. Run single-item
refreshes for the affected numbers. A targeted **Maintainer triage** dispatch
also synchronizes the catalog. Retrying the same oversized sweep will fail
again until the number of targets drops.

Each workflow also runs daily to catch missed events, including a routing
notification superseded by a new commit before head verification.
Issue routing still listens directly for issue label and reopen events.

The metadata jobs run reviewed default-branch scripts with only the permissions
needed for labels and assignment. Each run uses the helper revision that shipped
with its workflow. For a push to another branch, the Size selector checks out
the default branch and passes that exact commit to its writers. A revert
therefore leaves queued jobs using compatible helpers. Cancel outstanding
runs before reverting if their behavior must stop, then refresh affected items.
Writers still read current item state and Vouch still resolves the registry
from the live default branch. PR commits are passive Git objects for the
size calculation. Contributor code, artifacts, and trust-list edits are never
executed by these write-token jobs. Application CI and release/signing permissions
remain separate.

The policy sources and their preserved MIT notices are listed in
[CREDITS.md](../CREDITS.md#contributor-workflow-references).

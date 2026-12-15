# Contributing to Cinlum

Thank you for helping improve Cinlum. Platform fixes, accessibility improvements, documentation, tests, and reproducible bug reports are useful contributions.

## Before opening a change

Check existing issues and pull requests. For a substantial feature, explain the user problem and intended platforms in an issue first. Features are not automatically identical on desktop, Apple, and Android.

Make a branch and open a pull request targeting main. Keep changes focused, describe the resulting behavior, and include the checks you ran. All changes to main go through review. Never commit signing material, server tokens, personal databases, or private network configuration.

## Start a feature branch

`main` is the persistent development branch. Start each independent change from the latest main:

~~~bash
git switch main
git pull --ff-only origin main
git switch -c feat/my-change
~~~

Make and commit your changes on that feature branch, push it, and open a pull request with **base: main** and **compare: feat/my-change**. After the PR is merged, delete the feature branch and start the next change from the updated main.

Nightly and stable are release channels identified by tags; they do not need separate development branches. Merging a PR makes its changes eligible for a nightly. A maintainer later promotes a tested nightly's exact commit to stable.

## Build and test

Follow [BUILDING.md](docs/BUILDING.md). Use the pinned Rust toolchain and committed dependency locks. Run relevant unit/integration tests, format Rust, and verify versions and credits. CI runs the supported platform matrix; a passing compile is not a substitute for native app tests.

When fixing a behavior bug, prefer a regression test that fails for the actual bug. Use generated fixtures and local mock servers. Tests must not require a contributor's Plex, Jellyfin, or Emby account.

## Licensing and attribution

Contributions to the application are under GPL-3.0-only. You must have the right to contribute the code or assets. Preserve existing copyright and license notices and document new third-party components in CREDITS.md and the generated inventories. Do not copy upstream logos, product registrations, or credentials into the project.

## Bug reports

Include the app version/channel, operating system and architecture, server type/version where relevant, expected behavior, actual behavior, and reproduction steps. Screenshots and short logs help when they contain no sensitive information.

Remove tokens, passwords, private server addresses, user identifiers, and private media metadata before sharing logs. Report security issues through [SECURITY.md](SECURITY.md).

## Review and releases

PRs receive an automatic `size:XS` through `size:XXL` label and a `vouch:*`
classification. New, unvouched contributors are welcome; these labels do not
replace review or CI. Maintainers use `takeover:*` to continue a contribution
while preserving its author's credit, and `needs-dwayne` to route a decision to
Dwayne. The [triage guide](docs/TRIAGE.md) explains the exact size rules, trust
list, label transitions, and Dependabot update process.

CodeRabbit adds automated review alongside the required platform checks. Its
[review guide](docs/CODERABBIT.md) explains the reviewed paths, manual review
commands, free OSS limits, and how the protected review policy is configured.

The [release guide](docs/RELEASING.md) documents automatic/manual nightlies from main, promotion of a tested nightly to stable, version changes, source information, and signing. Clear PR titles and feature/fix/documentation labels become release notes, with authors credited automatically. A pull request should not create a release tag or publish artifacts.

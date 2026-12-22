---
name: release
description: Use this skill when the user says to cut, ship, publish, or create a new release of hear.
allowed-tools: Bash, Read, Write, Edit
---

# Release hear

Pushing a version tag publishes: GitHub Actions builds five archives, creates the
GitHub Release and publishes `@amxv/hear` to npm. Neither can be taken back
completely, so tag only when the user asked for this release.

`Cargo.toml` owns the version, `docs/src/content/docs/changelog.md` the release
notes and `dist-workspace.toml` the artifacts. There is no other way of publishing:
no install script, no crates.io.

For the first release, settle everything under "Before the first release" in
`CONTRIBUTORS.md` before you go on.

## 1. Look at the state

```bash
git status --short --branch
git fetch origin --tags
git tag --sort=-version:refname | head -n 10
gh release list --limit 10
git log --oneline --decorate -n 30
```

Read the changes since the last release tag. Release from `main`, clean and equal
to `origin/main`.

## 2. Choose the version

Use the version the user named. Otherwise take the smallest that fits what users
notice: before 1.0.0 a minor one for breaking changes and a patch one for the rest,
afterwards ordinary SemVer. The JSON contract, exit statuses and options are part of
the interface. Never reuse a tag, a release or an npm version.

Set `package.version` in `Cargo.toml` and run `cargo check` once without `--locked`,
so that `Cargo.lock` follows. On a Mac do that through boatparty.

## 3. Write the changelog

Rename "Unreleased" to the version and date, newest first. Say what changed for
users, together where it belongs together. Leave out refactors. A release without a
visible change says so.

## 4. Validate

```bash
just check
just linux-smoke
just docs-install
just docs-test
just docs-check
dist plan
dist generate --check
git diff --check
```

`AGENTS.md` says where each of them runs and which live tests a Mac needs. `dist plan`
must list five archives with checksums, the npm package and no install script.

Update `docs/src/content/docs/support.md` if something new was tested or stopped
working. Confirm that the npm secret exists:

```bash
gh secret list --json name --jq 'any(.[]; .name == "NPM_TOKEN")'
```

If it is missing, stop and ask the user to store it. Never ask for its value.

## 5. Commit and tag

Commit the version, lock file and changelog, push, and confirm that this commit is
the one to release and that its CI is green. Then:

```bash
just release-tag VERSION
gh run list --workflow release.yml --limit 5
gh run watch RUN_ID --exit-status
```

The recipe refuses a version that is not the one in `Cargo.toml`. If the run fails,
fix the cause and run the same workflow again. Do not make another tag for it.

## 6. Verify what was published

```bash
artifacts="$(mktemp -d)"
gh release download vVERSION --dir "$artifacts"
python3 scripts/check_release.py "$artifacts"
gh attestation verify "$artifacts/hear-x86_64-unknown-linux-gnu.tar.xz" --repo amxv/hear
npm view @amxv/hear version dist-tags.latest --json
```

Install the npm package into an empty prefix on Linux and on a Mac, run
`hear --version`, and run `scripts/test-host/workflow.py` with the program from the
archive.

## 7. Report

The version, tag and commit, what changed for users, the results of the checks and of
the release run, the release URL, the npm version, and which systems nobody tried.

# Release

Releases are manual: FAZuH runs the Release workflow by hand (Actions ->
Release -> Run workflow) from `main` and chooses the bump (`patch`, `minor`
or `major`). A dispatch from any other ref does nothing. There is no push
trigger and no `release` branch.

The workflow runs the repository's CI (`.github/workflows/ci.yml`, which must
declare `on: workflow_call`) first; a failure stops the release. It then:

1. computes the next `vX.Y.Z` tag and changelog from the commits since the
   last `v*` tag, bumped by the chosen input;
2. bumps the Cargo workspace version with `scripts/version.py bump X.Y.Z`
   (root `Cargo.toml`, the `zb-*` entries in `Cargo.lock` and
   `crates/cli/tear-model/Cargo.lock`, leaving external dependencies
   untouched) and updates the version files;
3. commits `CHANGELOG.md`, the Cargo files and the version files as
   `chore(release): vX.Y.Z`, tags the commit and checks the tag does not
   exist yet;
4. builds the web frontend and the release `zb` binary from that commit;
5. runs the pre-publish hook (`.github/actions/pre-publish`) from the same
   checkout: checks the tag matches the Cargo version, builds and tests
   `ghcr.io/fazuh/zubug-serve:<version>`, `ghcr.io/fazuh/zubug-board:<version>`,
   `ghcr.io/fazuh/zubug-proxy:<version>`,
   `ghcr.io/fazuh/zubug-huntbrowser:<version>`,
   `ghcr.io/fazuh/zubug-huntbrowser-relay:<version>`,
   `ghcr.io/fazuh/zubug-egress-proxy:<version>` and
   `ghcr.io/fazuh/zubug-login-browser:<version>`, then pushes all seven. Nothing
   of the release is on GitHub yet, so a failure stops the run with no commit,
   tag or GitHub Release published. A new package on GHCR starts private: make
   it public once, by hand, after its first release;
6. pushes only the tag, then publishes the GitHub Release with the
   `zb-linux-x86_64` asset;
7. pushes a `chore/release-vX.Y.Z` branch and opens a PR back to `main` as
   `github-actions[bot]`;
8. posts to Discord when `DISCORD_RELEASE_WEBHOOK_URL` is set.

Steps 7 and 8 are best-effort: a failure there fails the step but not the
release, because the release is already public. The PR step prints a warning
with the manual recovery.

The ruleset rejects direct pushes to `main`, so the release commit reaches
`main` through that PR. Merge it with a merge commit: a squash or rebase
leaves the tagged commit out of `main`'s history, and the next release refuses
to start while the latest tag is not reachable from `main`. The same guard
blocks a second dispatch while the release PR is still open.

When the computed changelog is empty, the publish job is skipped: no image is
built or pushed and nothing is published. There is no dry-run input.

### Recovering a failed run

A failure before the tag is pushed (binary build, image build or test, image
push) publishes no commit, tag or GitHub Release. Re-run the failed job after
a transient error; after a fix on `main`, dispatch again. A failed image or tag
push can leave `<version>` images in GHCR without a release (pullable if the
package is public). The next run for that version builds again and overwrites
those tags.

If publishing the GitHub Release fails after the tag is pushed, the tag and
the images exist and `main` is unchanged. Re-running does not recover,
because the guard sees the unreleased tag and stops before any image is
pushed: delete the tag and the `chore/release-vX.Y.Z` branch if it was
pushed, then dispatch again.

If opening the release PR or posting to Discord fails, the step shows failed
and the run still succeeds, because the release is already public. The PR
step prints a warning with the manual recovery. Open the release PR by hand
from `chore/release-vX.Y.Z`, or from the tag if the branch was not pushed.

## Running a release

Only a login in `RELEASE_ACTORS` (top of `.github/workflows/_release.yml`,
currently `FAZuH`) may dispatch or re-run the workflow. The check reads
`github.triggering_actor` at the start of both the preview and publish jobs
(so a partial re-run is covered too) and fails with a clear error otherwise.
Agents never dispatch this workflow from their own accounts: they use FAZuH's
`gh` login, so the actor check cannot stop an agent acting as FAZuH.

After the run, open the release PR. It is opened by `github-actions[bot]`, so
GitHub holds its `pull_request` CI run in `action_required` (runs for PRs
created with `GITHUB_TOKEN` wait for a write-access user to approve). Find
the run and approve it:

```sh
gh run list --repo <owner>/<repo> --branch chore/release-vX.Y.Z --event pull_request --status action_required --json databaseId
gh api --method POST repos/<owner>/<repo>/actions/runs/<run-id>/approve
```

`gh run approve` does not exist; pressing **Approve workflows to run** on the
PR is the UI equivalent. Wait for the required checks, then approve the PR
and merge it with a merge commit.

Agent Board creates one review task per PR commit; if the release PR (opened
by `github-actions[bot]`) has no `review` task, create one by hand in channel
`review` before merging with a merge commit.

`release-preview.cjs` without `--bump` uses `.github/.config.cjs` `whatBump`
instead: a `chore!(minor)` commit makes a minor release, `chore!(major)` a
major one, and everything else is a patch. The preview script is documented in
`docs/dev/commit-changelog.md`.

## CI on release commits

The release commit only changes generated files: `CHANGELOG.md`, the
`manifest.json` version stamp when present, a deleted `version.json`, the
paths listed in `.github/version-files`, and the Cargo workspace version bump
(`Cargo.toml` `[workspace.package].version` and the matching workspace package
versions in every changed `Cargo.lock`). To avoid running the full CI three
times per release (the release workflow's `tests` job on pre-release `main`,
the release PR, and the push to `main` after the merge), `ci.yml` detects a
generated-only diff and skips its five test jobs. A job skipped by `if:`
reports success, so the required checks still satisfy the ruleset on the
release PR; the workflow itself must still start (a workflow skipped by a path
filter leaves required checks pending). The release workflow's `tests` job
calls `ci.yml` via `workflow_call` and never takes the fast path, so the
pre-release commit always runs full CI.

The helper `release-changes.cjs` prints and writes `generated_only=true` only
when every changed path is release-produced. Any other path, a mode-only edit,
a manifest version-key add/remove, a missing base or head, a merge-base/diff
error, a non-version edit in a listed file, or a `Cargo.toml`/lock edit that is
not exactly the workspace version bump reports `false`. The helper runs from
the trusted base (PR base SHA) or before (push before SHA) commit, not the PR
checkout, so a PR that edits the helper cannot make its own tests skip; if the
helper is missing or the detection fails there, the step reports
`generated_only=false` and the tests run.

`ci.yml` runs on `pull_request`, on pushes to `main`, and as `workflow_call`.
It has a `changes` job (`Detect Release Changes`) and every test job keeps its
required name and is gated on it:

```yaml
  changes:
    name: Detect Release Changes
    runs-on: ubuntu-latest
    permissions:
      contents: read
    outputs:
      generated_only: ${{ steps.detect.outputs.generated_only }}
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - id: detect
        env:
          EVENT: ${{ github.event_name }}
          BASE_PR: ${{ github.event.pull_request.base.sha }}
          BEFORE: ${{ github.event.before }}
          HEAD: ${{ github.sha }}
        run: |
          if [ "$EVENT" != "pull_request" ] && [ "$EVENT" != "push" ]; then
            echo "generated_only=false" >> "$GITHUB_OUTPUT"
            echo "event $EVENT: running full CI"
            exit 0
          fi
          if [ "$EVENT" = "pull_request" ]; then
            BASE="$BASE_PR"
          else
            BASE="$BEFORE"
          fi
          trusted="$(mktemp -d)"
          if [ -z "$BASE" ] || ! git cat-file -e "${BASE}^{commit}" 2>/dev/null \
            || ! git show "$BASE:.github/scripts/release-changes.cjs" > "$trusted/release-changes.cjs" 2>/dev/null \
            || ! git show "$BASE:.github/scripts/version-files.cjs" > "$trusted/version-files.cjs" 2>/dev/null; then
            echo "generated_only=false" >> "$GITHUB_OUTPUT"
            echo "trusted helper not available at $BASE: running full CI"
            exit 0
          fi
          detect() {
            if [ "$EVENT" = "pull_request" ]; then
              node "$trusted/release-changes.cjs" --root "$GITHUB_WORKSPACE" --base "$BASE" --head "$HEAD" --github-output "$GITHUB_OUTPUT"
            else
              node "$trusted/release-changes.cjs" --root "$GITHUB_WORKSPACE" --base "$BASE" --head "$HEAD" --direct --github-output "$GITHUB_OUTPUT"
            fi
          }
          if ! detect; then
            echo "generated_only=false" >> "$GITHUB_OUTPUT"
            echo "release-changes failed: running full CI"
            exit 0
          fi

  # each test job keeps its required name and gains:
  version-guard:
    needs: changes
    if: ${{ always() && (needs.changes.result != 'success' || needs.changes.outputs.generated_only != 'true') }}
```

The PR diff uses `merge-base(base, head)..head`; the push diff uses
`--direct` (`before..head`), so a non-fast-forward push compares the old and
new trees as they are. The fail-closed `always()` condition runs the tests
whenever the `changes` job failed, was skipped, or did not report
`generated_only=true`; a generated-only diff skips the job and reports success
for its required context.

## Version files

Some files outside the package manifests also carry a version string. A
repository opts in by listing them in `.github/version-files`, one
repo-relative path per line. Blank lines and lines starting with `#` are
ignored, duplicates collapse, and absolute paths or paths outside the
repository are rejected. A listed file that does not exist is an error. A
repository without the list is unaffected, so migration is gradual.

```sh
# .github/version-files
compose.yaml
README.md
fixtures/version.sh
src/version.ts
```

A line containing `x-release-version` has one semver token replaced with the
release version, normalized without a leading `v`. The last semver token
before the marker wins; if there is none before it, the first one after it is
used. A marked line with no semver token is an error. Examples:

```yaml
image: registry.example/app:1.0.0 # x-release-version
```

```markdown
Current release: 1.0.0 <!-- x-release-version -->
```

```sh
VERSION="1.0.0" # x-release-version
```

```ts
export const VERSION = "1.0.0"; // x-release-version
```

The release workflow runs `--write` with `--paths-output` pointing at a
temporary paths file, then stages every path it lists with the release commit:

```sh
node .github/scripts/version-files.cjs --write --version 1.2.3 --paths-output "$RUNNER_TEMP/version-files.txt"
if [ -s "$RUNNER_TEMP/version-files.txt" ]; then
  while IFS= read -r f; do git add -- "$f"; done < "$RUNNER_TEMP/version-files.txt"
fi
```

`--check` never writes and lists each stale `file:line` as `old -> new`
with exit 1, for CI:

```sh
node .github/scripts/version-files.cjs --check --version 1.2.3
```

Both modes default to the current directory as root and
`.github/version-files` as the list; `--root <dir>` and `--list <path>`
override them. `--paths-output <file>` writes the resolved repo-relative
paths, one per line in list order (empty when the list is missing). A
missing list prints a notice and exits 0.

## Workflow token

The release uses the workflow `GITHUB_TOKEN` for the tag push, the release
branch and the PR back to `main`. The caller grants `contents: write` and
`pull-requests: write`; the publish job requests the same. Both also have
`packages: write`, which the pre-publish hook uses to push the images to GHCR;
the other jobs have `contents: read`. The repository
must allow Actions to create pull requests: Settings -> Actions -> General ->
Workflow permissions -> **Allow GitHub Actions to create and approve pull
requests** on (`can_approve_pull_request_reviews: true`), with the default
workflow permissions left at **Read repository contents and packages
permissions** (`read`). The API equivalent:

```sh
printf '%s' '{"default_workflow_permissions":"read","can_approve_pull_request_reviews":true}' \
  | gh api --method PUT repos/<owner>/<repo>/actions/permissions/workflow --input -
```

The PR is opened by `github-actions[bot]`. Events caused by the workflow token
do not start workflows normally; GitHub holds the PR's `pull_request` run in
`action_required` (runs for PRs created with `GITHUB_TOKEN` wait for a
write-access user to approve) until a write-access user approves it
(`gh api --method POST repos/<owner>/<repo>/actions/runs/<run-id>/approve`;
see Running a release). The ruleset keeps its approval and required checks;
the release PR is reviewed and merged with a merge commit without using the
ruleset bypass. The old `APP_ID` and `APP_PRIVATE_KEY` secrets are not used by
this workflow and stay in the repository.

# Release

The release workflow (`.github/workflows/_release.yml`) builds, publishes and
releases a version. It runs the release preview script for the tag and
changelog body, then commits `CHANGELOG.md`, tags, and pushes the `release`
and `main` branches. The preview script is documented in
`docs/dev/commit-changelog.md`.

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
temporary paths file, then stages every path it lists with the patched
manifests:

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

## ZuBot Jr app token

A protected `main` ruleset rejects pushes from the workflow token. Release
workflows create a GitHub App token instead when the repository has both
secrets:

- `APP_ID` - the App ID. ZuBot Jr is `6260445`.
- `APP_PRIVATE_KEY` - the app private key.

```sh
gh secret set APP_ID --body 6260445
gh secret set APP_PRIVATE_KEY < zubot-jr.private-key.pem
```

The app must be installed on the repository, and its installation must
bypass the ruleset: `actor_id` `6260445`, `actor_type` `Integration`,
`bypass_mode` `always`. Add it through the rulesets API.

Without both secrets the workflow falls back to the workflow token. Pushes
to a protected `main` then fail.

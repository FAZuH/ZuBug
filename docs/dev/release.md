# Release

The release workflow (`.github/workflows/_release.yml`) builds, publishes and
releases a version. It runs the release preview script for the tag and
changelog body, then commits `CHANGELOG.md`, tags, and pushes the `release`
and `main` branches. The preview script is documented in
`docs/dev/commit-changelog.md`.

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

## Binary assets

- `.github/workflows/build.yml` builds on `ubuntu-latest` (Linux x86_64) and
  uploads the artifact `<binary-name>-linux-x86_64`; for zb that is
  `zb-linux-x86_64`. It builds the web frontend (`npm ci && npm run build` in
  `web`) into `crates/cli/web-dist` before `cargo build`, so the binary embeds
  the SPA.
- `release.yml` calls `_release.yml` with `binary-name: zb` and
  `build-binaries: true`. The build job builds
  `--release --all-features --all-targets` and requires the patched manifests
  from `patch-version`.
- Asset names match `install.sh`: `zb-<os>-<arch>` (`linux`/`darwin`,
  `x86_64`/`aarch64`). Only Linux x86_64 is built today; macOS and Windows
  assets do not exist. Releases publish `zb-linux-x86_64` (with the embedded
  web UI); the repository is private, so downloads require GitHub auth (see
  `docs/zb.md`).
- Releasing different code requires bumping the workspace version in
  `Cargo.toml` on `main` first. Then update the `release` branch from `main`
  and push it (the push trigger runs on `release`), or run `workflow_dispatch`
  with `--ref release` so the workflow runs on the updated release branch
  (`version` rejects other refs).
- `publish-changelog` commits `CHANGELOG.md`, tags the release, pushes the
  `release` branch and tag, and syncs the version bump back to `main`.
  `release-github` downloads the build artifacts and uploads
  `zb-linux-x86_64` to the GitHub release.

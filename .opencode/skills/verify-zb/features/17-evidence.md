# Evidence packages: `zb evidence`

An operator packages a finding's `.scratch/evidence/` directory into a deterministic stored-entry zip with a `.sha256` sidecar, and later checks that the zip, sidecar, `SHA256SUMS.txt` and evidence directory still agree. This feature proves both commands and their failure modes.

## Sub-features

- `evidence-package` builds `.scratch/<slug>-evidence.zip` and `.scratch/<slug>-evidence.zip.sha256` from `<finding>/.scratch/evidence/`; prints the sidecar line and byte count; is deterministic across mtimes; refuses a missing evidence directory, newline/CR filenames and links out of the finding. The CLI passes `limit: None` (`crates/core/src/evidence.rs:872-878`), so it has no bundle size cap; only the server's `evidence-zip` route passes `Some(MAX_FILE_BYTES)` (256 MiB, `crates/server/src/review.rs:1071`).
- `evidence-check` verifies the sidecar hash, `SHA256SUMS.txt` against the evidence directory, and rebuilt-bytes equality; exits 0 with `OK: <zip> sha256:<hash> bytes:<n>`; fails on tampered evidence, a stale sidecar, a missing zip, a missing `SHA256SUMS.txt` entry or a legacy deflate entry (naming `zb evidence package <finding>` as the remedy).

## How to get to it (user POV)

- `zb evidence package <finding>`
- `zb evidence check <finding>`

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)` and `scripts/control-zb doctor "$RUN"` passes.
- Seed a finding: `scripts/control-zb zb "$RUN" -- program add hackerone/acme` and `scripts/control-zb zb "$RUN" -- finding new hackerone/acme/leak --title Leak --asset api.acme.com`. Exit code `0` each.
- The finding directory is `$RUN/instance/store/findings/hackerone/acme/leak`.

- **Package.** Create `$RUN/instance/store/findings/hackerone/acme/leak/.scratch/evidence/sub/` and write `a.txt` (`hello`) and `sub/b.txt` (`world!`). Run `scripts/control-zb zb "$RUN" -- evidence package hackerone/acme/leak`. Exit code `0`; stdout contains `bytes: ` and the sidecar line `<sha256>  <zip path>`; `.scratch/leak-evidence.zip` and `.scratch/leak-evidence.zip.sha256` exist; the sidecar's first field equals `sha256sum` of the zip.

- **Deterministic.** Record `sha256sum` of the zip, touch both evidence files to a new mtime, and rerun `evidence package`. Exit code `0`; the zip's sha256 is unchanged.

- **Check.** Run `scripts/control-zb zb "$RUN" -- evidence check hackerone/acme/leak`. Exit code `0`; stdout is `OK: <zip path> sha256:<hash> bytes:<n>` with the same hash and byte count as the package.

- **Tampered evidence.** Change `a.txt` to `tampered` and run `evidence check`. Exit code `1`; stderr mentions `SHA256SUMS` or `stale`. Repackage with `evidence package` and rerun `evidence check`: exit `0`.

- **Stale sidecar.** Overwrite `.scratch/leak-evidence.zip.sha256` with `<64 zeros>  <zip path>`. Run `evidence check`: exit `1`; stderr says `hash mismatch`. Repackage and check again: exit `0`.

- **Missing zip.** On a second finding `hackerone/acme/other` with `.scratch/evidence/a.txt` but no package, run `evidence check hackerone/acme/other`: exit `1`; stderr says `evidence zip not found`.

- **Missing evidence directory.** On a finding with no `.scratch/evidence/`, run `evidence package <ref>`: exit `1`; stderr says `no evidence directory`.

- **Legacy deflate bundle.** Flip every entry's compression method byte in the zip from `0` to `8` (local header offset +8, central directory offset +10), refresh the sidecar to the new zip hash, and run `evidence check`. Exit code `1`; stderr says the entry uses an unsupported method and names `repackage with: zb evidence package hackerone/acme/leak`.

- **Proof.** Keep the `zb-NNN.log` files for every command, the zip and sidecar, and the `evidence check` output before and after each tamper.

## Gotchas

- The zip is stored-entry only (method 0), deterministic across mtimes, and contains `SHA256SUMS.txt` plus `evidence/<relative path>` entries. A legacy deflate bundle fails `check`; the remedy is `zb evidence package <finding>`, which changes the recorded hashes.
- `evidence package` refuses a missing `.scratch/evidence/` directory, a filename containing a newline or CR, and a `.scratch` or evidence folder that is a link out of the finding. It does not enforce a bundle size limit: `cmd_evidence_package` passes `limit: None` (`crates/core/src/evidence.rs:872-878`), and `check_zip_limit` only enforces `Some(limit)` (`:627-632`). Links inside the evidence folder are skipped.
- `evidence check` requires both the zip and its `.sha256` sidecar; a missing zip or sidecar is an error, not a pass. It compares the sidecar hash, the `SHA256SUMS.txt` entry against the current evidence directory, and the rebuilt zip bytes against the stored zip, so any evidence change after packaging fails as stale.
- The zip path is `.scratch/<slug>-evidence.zip` and the sidecar is `.scratch/<slug>-evidence.zip.sha256`; the sidecar line is `<sha256>  <absolute zip path>`. Use the full `platform/handle/slug` ref when the store has more than one finding with the same slug.
- `zb evidence package` and `zb evidence check` are CLI-only operator commands; the server's `POST /api/findings/<platform>/<handle>/<slug>/evidence-zip` rebuild route is not covered by feature 07 or this feature.

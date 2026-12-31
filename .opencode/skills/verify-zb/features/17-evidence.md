# Evidence packages: `package_evidence`

An operator packages a finding's `.scratch/evidence/` directory into a deterministic stored-entry zip with a `.sha256` sidecar, and later checks that the zip, sidecar, `SHA256SUMS.txt` and evidence directory still agree. This feature proves both MCP tools and their failure modes.

## Sub-features

- `evidence-package` builds `.scratch/<slug>-evidence.zip` and `.scratch/<slug>-evidence.zip.sha256` from `<finding>/.scratch/evidence/`; prints the sidecar line and byte count; is deterministic across mtimes; refuses a missing evidence directory, newline/CR filenames and links out of the finding. The CLI leaf passes `limit: None` (`crates/core/src/evidence.rs:872-878`), so it has no bundle size cap; only the server's `evidence-zip` route passes `Some(MAX_FILE_BYTES)` (256 MiB, `crates/server/src/review.rs:1071`).
- `evidence-check` verifies the sidecar hash, `SHA256SUMS.txt` against the evidence directory, and rebuilt-bytes equality; returns `OK: <zip> sha256:<hash> bytes:<n>`; fails on tampered evidence, a stale sidecar, a missing zip, a missing `SHA256SUMS.txt` entry or a legacy deflate entry (naming the remedy `repackage with the MCP tool package_evidence for <finding>`; repackage with MCP `package_evidence`).

## How to get to it (user POV)

- Call MCP `package_evidence` with `ref: "<finding>"`.
- Call MCP `check_finding` with `ref: "<finding>"`, `check: "evidence"`.

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)` and `scripts/control-zb doctor "$RUN"` passes.
- Seed a finding: `scripts/control-zb mcp "$RUN" -- add_program '{"ref":"hackerone/acme"}'` and `scripts/control-zb mcp "$RUN" -- create_finding '{"path":"hackerone/acme/leak","title":"Leak","asset":"api.acme.com"}'`. Exit code `0` each.
- The finding directory is `$RUN/instance/store/findings/hackerone/acme/leak`.

- **Package.** Create `$RUN/instance/store/findings/hackerone/acme/leak/.scratch/evidence/sub/` and write `a.txt` (`hello`) and `sub/b.txt` (`world!`). Run `scripts/control-zb mcp "$RUN" -- package_evidence '{"ref":"hackerone/acme/leak"}'`. Exit code `0`; stdout contains `bytes: ` and the sidecar line `<sha256>  <zip path>`; `.scratch/leak-evidence.zip` and `.scratch/leak-evidence.zip.sha256` exist; the sidecar's first field equals `sha256sum` of the zip.

- **Deterministic.** Record `sha256sum` of the zip, touch both evidence files to a new mtime, and rerun `package_evidence`. Exit code `0`; the zip's sha256 is unchanged.

- **Check.** Run `scripts/control-zb mcp "$RUN" -- check_finding '{"ref":"hackerone/acme/leak","check":"evidence"}'`. Exit code `0`; stdout is `OK: <zip path> sha256:<hash> bytes:<n>` with the same hash and byte count as the package.

- **Tampered evidence.** Change `a.txt` to `tampered` and run `check_finding` `check: "evidence"`. Exit code `1`; stderr mentions `SHA256SUMS` or `stale`. Repackage with `package_evidence` and rerun `check_finding`: exit `0`, stdout starts `OK:`.

- **Stale sidecar.** Overwrite `.scratch/leak-evidence.zip.sha256` with `<64 zeros>  <zip path>`. Run `check_finding` `check: "evidence"`: exit code `1`; stderr says `hash mismatch`. Repackage and check again: exit `0`, stdout starts `OK:`.

- **Missing zip.** On a second finding `hackerone/acme/other` with `.scratch/evidence/a.txt` but no package, run `check_finding` `{"ref":"hackerone/acme/other","check":"evidence"}`: exit code `1`; stderr says `evidence zip not found`.

- **Missing evidence directory.** On a finding with no `.scratch/evidence/`, run `package_evidence` `{"ref":"<ref>"}`: exit code `1`; stderr says `no evidence directory`.

- **Legacy deflate bundle.** Flip every entry's compression method byte in the zip from `0` to `8` (local header offset +8, central directory offset +10), refresh the sidecar to the new zip hash, and run `check_finding` `check: "evidence"`. Exit code `1`; stderr says the entry uses an unsupported method and names `repackage with the MCP tool package_evidence for hackerone/acme/leak`; repackage with MCP `package_evidence`.

- **Proof.** Keep the `zb-NNN.log` files for every call, the zip and sidecar, and the `check_finding` output before and after each tamper.

## Gotchas

- The zip is stored-entry only (method 0), deterministic across mtimes, and contains `SHA256SUMS.txt` plus `evidence/<relative path>` entries. A legacy deflate bundle fails `check`; the remedy is MCP `package_evidence`, which changes the recorded hashes.
- `package_evidence` refuses a missing `.scratch/evidence/` directory, a filename containing a newline or CR, and a `.scratch` or evidence folder that is a link out of the finding. It does not enforce a bundle size limit: `cmd_evidence_package` passes `limit: None` (`crates/core/src/evidence.rs:872-878`), and `check_zip_limit` only enforces `Some(limit)` (`:627-632`). Links inside the evidence folder are skipped.
- `check_finding` `check: "evidence"` requires both the zip and its `.sha256` sidecar; a missing zip or sidecar is an error, not a pass. It compares the sidecar hash, the `SHA256SUMS.txt` entry against the current evidence directory, and the rebuilt zip bytes against the stored zip, so any evidence change after packaging fails as stale.
- The zip path is `.scratch/<slug>-evidence.zip` and the sidecar is `.scratch/<slug>-evidence.zip.sha256`; the sidecar line is `<sha256>  <absolute zip path>`. Use the full `platform/handle/slug` ref when the store has more than one finding with the same slug.
- `package_evidence` and `check_finding` `check: "evidence"` are the MCP tools for this; the server's `POST /api/findings/<platform>/<handle>/<slug>/evidence-zip` rebuild route is not covered by feature 07 or this feature.
- The finding page reads the evidence-zip stale answer through a bounded per-finding cache (64 entries, keyed by a stat fingerprint; a recent change is never cached), so an unchanged finding does not rebuild or recompare the zip on each GET. The `POST .../evidence-zip` rebuild is a separate route.

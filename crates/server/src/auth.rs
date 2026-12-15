use sha2::{Digest, Sha256};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use zb_core::util::*;

pub fn private_mode(path: &Path) -> Res<()> {
    // symlink_metadata: a symlink is refused rather than followed, so a
    // planted link cannot redirect the token read somewhere else.
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    if meta.file_type().is_symlink() {
        return zb_err(format!(
            "{}: must not be a symlink; pass the real file",
            path.display()
        ));
    }
    if !meta.is_file() {
        return zb_err(format!("{}: not a regular file", path.display()));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return zb_err(format!(
            "{}: must be mode 0600 (not readable by group or others); found {:03o} - run chmod 600 {}",
            path.display(),
            mode,
            path.display()
        ));
    }
    let uid = meta.uid();
    let euid = unsafe { libc::geteuid() };
    if uid != euid {
        return zb_err(format!(
            "{}: must be owned by the current user (uid {}); found uid {}",
            path.display(),
            euid,
            uid
        ));
    }
    Ok(())
}

/// Reads a bearer token from a private (0600) file, trimming ends.
pub fn load_server_token(path: &Path) -> Res<String> {
    private_mode(path)?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    let token = text.trim().to_string();
    if token.is_empty() {
        return zb_err(format!("{}: token file is empty", path.display()));
    }
    Ok(token)
}

/// Atomically replaces the server token file with a new token: temp file
/// in the same directory created mode 0600, fsynced, renamed over the
/// target, directory fsynced. The token value is never logged.
pub fn write_server_token(path: &Path, token: &str) -> Res<()> {
    let parent = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(&parent).map_err(|e| os_error_text(&e))?;
    }
    let tmp = parent.join(format!(
        ".serve-token-tmp-{}-{}",
        std::process::id(),
        rand_hex(4)
    ));
    let write_tmp = |tmp: &Path| -> Res<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp)
            .map_err(|e| os_error_text(&e))?;
        file.write_all(format!("{token}\n").as_bytes())
            .map_err(|e| os_error_text(&e))?;
        file.sync_all().map_err(|e| os_error_text(&e))?;
        drop(file);
        std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| os_error_text(&e))?;
        std::fs::rename(tmp, path).map_err(|e| os_error_text(&e))?;
        if let Ok(dir) = std::fs::File::open(&parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    };
    let result = write_tmp(&tmp);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Constant-time bearer check: both sides are hashed to a fixed width first,
/// so neither the token's length nor its first differing byte leaks timing.
pub fn token_matches(expected: &[u8; 32], presented: Option<&str>) -> bool {
    let Some(presented) = presented else {
        return false;
    };
    let got = hash_token(presented);
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(got.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/zb-tests/auth")
                .join(format!("{}-{}-{}", name, std::process::id(), n));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempDir { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn write_mode(path: &Path, text: &str, mode: u32) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn server_token_requires_private_regular_file() {
        let dir = TempDir::new("server-token");
        let good = dir.path.join("good");
        write_mode(&good, "  secret-token  \n", 0o600);
        assert_eq!(load_server_token(&good).unwrap(), "secret-token");

        let loose = dir.path.join("loose");
        write_mode(&loose, "secret-token\n", 0o644);
        let err = load_server_token(&loose).unwrap_err();
        assert!(err.contains("0600"), "{}", err);
        assert!(
            !err.contains("secret-token"),
            "must not leak the token: {}",
            err
        );

        let group = dir.path.join("group");
        write_mode(&group, "secret-token\n", 0o640);
        assert!(load_server_token(&group).is_err());

        let empty = dir.path.join("empty");
        write_mode(&empty, "  \n", 0o600);
        assert!(load_server_token(&empty).unwrap_err().contains("empty"));

        let missing = dir.path.join("missing");
        assert!(load_server_token(&missing).is_err());
        assert!(load_server_token(&dir.path).is_err());

        let link = dir.path.join("link");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        let err = load_server_token(&link).unwrap_err();
        assert!(err.contains("symlink"), "{}", err);
        assert!(!err.contains("secret-token"), "must not leak: {}", err);
    }
    #[test]
    fn token_matching_is_exact_and_rejects_absent() {
        let expected = hash_token("correct horse battery staple");
        assert!(token_matches(
            &expected,
            Some("correct horse battery staple")
        ));
        assert!(!token_matches(
            &expected,
            Some("correct horse battery stapl")
        ));
        assert!(!token_matches(&expected, Some("")));
        assert!(!token_matches(&expected, None));
        assert!(!token_matches(
            &expected,
            Some("Correct horse battery staple")
        ));
    }

    #[tear_pbt::test]
    fn token_compare_matches_only_the_exact_token() {
        use tear_pbt::prelude::*;
        let gen = gens::tuple((
            gens::alphanumeric().max_len(11).map(|s| format!("t{s}")),
            gens::u8_range(0..=255),
        ));
        property(gen, |_cx, (token, pick): (String, u8)| {
            let expected = hash_token(&token);
            prop_assert!(token_matches(&expected, Some(&token)), "token-matches-itself");
            prop_assert!(!token_matches(&expected, Some("")), "empty-token-never-matches");
            prop_assert!(!token_matches(&expected, None), "missing-token-never-matches");
            let mut mutated = token.clone();
            let idx = (pick as usize) % mutated.len();
            let orig = mutated.as_bytes()[idx];
            let repl = if orig == b'x' { b'y' } else { b'x' };
            mutated.replace_range(idx..idx + 1, &(repl as char).to_string());
            prop_assert!(mutated != token, "mutation-changes-token");
            prop_assert!(
                !token_matches(&expected, Some(&mutated)),
                "one-char-mutated-token-never-matches"
            );
        })
        .example(("a".to_string(), 0u8))
        .example(("token-123".to_string(), 3u8))
        .check();
    }

}

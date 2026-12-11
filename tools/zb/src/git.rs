use std::path::Path;
use std::process::Command;

use crate::util::*;

pub fn git_line(repo: &Path, args: &[&str]) -> Res<String> {
    let output = match Command::new("git").arg("-C").arg(repo).args(args).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err("git is not installed")
        }
        Err(e) => {
            return zb_err(format!(
                "git {} failed in {}: {}",
                args.join(" "),
                repo.display(),
                os_error_text(&e)
            ))
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let m = stderr.trim();
        let message = if !m.is_empty() {
            m.to_string()
        } else {
            stdout.trim().to_string()
        };
        return zb_err(format!(
            "git {} failed in {}: {}",
            args.join(" "),
            repo.display(),
            message
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

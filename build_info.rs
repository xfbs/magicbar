//! What a build was made from, for build scripts (the firmware's, and the CLI's
//! when it builds the firmware in):
//!
//! ```ignore
//! #[path = "../build_info.rs"]
//! mod build_info;
//! ```

use std::path::Path;
use std::process::Command;

/// The commit checked out in `repo`, short, with `-dirty` if tracked files have
/// changes: `3f9c2e1` or `3f9c2e1-dirty`. `unknown` without git.
pub fn commit(repo: &Path) -> String {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let Some(hash) = git(&["rev-parse", "--short=7", "HEAD"]).filter(|h| !h.is_empty()) else {
        return "unknown".into();
    };
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|changes| !changes.is_empty());
    if dirty { format!("{hash}-dirty") } else { hash }
}

/// Run the build script again when the commit changes (a commit, a checkout) or the
/// staged changes do. Edits not yet staged are only noticed when something else
/// makes it run again (e.g. the sources it also watches).
pub fn rerun_on_git(repo: &Path) {
    let git = repo.join(".git");
    let mut watch = vec![git.join("HEAD"), git.join("index"), git.join("packed-refs")];
    // The branch HEAD points at moves with every commit.
    if let Ok(head) = std::fs::read_to_string(git.join("HEAD"))
        && let Some(branch) = head.trim().strip_prefix("ref: ")
    {
        watch.push(git.join(branch));
    }
    // Only files that exist: Cargo counts a missing one as always changed, and
    // would rebuild every time (git doesn't always have `packed-refs`).
    for file in watch.iter().filter(|f| f.exists()) {
        println!("cargo::rerun-if-changed={}", file.display());
    }
}

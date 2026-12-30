use crate::utils::{FastMap, FastMapExt as _};
use std::path::{Path, PathBuf};

/// Parse a `.git/HEAD` payload: branch name for `ref: refs/heads/x`,
/// short hash for a detached HEAD, the ref tail for other refs.
/// Branch names are external text from an untrusted checkout and
/// are sanitized before display.
fn parse_head(head: &str) -> Option<(String, Option<String>)> {
    let head = head.trim();
    if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
        let branch = crate::utils::sanitize_external_text(branch);
        if branch.is_empty() {
            return None;
        }
        return Some((branch.clone(), Some(branch)));
    }
    if let Some(reference) = head.strip_prefix("ref: ") {
        let name = crate::utils::sanitize_external_text(
            reference.rsplit('/').next().unwrap_or(reference),
        );
        if name.is_empty() {
            return None;
        }
        return Some((name, None));
    }
    // Detached HEAD: a hex object id.
    if head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some((format!("detached {}", &head[..7]), None));
    }
    None
}

/// Resolve the HEAD file for a `.git` entry: a directory holds it
/// directly, a worktree/submodule `.git` file points at the real
/// gitdir with `gitdir: <path>` (relative to the worktree).
fn head_path(dot_git: &Path) -> Option<PathBuf> {
    let direct = dot_git.join("HEAD");
    if direct.is_file() {
        return Some(direct);
    }
    let content = crate::utils::read_to_string(dot_git)?;
    let target = content.trim().strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    let gitdir = if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        dot_git.parent()?.join(target)
    };
    Some(gitdir.join("HEAD"))
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Walk up from the current directory like git itself; the old
    // code only looked at ./.git/HEAD, so any subdirectory of a
    // checkout reported no branch. Bounded depth, and every read
    // is non-blocking (a FIFO HEAD in a crafted repo cannot hang).
    let mut dir = std::env::current_dir().ok()?;
    for _ in 0..64 {
        let dot_git = dir.join(".git");
        if let Some(head) = head_path(&dot_git)
            && let Some(content) = crate::utils::read_to_string(&head)
            && let Some((display, branch)) = parse_head(&content)
        {
            let mut vars = FastMap::with_capacity(2);
            if let Some(branch) = branch {
                vars.insert("branch".into(), branch);
            }
            vars.insert("git".into(), display.clone());
            return Some((display, vars));
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_head;

    #[test]
    fn head_parsing() {
        assert_eq!(
            parse_head("ref: refs/heads/feature/x\n"),
            Some(("feature/x".into(), Some("feature/x".into())))
        );
        assert_eq!(
            parse_head("0123456789abcdef0123456789abcdef01234567\n"),
            Some(("detached 0123456".into(), None))
        );
        assert_eq!(
            parse_head("ref: refs/tags/v1.0\n"),
            Some(("v1.0".into(), None))
        );
        // Terminal sequences in a crafted branch name are stripped.
        assert_eq!(
            parse_head("ref: refs/heads/\x1b[31mevil\x1b[0m\n"),
            Some(("evil".into(), Some("evil".into())))
        );
        assert_eq!(parse_head("garbage"), None);
        assert_eq!(parse_head(""), None);
    }
}

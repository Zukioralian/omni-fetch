use crate::utils::read_to_string;
use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let head = read_to_string(".git/HEAD")?;
    let branch = head
        .trim()
        .strip_prefix("ref: refs/heads/")
        .unwrap_or("detached");
    Some((branch.to_string(), FastMap::new()))
}

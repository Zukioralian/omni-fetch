//! `custom` module: a literal, user-configured string.
//!
//! Unlike `command`, nothing here is executed: the spec is shown as-is.
//! Template placeholders (`{...}`) are *not* expanded here either —
//! `main` renders `[format] custom = "..."` through the template engine
//! itself. [`collect_with`] therefore only packages an already-final
//! string (e.g. a `[values]` entry, or a template the caller rendered)
//! into the usual collector shape; passing a raw template to it would
//! show the placeholders verbatim.

use crate::utils::{FastMap, FastMapExt as _};
use std::time::Duration;

/// Collector stub: without a configured spec there is nothing to show.
/// Kept for the generic collector dispatch; use [`collect_with`] when
/// the configured text is available.
pub fn collect() -> Option<(String, FastMap<String, String>)> {
    None
}

/// Package `spec` as the module value with `val`/`value` template
/// variables, mirroring `command::collect_with` so callers can treat
/// both modules uniformly. The text is taken literally — no shell, no
/// template rendering — and kept untrimmed; only a blank spec is
/// `None`. `timeout` is accepted for signature symmetry and ignored,
/// since nothing runs.
#[allow(dead_code)] // Public library API; the binary passes an explicit timeout.
pub fn collect_with(spec: &str, _timeout: Duration) -> Option<(String, FastMap<String, String>)> {
    if spec.trim().is_empty() {
        return None;
    }
    let value = spec.to_string();
    let vars = FastMap::from_array([
        ("val".to_string(), value.clone()),
        ("value".to_string(), value.clone()),
    ]);
    Some((value, vars))
}

#[cfg(test)]
mod tests {
    use super::{collect, collect_with};
    use std::time::Duration;

    #[test]
    fn collect_stub_is_none() {
        assert!(collect().is_none());
    }

    #[test]
    fn spec_is_literal_never_executed() {
        let (value, vars) =
            collect_with("echo hello", Duration::ZERO).expect("literal should succeed");
        assert_eq!(value, "echo hello");
        assert_eq!(vars.get("val").map(String::as_str), Some("echo hello"));
        assert_eq!(vars.get("value").map(String::as_str), Some("echo hello"));
        assert_eq!(vars.len(), 2);
    }

    #[test]
    fn blank_spec_is_none_and_text_is_untrimmed() {
        assert!(collect_with("", Duration::ZERO).is_none());
        assert!(collect_with("  \n\t ", Duration::ZERO).is_none());
        let (value, _) = collect_with("  padded  ", Duration::ZERO).expect("padded text");
        assert_eq!(value, "  padded  ");
    }
}

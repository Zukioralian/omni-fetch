use crate::utils::{FastMap, FastMapExt as _};
use std::time::{SystemTime, UNIX_EPOCH};

/// Built-in quotes, one `text|author` per line in `quotes.txt`,
/// deflated with the help/completion blob (see `embedded_text`):
/// a table of string pairs cost ~800 B of pointers and relocations
/// for ~400 B of text. Only inflated when the quote module runs.
fn builtin_quotes() -> String {
    crate::embedded_text::text(crate::embedded_text::QUOTES)
}

fn pick_index(len: usize) -> usize {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    nanos % len.max(1)
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let quotes = builtin_quotes();
    let lines: Vec<&str> = quotes.lines().collect();
    let (text, author) = lines[pick_index(lines.len())].split_once('|')?;
    Some(build(text, author))
}

pub fn collect_with_file(path: Option<&str>) -> Option<(String, FastMap<String, String>)> {
    let path = match path {
        Some(p) => p,
        None => return collect(),
    };
    // Capped, non-blocking read: a FIFO or a multi-gigabyte
    // "quotes" file must not hang or OOM the run.
    #[cfg(unix)]
    let content_owned;
    #[cfg(unix)]
    let content = {
        let mut buf = [0u8; 8192];
        let bytes =
            crate::utils::read_file_at_cow(libc::AT_FDCWD, path.as_bytes(), b"", &mut buf)?;
        content_owned = String::from_utf8(bytes.to_vec()).ok()?;
        &content_owned
    };
    #[cfg(windows)]
    let content_owned = crate::utils::read_to_string(path)?;
    #[cfg(windows)]
    let content = &content_owned;
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in content.lines().take(10_000) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (text, author) = if let Some((t, a)) = line.split_once('|') {
            (t.trim(), a.trim())
        } else if let Some((t, a)) = line.rsplit_once(" — ") {
            (t.trim(), a.trim())
        } else {
            (line, "")
        };
        let text = crate::utils::sanitize_external_text(text);
        if text.is_empty() {
            continue;
        }
        entries.push((text, crate::utils::sanitize_external_text(author)));
    }
    if entries.is_empty() {
        return None;
    }
    let (text, author) = &entries[pick_index(entries.len())];
    Some(build(text, author))
}

fn build(text: &str, author: &str) -> (String, FastMap<String, String>) {
    let mut vars = FastMap::with_capacity(4);
    vars.insert("quote".to_string(), text.to_string());
    vars.insert("q".to_string(), text.to_string());
    vars.insert("author".to_string(), author.to_string());
    vars.insert("a".to_string(), author.to_string());
    let display = if author.is_empty() {
        format!("\"{}\"", text)
    } else {
        format!("\"{}\" — {}", text, author)
    };
    (display, vars)
}

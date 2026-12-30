//! `--privacy` masking for screenshots: sensitive values are masked
//! after collection (and after the cache write is captured, so the
//! cache always stores the real value and a privacy run never
//! poisons it), before `[format]` rendering, table/JSON rendering
//! and HTML/SVG export. See CONFIG.md ("Privacy") for the exact
//! list of what is and is not masked.

use crate::utils::FastMap;
use std::sync::OnceLock;

pub const MASK: &str = "***";

fn home_dir() -> Option<&'static str> {
    static HOME: OnceLock<Option<String>> = OnceLock::new();
    HOME.get_or_init(|| std::env::var("HOME").ok().filter(|h| h.len() > 1))
        .as_deref()
}

/// Variable names whose whole value is a secret/identifier wherever
/// they appear (DMI and peripheral serials, Wi-Fi SSID/BSSID, MACs).
fn is_secret_var(name: &str) -> bool {
    matches!(
        name,
        "serial" | "serial_number" | "ssid" | "bssid" | "mac" | "mac_address" | "uuid"
    ) || name.ends_with("_serial")
}

/// Mask one collected module result in place: the display value and
/// every template variable. `id` is the module ID.
pub fn mask_module(id: &str, value: &mut String, vars: &mut FastMap<String, String>) {
    mask_module_with_home(id, value, vars, home_dir());
}

fn mask_module_with_home(
    id: &str,
    value: &mut String,
    vars: &mut FastMap<String, String>,
    home: Option<&str>,
) {
    // Whole-value masks for modules whose display *is* the identity.
    if id == "users" || id == "media" {
        *value = MASK.to_string();
    }
    // Collect exact secret strings first so they can also be scrubbed
    // out of the display value and sibling variables (a serial that
    // a collector embedded in its display string must not survive).
    let mut secrets: Vec<String> = Vec::new();
    for (name, val) in vars.iter() {
        let secret = is_secret_var(name)
            || (id == "title"
                && matches!(
                    name.as_str(),
                    "user"
                        | "username"
                        | "short"
                        | "host"
                        | "hostname"
                        | "fqdn"
                        | "short_host"
                        | "full_user_name"
                        | "user_id"
                ))
            || (id == "users" && name == "user")
            || (id == "media"
                && matches!(
                    name.as_str(),
                    "title" | "artist" | "album" | "url" | "val" | "value"
                ));
        if secret && val.len() >= 4 {
            secrets.push(val.clone());
        }
    }
    for (name, val) in vars.iter_mut() {
        if is_secret_var(name)
            || (id == "title"
                && matches!(
                    name.as_str(),
                    "user"
                        | "username"
                        | "short"
                        | "host"
                        | "hostname"
                        | "fqdn"
                        | "short_host"
                        | "full_user_name"
                        | "user_id"
                ))
            || (id == "users" && name == "user")
            || (id == "media"
                && matches!(
                    name.as_str(),
                    "title" | "artist" | "album" | "url" | "val" | "value"
                ))
        {
            *val = MASK.to_string();
        } else {
            *val = scrub_with_home(val, home);
            for secret in &secrets {
                if val.contains(secret.as_str()) {
                    *val = val.replace(secret.as_str(), MASK);
                }
            }
        }
    }
    if id != "users" && id != "media" {
        *value = scrub_with_home(value, home);
        for secret in &secrets {
            if value.contains(secret.as_str()) {
                *value = value.replace(secret.as_str(), MASK);
            }
        }
    }
}

/// Generic text scrub used for every (non-user-authored) value and
/// template variable: `$HOME` becomes `~`, other users' home/media
/// path segments, IPv4/IPv6 addresses and MAC addresses are masked.
pub fn scrub_text(text: &str) -> String {
    scrub_with_home(text, home_dir())
}

fn scrub_with_home(text: &str, home: Option<&str>) -> String {
    let mut out = text.to_string();
    if let Some(home) = home {
        let home = home.trim_end_matches('/');
        if home.len() > 1 && out.contains(home) {
            // Replace only at a path boundary so "/home/user2" is not
            // mangled when HOME is "/home/user".
            let mut replaced = String::with_capacity(out.len());
            let mut rest = out.as_str();
            while let Some(pos) = rest.find(home) {
                let after = &rest[pos + home.len()..];
                let boundary = after.is_empty()
                    || after.starts_with('/')
                    || !after
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.');
                replaced.push_str(&rest[..pos]);
                if boundary {
                    replaced.push('~');
                } else {
                    replaced.push_str(home);
                }
                rest = after;
            }
            replaced.push_str(rest);
            out = replaced;
        }
    }
    out = mask_user_path_segments(&out);
    out = mask_addresses(&out);
    out
}

/// `/home/<name>/…`, `/media/<name>/…`, `/run/media/<name>/…`:
/// the user segment becomes `***` (the caller's own `$HOME` was
/// already turned into `~` above).
fn mask_user_path_segments(text: &str) -> String {
    let mut out = text.to_string();
    for prefix in ["/home/", "/run/media/", "/media/"] {
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(pos) = rest.find(prefix) {
            let seg_start = pos + prefix.len();
            let seg_end = rest[seg_start..]
                .find(|c: char| {
                    c == '/' || c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ',' | ':')
                })
                .map(|i| seg_start + i)
                .unwrap_or(rest.len());
            if seg_end == seg_start {
                break;
            }
            result.push_str(&rest[..seg_start]);
            result.push_str(MASK);
            rest = &rest[seg_end..];
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// Mask IPv4 (`***.***.***.***`), MAC (`**:**:**:**:**:**`) and IPv6
/// addresses in free text. Conservative: version strings, times and
/// ratios must survive, so IPv6 needs `::` or at least four
/// colon-separated hex groups, and IPv4 octets must be ≤ 255 with
/// non-digit boundaries.
fn mask_addresses(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_hexdigit() || bytes[i] == b':' {
            // Candidate token: hex digits, dots and colons.
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_hexdigit() || matches!(bytes[i], b'.' | b':'))
            {
                i += 1;
            }
            let token = &text[start..i];
            // Trim trailing punctuation that is not part of an address
            // (a sentence-final dot, a trailing colon).
            let core_len = token
                .trim_end_matches(['.', ':'])
                .len()
                .max(if token.contains("::") { token.len() } else { 0 });
            let (core, tail) = token.split_at(core_len.min(token.len()));
            if let Some(masked) = mask_address_token(core) {
                out.push_str(&masked);
                out.push_str(tail);
            } else {
                out.push_str(token);
            }
        } else {
            // Copy one UTF-8 char.
            let ch_len = utf8_len(bytes[i]);
            out.push_str(&text[i..(i + ch_len).min(text.len())]);
            i += ch_len;
        }
    }
    out
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

fn mask_address_token(token: &str) -> Option<String> {
    // IPv4: four decimal octets.
    let octets: Vec<&str> = token.split('.').collect();
    if octets.len() == 4
        && octets.iter().all(|o| {
            !o.is_empty()
                && o.len() <= 3
                && o.bytes().all(|b| b.is_ascii_digit())
                && o.parse::<u16>().is_ok_and(|n| n <= 255)
        })
    {
        return Some("***.***.***.***".to_string());
    }
    if token.contains(':') {
        let groups: Vec<&str> = token.split(':').collect();
        // MAC: six groups of exactly two hex digits.
        if groups.len() == 6
            && groups
                .iter()
                .all(|g| g.len() == 2 && g.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Some("**:**:**:**:**:**".to_string());
        }
        // IPv6: `::` compression or >= 4 hex groups of 1..=4 digits
        // (an embedded IPv4 tail was already handled above only when
        // the whole token is IPv4; `::ffff:1.2.3.4` has dots in the
        // last group and is caught by the `::` branch).
        let hex_groups = groups
            .iter()
            .all(|g| g.is_empty() || (g.len() <= 4 && g.bytes().all(|b| b.is_ascii_hexdigit())));
        let has_digits = groups.iter().any(|g| !g.is_empty());
        if has_digits
            && (token.contains("::") && hex_groups_or_ipv4_tail(&groups)
                || (groups.len() >= 4 && hex_groups))
        {
            return Some("****:****:****:****".to_string());
        }
    }
    None
}

fn hex_groups_or_ipv4_tail(groups: &[&str]) -> bool {
    groups.iter().enumerate().all(|(i, g)| {
        g.is_empty()
            || (g.len() <= 4 && g.bytes().all(|b| b.is_ascii_hexdigit()))
            || (i + 1 == groups.len() && mask_address_token(g).is_some())
    })
}

/// Scrub one diagnostic line for `--privacy --show-errors`: the
/// generic [`scrub_text`] pass (home, IPs, MACs), plus the parts of
/// a diagnostic that echo user-supplied values or filesystem paths.
/// Key names stay (they are what makes the diagnostic useful); a
/// value after `got`, an unknown theme/preset/module name, and any
/// absolute path become `***`. A `path:line:` location prefix keeps
/// its line number.
pub fn scrub_diagnostic(text: &str) -> String {
    scrub_diagnostic_with_home(text, home_dir())
}

fn scrub_diagnostic_with_home(text: &str, home: Option<&str>) -> String {
    let mut out = scrub_with_home(text, home);
    out = redact_diagnostic_values(&out);
    redact_absolute_paths(&out)
}

/// ``got `value` ``, ``unknown theme `value` `` and friends: the
/// backtick-quoted tail is user input, not a key name.
fn redact_diagnostic_values(text: &str) -> String {
    const MARKERS: &[&str] = &[
        "got `",
        "unknown theme `",
        "unknown preset `",
        "unknown module ID `",
        "unknown property or module ID `",
        "unknown section `[",
        "invalid property name `",
        "invalid preset name `",
        "unknown base preset `",
    ];
    let mut out = text.to_string();
    for marker in MARKERS {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(marker) {
            let value_start = search_from + rel + marker.len();
            let Some(rel_end) = out[value_start..].find('`') else {
                break;
            };
            let value_end = value_start + rel_end;
            out.replace_range(value_start..value_end, MASK);
            search_from = value_start + MASK.len();
        }
    }
    out
}

/// Replace absolute Unix paths (`/home/…`, `/etc/…`, any `/a/b`) and
/// Windows paths (`C:\…`) and `~/…` paths (what `$HOME` scrubbing
/// leaves behind) with `***`, keeping a trailing `:line` location
/// suffix. Bare relative names stay.
fn redact_absolute_paths(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let windows_path = i + 2 < bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && bytes[i + 2] == b'\\'
            && (i == 0 || matches!(bytes[i - 1], b' ' | b':' | b'(' | b'"' | b'\''));
        let unix_path = (bytes[i] == b'~' && bytes.get(i + 1) == Some(&b'/'))
            || bytes[i] == b'/'
            && bytes.get(i + 1).is_some_and(|b| !b.is_ascii_whitespace())
            && (i == 0 || matches!(bytes[i - 1], b' ' | b':' | b'(' | b'"' | b'\''))
            // A lone `/` or a ratio/date fragment is not a path:
            // require a second slash or a dot in the first segment.
            && text[i + 1..]
                .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ','))
                .next()
                .is_some_and(|seg| seg.contains('/') || seg.contains('.'));
        if windows_path || unix_path {
            // Consume the path token; stop before `:line` so the
            // location survives as `***:12: …`.
            let mut end = i;
            while end < bytes.len()
                && !bytes[end].is_ascii_whitespace()
                && !matches!(bytes[end], b'"' | b'\'' | b')' | b']' | b',')
            {
                if bytes[end] == b':' && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
                    break;
                }
                end += 1;
            }
            // Sentence punctuation after a path is not part of it.
            let mut trimmed = end;
            while trimmed > i && matches!(bytes[trimmed - 1], b'.' | b';' | b':') {
                trimmed -= 1;
            }
            out.push_str(MASK);
            out.push_str(&text[trimmed..end]);
            i = end;
        } else {
            let ch_len = utf8_len(bytes[i]);
            out.push_str(&text[i..(i + ch_len).min(text.len())]);
            i += ch_len;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(id: &str, value: &str, vars: &[(&str, &str)]) -> (String, FastMap<String, String>) {
        let mut value = value.to_string();
        let mut vars: FastMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        mask_module_with_home(id, &mut value, &mut vars, Some("/home/alice"));
        (value, vars)
    }

    #[test]
    fn title_and_users_mask_identity() {
        let (value, vars) = masked(
            "title",
            "alice@workstation",
            &[
                ("user", "alice"),
                ("host", "workstation"),
                ("hostname", "workstation"),
            ],
        );
        assert_eq!(value, "***@***");
        assert_eq!(vars["user"], "***");
        assert_eq!(vars["host"], "***");
        let (value, vars) = masked("users", "alice", &[("user", "alice")]);
        assert_eq!(value, "***");
        assert_eq!(vars["user"], "***");
    }

    #[test]
    fn ips_dns_and_mac_masked_interface_kept() {
        let (value, vars) = masked(
            "localip",
            "192.168.1.42 (wlan0)",
            &[("ip", "192.168.1.42 (wlan0)"), ("ifname", "wlan0")],
        );
        assert_eq!(value, "***.***.***.*** (wlan0)");
        assert_eq!(vars["ip"], "***.***.***.*** (wlan0)");
        assert_eq!(vars["ifname"], "wlan0");
        let (value, vars) = masked("publicip", "203.0.113.7", &[("ip", "203.0.113.7")]);
        assert_eq!(value, "***.***.***.***");
        assert_eq!(vars["ip"], "***.***.***.***");
        let (value, _) = masked(
            "dns",
            "1.1.1.1, 2001:4860:4860::8888",
            &[("dns", "1.1.1.1")],
        );
        assert_eq!(value, "***.***.***.***, ****:****:****:****");
        assert_eq!(
            scrub_with_home("mac aa:bb:cc:dd:ee:ff end", None),
            "mac **:**:**:**:**:** end"
        );
    }

    #[test]
    fn serials_ssid_masked_and_scrubbed_from_value() {
        let (value, vars) = masked(
            "host",
            "Latitude (S/N ABC123XYZ)",
            &[("name", "Latitude"), ("serial", "ABC123XYZ")],
        );
        assert_eq!(value, "Latitude (S/N ***)");
        assert_eq!(vars["serial"], "***");
        assert_eq!(vars["name"], "Latitude");
        let (_, vars) = masked(
            "wifi",
            "wlan0",
            &[("ssid", "HomeNet"), ("interface", "wlan0")],
        );
        assert_eq!(vars["ssid"], "***");
        assert_eq!(vars["interface"], "wlan0");
    }

    #[test]
    fn home_and_other_user_paths() {
        assert_eq!(
            scrub_with_home("/home/alice/Pictures/wall.png", Some("/home/alice")),
            "~/Pictures/wall.png"
        );
        assert_eq!(scrub_with_home("/home/alice", Some("/home/alice")), "~");
        assert_eq!(
            scrub_with_home("/home/alice2/file", Some("/home/alice")),
            "/home/***/file"
        );
        assert_eq!(
            scrub_with_home("/run/media/bob/USB", Some("/home/alice")),
            "/run/media/***/USB"
        );
        let (value, vars) = masked(
            "wallpaper",
            "/home/alice/w.png",
            &[
                ("path", "/home/alice/w.png"),
                ("source", "/home/alice/.config/sway/config"),
            ],
        );
        assert_eq!(value, "~/w.png");
        assert_eq!(vars["source"], "~/.config/sway/config");
    }

    #[test]
    fn non_addresses_survive() {
        for text in [
            "6.12.1-arch1",
            "12:34:56",
            "1920x1080 @ 60Hz",
            "version 1.2.3",
            "999.1.1.1",
            "ratio 16:9",
            "deadbeef cafe",
        ] {
            assert_eq!(scrub_with_home(text, Some("/home/alice")), text, "{text}");
        }
    }

    #[test]
    fn diagnostics_scrub_values_and_paths() {
        let home = Some("/home/alice");
        // Location prefix: path redacted, line kept; value redacted,
        // key kept.
        assert_eq!(
            scrub_diagnostic_with_home(
                "/home/alice/.config/omni-fetch/config.toml:3: `key_color` must be a #RRGGBB color or a color name, got `hunter2`",
                home
            ),
            "***:3: `key_color` must be a #RRGGBB color or a color name, got `***`"
        );
        assert_eq!(
            scrub_diagnostic_with_home("unknown theme `secret-theme`", home),
            "unknown theme `***`"
        );
        assert_eq!(
            scrub_diagnostic_with_home(
                "could not read logo file /srv/private/art.txt: No such file",
                home
            ),
            "could not read logo file ***: No such file"
        );
        assert_eq!(
            scrub_diagnostic_with_home(
                "duplicate key `color` (first defined at line 1); the later value wins",
                home
            ),
            "duplicate key `color` (first defined at line 1); the later value wins"
        );
        // Ratios, dates and module lists are not paths.
        assert_eq!(
            scrub_diagnostic_with_home("ratio 16/9 at 12:30, modules os/cpu", home),
            "ratio 16/9 at 12:30, modules os/cpu"
        );
    }
}

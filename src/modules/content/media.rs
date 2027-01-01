//! Media / player modules: what is currently playing, via MPRIS.
//!
//! On Linux this talks to the session D-Bus directly over its unix socket
//! (EXTERNAL auth, `Hello`, `ListNames`, then
//! `org.freedesktop.DBus.Properties.GetAll` on every
//! `org.mpris.MediaPlayer2.*` name) — no D-Bus library, only std.
//! If the bus cannot be reached, auth/`Hello`/`ListNames` fails, or every
//! player's `GetAll` fails, it falls back to `playerctl --all-players`.
//! A bus that answers but has no MPRIS players is authoritative: no
//! fallback spawn in that case.
//!
//! The whole collection (D-Bus plus possible `playerctl`) is bounded by a
//! ~250 ms budget: the D-Bus phase gets the first ~120 ms (40 ms per
//! player), `playerctl` gets whatever is left. Results are cached for
//! 500 ms so asking for both `media` and `player` in one run costs one
//! collection. When several players exist, `Playing` wins over `Paused`,
//! which wins over anything else (`Stopped`, unknown); ties keep
//! `ListNames` order.
//!
//! On non-Linux both collectors return `None`.

use crate::utils::FastMap;
#[cfg(any(target_os = "linux", test))]
use crate::utils::FastMapExt as _;

/// Collect the current track.
///
/// Value is `"Artist - Title (Album)"`, degrading to `"Artist - Title"`,
/// `"Title (Album)"` or just `"Title"` when fields are missing.
/// Vars (only present when non-empty): `title`, `artist`, `album`,
/// `status` (`Playing`/`Paused`/`Stopped`/…), `player` (MPRIS `Identity`
/// when available, else the bus-name suffix, e.g. `spotify`), `url`
/// (`xesam:url`) and `length_us` (`mpris:length`, microseconds, decimal).
/// Returns `None` when no player reports a title.
#[allow(dead_code)] // Public library API; the binary passes an explicit timeout.
pub fn collect_media() -> Option<(String, FastMap<String, String>)> {
    collect_media_with_timeout(std::time::Duration::from_millis(250))
}

#[cfg(target_os = "linux")]
pub fn collect_media_with_timeout(
    timeout: std::time::Duration,
) -> Option<(String, FastMap<String, String>)> {
    let infos = imp::collect_cached(timeout);
    pick_candidate(&infos, true).map(format_media)
}

#[cfg(not(target_os = "linux"))]
pub fn collect_media_with_timeout(
    _timeout: std::time::Duration,
) -> Option<(String, FastMap<String, String>)> {
    None
}

/// Collect the current player.
///
/// Value is `"Player (Status)"`, e.g. `"Spotify (Playing)"` (just the name
/// when the status is unknown). Vars: `player` and, when known, `status`.
/// Returns `None` when no MPRIS player exists. Unlike [`collect_media`]
/// this does not require a track title.
#[allow(dead_code)] // Public library API; the binary passes an explicit timeout.
pub fn collect_player() -> Option<(String, FastMap<String, String>)> {
    collect_player_with_timeout(std::time::Duration::from_millis(250))
}

#[cfg(target_os = "linux")]
pub fn collect_player_with_timeout(
    timeout: std::time::Duration,
) -> Option<(String, FastMap<String, String>)> {
    let infos = imp::collect_cached(timeout);
    pick_candidate(&infos, false).map(format_player)
}

#[cfg(not(target_os = "linux"))]
pub fn collect_player_with_timeout(
    _timeout: std::time::Duration,
) -> Option<(String, FastMap<String, String>)> {
    None
}

// ---------------------------------------------------------------------------
// Pure helpers (also compiled under `test` on non-Linux so the unit tests
// for parsing/formatting run anywhere).
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MediaInfo {
    player: String,
    status: String,
    title: String,
    artist: String,
    album: String,
    url: String,
    length_us: Option<i64>,
}

/// Trim and replace control characters (newlines in titles etc.) with spaces.
#[cfg(any(target_os = "linux", test))]
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Canonicalise the well-known MPRIS playback statuses; keep anything else
/// as reported.
#[cfg(any(target_os = "linux", test))]
fn normalize_status(s: &str) -> String {
    let s = clean(s);
    for known in ["Playing", "Paused", "Stopped"] {
        if s.eq_ignore_ascii_case(known) {
            return known.to_string();
        }
    }
    s
}

/// Lower is better: Playing, then Paused, then everything else.
#[cfg(any(target_os = "linux", test))]
fn status_rank(status: &str) -> u8 {
    if status.eq_ignore_ascii_case("playing") {
        0
    } else if status.eq_ignore_ascii_case("paused") {
        1
    } else {
        2
    }
}

#[cfg(any(target_os = "linux", test))]
fn pick_index(infos: &[MediaInfo], require_title: bool) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, info) in infos.iter().enumerate() {
        if require_title && clean(&info.title).is_empty() {
            continue;
        }
        match best {
            None => best = Some(i),
            Some(b) if status_rank(&info.status) < status_rank(&infos[b].status) => {
                best = Some(i);
            }
            _ => {}
        }
    }
    best
}

#[cfg(any(target_os = "linux", test))]
fn pick_candidate(infos: &[MediaInfo], require_title: bool) -> Option<&MediaInfo> {
    pick_index(infos, require_title).map(|i| &infos[i])
}

#[cfg(any(target_os = "linux", test))]
fn format_media(info: &MediaInfo) -> (String, FastMap<String, String>) {
    let title = clean(&info.title);
    let artist = clean(&info.artist);
    let album = clean(&info.album);
    let status = normalize_status(&info.status);
    let player = clean(&info.player);
    let url = clean(&info.url);

    let value = match (artist.is_empty(), album.is_empty()) {
        (false, false) => format!("{artist} - {title} ({album})"),
        (false, true) => format!("{artist} - {title}"),
        (true, false) => format!("{title} ({album})"),
        (true, true) => title.clone(),
    };

    let mut vars = FastMap::with_capacity(7);
    vars.insert("title".to_string(), title);
    if !artist.is_empty() {
        vars.insert("artist".to_string(), artist);
    }
    if !album.is_empty() {
        vars.insert("album".to_string(), album);
    }
    if !status.is_empty() {
        vars.insert("status".to_string(), status);
    }
    if !player.is_empty() {
        vars.insert("player".to_string(), player);
    }
    if !url.is_empty() {
        vars.insert("url".to_string(), url);
    }
    if let Some(length) = info.length_us.filter(|l| *l > 0) {
        vars.insert("length_us".to_string(), length.to_string());
    }
    (value, vars)
}

#[cfg(any(target_os = "linux", test))]
fn format_player(info: &MediaInfo) -> (String, FastMap<String, String>) {
    let player = clean(&info.player);
    let status = normalize_status(&info.status);
    let value = if status.is_empty() {
        player.clone()
    } else {
        format!("{player} ({status})")
    };
    let mut vars = FastMap::with_capacity(2);
    if !player.is_empty() {
        vars.insert("player".to_string(), player);
    }
    if !status.is_empty() {
        vars.insert("status".to_string(), status);
    }
    (value, vars)
}

/// `org.mpris.MediaPlayer2.spotify` -> `spotify`,
/// `org.mpris.MediaPlayer2.firefox.instance123` -> `firefox`.
#[cfg(any(target_os = "linux", test))]
fn player_name_from_bus_name(name: &str) -> Option<String> {
    let rest = name.strip_prefix("org.mpris.MediaPlayer2.")?;
    let first = rest.split('.').next().unwrap_or("");
    let first = clean(first);
    if first.is_empty() { None } else { Some(first) }
}

// ---------------------------------------------------------------------------
// Session bus address parsing: `unix:path=/run/user/1000/bus,guid=…`,
// `unix:abstract=/tmp/dbus-XXX,guid=…`, `;`-separated alternatives,
// percent-encoded values.
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum BusAddr {
    Path(Vec<u8>),
    Abstract(Vec<u8>),
}

#[cfg(any(target_os = "linux", test))]
fn percent_decode(s: &str) -> Vec<u8> {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

#[cfg(any(target_os = "linux", test))]
fn parse_bus_address(addr: &str) -> Option<BusAddr> {
    for entry in addr.split(';') {
        let Some(params) = entry.trim().strip_prefix("unix:") else {
            continue;
        };
        let mut path = None;
        let mut abstract_name = None;
        for param in params.split(',') {
            let Some((key, value)) = param.split_once('=') else {
                continue;
            };
            match key {
                "path" => path = Some(percent_decode(value)),
                "abstract" => abstract_name = Some(percent_decode(value)),
                _ => {}
            }
        }
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            return Some(BusAddr::Path(path));
        }
        if let Some(name) = abstract_name.filter(|n| !n.is_empty()) {
            return Some(BusAddr::Abstract(name));
        }
    }
    None
}

/// `\0AUTH EXTERNAL <hex of the uid as ASCII>\r\n`, the first thing sent on
/// the socket.
#[cfg(any(target_os = "linux", test))]
fn auth_external_line(uid: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    out.push(0);
    out.extend_from_slice(b"AUTH EXTERNAL ");
    for b in uid.to_string().bytes() {
        out.extend_from_slice(format!("{b:02x}").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out
}

// ---------------------------------------------------------------------------
// Minimal D-Bus wire codec: enough to build method calls and to parse any
// reply body generically (all basic types, arrays, structs, dict entries,
// variants; little- and big-endian messages).
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", test))]
fn enc_align(buf: &mut Vec<u8>, align: usize) {
    while !buf.len().is_multiple_of(align) {
        buf.push(0);
    }
}

#[cfg(any(target_os = "linux", test))]
fn enc_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

/// STRING / OBJECT_PATH value (alignment 4, u32 length, bytes, NUL).
#[cfg(any(target_os = "linux", test))]
fn enc_string(buf: &mut Vec<u8>, s: &str) {
    enc_align(buf, 4);
    enc_u32(buf, s.len() as u32);
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

/// SIGNATURE value (alignment 1, u8 length, bytes, NUL).
#[cfg(any(target_os = "linux", test))]
fn enc_signature(buf: &mut Vec<u8>, sig: &str) {
    buf.push(sig.len() as u8);
    buf.extend_from_slice(sig.as_bytes());
    buf.push(0);
}

/// A variant holding a string-like value (`s`/`o` via STRING encoding,
/// `g` via SIGNATURE encoding).
#[cfg(any(target_os = "linux", test))]
fn enc_variant_string(buf: &mut Vec<u8>, sig: &str, value: &str) {
    enc_signature(buf, sig);
    if sig == "g" {
        enc_signature(buf, value);
    } else {
        enc_string(buf, value);
    }
}

/// One header field: struct(byte code, variant value), alignment 8.
#[cfg(any(target_os = "linux", test))]
fn enc_header_field(buf: &mut Vec<u8>, code: u8, sig: &str, value: &str) {
    enc_align(buf, 8);
    buf.push(code);
    enc_variant_string(buf, sig, value);
}

#[cfg(any(target_os = "linux", test))]
fn encode_string_body(s: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(s.len() + 8);
    enc_string(&mut buf, s);
    buf
}

#[cfg(any(target_os = "linux", test))]
struct MethodCall<'a> {
    destination: &'a str,
    path: &'a str,
    interface: &'a str,
    member: &'a str,
    signature: Option<&'a str>,
    body: &'a [u8],
}

/// Build a little-endian method-call message. Header field codes:
/// PATH=1, INTERFACE=2, MEMBER=3, DESTINATION=6, SIGNATURE=8.
#[cfg(any(target_os = "linux", test))]
fn build_method_call(serial: u32, call: &MethodCall) -> Vec<u8> {
    let mut buf = Vec::with_capacity(128 + call.body.len());
    buf.extend_from_slice(&[b'l', 1, 0, 1]); // little-endian, method call, no flags, v1
    enc_u32(&mut buf, call.body.len() as u32);
    enc_u32(&mut buf, serial);
    enc_u32(&mut buf, 0); // header-fields length, patched below
    let fields_start = buf.len();
    enc_header_field(&mut buf, 1, "o", call.path);
    enc_header_field(&mut buf, 2, "s", call.interface);
    enc_header_field(&mut buf, 3, "s", call.member);
    enc_header_field(&mut buf, 6, "s", call.destination);
    if let Some(sig) = call.signature {
        enc_header_field(&mut buf, 8, "g", sig);
    }
    let fields_len = (buf.len() - fields_start) as u32;
    buf[12..16].copy_from_slice(&fields_len.to_le_bytes());
    enc_align(&mut buf, 8); // body starts 8-aligned
    buf.extend_from_slice(call.body);
    buf
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq)]
enum Type {
    Byte,
    Bool,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F64,
    Fd,
    Str,
    ObjectPath,
    Signature,
    Variant,
    Array(Box<Type>),
    Struct(Vec<Type>),
    DictEntry(Box<Type>, Box<Type>),
}

#[cfg(any(target_os = "linux", test))]
impl Type {
    fn alignment(&self) -> usize {
        match self {
            Type::Byte | Type::Signature | Type::Variant => 1,
            Type::I16 | Type::U16 => 2,
            Type::Bool
            | Type::I32
            | Type::U32
            | Type::Fd
            | Type::Str
            | Type::ObjectPath
            | Type::Array(_) => 4,
            Type::I64 | Type::U64 | Type::F64 | Type::Struct(_) | Type::DictEntry(..) => 8,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
struct SigParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

#[cfg(any(target_os = "linux", test))]
impl SigParser<'_> {
    fn parse_type(&mut self, depth: usize) -> Option<Type> {
        if depth > 32 {
            return None;
        }
        let code = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(match code {
            b'y' => Type::Byte,
            b'b' => Type::Bool,
            b'n' => Type::I16,
            b'q' => Type::U16,
            b'i' => Type::I32,
            b'u' => Type::U32,
            b'x' => Type::I64,
            b't' => Type::U64,
            b'd' => Type::F64,
            b'h' => Type::Fd,
            b's' => Type::Str,
            b'o' => Type::ObjectPath,
            b'g' => Type::Signature,
            b'v' => Type::Variant,
            b'a' => Type::Array(Box::new(self.parse_type(depth + 1)?)),
            b'(' => {
                let mut fields = Vec::new();
                while *self.bytes.get(self.pos)? != b')' {
                    fields.push(self.parse_type(depth + 1)?);
                }
                self.pos += 1;
                if fields.is_empty() {
                    return None;
                }
                Type::Struct(fields)
            }
            b'{' => {
                let key = self.parse_type(depth + 1)?;
                let value = self.parse_type(depth + 1)?;
                if *self.bytes.get(self.pos)? != b'}' {
                    return None;
                }
                self.pos += 1;
                Type::DictEntry(Box::new(key), Box::new(value))
            }
            _ => return None,
        })
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_signature(sig: &str) -> Option<Vec<Type>> {
    let mut parser = SigParser {
        bytes: sig.as_bytes(),
        pos: 0,
    };
    let mut types = Vec::new();
    while parser.pos < parser.bytes.len() {
        types.push(parser.parse_type(0)?);
    }
    Some(types)
}

#[cfg(any(target_os = "linux", test))]
fn parse_single_type(sig: &str) -> Option<Type> {
    let mut parser = SigParser {
        bytes: sig.as_bytes(),
        pos: 0,
    };
    let ty = parser.parse_type(0)?;
    if parser.pos == parser.bytes.len() {
        Some(ty)
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Byte(u8),
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    /// `ay` byte array, materialized as bytes (never one `Value`
    /// per byte) and capped: see `MAX_DBUS_BYTE_ARRAY`.
    Bytes(Vec<u8>),
    Array(Vec<Value>),
    Struct(Vec<Value>),
    Variant(Box<Value>),
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

#[cfg(any(target_os = "linux", test))]
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    end: usize,
    endian: Endian,
    /// Remaining value budget for this message. A body is at most
    /// 16 MiB on the wire, but expanding it into `Value`s multiplies
    /// that; past the budget the message is rejected and the caller
    /// falls back to playerctl.
    budget: usize,
}

/// Most `ay` payload materialized. MPRIS metadata can carry cover
/// art bytes (`mpris:artUrl` is a string, but some players embed
/// `ay` data); we never read the contents, so anything larger is
/// skipped over without copying.
#[cfg(any(target_os = "linux", test))]
const MAX_DBUS_BYTE_ARRAY: usize = 64 * 1024;
/// Most values parsed from one D-Bus message (header + body).
#[cfg(any(target_os = "linux", test))]
const MAX_DBUS_VALUES: usize = 100_000;

#[cfg(any(target_os = "linux", test))]
impl<'a> Reader<'a> {
    fn align(&mut self, align: usize) -> Option<()> {
        let aligned = self.pos.checked_add(align - 1)? / align * align;
        if aligned > self.end {
            return None;
        }
        self.pos = aligned;
        Some(())
    }

    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        if end > self.end {
            return None;
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    fn uint(&mut self, n: usize) -> Option<u64> {
        let bytes = self.bytes(n)?;
        let mut value = 0u64;
        match self.endian {
            Endian::Little => {
                for (i, b) in bytes.iter().enumerate() {
                    value |= (*b as u64) << (8 * i);
                }
            }
            Endian::Big => {
                for b in bytes {
                    value = (value << 8) | *b as u64;
                }
            }
        }
        Some(value)
    }

    fn parse_value(&mut self, ty: &Type, depth: usize) -> Option<Value> {
        if depth > 64 || self.budget == 0 {
            return None;
        }
        self.budget -= 1;
        Some(match ty {
            Type::Byte => Value::Byte(self.u8()?),
            Type::Bool => {
                self.align(4)?;
                Value::Bool(self.uint(4)? != 0)
            }
            Type::I16 => {
                self.align(2)?;
                Value::I64(self.uint(2)? as u16 as i16 as i64)
            }
            Type::U16 => {
                self.align(2)?;
                Value::U64(self.uint(2)?)
            }
            Type::I32 => {
                self.align(4)?;
                Value::I64(self.uint(4)? as u32 as i32 as i64)
            }
            Type::U32 | Type::Fd => {
                self.align(4)?;
                Value::U64(self.uint(4)?)
            }
            Type::I64 => {
                self.align(8)?;
                Value::I64(self.uint(8)? as i64)
            }
            Type::U64 => {
                self.align(8)?;
                Value::U64(self.uint(8)?)
            }
            Type::F64 => {
                self.align(8)?;
                Value::F64(f64::from_bits(self.uint(8)?))
            }
            Type::Str | Type::ObjectPath => {
                self.align(4)?;
                let len = self.uint(4)? as usize;
                let bytes = self.bytes(len)?;
                if self.u8()? != 0 {
                    return None;
                }
                Value::Str(String::from_utf8_lossy(bytes).into_owned())
            }
            Type::Signature => {
                let len = self.u8()? as usize;
                let bytes = self.bytes(len)?;
                if self.u8()? != 0 {
                    return None;
                }
                Value::Str(String::from_utf8_lossy(bytes).into_owned())
            }
            Type::Variant => {
                let Value::Str(sig) = self.parse_value(&Type::Signature, depth + 1)? else {
                    return None;
                };
                let inner = parse_single_type(&sig)?;
                Value::Variant(Box::new(self.parse_value(&inner, depth + 1)?))
            }
            Type::Array(elem) => {
                self.align(4)?;
                let len = self.uint(4)? as usize;
                if **elem == Type::Byte {
                    // `ay`: copy at most the cap, skip the rest.
                    // Expanding to one Value per byte turned a
                    // 16 MiB body into hundreds of MiB.
                    let bytes = self.bytes(len)?;
                    let keep = len.min(MAX_DBUS_BYTE_ARRAY);
                    return Some(Value::Bytes(bytes[..keep].to_vec()));
                }
                // Padding between the length and the first element is not
                // part of the array length.
                self.align(elem.alignment())?;
                let array_end = self.pos.checked_add(len)?;
                if array_end > self.end {
                    return None;
                }
                let saved_end = self.end;
                self.end = array_end;
                let mut items = Vec::new();
                while self.pos < self.end {
                    items.push(self.parse_value(elem, depth + 1)?);
                }
                let exact = self.pos == array_end;
                self.end = saved_end;
                if !exact {
                    return None;
                }
                Value::Array(items)
            }
            Type::Struct(fields) => {
                self.align(8)?;
                let mut items = Vec::with_capacity(fields.len());
                for field in fields {
                    items.push(self.parse_value(field, depth + 1)?);
                }
                Value::Struct(items)
            }
            Type::DictEntry(key, value) => {
                self.align(8)?;
                let key = self.parse_value(key, depth + 1)?;
                let value = self.parse_value(value, depth + 1)?;
                Value::Struct(vec![key, value])
            }
        })
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq)]
struct Message {
    msg_type: u8,
    reply_serial: Option<u32>,
    signature: String,
    body: Vec<Value>,
}

#[cfg(any(target_os = "linux", test))]
fn read_u32_at(buf: &[u8], offset: usize, endian: Endian) -> u32 {
    let bytes = &buf[offset..offset + 4];
    match endian {
        Endian::Little => u32::from_le_bytes(bytes.try_into().unwrap()),
        Endian::Big => u32::from_be_bytes(bytes.try_into().unwrap()),
    }
}

/// Total length of the message at the front of `buf`:
/// `None` = invalid header, `Some(None)` = need more bytes,
/// `Some(Some(n))` = one complete message of `n` bytes.
#[cfg(any(target_os = "linux", test))]
fn message_total_len(buf: &[u8]) -> Option<Option<usize>> {
    if buf.is_empty() {
        return Some(None);
    }
    let endian = match buf[0] {
        b'l' => Endian::Little,
        b'B' => Endian::Big,
        _ => return None,
    };
    if buf.len() < 16 {
        return Some(None);
    }
    if buf[3] != 1 {
        return None; // protocol version
    }
    let body_len = read_u32_at(buf, 4, endian) as usize;
    let header_len = read_u32_at(buf, 12, endian) as usize;
    if body_len > 16 * 1024 * 1024 || header_len > 1024 * 1024 {
        return None;
    }
    let body_start = (16 + header_len).div_ceil(8) * 8;
    let total = body_start.checked_add(body_len)?;
    if buf.len() < total {
        Some(None)
    } else {
        Some(Some(total))
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_message(buf: &[u8]) -> Option<Message> {
    let total = message_total_len(buf)??;
    let buf = &buf[..total];
    let endian = if buf[0] == b'l' {
        Endian::Little
    } else {
        Endian::Big
    };
    let msg_type = buf[1];
    let body_len = read_u32_at(buf, 4, endian) as usize;
    let header_len = read_u32_at(buf, 12, endian) as usize;

    // Header fields: array of struct(byte, variant) starting at offset 16.
    // REPLY_SERIAL=5 (u), SIGNATURE=8 (g); the rest we do not need.
    let mut reply_serial = None;
    let mut signature = String::new();
    let mut reader = Reader {
        buf,
        pos: 16,
        end: 16 + header_len,
        endian,
        budget: MAX_DBUS_VALUES,
    };
    while reader.pos < reader.end {
        reader.align(8)?;
        if reader.pos >= reader.end {
            break;
        }
        let code = reader.u8()?;
        let value = reader.parse_value(&Type::Variant, 0)?;
        let Value::Variant(inner) = value else {
            return None;
        };
        match (code, *inner) {
            (5, Value::U64(v)) => reply_serial = Some(v as u32),
            (8, Value::Str(s)) => signature = s,
            _ => {}
        }
    }

    let body_start = (16 + header_len).div_ceil(8) * 8;
    let types = parse_signature(&signature)?;
    let mut reader = Reader {
        buf,
        pos: body_start,
        end: body_start + body_len,
        endian,
        budget: MAX_DBUS_VALUES,
    };
    let mut body = Vec::with_capacity(types.len());
    for ty in &types {
        body.push(reader.parse_value(ty, 0)?);
    }
    Some(Message {
        msg_type,
        reply_serial,
        signature,
        body,
    })
}

// ---------------------------------------------------------------------------
// Extracting MPRIS data from parsed values.
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "linux", test))]
fn as_str(value: &Value) -> Option<&str> {
    match value {
        Value::Str(s) => Some(s),
        Value::Variant(inner) => as_str(inner),
        _ => None,
    }
}

/// Entries of an `a{sv}` value (possibly wrapped in a variant).
#[cfg(any(target_os = "linux", test))]
fn dict_entries(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Array(items) => Some(items),
        Value::Variant(inner) => dict_entries(inner),
        _ => None,
    }
}

/// Look up `key` in `a{sv}` entries; returns the unwrapped variant value.
#[cfg(any(target_os = "linux", test))]
fn dict_get<'a>(entries: &'a [Value], key: &str) -> Option<&'a Value> {
    for entry in entries {
        let Value::Struct(pair) = entry else {
            continue;
        };
        if pair.len() != 2 {
            continue;
        }
        if as_str(&pair[0]) == Some(key) {
            return Some(match &pair[1] {
                Value::Variant(inner) => inner,
                other => other,
            });
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn dict_str(entries: &[Value], key: &str) -> String {
    dict_get(entries, key)
        .and_then(as_str)
        .map(clean)
        .unwrap_or_default()
}

/// `xesam:artist` is `as` per spec, but some players send a plain `s`.
#[cfg(any(target_os = "linux", test))]
fn metadata_artist(entries: &[Value], key: &str) -> String {
    match dict_get(entries, key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(as_str)
            .map(clean)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Some(value) => as_str(value).map(clean).unwrap_or_default(),
        None => String::new(),
    }
}

/// Build a `MediaInfo` from the `a{sv}` of
/// `Properties.GetAll("org.mpris.MediaPlayer2.Player")`.
#[cfg(any(target_os = "linux", test))]
fn info_from_player_getall(bus_name: &str, entries: &[Value]) -> MediaInfo {
    let metadata = dict_get(entries, "Metadata")
        .and_then(dict_entries)
        .unwrap_or(&[]);
    let mut artist = metadata_artist(metadata, "xesam:artist");
    if artist.is_empty() {
        artist = metadata_artist(metadata, "xesam:albumArtist");
    }
    let length_us = match dict_get(metadata, "mpris:length") {
        Some(Value::I64(v)) if *v > 0 => Some(*v),
        Some(Value::U64(v)) => i64::try_from(*v).ok().filter(|v| *v > 0),
        _ => None,
    };
    MediaInfo {
        player: player_name_from_bus_name(bus_name).unwrap_or_default(),
        status: normalize_status(&dict_str(entries, "PlaybackStatus")),
        title: dict_str(metadata, "xesam:title"),
        artist,
        album: dict_str(metadata, "xesam:album"),
        url: dict_str(metadata, "xesam:url"),
        length_us,
    }
}

/// `Identity` from `Properties.GetAll("org.mpris.MediaPlayer2")`.
#[cfg(any(target_os = "linux", test))]
fn identity_from_getall(entries: &[Value]) -> Option<String> {
    let identity = dict_str(entries, "Identity");
    if identity.is_empty() {
        None
    } else {
        Some(identity)
    }
}

/// MPRIS bus names from a `ListNames` reply body (`as`), deduplicated,
/// capped so a bus full of player instances cannot eat the budget.
#[cfg(any(target_os = "linux", test))]
fn names_from_listnames(body: &[Value]) -> Vec<String> {
    const MAX_PLAYERS: usize = 16;
    let mut names: Vec<String> = Vec::new();
    let Some(Value::Array(items)) = body.first() else {
        return names;
    };
    for item in items {
        let Some(name) = as_str(item) else {
            continue;
        };
        if player_name_from_bus_name(name).is_some() && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
            if names.len() >= MAX_PLAYERS {
                break;
            }
        }
    }
    names
}

// ---------------------------------------------------------------------------
// playerctl fallback output parsing. Fields are separated by U+001F (unit
// separator, which does not occur in titles in practice); title goes last
// so a separator inside it can be rejoined instead of shifting fields.
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
const PLAYERCTL_FORMAT: &str = "{{playerName}}\u{1f}{{status}}\u{1f}{{artist}}\u{1f}{{album}}\u{1f}{{xesam:url}}\u{1f}{{mpris:length}}\u{1f}{{title}}";

#[cfg(any(target_os = "linux", test))]
fn parse_playerctl_output(output: &str) -> Vec<MediaInfo> {
    let mut infos = Vec::new();
    for line in output.lines() {
        let fields: Vec<&str> = line.split('\u{1f}').collect();
        if fields.len() < 7 {
            continue;
        }
        let title = clean(&fields[6..].join(" "));
        let mut player = clean(fields[0]);
        if player.is_empty() && title.is_empty() {
            continue;
        }
        if player.is_empty() {
            player = "playerctl".to_string();
        }
        infos.push(MediaInfo {
            player,
            status: normalize_status(fields[1]),
            title,
            artist: clean(fields[2]),
            album: clean(fields[3]),
            url: clean(fields[4]),
            length_us: fields[5].trim().parse::<i64>().ok().filter(|v| *v > 0),
        });
    }
    infos
}

// ---------------------------------------------------------------------------
// Linux runtime: socket, deadlines, playerctl process.
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::io::{Read, Write};
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::net::{SocketAddr, UnixStream};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Default whole-collection budget when no timeout is configured;
    /// the D-Bus phase gets the first ~48% of the total, the rest
    /// stays available for the playerctl fallback.
    /// One player's GetAll (or the Identity lookup) may not eat more.
    const PER_CALL_BUDGET: Duration = Duration::from_millis(40);
    const CACHE_TTL: Duration = Duration::from_millis(500);

    static CACHE: Mutex<Option<(Instant, Arc<[MediaInfo]>)>> = Mutex::new(None);

    pub fn collect_cached(total_budget: Duration) -> Arc<[MediaInfo]> {
        if let Ok(guard) = CACHE.lock()
            && let Some((at, infos)) = guard.as_ref()
            && at.elapsed() < CACHE_TTL
        {
            return Arc::clone(infos);
        }
        let infos: Arc<[MediaInfo]> = Arc::from(collect_uncached(total_budget));
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((Instant::now(), Arc::clone(&infos)));
        }
        infos
    }

    fn collect_uncached(total_budget: Duration) -> Vec<MediaInfo> {
        let start = Instant::now();
        let dbus_budget = total_budget.mul_f64(0.48);
        match collect_via_dbus(start + dbus_budget, start + total_budget) {
            DbusOutcome::Players(infos) => infos,
            DbusOutcome::Failed => collect_via_playerctl(start + total_budget),
        }
    }

    enum DbusOutcome {
        /// Bus answered. Empty vec means: no MPRIS players, authoritatively.
        Players(Vec<MediaInfo>),
        /// Bus unreachable / protocol failure / every GetAll failed.
        Failed,
    }

    fn remaining(deadline: Instant) -> Option<Duration> {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    }

    fn call_deadline(limit: Instant, cap: Duration) -> Option<Instant> {
        let now = Instant::now();
        if now >= limit {
            None
        } else {
            Some(limit.min(now + cap))
        }
    }

    // Declared directly instead of via the libc crate: it is the only libc
    // symbol this module needs, and keeping the file std-only lets it be
    // compiled and unit-tested standalone with plain rustc.
    unsafe extern "C" {
        fn getuid() -> u32;
    }

    fn uid() -> u32 {
        // SAFETY: getuid takes no arguments and cannot fail.
        unsafe { getuid() }
    }

    fn bus_candidates() -> Vec<BusAddr> {
        fn push_unique(out: &mut Vec<BusAddr>, addr: BusAddr) {
            if !out.contains(&addr) {
                out.push(addr);
            }
        }
        let mut out = Vec::with_capacity(3);
        if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            && let Some(parsed) = parse_bus_address(&addr)
        {
            push_unique(&mut out, parsed);
        }
        if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
            && dir.starts_with('/')
        {
            let path = format!("{}/bus", dir.trim_end_matches('/'));
            push_unique(&mut out, BusAddr::Path(path.into_bytes()));
        }
        push_unique(
            &mut out,
            BusAddr::Path(format!("/run/user/{}/bus", uid()).into_bytes()),
        );
        out
    }

    fn connect(addr: &BusAddr, deadline: Instant) -> Option<UnixStream> {
        remaining(deadline)?;
        // UnixStream has no connect timeout; a local session-bus connect
        // either succeeds or is refused immediately in practice.
        match addr {
            BusAddr::Path(bytes) => {
                UnixStream::connect(PathBuf::from(std::ffi::OsString::from_vec(bytes.clone()))).ok()
            }
            BusAddr::Abstract(name) => {
                let sockaddr = SocketAddr::from_abstract_name(name).ok()?;
                UnixStream::connect_addr(&sockaddr).ok()
            }
        }
    }

    fn read_auth_line(stream: &mut UnixStream, deadline: Instant) -> Option<String> {
        let mut line = Vec::with_capacity(64);
        loop {
            stream.set_read_timeout(remaining(deadline)).ok()?;
            let mut byte = [0u8; 1];
            match stream.read(&mut byte) {
                Ok(0) => return None,
                Ok(_) => {
                    if byte[0] == b'\n' {
                        return Some(String::from_utf8_lossy(&line).trim().to_string());
                    }
                    line.push(byte[0]);
                    if line.len() > 512 {
                        return None;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
    }

    fn authenticate(stream: &mut UnixStream, deadline: Instant) -> bool {
        let write = |stream: &mut UnixStream, bytes: &[u8]| -> bool {
            match remaining(deadline) {
                Some(left) => {
                    stream.set_write_timeout(Some(left)).is_ok() && stream.write_all(bytes).is_ok()
                }
                None => false,
            }
        };
        if !write(stream, &auth_external_line(uid())) {
            return false;
        }
        let Some(reply) = read_auth_line(stream, deadline) else {
            return false;
        };
        if !reply.starts_with("OK ") {
            return false; // REJECTED or anything unexpected: playerctl's problem now
        }
        write(stream, b"BEGIN\r\n")
    }

    /// A D-Bus connection with a leftover buffer: a per-player timeout can
    /// fire mid-message, and the partial bytes must survive so the next
    /// call still parses framed messages (late replies are skipped by
    /// serial).
    struct Conn {
        stream: UnixStream,
        buf: Vec<u8>,
        serial: u32,
        broken: bool,
    }

    impl Conn {
        fn call(&mut self, call: &MethodCall, deadline: Instant) -> Option<Message> {
            if self.broken {
                return None;
            }
            self.serial = self.serial.wrapping_add(1);
            if self.serial == 0 {
                self.serial = 1;
            }
            let serial = self.serial;
            let message = build_method_call(serial, call);
            self.stream.set_write_timeout(remaining(deadline)).ok()?;
            if self.stream.write_all(&message).is_err() {
                self.broken = true;
                return None;
            }
            // Skip signals and late replies to earlier, timed-out calls.
            for _ in 0..128 {
                let reply = self.read_message(deadline)?;
                if reply.reply_serial == Some(serial) {
                    // Type 2 = method return; type 3 = error.
                    return if reply.msg_type == 2 {
                        Some(reply)
                    } else {
                        None
                    };
                }
            }
            None
        }

        fn read_message(&mut self, deadline: Instant) -> Option<Message> {
            loop {
                match message_total_len(&self.buf) {
                    None => {
                        self.broken = true;
                        return None;
                    }
                    Some(Some(total)) => {
                        // Parsed fields are owned; only the unread tail must survive.
                        let message = parse_message(&self.buf[..total]);
                        self.buf.drain(..total);
                        match message {
                            Some(message) => return Some(message),
                            None => {
                                self.broken = true;
                                return None;
                            }
                        }
                    }
                    Some(None) => {}
                }
                self.stream.set_read_timeout(remaining(deadline)).ok()?;
                let mut chunk = [0u8; 8192];
                match self.stream.read(&mut chunk) {
                    Ok(0) => {
                        self.broken = true;
                        return None;
                    }
                    Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    // Timeout: keep `buf` (possibly a partial message) for
                    // the next call; the connection is not desynced.
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        return None;
                    }
                    Err(_) => {
                        self.broken = true;
                        return None;
                    }
                }
            }
        }
    }

    fn bus_call(member: &str) -> MethodCall<'_> {
        MethodCall {
            destination: "org.freedesktop.DBus",
            path: "/org/freedesktop/DBus",
            interface: "org.freedesktop.DBus",
            member,
            signature: None,
            body: &[],
        }
    }

    fn get_all_call<'a>(destination: &'a str, body: &'a [u8]) -> MethodCall<'a> {
        MethodCall {
            destination,
            path: "/org/mpris/MediaPlayer2",
            interface: "org.freedesktop.DBus.Properties",
            member: "GetAll",
            signature: Some("s"),
            body,
        }
    }

    fn collect_via_dbus(dbus_deadline: Instant, total_deadline: Instant) -> DbusOutcome {
        for addr in bus_candidates() {
            let Some(mut stream) = connect(&addr, dbus_deadline) else {
                continue;
            };
            if !authenticate(&mut stream, dbus_deadline) {
                continue;
            }
            let mut conn = Conn {
                stream,
                buf: Vec::new(),
                serial: 0,
                broken: false,
            };
            // Hello: if this candidate is not really a bus, try the next
            // address. Once Hello succeeds this is the session bus, and
            // later failures go to the playerctl fallback instead.
            if conn.call(&bus_call("Hello"), dbus_deadline).is_none() {
                continue;
            }
            let Some(names_msg) = conn.call(&bus_call("ListNames"), dbus_deadline) else {
                return DbusOutcome::Failed;
            };
            if names_msg.signature != "as" {
                return DbusOutcome::Failed;
            }
            let names = names_from_listnames(&names_msg.body);
            if names.is_empty() {
                return DbusOutcome::Players(Vec::new());
            }

            let mut infos: Vec<MediaInfo> = Vec::new();
            let mut info_bus_names: Vec<String> = Vec::new();
            for name in &names {
                if conn.broken {
                    break;
                }
                let Some(deadline) = call_deadline(dbus_deadline, PER_CALL_BUDGET) else {
                    break;
                };
                let body = encode_string_body("org.mpris.MediaPlayer2.Player");
                if let Some(msg) = conn.call(&get_all_call(name, &body), deadline)
                    && msg.signature == "a{sv}"
                    && let Some(entries) = msg.body.first().and_then(dict_entries)
                {
                    infos.push(info_from_player_getall(name, entries));
                    info_bus_names.push(name.clone());
                }
            }
            if infos.is_empty() {
                // Players exist but none answered us; playerctl may fare
                // better (different timing, battle-tested parser).
                return DbusOutcome::Failed;
            }

            // Pretty player name (Identity) only for the candidates that
            // will actually be shown: best overall and best with a title.
            let mut wanted: Vec<usize> = Vec::new();
            for require_title in [false, true] {
                if let Some(i) = pick_index(&infos, require_title)
                    && !wanted.contains(&i)
                {
                    wanted.push(i);
                }
            }
            for i in wanted {
                if conn.broken {
                    break;
                }
                let Some(deadline) = call_deadline(total_deadline, PER_CALL_BUDGET) else {
                    break;
                };
                let body = encode_string_body("org.mpris.MediaPlayer2");
                let destination = info_bus_names[i].clone();
                if let Some(msg) = conn.call(&get_all_call(&destination, &body), deadline)
                    && msg.signature == "a{sv}"
                    && let Some(entries) = msg.body.first().and_then(dict_entries)
                    && let Some(identity) = identity_from_getall(entries)
                {
                    infos[i].player = identity;
                }
            }
            return DbusOutcome::Players(infos);
        }
        DbusOutcome::Failed
    }

    fn collect_via_playerctl(deadline: Instant) -> Vec<MediaInfo> {
        collect_via_playerctl_with(std::path::Path::new("playerctl"), deadline)
    }

    /// Run playerctl, draining stdout and stderr on reader threads
    /// while waiting. Reading only after exit deadlocks once output
    /// exceeds the pipe buffer: the child blocks writing, the parent
    /// blocks waiting, and the deadline kill discards everything.
    /// Stdout is kept up to a cap and discarded past it; stderr is
    /// drained and discarded, so neither pipe can stall the child.
    fn collect_via_playerctl_with(program: &std::path::Path, deadline: Instant) -> Vec<MediaInfo> {
        if remaining(deadline).is_none() {
            return Vec::new();
        }
        let mut child = match Command::new(program)
            .args(["--all-players", "metadata", "--format", PLAYERCTL_FORMAT])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return Vec::new(), // not installed
        };
        const MAX_OUTPUT: usize = 64 * 1024;
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        if let Some(mut stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                let mut sent = 0usize;
                let mut chunk = [0u8; 8192];
                loop {
                    match stdout.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sent < MAX_OUTPUT {
                                let take = n.min(MAX_OUTPUT - sent);
                                if tx.send(chunk[..take].to_vec()).is_err() {
                                    break;
                                }
                                sent += take;
                            }
                            // Past the cap: keep draining, discard.
                        }
                    }
                }
            });
        }
        if let Some(mut stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                while matches!(stderr.read(&mut chunk), Ok(n) if n > 0) {}
            });
        }
        let mut output: Vec<u8> = Vec::new();
        let mut stdout_eof = false;
        loop {
            if !stdout_eof {
                match rx.recv_timeout(Duration::from_millis(2)) {
                    Ok(chunk) => output.extend_from_slice(&chunk),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => stdout_eof = true,
                }
                while let Ok(chunk) = rx.try_recv() {
                    output.extend_from_slice(&chunk);
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if remaining(deadline).is_none() {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Vec::new();
                    }
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Vec::new();
                }
            }
        }
        // Child exited; collect whatever is still in flight, briefly
        // (a grandchild holding the pipe must not hang us).
        if !stdout_eof {
            let grace = Instant::now() + Duration::from_millis(100);
            loop {
                let left = grace.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                match rx.recv_timeout(left) {
                    Ok(chunk) => output.extend_from_slice(&chunk),
                    Err(_) => break,
                }
            }
        }
        parse_playerctl_output(&String::from_utf8_lossy(&output))
    }

    #[cfg(test)]
    mod playerctl_tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt as _;

        #[test]
        fn flooding_playerctl_does_not_deadlock() {
            // Fake playerctl: one valid line, then far more than a
            // pipe buffer on both stdout and stderr. Reading after
            // exit would deadlock until the deadline.
            let dir =
                std::env::temp_dir().join(format!("omni-fetch-playerctl-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let script = dir.join("playerctl");
            std::fs::write(
                &script,
                "#!/bin/sh\n\
                 printf 'spotify\\037Playing\\037Artist\\037Album\\037\\0371000\\037Title\\n'\n\
                 head -c 300000 /dev/zero | tr '\\0' x\n\
                 head -c 300000 /dev/zero | tr '\\0' y >&2\n",
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let infos =
                collect_via_playerctl_with(&script, Instant::now() + Duration::from_secs(10));
            assert_eq!(infos.len(), 1, "{infos:?}");
            assert_eq!(infos[0].player, "spotify");
            assert_eq!(infos[0].title, "Title");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(player: &str, status: &str, title: &str) -> MediaInfo {
        MediaInfo {
            player: player.to_string(),
            status: status.to_string(),
            title: title.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn format_media_full_and_degraded() {
        let mut full = info("Spotify", "Playing", "Blue in Green");
        full.artist = "Miles Davis".to_string();
        full.album = "Kind of Blue".to_string();
        full.url = "file:///music/blue.flac".to_string();
        full.length_us = Some(337_000_000);
        let (value, vars) = format_media(&full);
        assert_eq!(value, "Miles Davis - Blue in Green (Kind of Blue)");
        assert_eq!(vars["title"], "Blue in Green");
        assert_eq!(vars["artist"], "Miles Davis");
        assert_eq!(vars["album"], "Kind of Blue");
        assert_eq!(vars["status"], "Playing");
        assert_eq!(vars["player"], "Spotify");
        assert_eq!(vars["url"], "file:///music/blue.flac");
        assert_eq!(vars["length_us"], "337000000");

        let (value, vars) = format_media(&info("mpv", "Paused", "movie.mkv"));
        assert_eq!(value, "movie.mkv");
        assert_eq!(vars.len(), 3); // title, status, player only
        assert!(!vars.contains_key("artist"));
        assert!(!vars.contains_key("length_us"));

        let mut no_album = info("vlc", "Playing", "Song");
        no_album.artist = "Artist".to_string();
        assert_eq!(format_media(&no_album).0, "Artist - Song");

        let mut no_artist = info("vlc", "Playing", "Song");
        no_artist.album = "Album".to_string();
        assert_eq!(format_media(&no_artist).0, "Song (Album)");
    }

    #[test]
    fn format_player_value_and_vars() {
        let (value, vars) = format_player(&info("Spotify", "playing", "ignored"));
        assert_eq!(value, "Spotify (Playing)"); // status canonicalised
        assert_eq!(vars["player"], "Spotify");
        assert_eq!(vars["status"], "Playing");
        assert_eq!(vars.len(), 2);

        let (value, vars) = format_player(&info("mpv", "", ""));
        assert_eq!(value, "mpv");
        assert!(!vars.contains_key("status"));
    }

    #[test]
    fn pick_prefers_playing_then_paused() {
        let infos = vec![
            info("a", "Stopped", "t1"),
            info("b", "Paused", "t2"),
            info("c", "Playing", "t3"),
            info("d", "Playing", "t4"),
        ];
        // First Playing wins among equals.
        assert_eq!(pick_candidate(&infos, false).unwrap().player, "c");
        assert_eq!(pick_candidate(&infos[..2], false).unwrap().player, "b");
        assert_eq!(pick_candidate(&infos[..1], false).unwrap().player, "a");
        assert!(pick_candidate(&[], false).is_none());

        // Media needs a title: an untitled Playing player is skipped.
        let infos = vec![
            info("browser", "Playing", ""),
            info("mpd", "Paused", "Song"),
        ];
        assert_eq!(pick_candidate(&infos, true).unwrap().player, "mpd");
        assert_eq!(pick_candidate(&infos, false).unwrap().player, "browser");
    }

    #[test]
    fn bus_address_parsing() {
        assert_eq!(
            parse_bus_address("unix:path=/run/user/1000/bus,guid=abc"),
            Some(BusAddr::Path(b"/run/user/1000/bus".to_vec()))
        );
        assert_eq!(
            parse_bus_address("unix:abstract=/tmp/dbus-XYZ,guid=abc"),
            Some(BusAddr::Abstract(b"/tmp/dbus-XYZ".to_vec()))
        );
        // Percent-encoded path, non-unix entries skipped.
        assert_eq!(
            parse_bus_address("tcp:host=localhost,port=1234;unix:path=/run/user/1000/my%20bus"),
            Some(BusAddr::Path(b"/run/user/1000/my bus".to_vec()))
        );
        assert_eq!(parse_bus_address("tcp:host=localhost,port=1234"), None);
        assert_eq!(parse_bus_address(""), None);
        assert_eq!(parse_bus_address("unix:guid=abc"), None);
    }

    #[test]
    fn auth_line_is_hex_uid() {
        // "1000" in hex ASCII.
        assert_eq!(auth_external_line(1000), b"\0AUTH EXTERNAL 31303030\r\n");
        assert_eq!(auth_external_line(0), b"\0AUTH EXTERNAL 30\r\n");
    }

    #[test]
    fn player_name_from_bus_name_cases() {
        assert_eq!(
            player_name_from_bus_name("org.mpris.MediaPlayer2.spotify").as_deref(),
            Some("spotify")
        );
        assert_eq!(
            player_name_from_bus_name("org.mpris.MediaPlayer2.firefox.instance123").as_deref(),
            Some("firefox")
        );
        assert_eq!(player_name_from_bus_name("org.mpris.MediaPlayer2."), None);
        assert_eq!(player_name_from_bus_name("org.freedesktop.DBus"), None);
    }

    #[test]
    fn signature_parsing() {
        assert_eq!(
            parse_signature("a{sv}asx"),
            Some(vec![
                Type::Array(Box::new(Type::DictEntry(
                    Box::new(Type::Str),
                    Box::new(Type::Variant)
                ))),
                Type::Array(Box::new(Type::Str)),
                Type::I64,
            ])
        );
        assert_eq!(parse_signature(""), Some(vec![]));
        assert_eq!(parse_signature("z"), None);
        assert_eq!(parse_signature("a{"), None);
        assert_eq!(parse_signature("()"), None);
        assert_eq!(parse_single_type("ss"), None);
    }

    // -- Synthetic message construction for parser tests --------------------

    fn push_dict_entry(
        buf: &mut Vec<u8>,
        key: &str,
        sig: &str,
        encode_value: impl FnOnce(&mut Vec<u8>),
    ) {
        enc_align(buf, 8);
        enc_string(buf, key);
        enc_signature(buf, sig);
        encode_value(buf);
    }

    fn push_dict_entry_string(buf: &mut Vec<u8>, key: &str, value: &str) {
        let value = value.to_string();
        push_dict_entry(buf, key, "s", move |buf| enc_string(buf, &value));
    }

    /// `a{sv}` array value; `entries` writes the dict entries.
    fn push_dict(buf: &mut Vec<u8>, entries: impl FnOnce(&mut Vec<u8>)) {
        enc_align(buf, 4);
        let len_at = buf.len();
        enc_u32(buf, 0);
        enc_align(buf, 8); // dict-entry alignment; padding not in length
        let start = buf.len();
        entries(buf);
        let len = (buf.len() - start) as u32;
        buf[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
    }

    fn push_string_array(buf: &mut Vec<u8>, items: &[&str]) {
        enc_align(buf, 4);
        let len_at = buf.len();
        enc_u32(buf, 0);
        let start = buf.len();
        for item in items {
            enc_string(buf, item);
        }
        let len = (buf.len() - start) as u32;
        buf[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
    }

    fn build_reply(reply_serial: u32, signature: &str, body: &[u8]) -> Vec<u8> {
        let mut buf = vec![b'l', 2, 0, 1]; // little-endian, method return
        enc_u32(&mut buf, body.len() as u32);
        enc_u32(&mut buf, 99); // own serial
        enc_u32(&mut buf, 0);
        let fields_start = buf.len();
        // REPLY_SERIAL=5, variant "u"
        enc_align(&mut buf, 8);
        buf.push(5);
        enc_signature(&mut buf, "u");
        enc_align(&mut buf, 4);
        enc_u32(&mut buf, reply_serial);
        enc_header_field(&mut buf, 8, "g", signature);
        let fields_len = (buf.len() - fields_start) as u32;
        buf[12..16].copy_from_slice(&fields_len.to_le_bytes());
        enc_align(&mut buf, 8);
        buf.extend_from_slice(body);
        buf
    }

    #[test]
    fn method_call_round_trips_through_parser() {
        let body = encode_string_body("org.mpris.MediaPlayer2.Player");
        let raw = build_method_call(
            7,
            &MethodCall {
                destination: "org.mpris.MediaPlayer2.spotify",
                path: "/org/mpris/MediaPlayer2",
                interface: "org.freedesktop.DBus.Properties",
                member: "GetAll",
                signature: Some("s"),
                body: &body,
            },
        );
        assert_eq!(message_total_len(&raw), Some(Some(raw.len())));
        let msg = parse_message(&raw).unwrap();
        assert_eq!(msg.msg_type, 1);
        assert_eq!(msg.reply_serial, None);
        assert_eq!(msg.signature, "s");
        assert_eq!(
            msg.body,
            vec![Value::Str("org.mpris.MediaPlayer2.Player".to_string())]
        );
    }

    #[test]
    fn getall_reply_parses_into_media_info() {
        let mut body = Vec::new();
        push_dict(&mut body, |buf| {
            push_dict_entry_string(buf, "PlaybackStatus", "Playing");
            push_dict_entry(buf, "Rate", "d", |buf| {
                enc_align(buf, 8);
                buf.extend_from_slice(&1.0f64.to_le_bytes());
            });
            push_dict_entry(buf, "CanPlay", "b", |buf| {
                enc_align(buf, 4);
                enc_u32(buf, 1);
            });
            push_dict_entry(buf, "Metadata", "a{sv}", |buf| {
                push_dict(buf, |buf| {
                    push_dict_entry_string(buf, "xesam:title", "Blue in Green");
                    push_dict_entry(buf, "xesam:artist", "as", |buf| {
                        push_string_array(buf, &["Miles Davis", "Bill Evans"]);
                    });
                    push_dict_entry_string(buf, "xesam:album", "Kind of Blue");
                    push_dict_entry_string(buf, "xesam:url", "file:///music/blue.flac");
                    push_dict_entry(buf, "mpris:length", "x", |buf| {
                        enc_align(buf, 8);
                        buf.extend_from_slice(&337_000_000i64.to_le_bytes());
                    });
                    push_dict_entry(buf, "xesam:trackNumber", "i", |buf| {
                        enc_align(buf, 4);
                        enc_u32(buf, 3);
                    });
                });
            });
            push_dict_entry(buf, "Position", "x", |buf| {
                enc_align(buf, 8);
                buf.extend_from_slice(&42_000_000i64.to_le_bytes());
            });
        });
        let raw = build_reply(3, "a{sv}", &body);
        let msg = parse_message(&raw).unwrap();
        assert_eq!(msg.msg_type, 2);
        assert_eq!(msg.reply_serial, Some(3));
        assert_eq!(msg.signature, "a{sv}");

        let entries = msg.body.first().and_then(dict_entries).unwrap();
        let info = info_from_player_getall("org.mpris.MediaPlayer2.spotify", entries);
        assert_eq!(info.player, "spotify");
        assert_eq!(info.status, "Playing");
        assert_eq!(info.title, "Blue in Green");
        assert_eq!(info.artist, "Miles Davis, Bill Evans");
        assert_eq!(info.album, "Kind of Blue");
        assert_eq!(info.url, "file:///music/blue.flac");
        assert_eq!(info.length_us, Some(337_000_000));
        assert_eq!(
            format_media(&info).0,
            "Miles Davis, Bill Evans - Blue in Green (Kind of Blue)"
        );
    }

    #[test]
    fn identity_and_listnames_extraction() {
        let mut body = Vec::new();
        push_dict(&mut body, |buf| {
            push_dict_entry_string(buf, "Identity", "Spotify");
            push_dict_entry_string(buf, "DesktopEntry", "spotify");
        });
        let msg = parse_message(&build_reply(1, "a{sv}", &body)).unwrap();
        let entries = msg.body.first().and_then(dict_entries).unwrap();
        assert_eq!(identity_from_getall(entries).as_deref(), Some("Spotify"));

        let mut body = Vec::new();
        push_string_array(
            &mut body,
            &[
                "org.freedesktop.DBus",
                ":1.42",
                "org.mpris.MediaPlayer2.spotify",
                "org.mpris.MediaPlayer2.firefox.instance7",
                "org.mpris.MediaPlayer2.spotify", // duplicate
            ],
        );
        let msg = parse_message(&build_reply(2, "as", &body)).unwrap();
        assert_eq!(
            names_from_listnames(&msg.body),
            vec![
                "org.mpris.MediaPlayer2.spotify".to_string(),
                "org.mpris.MediaPlayer2.firefox.instance7".to_string(),
            ]
        );
    }

    #[test]
    fn big_endian_values_parse() {
        // STRING "hi" and INT64 -2, big-endian.
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u32.to_be_bytes());
        buf.extend_from_slice(b"hi\0");
        buf.push(0); // pad 7 -> 8 for the INT64 alignment
        buf.extend_from_slice(&(-2i64).to_be_bytes());
        let mut reader = Reader {
            buf: &buf,
            pos: 0,
            end: buf.len(),
            endian: Endian::Big,
            budget: MAX_DBUS_VALUES,
        };
        assert_eq!(
            reader.parse_value(&Type::Str, 0),
            Some(Value::Str("hi".to_string()))
        );
        assert_eq!(reader.parse_value(&Type::I64, 0), Some(Value::I64(-2)));
    }

    #[test]
    fn malformed_messages_are_rejected() {
        assert_eq!(message_total_len(&[]), Some(None));
        assert_eq!(message_total_len(b"xyz"), None); // bad endian byte
        assert!(parse_message(b"l\x02\0\x01").is_none()); // truncated header

        let mut body = Vec::new();
        push_string_array(&mut body, &["org.mpris.MediaPlayer2.mpv"]);
        let raw = build_reply(1, "as", &body);
        // Incomplete: needs more bytes, not invalid.
        assert_eq!(message_total_len(&raw[..20]), Some(None));
        assert!(parse_message(&raw[..raw.len() - 3]).is_none());

        // Absurd body length is invalid, not "incomplete".
        let mut bad = raw.clone();
        bad[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(message_total_len(&bad), None);
    }

    #[test]
    fn playerctl_output_parsing() {
        let output = concat!(
            "spotify\u{1f}Playing\u{1f}Miles Davis\u{1f}Kind of Blue\u{1f}",
            "file:///music/blue.flac\u{1f}337000000\u{1f}Blue in Green\n",
            "firefox\u{1f}Paused\u{1f}\u{1f}\u{1f}https://example.com/v\u{1f}0\u{1f}Some Video\n",
            "garbage line without separators\n",
        );
        let infos = parse_playerctl_output(output);
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].player, "spotify");
        assert_eq!(infos[0].status, "Playing");
        assert_eq!(infos[0].title, "Blue in Green");
        assert_eq!(infos[0].artist, "Miles Davis");
        assert_eq!(infos[0].length_us, Some(337_000_000));
        assert_eq!(infos[1].status, "Paused");
        assert_eq!(infos[1].length_us, None); // 0 = unknown
        assert_eq!(pick_candidate(&infos, true).unwrap().player, "spotify");

        assert!(parse_playerctl_output("").is_empty());
        assert!(parse_playerctl_output("No players found\n").is_empty());
    }

    #[test]
    fn byte_arrays_are_capped_not_expanded() {
        // ay with 1 MiB of payload, then a string: the array is
        // materialized as capped bytes and parsing continues.
        let payload = 1024 * 1024usize;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(payload as u32).to_le_bytes());
        buf.resize(buf.len() + payload, 0xAB);
        // String after the array (4-aligned already).
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(b"hi\0");
        let mut reader = Reader {
            buf: &buf,
            pos: 0,
            end: buf.len(),
            endian: Endian::Little,
            budget: MAX_DBUS_VALUES,
        };
        let value = reader
            .parse_value(&Type::Array(Box::new(Type::Byte)), 0)
            .expect("ay parses");
        match value {
            Value::Bytes(bytes) => assert_eq!(bytes.len(), MAX_DBUS_BYTE_ARRAY),
            other => panic!("expected Bytes, got {other:?}"),
        }
        assert_eq!(
            reader.parse_value(&Type::Str, 0),
            Some(Value::Str("hi".to_string()))
        );
        // The value budget rejects absurd element counts.
        let mut reader = Reader {
            buf: &buf,
            pos: 0,
            end: buf.len(),
            endian: Endian::Little,
            budget: 0,
        };
        assert!(reader.parse_value(&Type::Byte, 0).is_none());
    }
}

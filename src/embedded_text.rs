//! Help text and shell completion scripts, deflated into one blob by
//! `build.rs` (~14.6 KiB of text becomes ~4.6 KiB; the four scripts
//! and the help share most of their vocabulary, so one stream beats
//! five). Inflated only on `--help` / `--completion`, never on the
//! default path. Sources stay editable as plain files:
//! `src/help.txt` and `src/completion/{bash,zsh,fish,powershell}.txt`.

include!(concat!(env!("OUT_DIR"), "/texts_generated.rs"));

pub const HELP: usize = 0;
pub const BASH: usize = 1;
pub const ZSH: usize = 2;
pub const FISH: usize = 3;
pub const POWERSHELL: usize = 4;
pub const SAMPLE_CONFIG: usize = 5;
pub const QUOTES: usize = 6;

/// Inflate the whole blob and return the requested text. The blob is
/// build-generated from checked-in files, so a failure here is a
/// build bug; fall back to empty rather than panic.
pub fn text(index: usize) -> String {
    let Some(raw) = crate::inflate::zlib_inflate(TEXT_BLOB, TEXT_RAW_LEN) else {
        return String::new();
    };
    let (off, len) = TEXT_RANGES[index];
    String::from_utf8_lossy(&raw[off as usize..off as usize + len as usize]).into_owned()
}

use crate::utils;
use crate::utils::{FastMap, FastMapExt as _};

#[allow(clippy::too_many_arguments)] // Output fields are independent and reused by fallback parsers.
fn parse_os_release_into(
    content: &str,
    name: &mut String,
    version: &mut String,
    version_id: &mut String,
    codename: &mut String,
    id: &mut String,
    id_like: &mut String,
    variant: &mut String,
    build_id: &mut String,
) {
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let mut v = v.trim();
        if v.len() >= 2
            && ((v.starts_with('"') && v.ends_with('"'))
                || (v.starts_with('\'') && v.ends_with('\'')))
        {
            v = &v[1..v.len() - 1];
        }
        match k {
            "PRETTY_NAME" | "DISTRIB_DESCRIPTION" if name.is_empty() => *name = v.to_string(),
            "NAME" if name.is_empty() => *name = v.to_string(),
            "VERSION" if version.is_empty() => *version = v.to_string(),
            "VERSION_ID" | "DISTRIB_RELEASE" if version_id.is_empty() => {
                *version_id = v.to_string()
            }
            "VERSION_CODENAME" | "DISTRIB_CODENAME" if codename.is_empty() => {
                *codename = v.to_string()
            }
            "UBUNTU_CODENAME" if codename.is_empty() => *codename = v.to_string(),
            "ID" | "DISTRIB_ID" if id.is_empty() => *id = v.to_string(),
            "ID_LIKE" if id_like.is_empty() => *id_like = v.to_string(),
            "VARIANT" if variant.is_empty() => *variant = v.to_string(),
            "VARIANT_ID" if variant.is_empty() => *variant = v.to_string(),
            "BUILD_ID" if build_id.is_empty() => *build_id = v.to_string(),
            _ => {}
        }
    }
}

fn read_release(path: &std::ffi::CStr) -> Option<String> {
    let mut buf = std::mem::MaybeUninit::<[u8; 4096]>::uninit();
    match utils::read_small_file_uninit(path, &mut buf) {
        Some(bytes) if bytes.len() < 4096 => std::str::from_utf8(bytes).ok().map(str::to_owned),
        // Full buffer: the file may continue past it, re-read whole.
        // Missing/empty (None) must not be re-opened by the fallback.
        Some(_) => utils::read_to_string(path.to_str().ok()?),
        None => None,
    }
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut name = String::new();
    let mut version = String::new();
    let mut version_id = String::new();
    let mut codename = String::new();
    let mut id = String::new();
    let mut id_like = String::new();
    let mut variant = String::new();
    let mut build_id = String::new();

    let mut any_read = false;
    if crate::utils::env_bytes(c"BEDROCK_RESTRICT") != Some(b"1".as_slice())
        && let Some(c) = read_release(c"/bedrock/strata/bedrock/etc/os-release")
    {
        any_read = true;
        parse_os_release_into(
            &c,
            &mut name,
            &mut version,
            &mut version_id,
            &mut codename,
            &mut id,
            &mut id_like,
            &mut variant,
            &mut build_id,
        );
    }
    if let Some(c) = read_release(c"/etc/os-release") {
        any_read = true;
        parse_os_release_into(
            &c,
            &mut name,
            &mut version,
            &mut version_id,
            &mut codename,
            &mut id,
            &mut id_like,
            &mut variant,
            &mut build_id,
        );
    }
    if (name.is_empty() || id.is_empty() || version_id.is_empty() || codename.is_empty())
        && let Some(c) = read_release(c"/etc/lsb-release")
    {
        any_read = true;
        parse_os_release_into(
            &c,
            &mut name,
            &mut version,
            &mut version_id,
            &mut codename,
            &mut id,
            &mut id_like,
            &mut variant,
            &mut build_id,
        );
    }
    if (name.is_empty() || id.is_empty())
        && let Some(c) = read_release(c"/usr/lib/os-release")
    {
        any_read = true;
        parse_os_release_into(
            &c,
            &mut name,
            &mut version,
            &mut version_id,
            &mut codename,
            &mut id,
            &mut id_like,
            &mut variant,
            &mut build_id,
        );
    }
    if !any_read {
        return None;
    }
    if version.is_empty() {
        version = version_id.clone();
    }

    let arch = utils::uname_machine().unwrap_or("unknown").to_string();

    let base = if version.is_empty() {
        name.clone()
    } else {
        format!("{} {}", name, version)
    };
    let display = if arch != "unknown" && !base.contains(&arch) {
        format!("{} [{}]", base, arch)
    } else {
        base
    };

    let mut vars = FastMap::with_capacity(12);
    vars.insert("n".into(), name.clone());
    vars.insert("name".into(), name);
    vars.insert("v".into(), version.clone());
    vars.insert("version".into(), version);
    vars.insert("a".into(), arch.clone());
    vars.insert("arch".into(), arch);
    vars.insert("id".into(), id);
    if !version_id.is_empty() {
        vars.insert("version_id".into(), version_id);
    }
    if !codename.is_empty() {
        vars.insert("codename".into(), codename);
    }
    if !id_like.is_empty() {
        vars.insert("id_like".into(), id_like);
    }
    if !variant.is_empty() {
        vars.insert("variant".into(), variant);
    }
    if !build_id.is_empty() {
        vars.insert("build_id".into(), build_id);
    }
    vars.insert("val".into(), display.clone());
    vars.insert("value".into(), display.clone());

    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::parse_os_release_into;

    #[derive(Default)]
    struct Fields {
        name: String,
        version: String,
        version_id: String,
        codename: String,
        id: String,
        id_like: String,
        variant: String,
        build_id: String,
    }

    fn parse(content: &str) -> Fields {
        let mut f = Fields::default();
        parse_os_release_into(
            content,
            &mut f.name,
            &mut f.version,
            &mut f.version_id,
            &mut f.codename,
            &mut f.id,
            &mut f.id_like,
            &mut f.variant,
            &mut f.build_id,
        );
        f
    }

    #[test]
    fn parses_quoted_and_bare_values() {
        let f = parse(
            "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=Debian\nVERSION_ID=\"13\"\n\
             VERSION_CODENAME=trixie\nID=debian\nID_LIKE=ubuntu\n",
        );
        assert_eq!(f.name, "Debian GNU/Linux 13 (trixie)");
        assert_eq!(f.version_id, "13");
        assert_eq!(f.codename, "trixie");
        assert_eq!(f.id, "debian");
        assert_eq!(f.id_like, "ubuntu");
    }

    #[test]
    fn first_value_wins_and_comments_are_skipped() {
        let f = parse("# comment\n\nID=first\nID=second\nBROKEN LINE\nNAME='Single Quoted'\n");
        assert_eq!(f.id, "first");
        assert_eq!(f.name, "Single Quoted");
    }

    #[test]
    fn lsb_release_aliases_fill_the_same_fields() {
        let f = parse(
            "DISTRIB_ID=Ubuntu\nDISTRIB_RELEASE=24.04\nDISTRIB_CODENAME=noble\n\
             DISTRIB_DESCRIPTION=\"Ubuntu 24.04 LTS\"\n",
        );
        assert_eq!(f.id, "Ubuntu");
        assert_eq!(f.version_id, "24.04");
        assert_eq!(f.codename, "noble");
        assert_eq!(f.name, "Ubuntu 24.04 LTS");
    }

    #[test]
    fn empty_and_garbage_input_stays_empty() {
        let f = parse("");
        assert!(f.name.is_empty() && f.id.is_empty());
        let f = parse("=value\nKEY=\n===\n");
        assert!(f.name.is_empty() && f.version.is_empty());
    }
}

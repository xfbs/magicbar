use std::{env, fs, path::PathBuf, process::Command, time::SystemTime};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");

    build_time();
}

/// Bake in the build time and the build machine's UTC offset, so the clock starts
/// roughly right until the CLI or server can set it.
///
/// - `MAGICBAR_BUILD_UNIX_MS`: milliseconds since 1970
/// - `MAGICBAR_BUILD_UTC_OFFSET_MIN`: local time minus UTC, from `date +%z`
fn build_time() {
    let unix_ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis();
    println!("cargo:rustc-env=MAGICBAR_BUILD_UNIX_MS={unix_ms}");

    let offset_min = Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|o| parse_utc_offset(String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or(0);
    println!("cargo:rustc-env=MAGICBAR_BUILD_UTC_OFFSET_MIN={offset_min}");

    // The full rule, with daylight saving: the last line of the zone file.
    let tz =
        fs::read("/etc/localtime").ok().and_then(|data| posix_tz_footer(&data)).unwrap_or_default();
    println!("cargo:rustc-env=MAGICBAR_BUILD_TZ={tz}");

    // A path that never exists makes Cargo rerun this script on every build, so the
    // time is fresh each time (otherwise it only reruns when memory.x changes).
    println!("cargo:rerun-if-changed=always-rerun-for-build-time");
}

/// The POSIX TZ string at the end of a TZif (v2+) zone file: `…\nCET-1CEST,…\n`.
fn posix_tz_footer(data: &[u8]) -> Option<String> {
    if !data.starts_with(b"TZif") || data.get(4).is_none_or(|&v| v < b'2') {
        return None;
    }
    let body = data.strip_suffix(b"\n")?;
    let start = body.iter().rposition(|&b| b == b'\n')? + 1;
    let tz = std::str::from_utf8(&body[start..]).ok()?;
    (!tz.is_empty() && tz.is_ascii()).then(|| tz.to_string())
}

/// `+0100` → 60, `-0530` → -330.
fn parse_utc_offset(s: &str) -> Option<i32> {
    let (sign, digits) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if digits.len() != 4 {
        return None;
    }
    let hours: i32 = digits[..2].parse().ok()?;
    let minutes: i32 = digits[2..].parse().ok()?;
    Some(sign * (hours * 60 + minutes))
}

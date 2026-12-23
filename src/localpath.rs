//! Platform-neutral path helpers for *local* paths.
//!
//! Plugin code compiled for `wasm32-wasip2` always sees Unix-style
//! `std::path` semantics, even when the IDE runs on Windows. Local paths that
//! come from the project API or the file pickers therefore have to be handled
//! as plain strings that understand both `/` and `\`.

use std::sync::atomic::{AtomicI32, Ordering};

/// Whether a path looks like a Windows path (backslash separator or drive).
pub fn is_windows_style(path: &str) -> bool {
    if path.contains('\\') {
        return true;
    }
    let b = path.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// The separator used to join onto `path`.
pub fn sep_of(path: &str) -> char {
    if is_windows_style(path) { '\\' } else { '/' }
}

fn is_sep(c: char) -> bool {
    c == '/' || c == '\\'
}

/// Splits `path` into its absolute prefix (`C:\`, `/`, `\\server\share`) and
/// the remaining relative part. A relative path has an empty prefix.
fn split_prefix(path: &str) -> (&str, &str) {
    let b = path.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let rest = &path[2..];
        if rest.starts_with('\\') || rest.starts_with('/') {
            return (&path[..3], &rest[1..]);
        }
        return (&path[..2], rest);
    }
    if path.starts_with("\\\\") || path.starts_with("//") {
        // UNC path: \\server\share\...
        let rest = &path[2..];
        let mut parts = rest.splitn(3, is_sep);
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if server.is_empty() || share.is_empty() {
            return ("/", rest);
        }
        let prefix_len = (2 + server.len() + 1 + share.len()).min(path.len());
        return (&path[..prefix_len], &path[prefix_len..]);
    }
    if let Some(rest) = path.strip_prefix('/') {
        return ("/", rest);
    }
    ("", path)
}

/// Whether `path` is absolute (POSIX or Windows style).
pub fn is_absolute(path: &str) -> bool {
    !split_prefix(path.trim()).0.is_empty()
}

fn components(rest: &str) -> Vec<String> {
    rest.split(is_sep).filter(|s| !s.is_empty()).map(|s| s.to_owned()).collect()
}

/// Lexically normalizes a local path: collapses duplicate separators and
/// resolves `.` and `..` segments without touching the file system.
pub fn normalize(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let win = is_windows_style(trimmed);
    let sep = if win { '\\' } else { '/' };
    let (prefix_raw, rest) = split_prefix(trimmed);
    let prefix: String = if prefix_raw.is_empty() {
        String::new()
    } else if prefix_raw.starts_with('/') {
        // POSIX root or a UNC path written with forward slashes
        if trimmed.starts_with('/') && !trimmed.starts_with("//") {
            "/".to_owned()
        } else {
            prefix_raw.replace('/', "\\")
        }
    } else if prefix_raw.starts_with('\\') {
        prefix_raw.replace('/', "\\")
    } else {
        // drive prefix, canonicalized to `C:\` (or `C:/` on POSIX-style input)
        format!("{}{}", &prefix_raw[..2], if win { '\\' } else { '/' })
    };
    let mut stack: Vec<String> = Vec::new();
    for part in rest.split(is_sep) {
        match part {
            "" | "." => {}
            ".." => {
                if let Some(last) = stack.last() {
                    if last != ".." {
                        stack.pop();
                    } else if prefix.is_empty() {
                        stack.push("..".to_owned());
                    }
                } else if prefix.is_empty() {
                    stack.push("..".to_owned());
                }
            }
            other => stack.push(other.to_owned()),
        }
    }
    let body = stack.join(&sep.to_string());
    if prefix.is_empty() {
        return if body.is_empty() { ".".to_owned() } else { body };
    }
    if body.is_empty() {
        if prefix.ends_with(sep) || prefix == "/" || prefix.starts_with("\\\\") {
            prefix
        } else {
            format!("{prefix}{sep}")
        }
    } else if prefix.ends_with(sep) {
        format!("{prefix}{body}")
    } else {
        format!("{prefix}{sep}{body}")
    }
}

/// The directory containing `path`, or `None` for a root (so navigation stops).
pub fn parent(path: &str) -> Option<String> {
    let p = normalize(path);
    if p.is_empty() {
        return None;
    }
    let (prefix_raw, rest) = split_prefix(&p);
    let mut comps = components(rest);
    if comps.is_empty() {
        return None;
    }
    comps.pop();
    if comps.is_empty() {
        if prefix_raw.is_empty() {
            return None;
        }
        return Some(prefix_raw.to_owned());
    }
    let sep = sep_of(&p);
    let body = comps.join(&sep.to_string());
    if prefix_raw.is_empty() {
        Some(body)
    } else if prefix_raw.ends_with('/') || prefix_raw.ends_with('\\') {
        Some(format!("{prefix_raw}{body}"))
    } else {
        Some(format!("{prefix_raw}{sep}{body}"))
    }
}

/// The last segment of `path` (without trailing separators).
pub fn file_name(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(is_sep);
    if trimmed.is_empty() {
        return String::new();
    }
    let (_, rest) = split_prefix(trimmed);
    rest.split(is_sep).filter(|s| !s.is_empty()).next_back().unwrap_or("").to_owned()
}

/// Joins `base` and `name` using the separator style of `base`.
pub fn join(base: &str, name: &str) -> String {
    let name = name.trim_start_matches(is_sep);
    if name.is_empty() {
        return base.to_owned();
    }
    if base.is_empty() {
        return name.to_owned();
    }
    let sep = sep_of(base);
    let b = base.trim_end_matches(is_sep);
    if b.is_empty() {
        let (prefix, _) = split_prefix(base);
        if prefix.is_empty() {
            return format!("{sep}{name}");
        }
        if prefix.ends_with('/') || prefix.ends_with('\\') {
            return format!("{prefix}{name}");
        }
        return format!("{prefix}{sep}{name}");
    }
    format!("{b}{sep}{name}")
}

/// Converts backslashes to forward slashes (paths handed to sftp/scp batches).
pub fn to_forward_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// If `path` lies inside `base`, returns the relative path with `/`
/// separators (empty string when `path` equals `base`). Case-insensitive for
/// Windows style paths.
pub fn relative_to(path: &str, base: &str) -> Option<String> {
    let p = normalize(path);
    let b = normalize(base);
    if p.is_empty() || b.is_empty() {
        return None;
    }
    let p_fwd = p.replace('\\', "/");
    let b_fwd = b.replace('\\', "/");
    let b_fwd = b_fwd.trim_end_matches('/').to_owned();
    let ci = is_windows_style(&p) || is_windows_style(&b);
    let (pf, bf) = if ci {
        (p_fwd.to_ascii_lowercase(), b_fwd.to_ascii_lowercase())
    } else {
        (p_fwd.clone(), b_fwd.clone())
    };
    if pf == bf {
        return Some(String::new());
    }
    let prefix = format!("{bf}/");
    if pf.starts_with(&prefix) {
        return Some(p_fwd[b_fwd.len() + 1..].to_owned());
    }
    None
}

/// Quotes a string for a POSIX remote shell (always single-quoted).
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Seconds since the Unix epoch.
pub fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Milliseconds since the Unix epoch (monotonic enough for progress timers).
pub fn now_millis() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Local timezone offset east of UTC in minutes, reported by the panel / Run
/// configuration webview; `None` until one of them has reported it. WASI has
/// no timezone database, so this is the only way the engine can render local
/// wall-clock times in logs.
static TZ_OFFSET_MINUTES: AtomicI32 = AtomicI32::new(i32::MIN);

/// Optional manual timezone (minutes east of UTC) from the plugin settings.
/// `i32::MIN` means "auto": use the offset reported by the webview.
static TZ_OVERRIDE_MINUTES: AtomicI32 = AtomicI32::new(i32::MIN);

/// Records the local timezone offset (minutes east of UTC, clamped to the
/// real-world range UTC-12:00 .. UTC+14:00). This is the machine/IDE timezone
/// reported by the panel; a manual setting override still wins.
pub fn set_tz_offset(minutes: i32) {
    TZ_OFFSET_MINUTES.store(minutes.clamp(-14 * 60, 14 * 60), Ordering::Relaxed);
}

/// Forgets the reported timezone offset (used by tests).
pub fn clear_tz_offset() {
    TZ_OFFSET_MINUTES.store(i32::MIN, Ordering::Relaxed);
}

/// Sets the manual timezone override from the plugin settings (`None` = auto,
/// follow the timezone reported by the panel / Run configuration page).
pub fn set_tz_override(minutes: Option<i32>) {
    let v = match minutes {
        Some(m) => m.clamp(-14 * 60, 14 * 60),
        None => i32::MIN,
    };
    TZ_OVERRIDE_MINUTES.store(v, Ordering::Relaxed);
}

/// The manual timezone override in minutes east of UTC, if any.
pub fn tz_override() -> Option<i32> {
    let v = TZ_OVERRIDE_MINUTES.load(Ordering::Relaxed);
    if v == i32::MIN { None } else { Some(v) }
}

/// The effective timezone offset in minutes east of UTC: the manual override
/// when set, otherwise the offset reported by the panel / Run configuration
/// webview (`None` until one of them has reported it).
pub fn tz_offset() -> Option<i32> {
    if let Some(v) = tz_override() {
        return Some(v);
    }
    let v = TZ_OFFSET_MINUTES.load(Ordering::Relaxed);
    if v == i32::MIN { None } else { Some(v) }
}

/// Formats seconds since the epoch as `YYYY-MM-DD HH:MM:SS` in a timezone
/// `offset_minutes` east of UTC.
pub fn format_in_offset(secs: u64, offset_minutes: i32) -> String {
    let local = secs as i64 + offset_minutes as i64 * 60;
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mth = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mth <= 2 { y + 1 } else { y };
    format!("{y:04}-{mth:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

/// Formats seconds since the epoch as `YYYY-MM-DD HH:MM:SS UTC`.
pub fn format_utc(secs: u64) -> String {
    format!("{} UTC", format_in_offset(secs, 0))
}

/// Formats seconds since the epoch in the reported local timezone as
/// `YYYY-MM-DD HH:MM:SS`. Falls back to `YYYY-MM-DD HH:MM:SS UTC` when no
/// webview has reported the machine's timezone yet.
pub fn format_local(secs: u64) -> String {
    match tz_offset() {
        Some(off) => format_in_offset(secs, off),
        None => format_utc(secs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths() {
        assert!(is_windows_style("C:\\Users\\a"));
        assert!(is_windows_style("C:/Users/a"));
        assert!(!is_windows_style("/home/a"));
        assert_eq!(parent("C:\\Users\\a\\b"), Some("C:\\Users\\a".into()));
        assert_eq!(parent("C:\\Users"), Some("C:\\".into()));
        assert_eq!(parent("C:\\"), None);
        assert_eq!(file_name("C:\\Users\\a\\app.jar"), "app.jar");
        assert_eq!(file_name("C:\\Users\\a\\"), "a");
        assert_eq!(join("C:\\proj", "src"), "C:\\proj\\src");
        assert_eq!(join("C:\\proj\\", "src"), "C:\\proj\\src");
        assert_eq!(join("C:\\", "src"), "C:\\src");
        assert_eq!(join("C:", "src"), "C:\\src");
        assert_eq!(normalize("C:\\proj\\\\src\\..\\main\\"), "C:\\proj\\main");
        assert_eq!(normalize("c:/proj/./a/../b"), "c:\\proj\\b");
        assert_eq!(normalize("C:"), "C:\\");
        assert_eq!(to_forward_slashes("C:\\proj\\dist\\app.jar"), "C:/proj/dist/app.jar");
        assert!(is_absolute("C:\\proj"));
        assert!(is_absolute("C:/proj"));
        assert!(!is_absolute("dist/app.jar"));
    }

    #[test]
    fn posix_paths() {
        assert_eq!(parent("/home/user/app"), Some("/home/user".into()));
        assert_eq!(parent("/home"), Some("/".into()));
        assert_eq!(parent("/"), None);
        assert_eq!(parent("relative/file"), Some("relative".into()));
        assert_eq!(parent("file"), None);
        assert_eq!(file_name("/a/b/c.txt"), "c.txt");
        assert_eq!(join("/opt/app", "lib"), "/opt/app/lib");
        assert_eq!(join("/", "lib"), "/lib");
        assert_eq!(normalize("/a//b/./c/../d"), "/a/b/d");
        assert_eq!(normalize("/.."), "/");
        assert!(is_absolute("/opt"));
        assert!(!is_absolute("opt/x"));
        assert_eq!(normalize("../a/b"), "../a/b");
    }

    #[test]
    fn unc_paths() {
        assert_eq!(normalize("\\\\server\\share\\dir\\..\\x"), "\\\\server\\share\\x");
        assert_eq!(parent("\\\\server\\share\\x"), Some("\\\\server\\share".into()));
        assert_eq!(parent("\\\\server\\share"), None);
        assert_eq!(file_name("\\\\server\\share\\x\\f.txt"), "f.txt");
        assert!(is_absolute("\\\\server\\share"));
    }

    #[test]
    fn relative_paths() {
        assert_eq!(relative_to("C:\\proj\\src\\Main.java", "C:\\proj"), Some("src/Main.java".into()));
        assert_eq!(relative_to("c:\\PROJ\\src", "C:\\proj"), Some("src".into()));
        assert_eq!(relative_to("C:\\proj", "C:\\proj"), Some(String::new()));
        assert_eq!(relative_to("C:\\project2\\a", "C:\\proj"), None);
        assert_eq!(relative_to("/work/app/x", "/work/app"), Some("x".into()));
        assert_eq!(relative_to("/work/application", "/work/app"), None);
        assert_eq!(relative_to("/x", "/"), Some("x".into()));
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(shell_quote("echo hi"), "'echo hi'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14 22:13:20 UTC");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00:00 UTC");
    }

    #[test]
    fn local_formatting_uses_reported_offset() {
        assert_eq!(format_in_offset(0, 0), "1970-01-01 00:00:00");
        // 2023-11-14 22:13:20 UTC in UTC+8 (China) is the next day 06:13:20.
        assert_eq!(format_in_offset(1_700_000_000, 480), "2023-11-15 06:13:20");
        // In UTC-5 it is 17:13:20 the same day.
        assert_eq!(format_in_offset(1_700_000_000, -300), "2023-11-14 17:13:20");
        assert_eq!(format_in_offset(951_782_400, 480), "2000-02-29 08:00:00");
        // Offset is clamped to the real-world range.
        let saved = tz_offset();
        set_tz_offset(i32::MAX);
        assert_eq!(tz_offset(), Some(14 * 60));
        set_tz_offset(i32::MIN + 1);
        assert_eq!(tz_offset(), Some(-14 * 60));
        set_tz_offset(480);
        assert_eq!(format_local(1_700_000_000), "2023-11-15 06:13:20");
        match saved {
            Some(v) => set_tz_offset(v),
            None => clear_tz_offset(),
        }
    }

    #[test]
    fn manual_timezone_override_wins_over_reported_offset() {
        set_tz_override(None);
        set_tz_offset(480);
        assert_eq!(tz_offset(), Some(480));
        // A manual setting (e.g. UTC+0) takes precedence over the reported offset.
        set_tz_override(Some(0));
        assert_eq!(tz_offset(), Some(0));
        assert_eq!(format_local(1_700_000_000), "2023-11-14 22:13:20");
        // The reported offset still updates underneath and is used once the
        // override returns to auto.
        set_tz_offset(-300);
        assert_eq!(tz_offset(), Some(0));
        set_tz_override(None);
        assert_eq!(tz_offset(), Some(-300));
        assert_eq!(format_local(1_700_000_000), "2023-11-14 17:13:20");
        // Overrides are clamped to the real-world range.
        set_tz_override(Some(i32::MAX));
        assert_eq!(tz_offset(), Some(14 * 60));
        set_tz_override(Some(i32::MIN + 1));
        assert_eq!(tz_offset(), Some(-14 * 60));
        set_tz_override(None);
        clear_tz_offset();
        assert_eq!(tz_offset(), None);
    }
}

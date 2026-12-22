//! SFTP helpers: OpenSSH `sftp -b` batch scripts, remote POSIX path handling
//! and parsing of `ls -l` / `pwd` output.

use crate::localpath;
use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// e.g. `drwxr-xr-x`
    pub mode: String,
    /// e.g. `755`
    pub permissions: String,
    pub owner: String,
    pub group: String,
    /// e.g. `Jan  1 12:00`
    pub modified: String,
}

/// Lexically normalizes a POSIX remote path. Keeps a leading `/` (absolute) or
/// `~` (home-relative); relative paths stay relative. `..` never climbs above
/// the root of an absolute path or above `~`.
pub fn normalize_remote(path: &str) -> String {
    let p = path.trim();
    if p.is_empty() {
        return ".".to_owned();
    }
    let (home, body) = if let Some(rest) = p.strip_prefix('~') {
        if rest.is_empty() {
            return "~".to_owned();
        }
        if let Some(r) = rest.strip_prefix('/') {
            ("~/", r)
        } else {
            ("./", p)
        }
    } else if p.starts_with('/') {
        ("/", p.trim_start_matches('/'))
    } else {
        ("", p)
    };
    let absolute = home == "/";
    let mut stack: Vec<&str> = Vec::new();
    for part in body.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if let Some(last) = stack.last() {
                    if *last != ".." {
                        stack.pop();
                    } else if !absolute && home.is_empty() {
                        stack.push("..");
                    }
                } else if !absolute && home.is_empty() {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }
    let joined = stack.join("/");
    match home {
        "/" => format!("/{joined}"),
        "~/" => format!("~/{joined}"),
        "" => {
            if joined.is_empty() { ".".to_owned() } else { joined }
        }
        _ => joined,
    }
}

/// Joins a remote directory and a child name.
pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_owned();
    }
    if name.is_empty() {
        return dir.to_owned();
    }
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", dir.trim_end_matches('/'), name)
    }
}

/// Parent directory of a remote path (`None` for `/`, `~` and bare names).
pub fn remote_parent(path: &str) -> Option<String> {
    let p = normalize_remote(path);
    if p == "/" || p == "~" || p == "." {
        return None;
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return Some(if rest.contains('/') {
            let parent = rest.rsplit_once('/').map(|(a, _)| a).unwrap_or("");
            if parent.is_empty() { "~".to_owned() } else { format!("~/{parent}") }
        } else {
            "~".to_owned()
        });
    }
    if p.starts_with('/') {
        let idx = p.rfind('/')?;
        return Some(if idx == 0 { "/".to_owned() } else { p[..idx].to_owned() });
    }
    let (parent, _) = p.rsplit_once('/')?;
    Some(parent.to_owned())
}

/// Last segment of a remote path.
pub fn remote_name(path: &str) -> String {
    let p = path.trim_end_matches('/');
    if p.is_empty() {
        return "/".to_owned();
    }
    p.rsplit('/').next().unwrap_or(p).to_owned()
}

/// Quotes a remote path for an sftp batch command. Plain paths are left as-is;
/// paths with whitespace or special characters are wrapped in double quotes.
pub fn sftp_quote(path: &str) -> String {
    let safe = !path.is_empty()
        && path.chars().all(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '\\' | '*' | '?' | '[' | ']'));
    if safe {
        path.to_owned()
    } else {
        let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }
}

fn local_for_sftp(path: &str) -> String {
    localpath::to_forward_slashes(path)
}

/// Creates a single batch script from lines (each already terminated by `\n`).
pub fn batch(lines: &[String]) -> String {
    let mut s = String::new();
    for l in lines {
        s.push_str(l);
        if !l.ends_with('\n') {
            s.push('\n');
        }
    }
    s
}

pub fn cmd_mkdir(path: &str) -> String {
    format!("mkdir {}\n", sftp_quote(path))
}

pub fn cmd_put(local: &str, remote: &str) -> String {
    format!("put {} {}\n", sftp_quote(&local_for_sftp(local)), sftp_quote(remote))
}

pub fn cmd_put_r(local: &str, remote: &str) -> String {
    format!("put -r {} {}\n", sftp_quote(&local_for_sftp(local)), sftp_quote(remote))
}

pub fn cmd_get(remote: &str, local: &str) -> String {
    format!("get {} {}\n", sftp_quote(remote), sftp_quote(&local_for_sftp(local)))
}

pub fn cmd_get_r(remote: &str, local: &str) -> String {
    format!("get -r {} {}\n", sftp_quote(remote), sftp_quote(&local_for_sftp(local)))
}

pub fn cmd_rm(path: &str) -> String {
    format!("rm {}\n", sftp_quote(path))
}

pub fn cmd_rmdir(path: &str) -> String {
    format!("rmdir {}\n", sftp_quote(path))
}

pub fn cmd_rename(from: &str, to: &str) -> String {
    format!("rename {} {}\n", sftp_quote(from), sftp_quote(to))
}

pub fn cmd_chmod(mode: &str, path: &str) -> String {
    format!("chmod {mode} {}\n", sftp_quote(path))
}

/// Script that prints the remote working directory (the login home) and lists
/// `path`. An empty path or `~` lists the home directory itself.
pub fn list_batch(path: &str) -> String {
    let target = if path.trim().is_empty() { "." } else { path.trim() };
    format!("pwd\nls -la {}\n", sftp_quote(target))
}

/// Extracts the remote working directory from `pwd` output.
pub fn parse_pwd_output(out: &str) -> Option<String> {
    for line in out.lines() {
        let line = line.trim_end_matches('\r').trim();
        if let Some(rest) = line.strip_prefix("Remote working directory:") {
            let v = rest.trim();
            if !v.is_empty() {
                return Some(v.to_owned());
            }
        }
    }
    None
}

/// Resolves the listed path against the home directory reported by `pwd`.
pub fn resolve_listed_path(requested: &str, home: &str) -> String {
    let req = requested.trim();
    if req.is_empty() || req == "~" {
        return normalize_remote(home);
    }
    if let Some(rest) = req.strip_prefix("~/") {
        return normalize_remote(&format!("{}/{}", home.trim_end_matches('/'), rest));
    }
    if req.starts_with('/') {
        return normalize_remote(req);
    }
    normalize_remote(&format!("{}/{}", home.trim_end_matches('/'), req))
}

fn octal_from_mode(mode: &str) -> String {
    let chars: Vec<char> = mode.chars().skip(1).take(9).collect();
    if chars.len() < 9 {
        return String::new();
    }
    let mut out = String::new();
    for chunk in chars.chunks(3) {
        let mut v = 0;
        if chunk[0] == 'r' {
            v += 4;
        }
        if chunk[1] == 'w' {
            v += 2;
        }
        if chunk[2] == 'x' || chunk[2] == 's' || chunk[2] == 't' {
            v += 1;
        }
        out.push(char::from_digit(v, 8).unwrap_or('0'));
    }
    out
}

/// Parses one `ls -l` line produced by the OpenSSH sftp client.
pub fn parse_ls_line(line: &str, dir: &str) -> Option<RemoteEntry> {
    let raw = line.trim_end_matches('\r');
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("sftp>") {
        return None;
    }
    let mut it = trimmed.split_whitespace();
    let mode = it.next()?;
    if mode.len() < 10 {
        return None;
    }
    let first = mode.chars().next()?;
    if !matches!(first, 'd' | '-' | 'l' | 'c' | 'b' | 'p' | 's') {
        return None;
    }
    // Windows OpenSSH masks permission bits it cannot map with `*`
    // (for example `-rw-******` or `drwx******`), so accept `*` here too.
    if !mode.chars().skip(1).take(9).all(|c| matches!(c, 'r' | 'w' | 'x' | '-' | 's' | 'S' | 't' | 'T' | '*')) {
        return None;
    }
    let _links = it.next()?;
    let owner = it.next()?.to_owned();
    let group = it.next()?.to_owned();
    let size: u64 = it.next()?.parse().ok()?;
    let month = it.next()?.to_owned();
    let day = it.next()?.to_owned();
    let time_or_year = it.next()?.to_owned();
    // Everything after the eight fixed columns is the name (which may contain
    // spaces): collect the byte spans of the whitespace separated fields and
    // take the raw remainder after the eighth one.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in raw.char_indices() {
        if ch.is_whitespace() {
            if let Some(s) = start.take() {
                spans.push((s, i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        spans.push((s, raw.len()));
    }
    if spans.len() < 9 {
        return None;
    }
    let mut name = raw[spans[8].0..].trim_end().to_owned();

    let is_link = first == 'l';
    let is_dir = first == 'd';
    if is_link {
        if let Some((left, _)) = name.split_once(" -> ") {
            name = left.to_owned();
        }
    }
    // Windows OpenSSH prints the listed directory in front of every name
    // (`ls -la .` -> `./name`, `ls -la /tmp` -> `/tmp/name`). A real entry
    // name never contains a slash, so drop any leading path components.
    if let Some((_, base)) = name.rsplit_once('/') {
        name = base.trim().to_owned();
    }
    if name == "." || name == ".." || name.is_empty() {
        return None;
    }
    Some(RemoteEntry {
        path: remote_join(dir, &name),
        name,
        is_dir,
        is_link,
        size,
        permissions: octal_from_mode(mode),
        mode: mode.to_owned(),
        owner,
        group,
        modified: format!("{month} {day} {time_or_year}"),
    })
}

/// Parses the whole output of [`list_batch`]: the resolved directory and its
/// entries, or a readable error for "no such file", "permission denied", ...
pub fn parse_list_output(out: &str, requested: &str) -> Result<(String, Vec<RemoteEntry>), String> {
    let home = parse_pwd_output(out).unwrap_or_else(|| "/".to_owned());
    let dir = resolve_listed_path(requested, &home);
    let mut entries = Vec::new();
    let mut error: Option<String> = None;
    for line in out.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("sftp>") || t.starts_with("Remote working directory:") {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        if lower.contains("no such file") || lower.contains("not found") || lower.contains("permission denied") || lower.starts_with("can't ls") || lower.starts_with("stat ") {
            error = Some(t.to_owned());
            continue;
        }
        if let Some(e) = parse_ls_line(line, &dir) {
            entries.push(e);
        }
    }
    if entries.is_empty() {
        if let Some(err) = error {
            return Err(err);
        }
    }
    // directories first, then files, each alphabetical (case-insensitive)
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
    Ok((dir, entries))
}

/// Extracts the file size from a single `ls -l` longname line printed by the
/// OpenSSH `sftp` client (used while polling an in-flight upload). Only
/// regular-file lines are accepted; prompts, directories and errors return
/// `None`.
///
/// The client masks permission bits it cannot map on Windows (`-rw-******`),
/// so the mode column is only checked for its leading `-`; the size is the
/// fifth field in both the POSIX form (`mode links owner group size ...`)
/// and the Windows form (`mode links owner group size ...`).
pub fn parse_remote_size_line(line: &str) -> Option<u64> {
    let raw = line.trim_end_matches(['\r', '\n']).trim();
    if raw.is_empty() || raw.starts_with("sftp>") {
        return None;
    }
    let mut it = raw.split_whitespace();
    let mode = it.next()?;
    if !mode.starts_with('-') || mode.len() < 10 {
        return None;
    }
    let _links = it.next()?;
    let _owner = it.next()?;
    let _group = it.next()?;
    let size = it.next()?;
    size.parse::<u64>().ok()
}

/// Validates an octal permission string like `755` or `0644`.
pub fn normalize_chmod(mode: &str) -> Result<String, String> {
    let m = mode.trim().trim_start_matches("0o").trim_start_matches('0');
    if m.is_empty() || m.len() > 4 || !m.chars().all(|c| ('0'..='7').contains(&c)) {
        return Err(format!("Invalid permission '{mode}': use an octal mode such as 755 or 644"));
    }
    Ok(m.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths() {
        assert_eq!(normalize_remote("/opt/app/../lib//x/"), "/opt/lib/x");
        assert_eq!(normalize_remote("/.."), "/");
        assert_eq!(normalize_remote(".."), "..");
        assert_eq!(normalize_remote("~/../x"), "~/x");
        assert_eq!(normalize_remote("~"), "~");
        assert_eq!(normalize_remote(""), ".");
        assert_eq!(normalize_remote("a/./b"), "a/b");
        assert_eq!(remote_join("/opt/app", "x.jar"), "/opt/app/x.jar");
        assert_eq!(remote_join("/", "x.jar"), "/x.jar");
        assert_eq!(remote_join("/opt/app/", "x.jar"), "/opt/app/x.jar");
        assert_eq!(remote_parent("/opt/app/x"), Some("/opt/app".into()));
        assert_eq!(remote_parent("/opt"), Some("/".into()));
        assert_eq!(remote_parent("/"), None);
        assert_eq!(remote_parent("~/a/b"), Some("~/a".into()));
        assert_eq!(remote_parent("~/a"), Some("~".into()));
        assert_eq!(remote_parent("a"), None);
        assert_eq!(remote_name("/opt/app/x.jar"), "x.jar");
        assert_eq!(remote_name("/"), "/");
    }

    #[test]
    fn quoting() {
        assert_eq!(sftp_quote("/opt/app/x.jar"), "/opt/app/x.jar");
        assert_eq!(sftp_quote("/opt/my app/x.jar"), "\"/opt/my app/x.jar\"");
        assert_eq!(sftp_quote("/opt/a\"b"), "\"/opt/a\\\"b\"");
        assert_eq!(
            cmd_put("C:\\Users\\me\\My App\\a.jar", "/opt/my app/a.jar"),
            "put \"C:/Users/me/My App/a.jar\" \"/opt/my app/a.jar\"\n"
        );
        assert_eq!(cmd_get("/opt/x.jar", "D:\\dl\\x.jar"), "get /opt/x.jar D:/dl/x.jar\n");
        assert_eq!(cmd_mkdir("/opt/new"), "mkdir /opt/new\n");
        assert_eq!(cmd_rename("/a", "/b"), "rename /a /b\n");
        assert_eq!(cmd_chmod("755", "/a"), "chmod 755 /a\n");
        assert_eq!(cmd_rmdir("/a"), "rmdir /a\n");
        assert_eq!(cmd_rm("/a b"), "rm \"/a b\"\n");
        assert_eq!(cmd_put_r("C:\\app\\dist", "/opt/app"), "put -r C:/app/dist /opt/app\n");
        assert_eq!(cmd_get_r("/opt/app", "C:\\dl"), "get -r /opt/app C:/dl\n");
        assert!(list_batch("").starts_with("pwd\nls -la .\n"));
    }

    #[test]
    fn ls_parsing_with_prompts_and_spaces() {
        let out = "sftp> pwd\nRemote working directory: /home/deploy\nsftp> ls -l /home/deploy/app\n\
drwxr-xr-x    2 deploy deploy     4096 Jan  1 12:00 lib\n\
-rw-r--r--    1 deploy deploy  1048576 Dec 31  2024 app-1.0 final.jar\n\
lrwxrwxrwx    1 root   root       10 Feb 28  2023 current -> app-1.0.jar\n\
-rw-r--r--    1 deploy deploy      120 Mar  5 09:07 .env\n";
        let (dir, entries) = parse_list_output(out, "/home/deploy/app").unwrap();
        assert_eq!(dir, "/home/deploy/app");
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].name, "lib");
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].permissions, "755");
        assert_eq!(entries[0].modified, "Jan 1 12:00");
        // files sorted case-insensitively after directories: ".env" < "app-1.0 final.jar" < "current"
        assert_eq!(entries[1].name, ".env");
        assert_eq!(entries[1].path, "/home/deploy/app/.env");
        assert_eq!(entries[2].name, "app-1.0 final.jar");
        assert_eq!(entries[2].size, 1_048_576);
        assert_eq!(entries[2].permissions, "644");
        assert_eq!(entries[3].name, "current");
        assert!(entries[3].is_link);
        // directories sort first
        assert!(entries[0].is_dir && !entries[1].is_dir);
    }

    #[test]
    fn ls_resolution_and_errors() {
        let out = "sftp> pwd\nRemote working directory: /home/deploy\nsftp> ls -l .\n"; // empty dir
        let (dir, entries) = parse_list_output(out, "").unwrap();
        assert_eq!(dir, "/home/deploy");
        assert!(entries.is_empty());
        let (dir2, _) = parse_list_output(out, "logs/2024").unwrap();
        assert_eq!(dir2, "/home/deploy/logs/2024");
        let (dir3, _) = parse_list_output(out, "~/x").unwrap();
        assert_eq!(dir3, "/home/deploy/x");
        let missing = "sftp> pwd\nRemote working directory: /home/deploy\nsftp> ls -l /nope\nstat /nope: No such file or directory\n";
        let err = parse_list_output(missing, "/nope").unwrap_err();
        assert!(err.contains("No such file"));
    }

    #[test]
    fn chmod_validation() {
        assert_eq!(normalize_chmod("755").unwrap(), "755");
        assert_eq!(normalize_chmod("0644").unwrap(), "644");
        assert_eq!(normalize_chmod("0o600").unwrap(), "600");
        assert!(normalize_chmod("888").is_err());
        assert!(normalize_chmod("").is_err());
        assert!(normalize_chmod("rwx").is_err());
    }

    #[test]
    fn remote_size_lines_are_parsed_for_posix_and_windows_format() {
        // POSIX sftp-server longname
        assert_eq!(parse_remote_size_line("-rw-r--r--    1 deploy deploy 1048576 Dec 22 00:03 /srv/app.jar\n"), Some(1_048_576));
        // Windows sftp client masks mode bits and prints `?` for the link count
        assert_eq!(parse_remote_size_line("\r-rw-******    ? user     user      1843200 Dec 22 00:03 file.bin\r\n"), Some(1_843_200));
        // Filenames with spaces do not matter (size is a fixed column)
        assert_eq!(parse_remote_size_line("-rw-r--r-- 1 root root 12 Jan  1 12:00 a file with spaces.bin"), Some(12));
        // Prompts, directories, errors and garbage are ignored
        assert_eq!(parse_remote_size_line("sftp> ls -l /srv/app.jar\r\n"), None);
        assert_eq!(parse_remote_size_line("drwxr-xr-x 2 root root 4096 Jan 1 12:00 dir"), None);
        assert_eq!(parse_remote_size_line("stat /srv/app.jar: No such file or directory"), None);
        assert_eq!(parse_remote_size_line("lrwxrwxrwx 1 root root 10 Jan 1 12:00 link -> target"), None);
        assert_eq!(parse_remote_size_line(""), None);
        assert_eq!(parse_remote_size_line("-rw-r--r-- 1 root root notanumber Jan 1 12:00 x"), None);
    }

    #[test]
    fn pwd_parse() {
        assert_eq!(parse_pwd_output("sftp> pwd\nRemote working directory: /root\n"), Some("/root".into()));
        assert_eq!(parse_pwd_output("garbage"), None);
    }

    #[test]
    fn windows_sftp_ls_output_lists_entries() {
        // Captured from Windows OpenSSH sftp (System32) with stdin commands:
        // mode bits are masked with `*` and names are prefixed with the
        // listed directory (`./name`, `/tmp/name`, `/name`).
        let home = "sftp> pwd\r\nRemote working directory: /home/test\r\nsftp> ls -la .\r\n\
drwx******    ? test     test         4096 Dec 23 00:20 ./. \r\n\
drwx******    ? root     root         4096 Dec 23 00:20 ./.. \r\n\
-rw-******    ? test     test          220 May  8  2026 ./.bash_logout \r\n\
-rw-******    ? test     test         3526 May  8  2026 ./.bashrc \r\n\
drwx******    ? test     test         4096 Dec 23 00:20 ./.ssh \r\n\
-rw-******    ? test     test           12 Dec 23 00:20 ./a file.txt \r\n";
        let (dir, entries) = parse_list_output(home, "").unwrap();
        assert_eq!(dir, "/home/test");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(!names.contains(&"."));
        assert!(!names.contains(&".."));
        assert!(names.contains(&".bashrc"));
        assert!(names.contains(&".ssh"));
        assert!(names.contains(&"a file.txt"));
        let ssh = entries.iter().find(|e| e.name == ".ssh").unwrap();
        assert!(ssh.is_dir);
        assert_eq!(ssh.path, "/home/test/.ssh");
        assert_eq!(ssh.mode, "drwx******");
        // Permission bits hidden by the Windows client can only be shown as 0.
        assert_eq!(ssh.permissions, "700");
        let bashrc = entries.iter().find(|e| e.name == ".bashrc").unwrap();
        assert_eq!(bashrc.path, "/home/test/.bashrc");

        // Absolute path listing: names carry the listed path as a prefix.
        let tmp = "Remote working directory: /home/test\r\nsftp> ls -la /tmp\r\n\
drwx******    ? root     root         4096 Dec 23 00:20 /tmp/. \r\n\
drwx******    ? root     root         4096 Dec 23 00:20 /tmp/.. \r\n\
-rw-r--r--    ? root     root           86 Dec 23 00:18 /tmp/id.pub \r\n";
        let (dir2, entries2) = parse_list_output(tmp, "/tmp").unwrap();
        assert_eq!(dir2, "/tmp");
        assert_eq!(entries2.len(), 1);
        assert_eq!(entries2[0].name, "id.pub");
        assert_eq!(entries2[0].path, "/tmp/id.pub");

        // POSIX sftp-server output (unmasked modes, bare names) still works.
        let posix = "Remote working directory: /root\nsftp> ls -la .\n\
drwxr-xr-x    2 root root 4096 Dec 22 00:03 logs\n\
-rw-r--r--    1 root root   12 Dec 22 00:03 app.jar\n";
        let (dir3, entries3) = parse_list_output(posix, "").unwrap();
        assert_eq!(dir3, "/root");
        let names3: Vec<&str> = entries3.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names3, vec!["logs", "app.jar"]);
    }
}

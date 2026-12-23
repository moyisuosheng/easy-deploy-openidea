//! Local filesystem helpers that work outside the plugin's `fs.read` grants.
//!
//! The host's `fs.*` API only reaches the open project, the plugin's own
//! directories and directories declared as `fs.read:<path>` in the manifest.
//! Windows users often keep "Downloads" (or other folders) on another drive,
//! which the `~/Downloads` grant does not cover because `~` expands to the
//! user profile directory. When the optional `process:powershell` capability
//! is granted, these helpers obtain metadata, directory listings, recursive
//! walks and drive roots through a short PowerShell script instead.
//!
//! The script text is fixed (nothing from the user is interpolated into
//! PowerShell code): the path travels in the `EASYDEPLOY_FS_PATH` environment
//! variable, and the result comes back as base64 encoded UTF-8 JSON, so
//! non-ASCII names survive Windows console code pages untouched.

use base64::Engine as _;
use openidea_plugin::{host, FileKind};
use serde_json::Value;

/// Name of the environment variable carrying the path for PowerShell.
pub const FS_PATH_ENV: &str = "EASYDEPLOY_FS_PATH";

/// Expands a leading `~` in `$p` (the host's sandbox does the same for
/// `fs.*`; PowerShell's `-LiteralPath` does not expand it by itself).
const TILDE: &str = "$p=$env:EASYDEPLOY_FS_PATH; if($p -eq '~'){$p=$env:USERPROFILE} elseif($p.StartsWith('~/') -or $p.StartsWith('~\\')){$p=Join-Path $env:USERPROFILE $p.Substring(2).Replace('/','\\')}";
/// Unix epoch in .NET ticks, used to report `modified` like `fs.stat` does.
const EPOCH_TICKS: &str = "621355968000000000";
const OUT: &str = "[Console]::Out.Write([Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($j)))";

fn stat_script() -> String {
    format!(
        "$ErrorActionPreference='Stop'; {TILDE}; $i=Get-Item -LiteralPath $p -Force -ErrorAction Stop; $k='file'; if($i.PSIsContainer){{$k='dir'}} elseif($i.LinkType){{$k='symlink'}}; $m=0; if($i.LastWriteTimeUtc){{$m=[int64](($i.LastWriteTimeUtc.ToUniversalTime().Ticks - {EPOCH_TICKS}) / 10000000)}}; $s=0; if(-not $i.PSIsContainer){{$s=[int64]$i.Length}}; $j=ConvertTo-Json -InputObject ([pscustomobject]@{{kind=$k;size=$s;modified=$m}}) -Compress; {OUT}"
    )
}

fn list_script() -> String {
    format!(
        "$ErrorActionPreference='Stop'; {TILDE}; $i=Get-Item -LiteralPath $p -Force -ErrorAction Stop; if(-not $i.PSIsContainer){{ $j='{{\"notDir\":true}}' }} else {{ $e=@(Get-ChildItem -LiteralPath $p -Force -ErrorAction Stop | ForEach-Object {{ $k='file'; if($_.PSIsContainer){{$k='dir'}} elseif($_.LinkType){{$k='symlink'}}; $m=0; if($_.LastWriteTimeUtc){{$m=[int64](($_.LastWriteTimeUtc.ToUniversalTime().Ticks - {EPOCH_TICKS}) / 10000000)}}; $s=0; if(-not $_.PSIsContainer){{$s=[int64]$_.Length}}; [pscustomobject]@{{name=$_.Name;kind=$k;size=$s;modified=$m}} }}); $j=ConvertTo-Json -InputObject @{{notDir=$false;entries=@($e)}} -Compress -Depth 4 }}; {OUT}"
    )
}

fn walk_script() -> String {
    format!(
        "$ErrorActionPreference='Stop'; {TILDE}; $root=$p.TrimEnd('\\','/'); if($root.EndsWith(':')){{$root=$root+'\\'}}; $prefix=$root.TrimEnd('\\')+'\\'; $fs=@(Get-ChildItem -LiteralPath $root -Recurse -Force -File -ErrorAction SilentlyContinue | ForEach-Object {{ $rel=$_.FullName.Substring($prefix.Length).Replace('\\','/'); [pscustomobject]@{{abs=$_.FullName;rel=$rel}} }}); $ds=@(Get-ChildItem -LiteralPath $root -Recurse -Force -Directory -ErrorAction SilentlyContinue | ForEach-Object {{ $_.FullName.Substring($prefix.Length).Replace('\\','/') }}); $j=ConvertTo-Json -InputObject @{{files=@($fs);dirs=@($ds)}} -Compress -Depth 4; {OUT}"
    )
}

fn roots_script() -> String {
    format!(
        "$ErrorActionPreference='Stop'; $d=@(Get-PSDrive -PSProvider FileSystem | ForEach-Object {{ [pscustomobject]@{{name=$_.Name;root=$_.Root}} }}); $j=ConvertTo-Json -InputObject @($d) -Compress; {OUT}"
    )
}

fn home_script() -> String {
    format!(
        "$ErrorActionPreference='Stop'; $h=$env:USERPROFILE; if(-not $h){{$h=$env:HOME}}; $j=ConvertTo-Json -InputObject ([pscustomobject]@{{path=$h}}) -Compress; {OUT}"
    )
}

/// One local entry returned by the PowerShell fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsEntry {
    pub name: String,
    pub path: String,
    pub kind: FileKind,
    pub size: u64,
    pub modified: Option<u64>,
}

/// Result of listing a directory through PowerShell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    NotDir,
    Entries(Vec<PsEntry>),
}

/// Files and directories below a root, using the same shapes as
/// `walk_local_dir`: files are `(absolute, relative-with-forward-slashes)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    pub files: Vec<(String, String)>,
    pub dirs: Vec<String>,
}

fn run(script: &str, path: &str) -> Result<Value, String> {
    // Errors are turned into a base64 JSON object as well: PowerShell's own
    // error stream uses the console code page and CLIXML, which cannot be
    // matched reliably (e.g. to recognise a missing path).
    let script = format!(
        "try {{ {script} }} catch {{ $j=ConvertTo-Json -InputObject ([pscustomobject]@{{error=$_.Exception.Message}}) -Compress; {OUT}; exit 0 }}"
    );
    // -EncodedCommand takes base64 of UTF-16LE; the script is fixed, so only
    // the environment variable carries user data.
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let mut cmd = host::Command::new("powershell");
    cmd.args = vec![
        "-NoLogo".to_owned(),
        "-NoProfile".to_owned(),
        "-NonInteractive".to_owned(),
        "-ExecutionPolicy".to_owned(),
        "Bypass".to_owned(),
        "-WindowStyle".to_owned(),
        "Hidden".to_owned(),
        "-EncodedCommand".to_owned(),
        encoded,
    ];
    cmd.env = vec![(FS_PATH_ENV.to_owned(), path.to_owned())];
    let opts = host::ProcessOptions { max_output_bytes: Some(4 * 1024 * 1024), buffer_bytes: None };
    let out = host::run_captured(&cmd, None, None, Some(opts)).map_err(|e| format!("无法运行 PowerShell：{e}"))?;
    if out.status != Some(0) {
        let err: String = out.stderr.trim().chars().take(400).collect();
        let detail = if err.is_empty() { format!("退出码 {:?}", out.status) } else { err };
        return Err(format!("PowerShell 读取本地路径失败：{detail}"));
    }
    result_value(&out.stdout)
}

fn result_value(stdout: &str) -> Result<Value, String> {
    let value = decode_output(stdout)?;
    if let Some(err) = value.get("error").and_then(Value::as_str) {
        return Err(format!("PowerShell 读取本地路径失败：{err}"));
    }
    Ok(value)
}

fn decode_output(stdout: &str) -> Result<Value, String> {
    let b64: String = stdout.chars().filter(|c| !c.is_whitespace()).collect();
    if b64.is_empty() {
        return Err("PowerShell 没有返回内容".to_owned());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("PowerShell 返回了无效的 Base64：{e}"))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("PowerShell 返回了无效的 UTF-8：{e}"))?;
    parse_json(&text)
}

fn parse_json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| {
        let tail: String = text.chars().take(160).collect();
        format!("无法解析 PowerShell 返回的 JSON：{e}（{tail}）")
    })
}

fn parse_kind(kind: &str) -> FileKind {
    match kind {
        "dir" | "directory" => FileKind::Directory,
        "symlink" | "link" => FileKind::Symlink,
        "other" => FileKind::Other,
        _ => FileKind::File,
    }
}

fn parse_modified(v: &Value) -> Option<u64> {
    v.as_u64().filter(|m| *m > 0)
}

/// Parses the object returned by the stat script.
pub fn parse_stat(value: &Value) -> PsEntry {
    PsEntry {
        name: String::new(),
        path: String::new(),
        kind: parse_kind(value.get("kind").and_then(Value::as_str).unwrap_or("file")),
        size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
        modified: value.get("modified").and_then(parse_modified),
    }
}

/// Parses the object returned by the list script; entry paths are joined with
/// `root` and names are kept exactly as the filesystem reports them.
pub fn parse_list(value: &Value, root: &str) -> Listing {
    if value.get("notDir").and_then(Value::as_bool).unwrap_or(false) {
        return Listing::NotDir;
    }
    // `entries` is normally an array; accept a single object or null as well.
    let raw = value.get("entries").cloned().unwrap_or(Value::Null);
    let items: Vec<Value> = match raw {
        Value::Array(v) => v,
        Value::Object(_) => vec![raw],
        _ => Vec::new(),
    };
    let entries = items
        .iter()
        .filter_map(|item| {
            let name = item.get("name").and_then(Value::as_str)?.to_owned();
            let mut e = parse_stat(item);
            e.path = crate::localpath::join(root, &name);
            e.name = name;
            Some(e)
        })
        .collect();
    Listing::Entries(entries)
}

/// Parses the object returned by the walk script.
pub fn parse_walk(value: &Value) -> Walk {
    let arr = |key: &str| -> Vec<Value> {
        match value.get(key).cloned().unwrap_or(Value::Null) {
            Value::Array(v) => v,
            _ => Vec::new(),
        }
    };
    let files = arr("files")
        .into_iter()
        .filter_map(|f| {
            let abs = f.get("abs").and_then(Value::as_str)?.to_owned();
            let rel = f.get("rel").and_then(Value::as_str)?.to_owned();
            Some((abs, rel))
        })
        .collect();
    let dirs = arr("dirs")
        .into_iter()
        .filter_map(|d| d.as_str().map(str::to_owned))
        .collect();
    Walk { files, dirs }
}

/// Parses the array returned by the roots script into `(display name, path)`.
pub fn parse_roots(value: &Value) -> Vec<(String, String)> {
    let items: Vec<Value> = match value {
        Value::Array(v) => v.clone(),
        Value::Object(_) => vec![value.clone()],
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name").and_then(Value::as_str)?;
            let root = item.get("root").and_then(Value::as_str)?;
            if root.is_empty() {
                return None;
            }
            Some((format!("{name}:"), root.to_owned()))
        })
        .collect()
}

/// Metadata of `path` through PowerShell.
pub fn stat(path: &str) -> Result<PsEntry, String> {
    let value = run(&stat_script(), path)?;
    let mut e = parse_stat(&value);
    e.path = path.to_owned();
    e.name = crate::localpath::file_name(path);
    Ok(e)
}

/// Lists directory `path` through PowerShell.
pub fn list(path: &str) -> Result<Listing, String> {
    let value = run(&list_script(), path)?;
    Ok(parse_list(&value, path))
}

/// Recursively walks `root` through PowerShell.
pub fn walk(root: &str) -> Result<Walk, String> {
    let value = run(&walk_script(), root)?;
    Ok(parse_walk(&value))
}

/// Existing filesystem drives through PowerShell.
pub fn roots() -> Result<Vec<(String, String)>, String> {
    let value = run(&roots_script(), "")?;
    Ok(parse_roots(&value))
}

/// Resolves the user's home directory (`USERPROFILE` / `HOME`) to an absolute
/// path. Used to expand `~` in the local SFTP pane so every returned entry path
/// is absolute and can be used directly by upload/download.
pub fn home() -> Result<String, String> {
    let value = run(&home_script(), "")?;
    let path = value.get("path").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    if path.is_empty() {
        return Err("USERPROFILE/HOME 为空".to_owned());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scripts_never_interpolate_the_path() {
        for script in [stat_script(), list_script(), walk_script()] {
            assert!(script.contains(FS_PATH_ENV));
        }
        for script in [stat_script(), list_script(), walk_script(), roots_script(), home_script()] {
            assert!(!script.contains("D:\\Downloads"));
        }
        assert!(list_script().contains("notDir"));
    }

    #[test]
    fn stat_json_is_parsed_with_epoch_seconds() {
        let e = parse_stat(&json!({"kind": "dir", "size": 0, "modified": 1700000000}));
        assert_eq!(e.kind, FileKind::Directory);
        assert_eq!(e.size, 0);
        assert_eq!(e.modified, Some(1700000000));
        let e = parse_stat(&json!({"kind": "file", "size": 42, "modified": 0}));
        assert_eq!(e.kind, FileKind::File);
        assert_eq!(e.size, 42);
        assert_eq!(e.modified, None);
        assert_eq!(parse_stat(&json!({"kind": "symlink"})).kind, FileKind::Symlink);
    }

    #[test]
    fn list_json_handles_zero_one_and_many_entries() {
        assert_eq!(parse_list(&json!({"notDir": true}), "D:/Downloads"), Listing::NotDir);
        let empty = parse_list(&json!({"notDir": false, "entries": []}), "D:/Downloads");
        assert_eq!(empty, Listing::Entries(Vec::new()));
        // A single entry may come back as an object instead of an array.
        let one = parse_list(
            &json!({"notDir": false, "entries": {"name": "log.txt", "kind": "file", "size": 7, "modified": 100}}),
            r"C:\Users\me\Desktop",
        );
        match one {
            Listing::Entries(v) => {
                assert_eq!(v.len(), 1);
                assert_eq!(v[0].path, r"C:\Users\me\Desktop\log.txt");
                assert_eq!(v[0].size, 7);
            }
            Listing::NotDir => panic!("expected entries"),
        }
        let many = parse_list(
            &json!({"notDir": false, "entries": [
                {"name": "子目录", "kind": "dir", "size": 0, "modified": 50},
                {"name": "a.bin", "kind": "file", "size": 9, "modified": 60}
            ]}),
            r"D:\Downloads",
        );
        match many {
            Listing::Entries(v) => {
                assert_eq!(v.len(), 2);
                assert_eq!(v[0].kind, FileKind::Directory);
                assert_eq!(v[1].name, "a.bin");
                assert_eq!(v[1].modified, Some(60));
            }
            Listing::NotDir => panic!("expected entries"),
        }
    }

    #[test]
    fn walk_and_roots_json_are_parsed() {
        let walk = parse_walk(&json!({
            "files": [{"abs": "D:\\proj\\a.txt", "rel": "a.txt"}, {"abs": "D:\\proj\\sub\\b.txt", "rel": "sub/b.txt"}],
            "dirs": ["sub"]
        }));
        assert_eq!(walk.files.len(), 2);
        assert_eq!(walk.files[1].1, "sub/b.txt");
        assert_eq!(walk.dirs, vec!["sub".to_owned()]);
        let empty = parse_walk(&json!({"files": {"abs": "x", "rel": "x"}, "dirs": "sub"}));
        assert!(empty.files.is_empty() && empty.dirs.is_empty());
        assert_eq!(
            parse_roots(&json!([{"name": "C", "root": "C:\\"}, {"name": "D", "root": "D:\\"}])),
            vec![("C:".to_owned(), "C:\\".to_owned()), ("D:".to_owned(), "D:\\".to_owned())]
        );
        assert_eq!(parse_roots(&json!({"name": "D", "root": "D:\\"})).len(), 1);
        assert!(parse_roots(&json!([])).is_empty());
    }

    #[test]
    fn output_decoder_requires_base64_json() {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(br#"{"kind":"file","size":3}"#);
        let v = decode_output(&format!("{b64}\r\n")).unwrap();
        assert_eq!(v["size"], 3);
        assert!(decode_output("").is_err());
        assert!(decode_output("not base64!!").is_err());
        let bad_json = base64::engine::general_purpose::STANDARD.encode(b"not json");
        assert!(decode_output(&bad_json).is_err());
    }

    #[test]
    fn script_errors_are_reported_as_utf8_messages() {
        use base64::Engine as _;
        let err_json = r#"{"error":"找不到路径“D:\\x”，因为该路径不存在。"}"#;
        let b64 = base64::engine::general_purpose::STANDARD.encode(err_json.as_bytes());
        let msg = result_value(&b64).unwrap_err();
        assert!(msg.contains("找不到路径"));
        let ok = base64::engine::general_purpose::STANDARD.encode(br#"{"kind":"file","size":1}"#);
        assert!(result_value(&ok).is_ok());
    }
}

//! Data model of the Easy Deploy plugin: hosts, commands, upload profiles,
//! parallel deploy groups, import/export DTOs and the persisted configuration.
//!
//! The JSON field names intentionally follow the original IntelliJ
//! `easy-deploy` project so that exported configuration files stay compatible.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, HashSet};

pub const PLUGIN_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_TAG: &str = "Default";
pub const DEFAULT_SSH_PORT: u16 = 22;
pub const AUTH_PASSWORD: u8 = 1;
pub const AUTH_PRIVATE_KEY: u8 = 2;
/// The confirmation phrase required by "Clean All Configuration".
pub const CLEAN_CONFIRM_PHRASE: &str = "Clean All Configuration";

// ---------------------------------------------------------------------------
// serde helpers that tolerate the `null`s Gson emits for unset boxed fields
// ---------------------------------------------------------------------------

fn null_or_u16<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Ok(Option::<u16>::deserialize(d)?.unwrap_or(DEFAULT_SSH_PORT))
}

fn null_or_u8<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    Ok(Option::<u8>::deserialize(d)?.unwrap_or(AUTH_PASSWORD))
}

fn null_or_i32<'de, D: Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    Ok(Option::<i32>::deserialize(d)?.unwrap_or(0))
}

fn null_or_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(d)?.unwrap_or(false))
}

fn null_or_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// Generates a short unique-ish identifier (uid) without external crates.
pub fn new_uid(salt: u64) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}{:04x}", nanos, salt & 0xffff)
}

/// Rejects host identity fields (user name / address) that OpenSSH could
/// otherwise parse as command-line options or extra arguments — for example a
/// crafted `-oProxyCommand=...` or a value containing spaces. `allow_colon`
/// permits `:` (needed for IPv6 addresses) but not for user names. This is the
/// machine-checkable form reused by both `Config::save_server` / `Config::import`
/// and the SSH command builder in `ssh_args`.
pub fn safe_host_token(s: &str, allow_colon: bool) -> bool {
    if s.is_empty() || s.starts_with('-') {
        return false;
    }
    s.chars()
        .all(|c| !c.is_whitespace() && !c.is_control() && c != ',' && c != '@' && (allow_colon || c != ':'))
}

/// Human-readable validation for the host identity, used when a host is saved.
pub fn validate_host_identity(username: &str, ip: &str) -> Result<(), String> {
    if !safe_host_token(ip, true) {
        return Err("Host address (IP / domain) contains invalid characters".into());
    }
    if !safe_host_token(username, false) {
        return Err("User name contains invalid characters".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Host (SshServer)
// ---------------------------------------------------------------------------

/// A remote host. Passwords and passphrases are never stored on disk; they are
/// kept only in the plugin instance's memory for the current session.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SshServer {
    pub id: i32,
    #[serde(deserialize_with = "null_or_string")]
    pub uid: String,
    #[serde(deserialize_with = "null_or_string")]
    pub ip: String,
    #[serde(deserialize_with = "null_or_u16")]
    pub port: u16,
    #[serde(deserialize_with = "null_or_string")]
    pub username: String,
    #[serde(deserialize_with = "null_or_string")]
    pub tag: String,
    #[serde(deserialize_with = "null_or_string")]
    pub description: String,
    pub proxy: Option<i32>,
    #[serde(deserialize_with = "null_or_u8")]
    pub auth_type: u8,
    #[serde(deserialize_with = "null_or_string")]
    pub pem_private_key: String,
    #[serde(deserialize_with = "null_or_i32")]
    pub success_command_exit_code: i32,
}

impl SshServer {
    pub fn new_for_test(ip: &str, port: u16, username: &str) -> Self {
        Self {
            port,
            ip: ip.to_owned(),
            username: username.to_owned(),
            auth_type: AUTH_PASSWORD,
            ..Default::default()
        }
    }

    /// `1` (password) or `2` (private key); anything else is treated as password.
    pub fn auth_kind(&self) -> u8 {
        if self.auth_type == AUTH_PRIVATE_KEY { AUTH_PRIVATE_KEY } else { AUTH_PASSWORD }
    }

    pub fn is_password_auth(&self) -> bool {
        self.auth_kind() == AUTH_PASSWORD
    }

    pub fn is_key_auth(&self) -> bool {
        self.auth_kind() == AUTH_PRIVATE_KEY
    }

    /// `ip:port`
    pub fn address(&self) -> String {
        format!("{}:{}", self.ip, self.port)
    }

    /// `username@ip`
    pub fn destination(&self) -> String {
        format!("{}@{}", self.username, self.ip)
    }

    pub fn display_name(&self) -> String {
        if self.description.trim().is_empty() {
            format!("{}@{}", self.username, self.address())
        } else {
            format!("{}@{} ({})", self.username, self.address(), self.description.trim())
        }
    }

    pub fn label(&self) -> String {
        let mut s = format!("{}@{}", self.username, self.address());
        if !self.tag.trim().is_empty() {
            s.push_str(&format!(" [{}]", self.tag.trim()));
        }
        if !self.description.trim().is_empty() {
            s.push_str(&format!(" - {}", self.description.trim()));
        }
        s
    }
}

// ---------------------------------------------------------------------------
// Command
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Command {
    pub id: i32,
    #[serde(deserialize_with = "null_or_string")]
    pub uid: String,
    pub ssh_id: i32,
    #[serde(deserialize_with = "null_or_string")]
    pub title: String,
    #[serde(deserialize_with = "null_or_string")]
    pub dir: String,
    #[serde(deserialize_with = "null_or_string")]
    pub content: String,
    #[serde(deserialize_with = "null_or_bool")]
    pub sharable: bool,
    /// Legacy per-command switch (v1.3.0–v1.4.0): kept so configurations and
    /// exports from those versions keep working. The switch now lives on the
    /// upload profile (`preUseUploadPath` / `postUseUploadPath`).
    #[serde(deserialize_with = "null_or_bool")]
    pub use_upload_path: bool,
}

impl Command {
    /// `cd <dir>; <content>`, optionally overriding the working directory
    /// (given by [`upload_command_dir`] when the command opts into
    /// "use the upload directory").
    pub fn generate_cmd_line(&self, override_dir: Option<&str>) -> String {
        let working = match override_dir {
            Some(d) if !d.trim().is_empty() => d,
            _ => self.dir.as_str(),
        };
        format!("cd {}; {}", working, self.content)
    }

    pub fn log_string(&self, override_dir: Option<&str>) -> String {
        self.generate_cmd_line(override_dir)
    }
}

// ---------------------------------------------------------------------------
// UploadProfile
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct UploadProfile {
    pub id: i32,
    #[serde(deserialize_with = "null_or_string")]
    pub uid: String,
    #[serde(deserialize_with = "null_or_string")]
    pub name: String,
    pub ssh_id: i32,
    /// Lines of `local-path` or `local-path::1` (the `1` marks a regex entry).
    #[serde(deserialize_with = "null_or_string")]
    pub file: String,
    /// Suffixes excluded from directory uploads, separated by `;` (`*.log;*.iml`).
    #[serde(deserialize_with = "null_or_string")]
    pub exclude: String,
    /// Remote target directory.
    #[serde(deserialize_with = "null_or_string")]
    pub location: String,
    /// Legacy "command" field: acts as the post-upload command when no explicit
    /// pre/post command is configured.
    pub command_id: Option<i32>,
    pub pre_command_id: Option<i32>,
    pub post_command_id: Option<i32>,
    /// Legacy single switch kept for configurations saved by older versions
    /// (and by easy-deploy): `true` makes both hooks use the upload directory
    /// unless the explicit per-hook switches below are set.
    #[serde(deserialize_with = "null_or_bool")]
    pub use_upload_path: bool,
    /// Pre-upload hook: use the profile's remote directory (Location) as the
    /// working directory instead of the command's own `dir`. `None` (field
    /// absent / null) keeps the legacy fallback; `Some(false)` turns it off.
    pub pre_use_upload_path: Option<bool>,
    /// Post-upload hook: same as [`Self::pre_use_upload_path`], for the
    /// post-upload command.
    pub post_use_upload_path: Option<bool>,
    #[serde(deserialize_with = "null_or_bool")]
    pub is_selected: bool,
}

impl UploadProfile {
    /// Whether the pre-upload command should run in the profile's remote
    /// Location. An explicit `preUseUploadPath` wins; otherwise the legacy
    /// profile-level `useUploadPath` or the command's legacy flag applies.
    pub fn pre_uses_upload_path(&self, cmd: &Command) -> bool {
        self.pre_use_upload_path.unwrap_or(self.use_upload_path || cmd.use_upload_path)
    }

    /// Whether the post-upload command should run in the profile's remote
    /// Location. An explicit `postUseUploadPath` wins; otherwise the legacy
    /// profile-level `useUploadPath` or the command's legacy flag applies.
    pub fn post_uses_upload_path(&self, cmd: &Command) -> bool {
        self.post_use_upload_path.unwrap_or(self.use_upload_path || cmd.use_upload_path)
    }

    /// The post command to execute, taking the legacy `commandId` field into
    /// account exactly like easy-deploy does.
    pub fn effective_post_command_id(&self) -> Option<i32> {
        if self.pre_command_id.is_none() && self.post_command_id.is_none() && self.command_id.is_some() {
            self.command_id
        } else {
            self.post_command_id
        }
    }

    pub fn file_entries(&self) -> Vec<LocalFileEntry> {
        parse_local_file_lines(&self.file)
    }
}

/// One line of `UploadProfile::file`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFileEntry {
    pub path: String,
    pub use_regex: bool,
}

/// Parses `UploadProfile::file`: one entry per line, `path::0|1` where `1`
/// means the last path segment is a regular expression used to filter the
/// files of the parent directory.
pub fn parse_local_file_lines(file: &str) -> Vec<LocalFileEntry> {
    let mut out = Vec::new();
    for raw in file.split('\n') {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        let (path, flag) = match line.split_once("::") {
            Some((p, f)) => (p.trim(), Some(f.trim())),
            None => (line, None),
        };
        if path.is_empty() {
            continue;
        }
        out.push(LocalFileEntry { path: path.to_owned(), use_regex: flag == Some("1") });
    }
    out
}

// ---------------------------------------------------------------------------
// Deploy groups (the OpenIDEA counterpart of easy-deploy's Run Configurations)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DeployEntry {
    pub active: bool,
    pub ssh_id: i32,
    pub profile_id: i32,
}

impl DeployEntry {
    /// `active@sshId@profileId`, the string form easy-deploy persists.
    pub fn to_profile_string(&self) -> String {
        format!("{}@{}@{}", if self.active { 1 } else { 0 }, self.ssh_id, self.profile_id)
    }

    /// Parses `active@sshId@profileId` (or `sshId@profileId`, active by default).
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.trim().split('@').collect();
        match parts.as_slice() {
            [a, s, p] => Some(Self {
                active: *a == "1" || a.eq_ignore_ascii_case("true"),
                ssh_id: s.parse().ok()?,
                profile_id: p.parse().ok()?,
            }),
            [s, p] => Some(Self { active: true, ssh_id: s.parse().ok()?, profile_id: p.parse().ok()? }),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DeployGroup {
    pub id: i32,
    pub name: String,
    pub entries: Vec<DeployEntry>,
    pub parallel: bool,
    /// The group run by the "Deploy Default Group" command.
    pub active: bool,
    /// Local shell commands run in order on this machine before any upload
    /// starts (e.g. `mvn clean package`). Failure aborts the deployment.
    /// Missing in configurations saved by older versions (`default`).
    pub pre_tasks: Vec<String>,
}

// ---------------------------------------------------------------------------
// Import / Export DTOs (compatible with easy-deploy's `ConfigImportExport`)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    #[serde(deserialize_with = "null_or_bool")]
    pub command: bool,
    #[serde(deserialize_with = "null_or_bool")]
    pub upload_profile: bool,
    #[serde(deserialize_with = "null_or_bool")]
    pub server_tags: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { command: true, upload_profile: true, server_tags: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HostInfo {
    #[serde(default)]
    pub server: SshServer,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<Command>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_profiles: Option<Vec<UploadProfile>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportConfig {
    pub options: ExportOptions,
    #[serde(deserialize_with = "null_or_string")]
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_tags: Option<Vec<String>>,
    pub host_infos: Vec<HostInfo>,
}

/// A host entry shown in the import preview dialog.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportHostPreview {
    pub address: String,
    pub username: String,
    pub tag: String,
    pub description: String,
    pub commands: usize,
    pub profiles: usize,
    pub auth_type: u8,
    pub has_proxy: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub version: String,
    pub options: ExportOptions,
    pub server_tags: Vec<String>,
    pub hosts: Vec<ImportHostPreview>,
    pub total_commands: usize,
    pub total_profiles: usize,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub servers: usize,
    pub commands: usize,
    pub profiles: usize,
    pub tags: usize,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub ssh_servers: Vec<SshServer>,
    pub commands: Vec<Command>,
    pub upload_profiles: Vec<UploadProfile>,
    pub server_tags: Vec<String>,
    pub deploy_groups: Vec<DeployGroup>,
}

impl Config {
    /// Repairs minor inconsistencies (missing ids, dangling references,
    /// invalid proxy chains, unknown tags). Always safe to call.
    pub fn normalize(&mut self) {
        // tags
        let mut seen = HashSet::new();
        let mut tags = Vec::new();
        for t in self.server_tags.drain(..) {
            let t = t.trim().to_owned();
            if !t.is_empty() && seen.insert(t.clone()) {
                tags.push(t);
            }
        }
        if tags.is_empty() {
            tags.push(DEFAULT_TAG.to_owned());
        }
        self.server_tags = tags;

        // servers: ids, ports, auth, tags
        let mut next = 1;
        let mut ids: HashSet<i32> = HashSet::new();
        for s in self.ssh_servers.iter_mut() {
            if s.id <= 0 || ids.contains(&s.id) {
                while ids.contains(&next) {
                    next += 1;
                }
                s.id = next;
            }
            ids.insert(s.id);
            next = next.max(s.id + 1);
            s.ip = s.ip.trim().to_owned();
            s.username = s.username.trim().to_owned();
            s.pem_private_key = s.pem_private_key.trim().to_owned();
            if s.port == 0 {
                s.port = DEFAULT_SSH_PORT;
            }
            if s.auth_type != AUTH_PASSWORD && s.auth_type != AUTH_PRIVATE_KEY {
                s.auth_type = AUTH_PASSWORD;
            }
            if s.uid.trim().is_empty() {
                s.uid = new_uid(s.id as u64);
            }
            s.tag = s.tag.trim().to_owned();
            if s.tag.is_empty() {
                s.tag = DEFAULT_TAG.to_owned();
            }
            if !self.server_tags.contains(&s.tag) {
                self.server_tags.push(s.tag.clone());
            }
        }
        // keep the original order of tags, appended unknown tags keep their order

        // proxies: drop dangling, self and cyclic references
        let mut live: HashMap<i32, Option<i32>> = self.ssh_servers.iter().map(|s| (s.id, s.proxy)).collect();
        let server_ids_now: HashSet<i32> = live.keys().copied().collect();
        for s in self.ssh_servers.iter_mut() {
            if let Some(p) = s.proxy {
                if p == s.id || !server_ids_now.contains(&p) || would_cycle(&live, s.id) {
                    s.proxy = None;
                    live.insert(s.id, None);
                }
            }
        }

        // commands
        let server_ids: HashSet<i32> = self.ssh_servers.iter().map(|s| s.id).collect();
        let mut next = 1;
        let mut ids: HashSet<i32> = HashSet::new();
        self.commands.retain(|c| server_ids.contains(&c.ssh_id));
        for c in self.commands.iter_mut() {
            if c.id <= 0 || ids.contains(&c.id) {
                while ids.contains(&next) {
                    next += 1;
                }
                c.id = next;
            }
            ids.insert(c.id);
            next = next.max(c.id + 1);
            if c.uid.trim().is_empty() {
                c.uid = new_uid(c.id as u64);
            }
        }
        let command_ids: HashSet<i32> = self.commands.iter().map(|c| c.id).collect();

        // upload profiles
        let mut next = 1;
        let mut ids: HashSet<i32> = HashSet::new();
        self.upload_profiles.retain(|p| server_ids.contains(&p.ssh_id));
        for p in self.upload_profiles.iter_mut() {
            if p.id <= 0 || ids.contains(&p.id) {
                while ids.contains(&next) {
                    next += 1;
                }
                p.id = next;
            }
            ids.insert(p.id);
            next = next.max(p.id + 1);
            if p.uid.trim().is_empty() {
                p.uid = new_uid(p.id as u64);
            }
            if p.name.trim().is_empty() {
                p.name = format!("Profile {}", p.id);
            }
            if let Some(id) = p.command_id {
                if !command_ids.contains(&id) {
                    p.command_id = None;
                }
            }
            if let Some(id) = p.pre_command_id {
                if !command_ids.contains(&id) {
                    p.pre_command_id = None;
                }
            }
            if let Some(id) = p.post_command_id {
                if !command_ids.contains(&id) {
                    p.post_command_id = None;
                }
            }
        }

        // deploy groups
        let profile_host: HashMap<i32, i32> = self.upload_profiles.iter().map(|p| (p.id, p.ssh_id)).collect();
        let mut next = 1;
        let mut ids: HashSet<i32> = HashSet::new();
        for g in self.deploy_groups.iter_mut() {
            if g.id <= 0 || ids.contains(&g.id) {
                while ids.contains(&next) {
                    next += 1;
                }
                g.id = next;
            }
            ids.insert(g.id);
            next = next.max(g.id + 1);
            g.entries.retain(|e| profile_host.get(&e.profile_id) == Some(&e.ssh_id));
        }
        self.deploy_groups.retain(|g| !g.entries.is_empty());
    }

    pub fn server(&self, id: i32) -> Option<&SshServer> {
        self.ssh_servers.iter().find(|s| s.id == id)
    }

    pub fn command(&self, id: i32) -> Option<&Command> {
        self.commands.iter().find(|c| c.id == id)
    }

    pub fn profile(&self, id: i32) -> Option<&UploadProfile> {
        self.upload_profiles.iter().find(|p| p.id == id)
    }

    pub fn group(&self, id: i32) -> Option<&DeployGroup> {
        self.deploy_groups.iter().find(|g| g.id == id)
    }

    pub fn max_server_id(&self) -> i32 {
        self.ssh_servers.iter().map(|s| s.id).max().unwrap_or(0)
    }

    pub fn max_command_id(&self) -> i32 {
        self.commands.iter().map(|c| c.id).max().unwrap_or(0)
    }

    pub fn max_profile_id(&self) -> i32 {
        self.upload_profiles.iter().map(|p| p.id).max().unwrap_or(0)
    }

    pub fn max_group_id(&self) -> i32 {
        self.deploy_groups.iter().map(|g| g.id).max().unwrap_or(0)
    }

    /// Commands of one host followed by the sharable commands of other hosts.
    pub fn commands_for_host(&self, ssh_id: i32) -> Vec<&Command> {
        let mut own: Vec<&Command> = self.commands.iter().filter(|c| c.ssh_id == ssh_id).collect();
        own.sort_by_key(|c| c.id);
        let mut shared: Vec<&Command> =
            self.commands.iter().filter(|c| c.sharable && c.ssh_id != ssh_id).collect();
        shared.sort_by_key(|c| c.id);
        own.extend(shared);
        own
    }

    /// Like [`commands_for_host`], but only the host's own commands.
    pub fn own_commands(&self, ssh_id: i32) -> Vec<&Command> {
        let mut v: Vec<&Command> = self.commands.iter().filter(|c| c.ssh_id == ssh_id).collect();
        v.sort_by_key(|c| c.id);
        v
    }

    pub fn profiles_for_host(&self, ssh_id: i32) -> Vec<&UploadProfile> {
        let mut v: Vec<&UploadProfile> = self.upload_profiles.iter().filter(|p| p.ssh_id == ssh_id).collect();
        v.sort_by_key(|p| p.id);
        v
    }

    // ----- mutations -----

    /// Creates or updates a host. Returns the stored host (with its id).
    pub fn save_server(&mut self, mut server: SshServer) -> Result<SshServer, String> {
        server.ip = server.ip.trim().to_owned();
        server.username = server.username.trim().to_owned();
        server.tag = server.tag.trim().to_owned();
        server.description = server.description.trim().to_owned();
        server.pem_private_key = server.pem_private_key.trim().to_owned();
        if server.ip.is_empty() {
            return Err("Host address (IP / domain) is required".into());
        }
        if server.username.is_empty() {
            return Err("User name is required".into());
        }
        validate_host_identity(&server.username, &server.ip)?;
        if server.port == 0 {
            server.port = DEFAULT_SSH_PORT;
        }
        if server.auth_type != AUTH_PASSWORD && server.auth_type != AUTH_PRIVATE_KEY {
            server.auth_type = AUTH_PASSWORD;
        }
        if server.tag.is_empty() {
            server.tag = DEFAULT_TAG.to_owned();
        }
        if server.is_key_auth() && server.pem_private_key.is_empty() {
            return Err("Private key path is required for private key authentication".into());
        }
        // validate proxy
        if let Some(proxy_id) = server.proxy {
            if proxy_id == server.id && server.id > 0 {
                return Err("Circular dependency in the host chain (a host cannot proxy through itself)".into());
            }
            if self.server(proxy_id).is_none() {
                return Err("The selected proxy host does not exist".into());
            }
            if server.id > 0 {
                // walk up from proxy; reaching this host means a cycle
                let mut cursor = Some(proxy_id);
                let mut hops = 0;
                while let Some(cur) = cursor {
                    if cur == server.id {
                        return Err("Circular dependency in the host chain. Please check the proxy chain.".into());
                    }
                    hops += 1;
                    if hops > 64 {
                        return Err("Circular dependency in the host chain. Please check the proxy chain.".into());
                    }
                    cursor = self.server(cur).and_then(|s| s.proxy);
                }
            }
        }
        if server.id <= 0 {
            server.id = self.max_server_id() + 1;
            server.uid = new_uid(server.id as u64);
            self.ssh_servers.push(server.clone());
        } else {
            let slot = self
                .ssh_servers
                .iter_mut()
                .find(|s| s.id == server.id)
                .ok_or_else(|| format!("Host {} does not exist", server.id))?;
            if server.uid.trim().is_empty() {
                server.uid = if slot.uid.trim().is_empty() { new_uid(server.id as u64) } else { slot.uid.clone() };
            }
            *slot = server.clone();
        }
        if !self.server_tags.contains(&server.tag) {
            self.server_tags.push(server.tag.clone());
        }
        Ok(server)
    }

    /// Removes a host together with its commands and upload profiles
    /// (same cascade as easy-deploy's `ConfigHelper.removeSshServer`).
    /// Deploy entries referencing the removed profiles disappear with them, and
    /// hosts that used it as proxy fall back to a direct connection.
    pub fn delete_server(&mut self, id: i32) -> bool {
        let before = self.ssh_servers.len();
        self.ssh_servers.retain(|s| s.id != id);
        if self.ssh_servers.len() == before {
            return false;
        }
        self.commands.retain(|c| c.ssh_id != id);
        let removed_profiles: HashSet<i32> =
            self.upload_profiles.iter().filter(|p| p.ssh_id == id).map(|p| p.id).collect();
        self.upload_profiles.retain(|p| p.ssh_id != id);
        let valid_cmds: HashSet<i32> = self.commands.iter().map(|c| c.id).collect();
        for p in self.upload_profiles.iter_mut() {
            if p.command_id.is_some_and(|x| !valid_cmds.contains(&x)) {
                p.command_id = None;
            }
            if p.pre_command_id.is_some_and(|x| !valid_cmds.contains(&x)) {
                p.pre_command_id = None;
            }
            if p.post_command_id.is_some_and(|x| !valid_cmds.contains(&x)) {
                p.post_command_id = None;
            }
        }
        for g in self.deploy_groups.iter_mut() {
            g.entries.retain(|e| !removed_profiles.contains(&e.profile_id) && e.ssh_id != id);
        }
        self.deploy_groups.retain(|g| !g.entries.is_empty());
        for s in self.ssh_servers.iter_mut() {
            if s.proxy == Some(id) {
                s.proxy = None;
            }
        }
        true
    }

    pub fn save_command(&mut self, mut cmd: Command) -> Result<Command, String> {
        cmd.title = cmd.title.trim().to_owned();
        cmd.dir = cmd.dir.trim().to_owned();
        if cmd.title.is_empty() {
            return Err("Title is required".into());
        }
        if cmd.dir.is_empty() {
            return Err("Directory is required".into());
        }
        if cmd.content.trim().is_empty() {
            return Err("Shell content is required".into());
        }
        if self.server(cmd.ssh_id).is_none() {
            return Err("The host of this command does not exist".into());
        }
        if cmd.id <= 0 {
            cmd.id = self.max_command_id() + 1;
            cmd.uid = new_uid(cmd.id as u64);
            self.commands.push(cmd.clone());
        } else {
            let slot = self
                .commands
                .iter_mut()
                .find(|c| c.id == cmd.id)
                .ok_or_else(|| format!("Command {} does not exist", cmd.id))?;
            if cmd.uid.trim().is_empty() {
                cmd.uid = slot.uid.clone();
            }
            *slot = cmd.clone();
        }
        Ok(cmd)
    }

    pub fn delete_command(&mut self, id: i32) -> bool {
        let before = self.commands.len();
        self.commands.retain(|c| c.id != id);
        if self.commands.len() == before {
            return false;
        }
        for p in self.upload_profiles.iter_mut() {
            if p.command_id == Some(id) {
                p.command_id = None;
            }
            if p.pre_command_id == Some(id) {
                p.pre_command_id = None;
            }
            if p.post_command_id == Some(id) {
                p.post_command_id = None;
            }
        }
        true
    }

    pub fn save_profile(&mut self, mut profile: UploadProfile) -> Result<UploadProfile, String> {
        profile.name = profile.name.trim().to_owned();
        profile.location = profile.location.trim().to_owned();
        profile.exclude = profile.exclude.trim().to_owned();
        if profile.name.is_empty() {
            return Err("Name is required".into());
        }
        if self.server(profile.ssh_id).is_none() {
            return Err("The host of this upload profile does not exist".into());
        }
        let entries = profile.file_entries();
        if entries.is_empty() {
            return Err("At least one local file or directory is required".into());
        }
        if profile.location.is_empty() {
            return Err("Location (remote directory) is required".into());
        }
        // normalize the file field: trim each line, drop blank lines
        profile.file = entries
            .iter()
            .map(|e| if e.use_regex { format!("{}::1", e.path) } else { e.path.clone() })
            .collect::<Vec<_>>()
            .join("\n");
        let valid: HashSet<i32> = self.commands.iter().map(|c| c.id).collect();
        if profile.command_id.is_some_and(|x| !valid.contains(&x)) {
            profile.command_id = None;
        }
        if profile.pre_command_id.is_some_and(|x| !valid.contains(&x)) {
            profile.pre_command_id = None;
        }
        if profile.post_command_id.is_some_and(|x| !valid.contains(&x)) {
            profile.post_command_id = None;
        }
        if profile.id <= 0 {
            profile.id = self.max_profile_id() + 1;
            profile.uid = new_uid(profile.id as u64);
            self.upload_profiles.push(profile.clone());
        } else {
            let slot = self
                .upload_profiles
                .iter_mut()
                .find(|p| p.id == profile.id)
                .ok_or_else(|| format!("Upload profile {} does not exist", profile.id))?;
            if profile.uid.trim().is_empty() {
                profile.uid = slot.uid.clone();
            }
            *slot = profile.clone();
        }
        Ok(profile)
    }

    pub fn delete_profile(&mut self, id: i32) -> bool {
        let before = self.upload_profiles.len();
        self.upload_profiles.retain(|p| p.id != id);
        if self.upload_profiles.len() == before {
            return false;
        }
        for g in self.deploy_groups.iter_mut() {
            g.entries.retain(|e| e.profile_id != id);
        }
        self.deploy_groups.retain(|g| !g.entries.is_empty());
        true
    }

    pub fn save_group(&mut self, mut group: DeployGroup) -> Result<DeployGroup, String> {
        group.name = group.name.trim().to_owned();
        if group.name.is_empty() {
            return Err("Name is required".into());
        }
        if group.entries.is_empty() {
            return Err("Add at least one deploy target".into());
        }
        let mut seen = HashSet::new();
        for e in group.entries.iter() {
            if !seen.insert((e.ssh_id, e.profile_id)) {
                return Err("Upload profile duplicate selection".into());
            }
            if self.profile(e.profile_id).is_none_or(|p| p.ssh_id != e.ssh_id) {
                return Err("A deploy target references a missing upload profile".into());
            }
        }
        if group.active {
            for g in self.deploy_groups.iter_mut() {
                g.active = false;
            }
        }
        if group.id <= 0 {
            group.id = self.max_group_id() + 1;
            self.deploy_groups.push(group.clone());
        } else {
            let slot = self
                .deploy_groups
                .iter_mut()
                .find(|g| g.id == group.id)
                .ok_or_else(|| format!("Deploy group {} does not exist", group.id))?;
            *slot = group.clone();
        }
        Ok(group)
    }

    pub fn delete_group(&mut self, id: i32) -> bool {
        let before = self.deploy_groups.len();
        self.deploy_groups.retain(|g| g.id != id);
        self.deploy_groups.len() != before
    }

    pub fn set_default_group(&mut self, id: i32) -> bool {
        if !self.deploy_groups.iter().any(|g| g.id == id) {
            return false;
        }
        for g in self.deploy_groups.iter_mut() {
            g.active = g.id == id;
        }
        true
    }

    /// Adds a tag if it is new and not blank.
    pub fn add_tag(&mut self, tag: &str) -> bool {
        let t = tag.trim();
        if t.is_empty() || self.server_tags.iter().any(|x| x == t) {
            return false;
        }
        self.server_tags.push(t.to_owned());
        true
    }

    /// Removes a tag; hosts using it move to the default tag. The default tag
    /// itself cannot be removed.
    pub fn remove_tag(&mut self, tag: &str) -> bool {
        let tag = tag.trim();
        if tag.is_empty() || tag == DEFAULT_TAG {
            return false;
        }
        let existed = self.server_tags.iter().any(|t| t == tag);
        self.server_tags.retain(|t| t != tag);
        if self.server_tags.is_empty() {
            self.server_tags.push(DEFAULT_TAG.to_owned());
        }
        for s in self.ssh_servers.iter_mut() {
            if s.tag == tag {
                s.tag = DEFAULT_TAG.to_owned();
            }
        }
        existed
    }

    /// Removes every host, command, upload profile and deploy group and resets
    /// the tags (easy-deploy's "Clean All Configuration").
    pub fn clean(&mut self) {
        self.ssh_servers.clear();
        self.commands.clear();
        self.upload_profiles.clear();
        self.deploy_groups.clear();
        self.server_tags = vec![DEFAULT_TAG.to_owned()];
    }

    // ----- import / export -----

    pub fn export(&self, options: &ExportOptions) -> ExportConfig {
        let mut host_infos = Vec::new();
        for server in &self.ssh_servers {
            let commands = if options.command {
                let mut v: Vec<Command> =
                    self.commands.iter().filter(|c| c.ssh_id == server.id).cloned().collect();
                v.sort_by_key(|c| c.id);
                Some(v)
            } else {
                None
            };
            let upload_profiles = if options.upload_profile {
                let mut v: Vec<UploadProfile> =
                    self.upload_profiles.iter().filter(|p| p.ssh_id == server.id).cloned().collect();
                v.sort_by_key(|p| p.id);
                Some(v)
            } else {
                None
            };
            host_infos.push(HostInfo { server: server.clone(), commands, upload_profiles });
        }
        ExportConfig {
            options: options.clone(),
            version: PLUGIN_VERSION.to_owned(),
            server_tags: if options.server_tags { Some(self.server_tags.clone()) } else { None },
            host_infos,
        }
    }

    /// Describes what `import` would add, without changing the configuration.
    pub fn preview_import(incoming: &ExportConfig) -> ImportPreview {
        let mut hosts = Vec::new();
        let mut total_commands = 0;
        let mut total_profiles = 0;
        for info in &incoming.host_infos {
            let cmds = if incoming.options.command { info.commands.as_ref().map_or(0, |v| v.len()) } else { 0 };
            let profs =
                if incoming.options.upload_profile { info.upload_profiles.as_ref().map_or(0, |v| v.len()) } else { 0 };
            total_commands += cmds;
            total_profiles += profs;
            hosts.push(ImportHostPreview {
                address: format!("{}:{}", info.server.ip.trim(), if info.server.port == 0 { DEFAULT_SSH_PORT } else { info.server.port }),
                username: info.server.username.trim().to_owned(),
                tag: info.server.tag.trim().to_owned(),
                description: info.server.description.trim().to_owned(),
                commands: cmds,
                profiles: profs,
                auth_type: info.server.auth_kind(),
                has_proxy: info.server.proxy.is_some(),
            });
        }
        ImportPreview {
            version: incoming.version.clone(),
            options: incoming.options.clone(),
            server_tags: incoming.server_tags.clone().unwrap_or_default(),
            hosts,
            total_commands,
            total_profiles,
        }
    }

    /// Appends the imported configuration with freshly allocated ids and
    /// remapped references (hosts, commands, upload profiles and proxies).
    pub fn import(&mut self, incoming: &ExportConfig) -> ImportSummary {
        let mut summary = ImportSummary::default();
        let options = &incoming.options;

        if options.server_tags {
            if let Some(tags) = &incoming.server_tags {
                for t in tags {
                    if self.add_tag(t) {
                        summary.tags += 1;
                    }
                }
            }
        }

        let mut ssh_map: HashMap<i32, i32> = HashMap::new();
        let mut cmd_map: HashMap<i32, i32> = HashMap::new();
        let mut pending_proxies: Vec<(i32, i32)> = Vec::new();
        let mut added_servers: Vec<i32> = Vec::new();

        for info in &incoming.host_infos {
            let mut server = info.server.clone();
            let old_id = server.id;
            let ip = server.ip.trim().to_owned();
            let username = server.username.trim().to_owned();
            if ip.is_empty() || username.is_empty() || !safe_host_token(&ip, true) || !safe_host_token(&username, false) {
                summary.skipped.push(format!(
                    "Host #{} ({}@{}) has an invalid address or user name",
                    old_id, username, ip
                ));
                continue;
            }
            server.id = self.max_server_id() + 1;
            server.uid = new_uid(server.id as u64);
            server.ip = ip;
            server.username = username;
            if server.port == 0 {
                server.port = DEFAULT_SSH_PORT;
            }
            if server.auth_type != AUTH_PASSWORD && server.auth_type != AUTH_PRIVATE_KEY {
                server.auth_type = AUTH_PASSWORD;
            }
            server.tag = server.tag.trim().to_owned();
            if server.tag.is_empty() {
                server.tag = DEFAULT_TAG.to_owned();
            }
            if !self.server_tags.contains(&server.tag) {
                self.server_tags.push(server.tag.clone());
            }
            if let Some(proxy) = server.proxy {
                pending_proxies.push((server.id, proxy));
            }
            server.proxy = None;
            self.ssh_servers.push(server.clone());
            added_servers.push(server.id);
            if old_id > 0 {
                ssh_map.insert(old_id, server.id);
            }
            summary.servers += 1;

            if options.command {
                for cmd in info.commands.iter().flatten() {
                    let mut c = cmd.clone();
                    let old_cmd = c.id;
                    c.id = self.max_command_id() + 1;
                    c.uid = new_uid(c.id as u64);
                    c.ssh_id = server.id;
                    self.commands.push(c.clone());
                    if old_cmd > 0 {
                        cmd_map.insert(old_cmd, c.id);
                    }
                    summary.commands += 1;
                }
            }

            if options.upload_profile {
                for prof in info.upload_profiles.iter().flatten() {
                    let mut p = prof.clone();
                    p.id = self.max_profile_id() + 1;
                    p.uid = new_uid(p.id as u64);
                    p.ssh_id = server.id;
                    p.command_id = p.command_id.and_then(|id| cmd_map.get(&id).copied());
                    p.pre_command_id = p.pre_command_id.and_then(|id| cmd_map.get(&id).copied());
                    p.post_command_id = p.post_command_id.and_then(|id| cmd_map.get(&id).copied());
                    if p.name.trim().is_empty() {
                        p.name = format!("Profile {}", p.id);
                    }
                    self.upload_profiles.push(p);
                    summary.profiles += 1;
                }
            }
        }

        // second pass: remap proxy references
        for (new_id, old_proxy) in pending_proxies {
            if let Some(mapped) = ssh_map.get(&old_proxy).copied() {
                if mapped != new_id {
                    if let Some(s) = self.ssh_servers.iter_mut().find(|s| s.id == new_id) {
                        s.proxy = Some(mapped);
                    }
                }
            } else {
                summary.warnings.push(format!(
                    "Host #{} used proxy #{} which is not part of the imported file; proxy cleared",
                    new_id, old_proxy
                ));
            }
        }

        summary
    }
}

fn would_cycle(proxies: &HashMap<i32, Option<i32>>, start: i32) -> bool {
    let mut cursor = proxies.get(&start).copied().flatten();
    let mut hops = 0;
    while let Some(cur) = cursor {
        if cur == start {
            return true;
        }
        hops += 1;
        if hops > 64 {
            return true;
        }
        cursor = proxies.get(&cur).copied().flatten();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> Config {
        let mut cfg = Config::default();
        let a = cfg
            .save_server(SshServer {
                ip: "10.0.0.1".into(),
                username: "root".into(),
                auth_type: AUTH_PASSWORD,
                ..Default::default()
            })
            .unwrap();
        let b = cfg
            .save_server(SshServer {
                ip: "10.0.0.2".into(),
                username: "deploy".into(),
                proxy: Some(a.id),
                auth_type: AUTH_PRIVATE_KEY,
                pem_private_key: "~/.ssh/id_ed25519".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        let cmd = cfg
            .save_command(Command {
                ssh_id: b.id,
                title: "restart".into(),
                dir: "/opt/app".into(),
                content: "./bin/start.sh".into(),
                sharable: true,
                ..Default::default()
            })
            .unwrap();
        cfg.save_profile(UploadProfile {
            name: "app".into(),
            ssh_id: b.id,
            file: "dist/app.jar\nsrc/main/resources::1".into(),
            exclude: "*.log;*.iml".into(),
            location: "/opt/app/lib".into(),
            post_command_id: Some(cmd.id),
            ..Default::default()
        })
        .unwrap();
        cfg.save_profile(UploadProfile {
            name: "app".into(),
            ssh_id: a.id,
            file: "README.md".into(),
            location: "data".into(),
            ..Default::default()
        })
        .unwrap();
        cfg.save_group(DeployGroup {
            id: 0,
            name: "staging".into(),
            entries: vec![
                DeployEntry { active: true, ssh_id: b.id, profile_id: 1 },
                DeployEntry { active: false, ssh_id: a.id, profile_id: 2 },
            ],
            parallel: true,
            active: true,
            ..Default::default()
        })
        .unwrap();
        cfg
    }

    #[test]
    fn parse_profile_file_lines() {
        let v = parse_local_file_lines("dist/app.jar\n  /a/b/App*.class::1 \n\nwin::path::0\n");
        assert_eq!(
            v,
            vec![
                LocalFileEntry { path: "dist/app.jar".into(), use_regex: false },
                LocalFileEntry { path: "/a/b/App*.class".into(), use_regex: true },
                LocalFileEntry { path: "win".into(), use_regex: false },
            ]
        );
    }

    #[test]
    fn command_line_matches_easy_deploy() {
        let c = Command { dir: "/opt".into(), content: "ls -l".into(), ..Default::default() };
        assert_eq!(c.generate_cmd_line(None), "cd /opt; ls -l");
        assert_eq!(c.generate_cmd_line(Some("")), "cd /opt; ls -l");
        assert_eq!(c.generate_cmd_line(Some("  ")), "cd /opt; ls -l");
        assert_eq!(c.generate_cmd_line(Some("/srv/app")), "cd /srv/app; ls -l");
    }

    #[test]
    fn legacy_command_id_acts_as_post_command() {
        let mut p = UploadProfile { command_id: Some(7), ..Default::default() };
        assert_eq!(p.effective_post_command_id(), Some(7));
        p.pre_command_id = Some(3);
        assert_eq!(p.effective_post_command_id(), None);
        p.post_command_id = Some(9);
        assert_eq!(p.effective_post_command_id(), Some(9));
    }

    #[test]
    fn upload_path_switches_are_independent_and_honor_legacy_flags() {
        let mut cmd = Command::default();
        let mut p = UploadProfile::default();
        assert!(!p.pre_uses_upload_path(&cmd));
        assert!(!p.post_uses_upload_path(&cmd));
        // Explicit switches are independent.
        p.pre_use_upload_path = Some(true);
        assert!(p.pre_uses_upload_path(&cmd));
        assert!(!p.post_uses_upload_path(&cmd));
        p.pre_use_upload_path = Some(false);
        p.post_use_upload_path = Some(true);
        assert!(!p.pre_uses_upload_path(&cmd));
        assert!(p.post_uses_upload_path(&cmd));
        // Explicit false turns a hook off even when legacy flags are set.
        p.use_upload_path = true;
        cmd.use_upload_path = true;
        assert!(!p.pre_uses_upload_path(&cmd));
        assert!(p.post_uses_upload_path(&cmd));
        // Without explicit switches the legacy profile / command flags apply.
        p.pre_use_upload_path = None;
        p.post_use_upload_path = None;
        assert!(p.pre_uses_upload_path(&cmd));
        assert!(p.post_uses_upload_path(&cmd));
        cmd.use_upload_path = false;
        assert!(p.pre_uses_upload_path(&cmd));
        p.use_upload_path = false;
        assert!(!p.pre_uses_upload_path(&cmd));
        cmd.use_upload_path = true;
        assert!(p.post_uses_upload_path(&cmd));
        assert!(p.pre_uses_upload_path(&cmd));
    }

    #[test]
    fn profile_upload_path_switches_roundtrip_and_tolerate_nulls() {
        let json = r#"{"name":"p","preUseUploadPath":true,"postUseUploadPath":false}"#;
        let p: UploadProfile = serde_json::from_str(json).unwrap();
        assert_eq!(p.pre_use_upload_path, Some(true));
        assert_eq!(p.post_use_upload_path, Some(false));
        let text = serde_json::to_string(&p).unwrap();
        assert!(text.contains("\"preUseUploadPath\":true"));
        assert!(text.contains("\"postUseUploadPath\":false"));
        // Legacy JSON (fields absent) or explicit nulls mean "not set".
        let legacy: UploadProfile = serde_json::from_str(r#"{"name":"p","useUploadPath":true}"#).unwrap();
        assert_eq!(legacy.pre_use_upload_path, None);
        assert_eq!(legacy.post_use_upload_path, None);
        let nulls: UploadProfile =
            serde_json::from_str(r#"{"name":"p","preUseUploadPath":null,"postUseUploadPath":null}"#).unwrap();
        assert_eq!(nulls.pre_use_upload_path, None);
        assert_eq!(nulls.post_use_upload_path, None);
    }

    #[test]
    fn proxy_cycle_is_rejected_and_normalized() {
        let mut cfg = sample_config();
        // make host 1 proxy through host 2, which proxies through host 1
        let err = cfg
            .save_server(SshServer { id: 1, ip: "10.0.0.1".into(), username: "root".into(), proxy: Some(2), ..Default::default() })
            .unwrap_err();
        assert!(err.contains("Circular"));
        // directly crafting a cycle is repaired by normalize
        cfg.ssh_servers[0].proxy = Some(2);
        cfg.normalize();
        assert_eq!(cfg.server(1).unwrap().proxy, None);
        assert_eq!(cfg.server(2).unwrap().proxy, Some(1));
    }

    #[test]
    fn deleting_host_cascades() {
        let mut cfg = sample_config();
        assert!(cfg.delete_server(2));
        assert!(cfg.command(1).is_none());
        assert!(cfg.profile(1).is_none());
        assert_eq!(cfg.deploy_groups.len(), 1);
        assert_eq!(cfg.deploy_groups[0].entries.len(), 1);
        assert_eq!(cfg.deploy_groups[0].entries[0].profile_id, 2);
    }

    #[test]
    fn deleting_host_clears_proxy() {
        let mut cfg = sample_config();
        assert!(cfg.delete_server(1));
        assert_eq!(cfg.server(2).unwrap().proxy, None);
    }

    #[test]
    fn commands_for_host_includes_sharable_from_others() {
        let mut cfg = sample_config();
        let shared = cfg
            .save_command(Command { ssh_id: 1, title: "shared".into(), dir: "/".into(), content: "uptime".into(), sharable: true, ..Default::default() })
            .unwrap();
        let private = cfg
            .save_command(Command { ssh_id: 1, title: "private".into(), dir: "/".into(), content: "id".into(), sharable: false, ..Default::default() })
            .unwrap();
        let ids: Vec<i32> = cfg.commands_for_host(2).iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![1, shared.id]);
        assert!(!ids.contains(&private.id));
        assert_eq!(cfg.commands_for_host(1).len(), 3); // own two + command 1 (sharable, hosted on 2)
    }

    #[test]
    fn export_import_roundtrip_remaps_ids() {
        let cfg = sample_config();
        let exported = cfg.export(&ExportOptions::default());
        assert_eq!(exported.host_infos.len(), 2);
        assert_eq!(exported.server_tags.as_ref().unwrap(), &vec!["Default".to_owned()]);

        let mut target = Config::default();
        let summary = target.import(&exported);
        assert_eq!(summary.servers, 2);
        assert_eq!(summary.commands, 1);
        assert_eq!(summary.profiles, 2);
        assert_eq!(target.max_server_id(), 2);
        // ids restart from 1 in an empty config
        let host_b = target.server(2).unwrap();
        assert_eq!(host_b.ip, "10.0.0.2");
        assert_eq!(host_b.proxy, Some(1));
        let prof = target.profiles_for_host(2).into_iter().next().cloned().unwrap();
        assert_eq!(prof.name, "app");
        assert_eq!(prof.post_command_id, Some(1));
        assert_eq!(target.command(1).unwrap().sharable, true);

        // importing into a non-empty config yields fresh ids and remaps refs
        let mut cfg2 = sample_config();
        let summary = cfg2.import(&exported);
        assert_eq!(summary.servers, 2);
        let imported_b = cfg2.server(4).unwrap();
        assert_eq!(imported_b.ip, "10.0.0.2");
        assert_eq!(imported_b.proxy, Some(3));
        let imported_profile = cfg2.profiles_for_host(4).into_iter().next().cloned().unwrap();
        assert_eq!(imported_profile.name, "app");
        assert_eq!(imported_profile.ssh_id, 4);
        let imported_cmd_id = imported_profile.post_command_id.unwrap();
        assert_eq!(cfg2.command(imported_cmd_id).unwrap().ssh_id, 4);
    }

    #[test]
    fn import_respects_options_and_preview() {
        let cfg = sample_config();
        let exported = cfg.export(&ExportOptions { command: false, upload_profile: false, server_tags: false });
        let preview = Config::preview_import(&exported);
        assert_eq!(preview.hosts.len(), 2);
        assert_eq!(preview.total_commands, 0);
        assert_eq!(preview.total_profiles, 0);
        let mut target = Config::default();
        let s = target.import(&exported);
        assert_eq!((s.servers, s.commands, s.profiles), (2, 0, 0));
        assert!(target.upload_profiles.is_empty());
    }

    #[test]
    fn import_tolerates_gson_nulls_and_unknown_proxy() {
        let json = r#"{
            "options": {"command": true, "uploadProfile": true, "serverTags": true},
            "version": "1.3.9",
            "serverTags": ["Prod"],
            "hostInfos": [{
                "server": {"id": 5, "uid": "u5", "ip": "10.1.1.1", "port": 2222, "username": "app",
                           "password": null, "tag": "Prod", "description": null, "proxy": 99,
                           "authType": 2, "pemPrivateKey": "/keys/id_rsa", "successCommandExitCode": 0},
                "commands": [{"id": 8, "uid": "c8", "sshId": 5, "title": "t", "dir": "/tmp", "content": "echo hi", "sharable": null, "useUploadPath": true}],
                "uploadProfiles": [{"id": 3, "uid": "p3", "name": "p", "sshId": 5, "file": "/tmp/a", "exclude": null,
                                     "location": "/opt", "commandId": 8, "preCommandId": null, "postCommandId": null,
                                     "preUseUploadPath": null, "postUseUploadPath": false,
                                     "isSelected": null, "useUploadPath": null}]
            }]
        }"#;
        let incoming: ExportConfig = serde_json::from_str(json).unwrap();
        let mut cfg = Config::default();
        let summary = cfg.import(&incoming);
        assert_eq!((summary.servers, summary.commands, summary.profiles), (1, 1, 1));
        assert_eq!(summary.warnings.len(), 1);
        let s = cfg.server(1).unwrap();
        assert_eq!(s.port, 2222);
        assert_eq!(s.auth_type, AUTH_PRIVATE_KEY);
        assert_eq!(s.pem_private_key, "/keys/id_rsa");
        assert_eq!(s.proxy, None);
        assert!(cfg.server_tags.contains(&"Prod".to_owned()));
        assert_eq!(cfg.command(1).unwrap().sharable, false);
        let p = cfg.profile(1).unwrap();
        assert_eq!(p.command_id, Some(1));
        assert_eq!(p.effective_post_command_id(), Some(1));
        assert_eq!(p.pre_use_upload_path, None);
        assert_eq!(p.post_use_upload_path, Some(false));
        let imported_cmd = cfg.command(1).unwrap();
        // pre: not set -> falls back to the imported command's legacy switch
        assert!(p.pre_uses_upload_path(imported_cmd));
        // post: explicit false wins over the legacy command switch
        assert!(!p.post_uses_upload_path(imported_cmd));
    }

    #[test]
    fn deploy_entry_string_roundtrip() {
        let e = DeployEntry { active: true, ssh_id: 2, profile_id: 5 };
        assert_eq!(e.to_profile_string(), "1@2@5");
        assert_eq!(DeployEntry::parse("1@2@5"), Some(e));
        assert_eq!(
            DeployEntry::parse("2@5"),
            Some(DeployEntry { active: true, ssh_id: 2, profile_id: 5 })
        );
        assert_eq!(
            DeployEntry::parse("0@2@5"),
            Some(DeployEntry { active: false, ssh_id: 2, profile_id: 5 })
        );
        assert_eq!(DeployEntry::parse("garbage"), None);
    }

    #[test]
    fn save_group_rejects_duplicates_and_keeps_default_unique() {
        let mut cfg = sample_config();
        let dup = DeployGroup {
            name: "dup".into(),
            entries: vec![
                DeployEntry { active: true, ssh_id: 2, profile_id: 1 },
                DeployEntry { active: false, ssh_id: 2, profile_id: 1 },
            ],
            ..Default::default()
        };
        assert!(cfg.save_group(dup).unwrap_err().contains("duplicate"));
        let second = cfg
            .save_group(DeployGroup {
                name: "prod".into(),
                entries: vec![DeployEntry { active: true, ssh_id: 1, profile_id: 2 }],
                active: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(second.id, 2);
        assert!(!cfg.group(1).unwrap().active);
        assert!(cfg.group(2).unwrap().active);
    }

    #[test]
    fn tags_management() {
        let mut cfg = sample_config();
        assert!(cfg.add_tag("Prod"));
        assert!(!cfg.add_tag("Prod"));
        assert!(cfg.remove_tag("Prod"));
        cfg.server_tags.clear();
        cfg.add_tag("Staging");
        let mut s = cfg.server(1).unwrap().clone();
        s.tag = "Staging".into();
        cfg.save_server(s).unwrap();
        assert!(cfg.remove_tag("Staging"));
        assert_eq!(cfg.server(1).unwrap().tag, DEFAULT_TAG);
        assert!(!cfg.remove_tag(DEFAULT_TAG));
    }

    #[test]
    fn validation_errors() {
        let mut cfg = Config::default();
        assert!(cfg.save_server(SshServer { ip: "".into(), username: "root".into(), ..Default::default() }).is_err());
        assert!(cfg
            .save_server(SshServer { ip: "h".into(), username: "".into(), ..Default::default() })
            .unwrap_err()
            .contains("User"));
        let mut cfg2 = Config::default();
        let s = cfg2.save_server(SshServer { ip: "h".into(), username: "u".into(), ..Default::default() }).unwrap();
        assert!(cfg2
            .save_command(Command { ssh_id: s.id, title: "".into(), dir: "/".into(), content: "x".into(), ..Default::default() })
            .unwrap_err()
            .contains("Title"));
        assert!(cfg2
            .save_profile(UploadProfile { name: "p".into(), ssh_id: s.id, file: "  ".into(), location: "/x".into(), ..Default::default() })
            .is_err());
    }

    #[test]
    fn deploy_group_pre_tasks_default_and_round_trip() {
        // Older configurations saved before 1.5.4 have no `preTasks` field.
        let legacy: DeployGroup = serde_json::from_str(r#"{"id":1,"name":"g","entries":[],"parallel":false,"active":false}"#).unwrap();
        assert!(legacy.pre_tasks.is_empty());
        let g: DeployGroup = serde_json::from_str(r#"{"id":1,"name":"g","preTasks":["mvn clean package","npm run build"]}"#).unwrap();
        assert_eq!(g.pre_tasks, vec!["mvn clean package".to_owned(), "npm run build".to_owned()]);
        let v = serde_json::to_value(&g).unwrap();
        assert_eq!(v["preTasks"][0], "mvn clean package");
        assert_eq!(v["preTasks"][1], "npm run build");
    }

    #[test]
    fn host_identity_rejects_option_injection_payloads() {
        let mut cfg = Config::default();
        // A crafted user name that OpenSSH would parse as an option.
        assert!(cfg
            .save_server(SshServer { ip: "x".into(), username: "-oProxyCommand=echo PWNED".into(), ..Default::default() })
            .is_err());
        // Leading `-`, whitespace, commas and `@` are rejected for the address.
        for bad_ip in ["-oProxyCommand=x", "10.0.0.1 extra", "10.0.0.1,evil", "user@host"] {
            assert!(cfg.save_server(SshServer { ip: bad_ip.into(), username: "root".into(), ..Default::default() }).is_err(), "ip should be rejected: {bad_ip}");
        }
        // User names must not contain `:`, `@` or whitespace.
        for bad_user in ["a:b", "a@b", "has space", "-flag"] {
            assert!(cfg.save_server(SshServer { ip: "10.0.0.1".into(), username: bad_user.into(), ..Default::default() }).is_err(), "user should be rejected: {bad_user}");
        }
        // Normal identities (domain with a hyphen, IPv6) are still accepted.
        assert!(safe_host_token("my-host.example.com", true));
        assert!(safe_host_token("::1", true));
        assert!(cfg.save_server(SshServer { ip: "my-host.example.com".into(), username: "ops".into(), ..Default::default() }).is_ok());
    }

    #[test]
    fn import_skips_hosts_with_option_injection_payloads() {
        let json = r#"{
            "options": {"command": true, "uploadProfile": true, "serverTags": true},
            "version": "1.3.9",
            "hostInfos": [
                {"server": {"id": 1, "ip": "10.1.1.1", "port": 22, "username": "good", "authType": 1}},
                {"server": {"id": 2, "ip": "x", "port": 22, "username": "-oProxyCommand=echo PWNED_LOCAL_EXEC >&2; exit 1 #", "authType": 1}},
                {"server": {"id": 3, "ip": "10.1.1.3 extra", "port": 22, "username": "u", "authType": 1}}
            ]
        }"#;
        let incoming: ExportConfig = serde_json::from_str(json).unwrap();
        let mut cfg = Config::default();
        let summary = cfg.import(&incoming);
        assert_eq!(summary.servers, 1);
        assert_eq!(summary.skipped.len(), 2);
        assert_eq!(cfg.ssh_servers.len(), 1);
        assert_eq!(cfg.ssh_servers[0].username, "good");
    }

    #[test]
    fn clean_resets_everything() {
        let mut cfg = sample_config();
        cfg.clean();
        assert!(cfg.ssh_servers.is_empty());
        assert!(cfg.commands.is_empty());
        assert!(cfg.upload_profiles.is_empty());
        assert!(cfg.deploy_groups.is_empty());
        assert_eq!(cfg.server_tags, vec![DEFAULT_TAG.to_owned()]);
    }
}

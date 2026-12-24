//! Persistence: the Easy Deploy configuration (hosts, commands, upload
//! profiles, deploy groups) lives in the plugin's key-value storage; user
//! preferences come from the IDE settings page (`settings.schema.json`) with
//! local defaults. Session secrets (passwords, passphrases) are never stored.

use crate::model::{Config, ExportOptions};
use crate::ssh_args::{IoOptions, Secrets};
use openidea_plugin::host;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const KEY_CONFIG: &str = "easydeploy.config.v1";
pub const KEY_HOT: &str = "easydeploy.hotreload.v1";
pub const KEY_UI: &str = "easydeploy.ui.v1";
pub const KEY_RUNCONFIGS: &str = "easydeploy.runconfigs.v1";

/// Preferences, read from the IDE settings (`host::setting*`) over defaults.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub ssh_keepalive: bool,
    pub heartbeat_interval: u32,
    /// `sftp` or `scp`.
    pub transfer_mode: String,
    /// `accept-new`, `strict` or `off`.
    pub host_key_policy: String,
    /// `sftp`, `terminal`, `properties` or `none` (double-click on a host).
    pub double_click_action: String,
    pub history_path_size: u32,
    pub default_export_path: String,
    pub export_commands: bool,
    pub export_profiles: bool,
    pub export_tags: bool,
    pub parallelism: u32,
    pub sftp_show_hidden: bool,
    pub confirm_before_delete: bool,
    pub connect_timeout: u32,
    /// Default timezone for timestamps in logs: `auto` (follow the machine /
    /// IDE timezone) or a fixed offset such as `UTC`, `UTC+08:00`, `UTC-05:00`.
    pub timezone: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ssh_keepalive: true,
            heartbeat_interval: 30,
            transfer_mode: "sftp".into(),
            host_key_policy: "accept-new".into(),
            double_click_action: "sftp".into(),
            history_path_size: 10,
            default_export_path: String::new(),
            export_commands: true,
            export_profiles: true,
            export_tags: true,
            parallelism: 4,
            sftp_show_hidden: true,
            confirm_before_delete: true,
            connect_timeout: 10,
            timezone: "auto".into(),
        }
    }
}

impl Settings {
    /// Defaults overlaid with the values of the IDE settings page.
    pub fn load() -> Self {
        let mut s = Self::default();
        s.apply_ide_settings();
        s.clamp();
        s
    }

    fn apply_ide_settings(&mut self) {
        if let Some(v) = host::setting_bool("sshKeepalive") {
            self.ssh_keepalive = v;
        }
        if let Some(v) = host::setting_number("heartbeatInterval") {
            self.heartbeat_interval = v.max(0.0) as u32;
        }
        if let Some(v) = host::setting_number("connectTimeout") {
            self.connect_timeout = v.max(0.0) as u32;
        }
        if let Some(v) = host::setting_string("transferMode") {
            if v == "sftp" || v == "scp" {
                self.transfer_mode = v;
            }
        }
        if let Some(v) = host::setting_string("hostKeyPolicy") {
            if matches!(v.as_str(), "accept-new" | "strict" | "off") {
                self.host_key_policy = v;
            }
        }
        if let Some(v) = host::setting_string("doubleClickAction") {
            if matches!(v.as_str(), "sftp" | "terminal" | "properties" | "none") {
                self.double_click_action = v;
            }
        }
        if let Some(v) = host::setting_number("historyPathSize") {
            self.history_path_size = v.max(0.0) as u32;
        }
        if let Some(v) = host::setting_string("defaultExportPath") {
            self.default_export_path = v;
        }
        if let Some(v) = host::setting_bool("exportCommands") {
            self.export_commands = v;
        }
        if let Some(v) = host::setting_bool("exportProfiles") {
            self.export_profiles = v;
        }
        if let Some(v) = host::setting_bool("exportTags") {
            self.export_tags = v;
        }
        if let Some(v) = host::setting_number("parallelism") {
            self.parallelism = v.max(1.0) as u32;
        }
        if let Some(v) = host::setting_bool("sftpShowHidden") {
            self.sftp_show_hidden = v;
        }
        if let Some(v) = host::setting_bool("confirmBeforeDelete") {
            self.confirm_before_delete = v;
        }
        if let Some(v) = host::setting_string("timezone") {
            self.timezone = v;
        }
    }

    /// Fixed timezone offset (minutes east of UTC) from the `timezone`
    /// setting; `None` means "auto" (follow the machine / IDE timezone).
    pub fn timezone_offset(&self) -> Option<i32> {
        parse_timezone(&self.timezone)
    }

    pub fn clamp(&mut self) {
        self.heartbeat_interval = self.heartbeat_interval.clamp(5, 3600);
        self.connect_timeout = self.connect_timeout.clamp(1, 120);
        self.history_path_size = self.history_path_size.clamp(0, 100);
        self.parallelism = self.parallelism.clamp(1, 6);
    }

    pub fn is_scp(&self) -> bool {
        self.transfer_mode == "scp"
    }

    pub fn export_options(&self) -> ExportOptions {
        ExportOptions {
            command: self.export_commands,
            upload_profile: self.export_profiles,
            server_tags: self.export_tags,
        }
    }

    pub fn io_options(&self, sshpass: bool, askpass: Option<String>) -> IoOptions {
        IoOptions {
            host_key_policy: self.host_key_policy.clone(),
            connect_timeout: self.connect_timeout,
            keepalive: self.ssh_keepalive,
            heartbeat_interval: self.heartbeat_interval,
            sshpass,
            askpass,
        }
    }
}

/// Parses the `timezone` setting: `auto` / empty / `local` → `None` (follow
/// the machine timezone reported by the panel), `UTC` / `Z` → `Some(0)`, and
/// fixed offsets such as `UTC+08:00`, `UTC-05:00`, `+08:00`, `-5`, `+5:30`
/// → minutes east of UTC. Unrecognised values fall back to auto.
pub fn parse_timezone(value: &str) -> Option<i32> {
    let t = value.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("auto") || t.eq_ignore_ascii_case("local") || t.eq_ignore_ascii_case("system") {
        return None;
    }
    if t.eq_ignore_ascii_case("utc") || t.eq_ignore_ascii_case("gmt") || t.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    let prefix = t.get(..3).unwrap_or("");
    let rest = if prefix.eq_ignore_ascii_case("utc") || prefix.eq_ignore_ascii_case("gmt") {
        &t[3..]
    } else {
        t
    }
    .trim();
    let (sign, body) = match rest.chars().next() {
        Some('+') => (1, &rest[1..]),
        Some('-') => (-1, &rest[1..]),
        _ => return None,
    };
    let body = body.trim();
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h.trim(), m.trim()),
        None => (body, "0"),
    };
    let hours: i32 = h.parse().ok()?;
    let mins: i32 = m.parse().ok()?;
    if hours < 0 || mins < 0 || mins > 59 {
        return None;
    }
    let total = hours * 60 + mins;
    // Real-world range UTC-12:00 .. UTC+14:00.
    if total > 14 * 60 || (sign < 0 && total > 12 * 60) {
        return None;
    }
    Some(sign * total)
}

pub fn load_config() -> Config {
    match host::storage::get(KEY_CONFIG) {
        Ok(Some(text)) => match serde_json::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                cfg.normalize();
                cfg
            }
            Err(e) => {
                host::log(
                    openidea_plugin::LogLevel::Warn,
                    &format!("Easy Deploy: stored configuration is unreadable ({e}); starting empty"),
                );
                Config::default()
            }
        },
        _ => Config::default(),
    }
}

pub fn save_config(cfg: &Config) -> Result<(), String> {
    let text = serde_json::to_string(cfg).map_err(|e| format!("Cannot serialize configuration: {e}"))?;
    host::storage::set(KEY_CONFIG, &text).map_err(|e| format!("Cannot save configuration: {e}"))
}

/// One deploy entry of a registered Easy Deploy run configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunConfigRecordEntry {
    pub active: bool,
    pub ssh_id: i32,
    pub profile_id: i32,
}

/// An Easy Deploy (`easy-deploy-run`) run configuration known to the panel.
///
/// The IDE offers no API to list saved run configurations, so the plugin keeps
/// this registry itself: entries are added when a group is saved as a run
/// configuration (with the IDE configuration id) and refreshed from the
/// snapshot whenever the configuration is run in the IDE.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunConfigRecord {
    /// IDE run-configuration id when known (created through the panel).
    pub id: Option<String>,
    pub name: String,
    pub entries: Vec<RunConfigRecordEntry>,
    pub parallel: bool,
    /// `panel` when created via "存为运行配置", `run` when last seen at run time.
    pub origin: String,
    pub updated_at: u64,
}

/// Inserts or updates `rec` in `list`; keeps the known IDE id and the `panel`
/// origin when a later run-time snapshot does not carry them.
pub fn merge_run_config(list: &mut Vec<RunConfigRecord>, mut rec: RunConfigRecord) {
    let pos = list.iter().position(|r| {
        let same_id = rec.id.as_deref().is_some_and(|id| !id.is_empty()) && r.id.as_deref() == rec.id.as_deref();
        let same_name = rec.id.as_deref().unwrap_or("").is_empty() && !rec.name.is_empty() && r.name == rec.name;
        same_id || same_name
    });
    match pos {
        Some(i) => {
            if rec.id.as_deref().unwrap_or("").is_empty() {
                rec.id = list[i].id.clone();
            }
            if rec.origin == "run" && list[i].origin == "panel" {
                rec.origin = "panel".to_owned();
            }
            list[i] = rec;
        }
        None => list.push(rec),
    }
    list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    list.truncate(50);
}

/// Removes records matching the given IDE id, or the name when no id is given.
pub fn remove_run_config(list: &mut Vec<RunConfigRecord>, id: &str, name: &str) {
    let id = id.trim();
    let name = name.trim();
    list.retain(|r| {
        let id_hit = !id.is_empty() && r.id.as_deref() == Some(id);
        let name_hit = id.is_empty() && !name.is_empty() && r.name == name;
        !(id_hit || name_hit)
    });
}

pub fn load_run_configs() -> Vec<RunConfigRecord> {
    host::storage::get(KEY_RUNCONFIGS)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Vec<RunConfigRecord>>(&t).ok())
        .unwrap_or_default()
}

fn save_run_configs(list: &[RunConfigRecord]) {
    if let Ok(text) = serde_json::to_string(list) {
        let _ = host::storage::set(KEY_RUNCONFIGS, &text);
    }
}

/// Records (or updates) one Easy Deploy run configuration and returns the new list.
pub fn upsert_run_config(rec: RunConfigRecord) -> Vec<RunConfigRecord> {
    let mut list = load_run_configs();
    merge_run_config(&mut list, rec);
    save_run_configs(&list);
    list
}

pub fn forget_run_config(id: &str, name: &str) -> Vec<RunConfigRecord> {
    let mut list = load_run_configs();
    remove_run_config(&mut list, id, name);
    save_run_configs(&list);
    list
}

pub fn clear_run_configs() {
    save_run_configs(&[]);
}

/// UI preferences persisted between sessions.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiPrefs {
    /// Active screen of the panel: hosts, deploy, sftp, hot.
    pub tab: String,
    pub selected_host: Option<i32>,
    pub selected_group: Option<i32>,
    pub tag_filter: String,
    pub search: String,
    pub local_dir: String,
    /// One-shot action requested by an IDE command (`new-host`, `import`,
    /// `export`, `clean`); consumed by the web panel when it becomes ready.
    pub pending: String,
    /// Recent remote directories visited in the SFTP pane (newest first).
    pub remote_history: Vec<String>,
    /// Recent local directories visited in the SFTP pane (newest first).
    pub local_history: Vec<String>,
    /// SFTP remote/local split ratio (0..1, remote share); absent = 50/50 auto.
    pub sftp_split_ratio: Option<f64>,
    /// SFTP host-bar split ratio (0..1, host-selector share of the host bar);
    /// absent = 0.85 (85% selector / 15% tag area). The Connect/Disconnect
    /// button is not part of the split.
    pub sftp_host_ratio: Option<f64>,
    /// Height (px) of the bottom task console when manually resized; absent = default.
    pub console_height: Option<u32>,
}

pub fn load_ui() -> UiPrefs {
    host::storage::get(KEY_UI).ok().flatten().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_ui(prefs: &UiPrefs) {
    if let Ok(text) = serde_json::to_string(prefs) {
        let _ = host::storage::set(KEY_UI, &text);
    }
}

/// Runtime session state shared by the engine (never persisted).
#[derive(Default)]
pub struct SessionSecrets {
    pub by_host: HashMap<i32, Secrets>,
}

impl SessionSecrets {
    pub fn get(&self, id: i32) -> Option<&Secrets> {
        self.by_host.get(&id)
    }

    pub fn set_password(&mut self, id: i32, password: Option<String>) {
        let entry = self.by_host.entry(id).or_default();
        entry.password = password.filter(|p| !p.is_empty());
        if entry.is_empty() {
            self.by_host.remove(&id);
        }
    }

    pub fn set_passphrase(&mut self, id: i32, passphrase: Option<String>) {
        let entry = self.by_host.entry(id).or_default();
        entry.passphrase = passphrase.filter(|p| !p.is_empty());
        if entry.is_empty() {
            self.by_host.remove(&id);
        }
    }

    pub fn clear(&mut self, id: i32) {
        self.by_host.remove(&id);
    }

    pub fn has_password(&self, id: i32) -> bool {
        self.by_host.get(&id).and_then(|s| s.password.as_ref()).is_some_and(|p| !p.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_are_clamped() {
        let mut s = Settings::default();
        s.heartbeat_interval = 1;
        s.parallelism = 99;
        s.history_path_size = 1000;
        s.connect_timeout = 0;
        s.clamp();
        assert_eq!(s.heartbeat_interval, 5);
        assert_eq!(s.parallelism, 6);
        assert_eq!(s.history_path_size, 100);
        assert_eq!(s.connect_timeout, 1);
        assert_eq!(s.transfer_mode, "sftp");
        assert_eq!(s.double_click_action, "sftp");
        assert_eq!(s.host_key_policy, "accept-new");
        assert_eq!(s.export_options(), ExportOptions { command: true, upload_profile: true, server_tags: true });
        assert_eq!(s.timezone, "auto");
        assert_eq!(s.timezone_offset(), None);
    }

    #[test]
    fn timezone_setting_parses_auto_utc_and_offsets() {
        assert_eq!(parse_timezone("auto"), None);
        assert_eq!(parse_timezone(""), None);
        assert_eq!(parse_timezone("UTC"), Some(0));
        assert_eq!(parse_timezone("utc"), Some(0));
        assert_eq!(parse_timezone("UTC+08:00"), Some(480));
        assert_eq!(parse_timezone("UTC-05:00"), Some(-300));
        assert_eq!(parse_timezone("UTC+5:30"), Some(330));
        assert_eq!(parse_timezone("+08:00"), Some(480));
        assert_eq!(parse_timezone("-5"), Some(-300));
        assert_eq!(parse_timezone("UTC+14:00"), Some(840));
        assert_eq!(parse_timezone("UTC-12:00"), Some(-720));
        // Out of range or garbage values fall back to auto.
        assert_eq!(parse_timezone("UTC+15:00"), None);
        assert_eq!(parse_timezone("UTC-13:00"), None);
        assert_eq!(parse_timezone("Mars/Olympus"), None);
        let mut s = Settings::default();
        s.timezone = "UTC+08:00".into();
        assert_eq!(s.timezone_offset(), Some(480));
    }

    #[test]
    fn run_config_records_merge_and_remove() {
        let mut list = Vec::new();
        merge_run_config(&mut list, RunConfigRecord {
            id: Some("cfg-1".into()),
            name: "重启".into(),
            entries: vec![RunConfigRecordEntry { active: true, ssh_id: 1, profile_id: 10 }],
            parallel: false,
            origin: "panel".into(),
            updated_at: 100,
        });
        // A run-time snapshot of the same configuration keeps the id and origin.
        merge_run_config(&mut list, RunConfigRecord {
            id: None,
            name: "重启".into(),
            entries: vec![
                RunConfigRecordEntry { active: true, ssh_id: 1, profile_id: 10 },
                RunConfigRecordEntry { active: false, ssh_id: 2, profile_id: 11 },
            ],
            parallel: true,
            origin: "run".into(),
            updated_at: 200,
        });
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id.as_deref(), Some("cfg-1"));
        assert_eq!(list[0].origin, "panel");
        assert!(list[0].parallel);
        assert_eq!(list[0].entries.len(), 2);
        // A configuration only ever seen at run time is added by name.
        merge_run_config(&mut list, RunConfigRecord {
            id: None,
            name: "只运行过".into(),
            entries: vec![RunConfigRecordEntry { active: true, ssh_id: 2, profile_id: 11 }],
            parallel: false,
            origin: "run".into(),
            updated_at: 300,
        });
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "只运行过");
        // Removing by name only removes the id-less record / the matching name.
        remove_run_config(&mut list, "", "只运行过");
        assert_eq!(list.len(), 1);
        remove_run_config(&mut list, "cfg-1", "");
        assert!(list.is_empty());
    }

    #[test]
    fn session_secrets_are_removed_when_empty() {
        let mut sec = SessionSecrets::default();
        sec.set_password(1, Some("secret".into()));
        assert!(sec.has_password(1));
        sec.set_password(1, Some(String::new()));
        assert!(!sec.has_password(1));
        assert!(sec.get(1).is_none());
        sec.set_passphrase(2, Some("pp".into()));
        assert_eq!(sec.get(2).unwrap().passphrase.as_deref(), Some("pp"));
        sec.clear(2);
        assert!(sec.get(2).is_none());
    }
}

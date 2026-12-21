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

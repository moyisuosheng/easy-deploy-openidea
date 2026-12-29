//! Easy Deploy for OpenIDEA — a functional counterpart of easy-deploy
//! (https://github.com/lin2j/easy-deploy): SSH host book, commands, upload
//! profiles, parallel deploy groups, SFTP panel, import/export and Arthas hot
//! reload, all driven through system OpenSSH.

pub mod crypto;
pub mod engine;
pub mod filter;
pub mod hotreload;
pub mod localpath;
pub mod localfs;
pub mod model;
pub mod runconfig;
pub mod sftp;
pub mod ssh_args;
pub mod store;
pub mod vault;

use crate::engine::{
    host_error, job_detail, job_summary, to_host_command, JobTarget, Jobs, LocalEntry, LogLine, OpError,
};
use crate::hotreload::HotState;
use crate::model::{
    Config, DeployGroup, ExportConfig, ImportPreview, ImportSummary, SshServer, UploadProfile, CLEAN_CONFIRM_PHRASE, PLUGIN_VERSION,
};
use crate::ssh_args::Purpose;
use crate::store::{Settings, SessionSecrets, UiPrefs};
use base64::Engine as _;
use openidea_plugin::views::{Body, View, ViewEvent, Viewport, Views};
use openidea_plugin::{host, Context, Error, Event, EventKind, Invocation, LogLevel, Plugin};
use serde_json::{json, Value};
use std::time::Instant;

/// Id of the web view declared in `plugin.toml`.
pub const VIEW_ID: &str = "easy-deploy.panel";
/// Id of the `[[contributes.runConfigTypes]]` form; the IDE sends its messages
/// (`ViewEvent::Message`) under this id and `post_view_message` replies to it.
pub const RUN_CONFIG_VIEW: &str = "easy-deploy-run";
/// Timer id used to poll running jobs while they are alive.
pub const TICK_TIMER: &str = "ed.tick";
/// Extra working directory for command-specific folders.
const TERMINAL_KEY_PREFIX: &str = "easy-deploy.terminal";

/// The plugin instance. One live instance per plugin (the host keeps it in a
/// thread-local and reclaims it after a few idle minutes); persistent data
/// lives in `host::storage` and the plugin's private directory.
pub struct EasyDeploy {
    pub cfg: Config,
    pub settings: Settings,
    pub secrets: SessionSecrets,
    pub jobs: Jobs,
    pub log_seq: u64,
    pub op_log: Vec<LogLine>,
    /// `None` until `sshpass` has been probed in this instance.
    pub sshpass: Option<bool>,
    pub hot: HotState,
    pub ui: UiPrefs,
    pub caps: Vec<String>,
    pub pending_import: Option<ExportConfig>,
    /// Path of the generated OpenSSH askpass helper (`easydeploy-askpass.cmd`), on Windows.
    pub askpass: Option<String>,
    pub askpass_checked: bool,
    /// DPAPI-encrypted saved passwords / passphrases (Windows only, never exported).
    pub saved_secrets: vault::SavedSecrets,
    /// Hosts whose saved secrets were already looked at in this session.
    pub hydration_tried: std::collections::HashSet<i32>,
    /// Counter for run-configuration log/exit files in the plugin directory.
    pub run_seq: u64,
}

impl Default for EasyDeploy {
    fn default() -> Self {
        Self {
            cfg: Config::default(),
            settings: Settings::default(),
            secrets: SessionSecrets::default(),
            jobs: Jobs::default(),
            log_seq: 0,
            op_log: Vec::new(),
            sshpass: None,
            hot: HotState::default(),
            ui: UiPrefs::default(),
            caps: Vec::new(),
            pending_import: None,
            askpass: None,
            askpass_checked: false,
            saved_secrets: vault::SavedSecrets::default(),
            hydration_tried: std::collections::HashSet::new(),
            run_seq: 0,
        }
    }
}

impl EasyDeploy {
    pub(crate) fn push_target_log(&mut self, target: &mut JobTarget, level: &str, text: &str) {
        self.log_seq += 1;
        target.logs.push(LogLine { seq: self.log_seq, ts: localpath::now_unix(), level: level.to_owned(), text: text.to_owned() });
        if target.logs.len() > 4000 {
            let drop_n = target.logs.len() - 4000;
            target.logs.drain(0..drop_n);
            target.log_sent = target.log_sent.saturating_sub(drop_n);
        }
    }

    /// Whether the IDE UI language is Chinese (`zh`, `zh-CN`, `zh-TW`, …).
    fn locale_is_zh() -> bool {
        host::locale().to_ascii_lowercase().starts_with("zh")
    }

    /// Appends a line to the panel console (non-job operations).
    pub fn push_op_log(&mut self, level: &str, text: &str) {
        self.log_seq += 1;
        let line = LogLine { seq: self.log_seq, ts: localpath::now_unix(), level: level.to_owned(), text: text.to_owned() };
        self.op_log.push(line.clone());
        if self.op_log.len() > 400 {
            let n = self.op_log.len() - 400;
            self.op_log.drain(0..n);
        }
        let _ = host::post_view_message(VIEW_ID, &json!({"op": "op-log", "line": line}).to_string());
    }

    /// Appends a localized line to the panel operation log: `zh` when the IDE
    /// UI language is Chinese, `en` otherwise. The IDE's language is read when
    /// the line is produced so it follows a language change immediately.
    pub fn push_op_log_i18n(&mut self, level: &str, en: String, zh: String) {
        let text = if Self::locale_is_zh() { zh } else { en };
        self.push_op_log(level, &text);
    }

    /// Reloads the IDE settings and applies the configured default timezone
    /// (the manual setting overrides the timezone reported by the webviews).
    fn reload_settings(&mut self) {
        self.settings = Settings::load();
        localpath::set_tz_override(self.settings.timezone_offset());
    }

    /// Whether the IDE (and therefore the plugin's private directory) runs on Windows.
    pub fn host_is_windows(&self) -> bool {
        host::fs::plugin_dir().map(|d| localpath::is_windows_style(&d)).unwrap_or(false)
    }

    /// Whether PowerShell can be spawned: Windows host plus the optional
    /// `process:powershell` capability. It is used for DPAPI ("remember
    /// password") and to read local directories outside the `fs.read` grants.
    pub fn can_run_powershell(&self) -> bool {
        self.host_is_windows() && self.caps.iter().any(|c| c == "process:powershell")
    }

    /// Whether "remember password" (Windows DPAPI via PowerShell) is usable.
    pub fn can_save_secrets(&self) -> bool {
        self.can_run_powershell()
    }

    /// Returns the path of the askpass helper, creating it on first use on
    /// Windows. The helper only echoes the `EASYDEPLOY_ASKPASS_SECRET`
    /// environment variable of the ssh/sftp/scp child process, so no secret is
    /// ever written to disk.
    pub fn askpass_helper(&mut self) -> Option<String> {
        if !self.askpass_checked {
            self.askpass_checked = true;
            if self.host_is_windows() {
                match Self::write_askpass_helper() {
                    Ok(path) => self.askpass = Some(path),
                    Err(e) => host::log(LogLevel::Warn, &format!("Easy Deploy: cannot create the askpass helper ({e})")),
                }
            }
        }
        self.askpass.clone()
    }

    fn write_askpass_helper() -> Result<String, String> {
        let dir = host::fs::plugin_dir().map_err(|e| e.to_string())?;
        let path = localpath::join(&dir, "easydeploy-askpass.cmd");
        // chcp 65001 keeps non-ASCII passwords UTF-8; delayed expansion prints
        // the value without interpreting & | < > ^ % in it.
        let content = format!(
            "@echo off\r\nchcp 65001>nul\r\nsetlocal EnableDelayedExpansion\r\necho(!{}!\r\n",
            ssh_args::ASKPASS_SECRET_ENV
        );
        host::fs::write_file(&path, &content).map_err(|e| e.to_string())?;
        Ok(path)
    }

    /// Decrypts saved (DPAPI) secrets into the in-memory session cache for the
    /// given hosts, when they are not already cached. Failures are logged and
    /// treated as "no saved secret", so the normal auth prompt still works.
    pub fn hydrate_secrets(&mut self, host_ids: &[i32]) {
        if self.saved_secrets.by_host.is_empty() || !self.can_save_secrets() {
            return;
        }
        for id in host_ids {
            if self.hydration_tried.contains(id) {
                continue;
            }
            let Some(saved) = self.saved_secrets.get(*id).cloned() else { continue };
            self.hydration_tried.insert(*id);
            let mut next = self.secrets.get(*id).cloned().unwrap_or_default();
            let mut changed = false;
            if next.password.as_deref().map_or(true, str::is_empty) {
                if let Some(blob) = saved.password.as_deref().filter(|b| !b.is_empty()) {
                    match vault::unprotect(blob) {
                        Ok(p) if !p.is_empty() => {
                            next.password = Some(p);
                            changed = true;
                        }
                        Ok(_) => {}
                        Err(e) => host::log(
                            LogLevel::Warn,
                            &format!("Easy Deploy: saved password for host #{id} could not be decrypted ({e})"),
                        ),
                    }
                }
            }
            if next.passphrase.as_deref().map_or(true, str::is_empty) {
                if let Some(blob) = saved.passphrase.as_deref().filter(|b| !b.is_empty()) {
                    match vault::unprotect(blob) {
                        Ok(p) if !p.is_empty() => {
                            next.passphrase = Some(p);
                            changed = true;
                        }
                        Ok(_) => {}
                        Err(e) => host::log(
                            LogLevel::Warn,
                            &format!("Easy Deploy: saved passphrase for host #{id} could not be decrypted ({e})"),
                        ),
                    }
                }
            }
            if changed && !next.is_empty() {
                self.secrets.by_host.insert(*id, next);
            }
        }
    }

    /// Stores (or forgets) saved secrets according to a `set-secret` request.
    /// `save == Some(true)` encrypts provided non-empty values; `Some(false)`
    /// or explicit null/empty values forget that field's saved blob.
    fn update_saved_secrets(&mut self, host_id: i32, msg: &Value, save: Option<bool>) -> Result<(), OpError> {
        let Some(want_save) = save else { return Ok(()) };
        let fields = ["password", "passphrase"];
        let provided: Vec<(&str, Option<&str>)> = fields
            .iter()
            .filter(|key| msg.get(**key).is_some())
            .map(|key| (*key, msg.get(*key).and_then(|v| v.as_str()).filter(|s| !s.is_empty())))
            .collect();
        let needs_encrypt = want_save && provided.iter().any(|(_, v)| v.is_some());
        if needs_encrypt && !self.can_save_secrets() {
            return Err(OpError::msg(
                "save_unsupported",
                "当前环境不支持保存密码：仅 Windows 主机且授予 process:powershell 权限后可用（其他系统请使用私钥认证）。",
            ));
        }
        let mut changed = false;
        for (key, value) in provided {
            let blob = match (want_save, value) {
                (true, Some(plain)) => Some(
                    vault::protect(plain).map_err(|e| OpError::msg("save_failed", format!("保存密码失败：{e}")))?,
                ),
                _ => None,
            };
            if key == "password" {
                self.saved_secrets.set_password(host_id, blob);
            } else {
                self.saved_secrets.set_passphrase(host_id, blob);
            }
            changed = true;
        }
        if changed {
            self.saved_secrets.save().map_err(|e| OpError::msg("io", e))?;
        }
        Ok(())
    }
    fn persist(&self) -> Result<(), OpError> {
        store::save_config(&self.cfg).map_err(|e| OpError::msg("io", e))
    }

    fn sanitize_ui(&mut self) {
        if let Some(id) = self.ui.selected_host {
            if self.cfg.server(id).is_none() {
                self.ui.selected_host = None;
            }
        }
        if let Some(id) = self.ui.selected_group {
            if self.cfg.group(id).is_none() {
                self.ui.selected_group = None;
            }
        }
        if !matches!(self.ui.tab.as_str(), "hosts" | "deploy" | "sftp" | "hot" | "help") {
            self.ui.tab = "hosts".to_owned();
        }
        let limit = (self.settings.history_path_size as usize).min(100);
        Self::trim_history(&mut self.ui.remote_history, limit);
        Self::trim_history(&mut self.ui.local_history, limit);
        if let Some(r) = self.ui.sftp_split_ratio {
            if !r.is_finite() {
                self.ui.sftp_split_ratio = None;
            } else if !(0.15..=0.85).contains(&r) {
                self.ui.sftp_split_ratio = Some(r.clamp(0.15, 0.85));
            }
        }
        if let Some(r) = self.ui.sftp_host_ratio {
            if !r.is_finite() {
                self.ui.sftp_host_ratio = None;
            } else if !(0.05..=0.95).contains(&r) {
                self.ui.sftp_host_ratio = Some(r.clamp(0.05, 0.95));
            }
        }
        if let Some(h) = self.ui.console_height {
            if h == 0 {
                self.ui.console_height = None;
            } else if h > 4000 {
                self.ui.console_height = Some(4000);
            }
        }
    }

    fn trim_history(list: &mut Vec<String>, limit: usize) {
        let mut seen: Vec<String> = Vec::new();
        for item in list.drain(..) {
            let path = item.trim().to_owned();
            if path.is_empty() || seen.iter().any(|p| p == &path) {
                continue;
            }
            seen.push(path);
            if seen.len() >= limit {
                break;
            }
        }
        if limit == 0 {
            seen.clear();
        }
        *list = seen;
    }

    /// Snapshot of everything the web panel needs to render.
    fn state_json(&mut self, ctx: &Invocation) -> Value {
        let sshpass = self.sshpass_available();
        let askpass = self.askpass_helper().is_some();
        let saved_password_hosts = self.saved_secrets.password_hosts();
        let saved_passphrase_hosts = self.saved_secrets.passphrase_hosts();
        let save_password_supported = self.can_save_secrets();
        let password_hosts: Vec<i32> = self
            .secrets
            .by_host
            .iter()
            .filter(|(_, s)| s.password.as_deref().is_some_and(|p| !p.is_empty()))
            .map(|(id, _)| *id)
            .collect();
        let passphrase_hosts: Vec<i32> = self
            .secrets
            .by_host
            .iter()
            .filter(|(_, s)| s.passphrase.as_deref().is_some_and(|p| !p.is_empty()))
            .map(|(id, _)| *id)
            .collect();
        let jobs: Vec<Value> = self.jobs.list.iter().map(job_summary).collect();
        json!({
            "version": PLUGIN_VERSION,
            "config": self.cfg,
            "settings": self.settings,
            "ui": self.ui,
            "sshpass": sshpass,
            "locale": host::locale(),
            // Effective timezone offset (minutes east of UTC) for timestamps
            // the panel renders itself: the manual Default timezone setting
            // when configured, else the machine offset reported by the page.
            "effectiveTzOffset": localpath::tz_offset(),
            "runConfigs": store::load_run_configs(),
            "projectRoot": self.project_root_of(ctx),
            "jobs": jobs,
            "opLog": self.op_log,
            "passwordHosts": password_hosts,
            "passphraseHosts": passphrase_hosts,
            "askpass": askpass,
            "savePasswordSupported": save_password_supported,
            "savedPasswordHosts": saved_password_hosts,
            "savedPassphraseHosts": saved_passphrase_hosts,
            "pendingImport": self.pending_import.is_some(),
            "hot": self.hot,
            "capabilities": self.caps,
        })
    }

    // -----------------------------------------------------------------------
    // IDE commands
    // -----------------------------------------------------------------------

    /// Opens (or focuses) an interactive SSH terminal session for `host_id`,
    /// optionally starting in `dir` on the remote host.
    pub fn open_terminal_for(&mut self, host_id: i32, dir: Option<&str>) -> Result<String, OpError> {
        let server = self.cfg.server(host_id).cloned().ok_or_else(|| OpError::not_found(format!("主机 #{host_id} 不存在")))?;
        let mut built = self.build_for(host_id, &Purpose::Interactive)?;
        if let Some(d) = dir {
            let d = d.trim();
            if !d.is_empty() {
                let remote_cmd = format!("cd {} && exec $SHELL -l", localpath::shell_quote(d));
                built = ssh_args::with_remote_command(built, &remote_cmd);
            }
        }
        let key = format!("{TERMINAL_KEY_PREFIX}.{host_id}");
        let title = format!("Easy Deploy — {}", server.label());
        host::open_terminal_session(&key, &title, &to_host_command(&built)).map_err(|e| host_error("打开终端", &e))?;
        Ok(key)
    }

    fn reveal(&self) -> Result<(), OpError> {
        host::reveal_view(VIEW_ID).map_err(|e| host_error("打开 Easy Deploy 面板", &e))
    }

    fn open_tab(&mut self, tab: &str, pending: &str, host_id: Option<i32>) -> Result<(), OpError> {
        self.ui.tab = tab.to_owned();
        if let Some(id) = host_id {
            if self.cfg.server(id).is_some() {
                self.ui.selected_host = Some(id);
            }
        }
        self.ui.pending = pending.to_owned();
        store::save_ui(&self.ui);
        self.reveal()
    }

    fn run_ide_command(&mut self, short: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        let arg = arg.map(|s| s.trim()).filter(|s| !s.is_empty());
        match short {
            "open-panel" => {
                self.reveal()?;
                Ok(None)
            }
            "settings" => {
                host::open_settings(None).map_err(|e| host_error("打开设置", &e))?;
                Ok(None)
            }
            "deploy-default" | "deploy" => {
                let id = self.start_deploy_job(ctx, None).map_err(Error::from)?;
                let _ = self.reveal();
                Ok(Some(format!("Easy Deploy: 部署任务 #{id} 已开始")))
            }
            "deploy-group" => {
                let gid: i32 = arg.and_then(|a| a.parse().ok()).ok_or_else(|| Error::Failed("用法：deploy-group <groupId>".into()))?;
                let id = self.start_deploy_job(ctx, Some(gid)).map_err(Error::from)?;
                let _ = self.reveal();
                Ok(Some(format!("Easy Deploy: 部署任务 #{id} 已开始")))
            }
            "upload" => {
                let (host_id, profile_id) = parse_pair(arg).ok_or_else(|| Error::Failed("用法：upload <hostId>@<profileId>".into()))?;
                let id = self.start_upload_job(ctx, host_id, profile_id).map_err(Error::from)?;
                let _ = self.reveal();
                Ok(Some(format!("Easy Deploy: 上传任务 #{id} 已开始")))
            }
            "run-command" => {
                let (host_id, command_id) = parse_pair(arg).ok_or_else(|| Error::Failed("用法：run-command <hostId>@<commandId>".into()))?;
                let id = self.start_command_job(ctx, host_id, command_id).map_err(Error::from)?;
                let _ = self.reveal();
                Ok(Some(format!("Easy Deploy: 命令任务 #{id} 已开始")))
            }
            "sftp" => {
                let host_id = arg.and_then(|a| a.parse::<i32>().ok());
                self.open_tab("sftp", "", host_id)?;
                Ok(None)
            }
            "hot-reload" => {
                let host_id = arg.and_then(|a| a.parse::<i32>().ok());
                self.open_tab("hot", "", host_id)?;
                Ok(None)
            }
            "add-host" => {
                self.open_tab("hosts", "new-host", None)?;
                Ok(None)
            }
            "import-config" => {
                self.open_tab("hosts", "import", None)?;
                Ok(None)
            }
            "export-config" => {
                self.open_tab("hosts", "export", None)?;
                Ok(None)
            }
            "clean" => {
                self.open_tab("hosts", "clean", None)?;
                Ok(None)
            }
            "terminal" => {
                let parts: Vec<&str> = arg.unwrap_or("").splitn(2, '@').collect();
                let host_id: i32 = parts.first().and_then(|s| s.trim().parse().ok()).ok_or_else(|| Error::Failed("用法：terminal <hostId>".into()))?;
                let dir = parts.get(1).map(|s| s.trim()).filter(|s| !s.is_empty());
                let key = self.open_terminal_for(host_id, dir).map_err(Error::from)?;
                Ok(Some(format!("终端已打开（{key}）")))
            }
            "run-configs" => {
                host::open_edit_configurations(None).map_err(|e| host_error("打开运行配置", &e))?;
                Ok(None)
            }
            // `prepareCommand` of the Easy Deploy run configuration: starts the
            // deploy job and returns the launch patch (the Run console waiter).
            "run-config-run" => {
                let patch = self.run_config_prepare(ctx, arg).map_err(Error::from)?;
                Ok(Some(patch))
            }
            other => Err(Error::Failed(format!("未知命令：{other}"))),
        }
    }

    // -----------------------------------------------------------------------
    // Web bridge
    // -----------------------------------------------------------------------

    fn handle_web_message(&mut self, view: &str, text: &str, ctx: &Invocation) {
        let Ok(msg) = serde_json::from_str::<Value>(text) else { return };
        let Some(op) = msg.get("op").and_then(|v| v.as_str()).map(|s| s.to_owned()) else { return };
        // The correlation id travels as `rid` so that operations can use `id`
        // for the id of the entity they act on (delete-host, delete-command…).
        let id = msg.get("rid").cloned().unwrap_or(Value::Null);
        let reply = match self.dispatch(&op, &msg, ctx) {
            Ok(data) => json!({"op": "reply", "id": id, "ok": true, "data": data}),
            Err(e) => json!({"op": "reply", "id": id, "ok": false, "error": e.to_json()}),
        };
        let _ = host::post_view_message(view, &reply.to_string());
    }

    fn dispatch(&mut self, op: &str, msg: &Value, ctx: &Invocation) -> Result<Value, OpError> {
        match op {
            "tz-offset" => {
                // The panel / Run config webview reports the machine's local
                // timezone (minutes east of UTC) once on load; WASI has no
                // timezone database, so the engine needs it to render local
                // wall-clock timestamps in logs. A manual timezone in the
                // plugin settings still takes precedence (see tz_offset()).
                let minutes = msg
                    .get("offsetMinutes")
                    .and_then(|v| v.as_f64())
                    .map(|v| v.round() as i64)
                    .ok_or_else(|| OpError::invalid("缺少参数：offsetMinutes"))?;
                let clamped = minutes.clamp(-14 * 60, 14 * 60) as i32;
                localpath::set_tz_offset(clamped);
                Ok(json!({ "offsetMinutes": clamped, "effectiveMinutes": localpath::tz_offset() }))
            }
            "ready" | "refresh" => {
                self.reload_settings();
                Ok(self.state_json(ctx))
            }
            "save-ui" => {
                let prefs: UiPrefs = serde_json::from_value(msg.get("prefs").cloned().unwrap_or(Value::Null))
                    .map_err(|e| OpError::invalid(format!("界面状态格式错误：{e}")))?;
                let pending = std::mem::take(&mut self.ui.pending);
                self.ui = prefs;
                self.ui.pending = pending;
                self.sanitize_ui();
                store::save_ui(&self.ui);
                Ok(self.state_json(ctx))
            }
            "consume-pending" => {
                let p = std::mem::take(&mut self.ui.pending);
                store::save_ui(&self.ui);
                Ok(json!({ "pending": p }))
            }
            "save-host" => {
                let server: SshServer = serde_json::from_value(msg.get("server").cloned().unwrap_or(Value::Null))
                    .map_err(|e| OpError::invalid(format!("主机数据格式错误：{e}")))?;
                let old = self.cfg.server(server.id).cloned();
                let saved = self.cfg.save_server(server).map_err(OpError::invalid)?;
                // Like easy-deploy (password keyed by user@host:port): changing where or
                // as whom the host logs in forgets the session and saved secrets.
                if let Some(old) = old {
                    if !old.same_identity(&saved) {
                        self.secrets.clear(saved.id);
                        self.hydration_tried.remove(&saved.id);
                        if self.saved_secrets.remove_host(saved.id) {
                            let _ = self.saved_secrets.save();
                        }
                    }
                }
                self.persist()?;
                self.ui.selected_host = Some(saved.id);
                store::save_ui(&self.ui);
                self.push_op_log_i18n("info", format!("Host saved: {}", saved.label()), format!("主机已保存：{}", saved.label()));
                Ok(self.state_json(ctx))
            }
            "delete-host" => {
                let id = arg_i32(msg, "id")?;
                let removed = self.cfg.delete_server(id);
                if removed {
                    self.secrets.clear(id);
                    self.hydration_tried.remove(&id);
                    if self.saved_secrets.remove_host(id) {
                        let _ = self.saved_secrets.save();
                    }
                    self.persist()?;
                    self.sanitize_ui();
                    store::save_ui(&self.ui);
                    self.push_op_log_i18n("info", format!("Host #{id} removed"), format!("主机 #{id} 已删除"));
                }
                Ok(self.state_json(ctx))
            }
            "save-command" => {
                let cmd: model::Command = serde_json::from_value(msg.get("command").cloned().unwrap_or(Value::Null))
                    .map_err(|e| OpError::invalid(format!("命令数据格式错误：{e}")))?;
                let saved = self.cfg.save_command(cmd).map_err(OpError::invalid)?;
                self.persist()?;
                self.push_op_log_i18n("info", format!("Command saved: {}", saved.title), format!("命令已保存：{}", saved.title));
                Ok(self.state_json(ctx))
            }
            "delete-command" => {
                let id = arg_i32(msg, "id")?;
                if self.cfg.delete_command(id) {
                    self.persist()?;
                }
                Ok(self.state_json(ctx))
            }
            "save-profile" => {
                let profile: UploadProfile = serde_json::from_value(msg.get("profile").cloned().unwrap_or(Value::Null))
                    .map_err(|e| OpError::invalid(format!("上传配置数据格式错误：{e}")))?;
                let saved = self.cfg.save_profile(profile).map_err(OpError::invalid)?;
                self.persist()?;
                self.push_op_log_i18n("info", format!("Upload profile saved: {}", saved.name), format!("上传配置已保存：{}", saved.name));
                Ok(self.state_json(ctx))
            }
            "delete-profile" => {
                let id = arg_i32(msg, "id")?;
                if self.cfg.delete_profile(id) {
                    self.persist()?;
                    self.sanitize_ui();
                    store::save_ui(&self.ui);
                }
                Ok(self.state_json(ctx))
            }
            "save-group" => {
                let group: DeployGroup = serde_json::from_value(msg.get("group").cloned().unwrap_or(Value::Null))
                    .map_err(|e| OpError::invalid(format!("部署分组数据格式错误：{e}")))?;
                let saved = self.cfg.save_group(group).map_err(OpError::invalid)?;
                self.persist()?;
                self.ui.selected_group = Some(saved.id);
                store::save_ui(&self.ui);
                self.push_op_log_i18n("info", format!("Deploy group saved: {}", saved.name), format!("部署分组已保存：{}", saved.name));
                Ok(self.state_json(ctx))
            }
            "delete-group" => {
                let id = arg_i32(msg, "id")?;
                if self.cfg.delete_group(id) {
                    self.persist()?;
                    self.sanitize_ui();
                    store::save_ui(&self.ui);
                }
                Ok(self.state_json(ctx))
            }
            "set-default-group" => {
                let id = arg_i32(msg, "id")?;
                if !self.cfg.set_default_group(id) {
                    return Err(OpError::not_found(format!("部署分组 #{id} 不存在")));
                }
                self.persist()?;
                Ok(self.state_json(ctx))
            }
            "add-tag" => {
                let tag = arg_string(msg, "tag")?;
                let t = tag.trim();
                if t.is_empty() {
                    return Err(OpError::invalid("标签不能为空。"));
                }
                if model::is_reserved_tag_name(t) {
                    return Err(OpError::invalid("“无标签 / Untagged”是系统保留名称，不能用作标签名。"));
                }
                if self.cfg.server_tags.iter().any(|x| x == t) {
                    return Err(OpError::invalid(format!("标签“{t}”已存在。")));
                }
                let color = msg.get("color").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
                let color = match color {
                    Some(c) => Some(model::normalize_tag_color(c).ok_or_else(|| OpError::invalid("标签颜色格式错误（应为 #RRGGBB）。"))?),
                    None => None,
                };
                self.cfg.add_tag(t);
                if let Some(c) = color {
                    if self.cfg.server_tags.iter().any(|x| x == t) {
                        self.cfg.set_tag_color(t, &c);
                    }
                }
                self.cfg.normalize();
                self.persist()?;
                Ok(self.state_json(ctx))
            }
            "rename-tag" => {
                let tag = arg_string(msg, "tag")?;
                let new_tag = arg_string(msg, "newTag")?;
                match self.cfg.rename_tag(tag, new_tag) {
                    Ok(()) => {
                        self.persist()?;
                        Ok(self.state_json(ctx))
                    }
                    Err(model::TagError::Empty) => Err(OpError::invalid("标签名不能为空。")),
                    Err(model::TagError::Reserved) => {
                        Err(OpError::invalid("“无标签 / Untagged”是系统保留名称，不能用作标签名。"))
                    }
                    Err(model::TagError::NotFound) => Err(OpError::not_found(format!("标签“{}”不存在。", tag.trim()))),
                    Err(model::TagError::Exists) => Err(OpError::invalid(format!("标签“{}”已存在。", new_tag.trim()))),
                }
            }
            "set-tag-color" => {
                let tag = arg_string(msg, "tag")?;
                let color = arg_string(msg, "color")?;
                let c = model::normalize_tag_color(color).ok_or_else(|| OpError::invalid("标签颜色格式错误（应为 #RRGGBB）。"))?;
                if !self.cfg.set_tag_color(tag, &c) {
                    return Err(OpError::not_found(format!("标签“{}”不存在。", tag.trim())));
                }
                self.persist()?;
                Ok(self.state_json(ctx))
            }
            "remove-tag" => {
                let tag = arg_string(msg, "tag")?;
                if tag.trim().is_empty() {
                    return Err(OpError::invalid("标签不能为空。"));
                }
                self.cfg.remove_tag(tag);
                self.persist()?;
                Ok(self.state_json(ctx))
            }
            "clean" => {
                let phrase = msg.get("phrase").and_then(|v| v.as_str()).unwrap_or("");
                if phrase != CLEAN_CONFIRM_PHRASE {
                    return Err(OpError::invalid(format!("确认文本不匹配：请输入 “{CLEAN_CONFIRM_PHRASE}” 以确认清除所有配置。")));
                }
                self.cfg.clean();
                self.persist()?;
                self.secrets = SessionSecrets::default();
                self.hydration_tried.clear();
                self.saved_secrets.clear();
                let _ = self.saved_secrets.save();
                self.pending_import = None;
                self.ui.selected_host = None;
                self.ui.selected_group = None;
                store::clear_run_configs();
                store::save_ui(&self.ui);
                self.push_op_log_i18n("warn", "All Easy Deploy configuration was cleaned".into(), "已清空全部 Easy Deploy 配置".into());
                Ok(self.state_json(ctx))
            }
            "set-secret" => {
                let host_id = arg_i32(msg, "hostId")?;
                if self.cfg.server(host_id).is_none() {
                    return Err(OpError::not_found(format!("主机 #{host_id} 不存在")));
                }
                let save = msg.get("save").and_then(|v| v.as_bool());
                if let Some(pw) = msg.get("password") {
                    let pw = if pw.is_null() { None } else { pw.as_str().map(|s| s.to_owned()) };
                    self.secrets.set_password(host_id, pw);
                }
                if let Some(pp) = msg.get("passphrase") {
                    let pp = if pp.is_null() { None } else { pp.as_str().map(|s| s.to_owned()) };
                    self.secrets.set_passphrase(host_id, pp);
                }
                self.update_saved_secrets(host_id, msg, save)?;
                if save == Some(true) {
                    self.hydration_tried.insert(host_id);
                }
                Ok(self.state_json(ctx))
            }
            "clear-secret" => {
                let host_id = arg_i32(msg, "hostId")?;
                self.secrets.clear(host_id);
                self.hydration_tried.remove(&host_id);
                if self.saved_secrets.remove_host(host_id) {
                    self.saved_secrets.save().map_err(|e| OpError::msg("io", e))?;
                }
                Ok(self.state_json(ctx))
            }
            "upload" => {
                let host_id = arg_i32(msg, "hostId")?;
                let profile_id = arg_i32(msg, "profileId")?;
                let job_id = self.start_upload_job(ctx, host_id, profile_id)?;
                Ok(json!({ "jobId": job_id }))
            }
            "sftp-upload" => {
                let host_id = arg_i32(msg, "hostId")?;
                let local_paths: Vec<String> = msg
                    .get("localPaths")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_owned())).collect())
                    .unwrap_or_default();
                let remote_dir = msg.get("remoteDir").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let job_id = self.start_sftp_upload_job(ctx, host_id, local_paths, remote_dir)?;
                Ok(json!({ "jobId": job_id }))
            }
            "run-command" => {
                let host_id = arg_i32(msg, "hostId")?;
                let command_id = arg_i32(msg, "commandId")?;
                let job_id = self.start_command_job(ctx, host_id, command_id)?;
                Ok(json!({ "jobId": job_id }))
            }
            "deploy" => {
                let group_id = msg.get("groupId").and_then(|v| v.as_i64()).map(|v| v as i32);
                let job_id = self.start_deploy_job(ctx, group_id)?;
                Ok(json!({ "jobId": job_id }))
            }
            "cancel-job" => {
                let job_id = arg_i32(msg, "jobId")?;
                self.cancel_job(job_id, ctx);
                Ok(json!({ "cancelled": true }))
            }
            "job-detail" => {
                let job_id = arg_i32(msg, "jobId")?;
                match self.jobs.get(job_id) {
                    Some(job) => Ok(job_detail(job)),
                    None => Err(OpError::not_found(format!("任务 #{job_id} 不存在（可能已被更早的任务挤出历史记录）。"))),
                }
            }
            "close-job" => {
                let job_id = arg_i32(msg, "jobId")?;
                if self.jobs.close_finished(job_id).is_err() {
                    return Err(OpError::invalid("任务仍在运行，完成后才能关闭。"));
                }
                let jobs: Vec<Value> = self.jobs.list.iter().map(job_summary).collect();
                Ok(json!({ "jobs": jobs }))
            }
            "clear-jobs" => {
                self.jobs.list.retain(|j| !j.status.is_finished());
                let jobs: Vec<Value> = self.jobs.list.iter().map(job_summary).collect();
                Ok(json!({ "jobs": jobs }))
            }
            "test-connection" => self.op_test_connection(msg),
            "terminal" => {
                let host_id = arg_i32(msg, "hostId")?;
                let dir = msg.get("dir").and_then(|v| v.as_str());
                let key = self.open_terminal_for(host_id, dir)?;
                Ok(json!({ "key": key }))
            }
            "list-local" => self.op_list_local(msg),
            "pick-file" => self.op_pick_file(msg),
            "pick-directory" => self.op_pick_directory(msg),
            "list-remote" => self.op_list_remote(msg),
            "sftp-mkdir" => self.op_sftp_mkdir(msg),
            "sftp-rename" => self.op_sftp_rename(msg),
            "sftp-delete" => self.op_sftp_delete(msg),
            "sftp-chmod" => self.op_sftp_chmod(msg),
            "sftp-download" => self.op_sftp_download(msg, ctx),
            "export" => self.op_export(msg),
            "import-preview" => self.op_import_preview(msg),
            "import-commit" => self.op_import_commit(ctx),
            "import-cancel" => {
                self.pending_import = None;
                Ok(json!({ "pendingImport": false }))
            }
            "hot-env" => {
                let host_id = arg_i32(msg, "hostId")?;
                self.hot_env(host_id)
            }
            "hot-download" => self.hot_download(),
            "hot-set-archive" => {
                let path = arg_string(msg, "path")?;
                self.hot_set_archive(path)
            }
            "hot-clear-archive" => Ok(self.hot_clear_archive()),
            "hot-upload" => {
                let host_id = arg_i32(msg, "hostId")?;
                self.hot_upload(host_id)
            }
            "hot-attach" => {
                let host_id = arg_i32(msg, "hostId")?;
                let pid = arg_string(msg, "pid")?;
                let port = msg.get("httpPort").and_then(|v| v.as_u64()).map(|v| v as u32);
                self.hot_attach(host_id, pid, port)
            }
            "hot-status" => {
                let host_id = arg_i32(msg, "hostId")?;
                let pid = arg_string(msg, "pid")?;
                self.hot_status(host_id, pid)
            }
            "hot-retransform" => {
                let host_id = arg_i32(msg, "hostId")?;
                let pid = arg_string(msg, "pid")?;
                let class_file = arg_string(msg, "classFile")?;
                let port = msg.get("httpPort").and_then(|v| v.as_u64()).map(|v| v as u32);
                self.hot_retransform(ctx, host_id, pid, class_file, port)
            }
            "hot-classes" => {
                let query = msg.get("query").and_then(|v| v.as_str()).unwrap_or("");
                self.hot_classes(ctx, query)
            }
            "open-permissions" => {
                host::open_permissions().map_err(|e| host_error("打开权限设置", &e))?;
                Ok(json!({}))
            }
            "open-settings" => {
                host::open_settings(None).map_err(|e| host_error("打开设置", &e))?;
                Ok(json!({}))
            }
            "copy-text" => {
                let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                host::copy_to_clipboard(text).map_err(|e| host_error("复制到剪贴板", &e))?;
                Ok(json!({}))
            }
            "runconfig-state" => Ok(self.runconfig_state()),
            "open-run-configs" => {
                let config_id = msg.get("configId").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
                host::open_edit_configurations(config_id).map_err(|e| host_error("打开运行配置", &e))?;
                Ok(json!({}))
            }
            "runconfig-forget" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let name = msg.get("name").and_then(|v| v.as_str()).unwrap_or("");
                store::forget_run_config(id, name);
                Ok(self.state_json(ctx))
            }
            "new-runconfig" => {
                // Create an empty Easy Deploy run configuration in the IDE and
                // open it for editing; it is registered so the deploy page lists it.
                let raw = msg.get("name").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
                let name = if raw.is_empty() { "新部署配置" } else { raw };
                let draft = openidea_plugin::RunConfigDraft {
                    id: None,
                    type_id: RUN_CONFIG_VIEW.to_owned(),
                    name: name.to_owned(),
                    command: None,
                    args: Vec::new(),
                    cwd: None,
                    env: Vec::new(),
                    params: vec![
                        (runconfig::PARAM_PROFILES.to_owned(), "[]".to_owned()),
                        (runconfig::PARAM_PARALLEL.to_owned(), "0".to_owned()),
                    ],
                    allow_parallel: true,
                };
                let id = host::upsert_run_configuration(&draft).map_err(|e| host_error("创建运行配置", &e))?;
                store::upsert_run_config(store::RunConfigRecord {
                    id: Some(id.clone()),
                    name: name.to_owned(),
                    entries: Vec::new(),
                    parallel: false,
                    origin: "panel".to_owned(),
                    updated_at: localpath::now_unix(),
                });
                let _ = host::open_edit_configurations(Some(&id));
                Ok(self.state_json(ctx))
            }
            // Saves a deploy group as an Easy Deploy run configuration and opens
            // the Run/Debug Configurations dialog on it.
            "group-to-runconfig" => {
                let gid = arg_i32(msg, "groupId")?;
                let group = self
                    .cfg
                    .group(gid)
                    .cloned()
                    .ok_or_else(|| OpError::not_found(format!("部署分组 #{gid} 不存在")))?;
                let entries: Vec<Value> = group
                    .entries
                    .iter()
                    .map(|e| json!({"active": e.active, "sshId": e.ssh_id, "profileId": e.profile_id}))
                    .collect();
                let profiles = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_owned());
                let draft = openidea_plugin::RunConfigDraft {
                    id: None,
                    type_id: RUN_CONFIG_VIEW.to_owned(),
                    name: group.name.clone(),
                    command: None,
                    args: Vec::new(),
                    cwd: None,
                    env: Vec::new(),
                    params: vec![
                        (runconfig::PARAM_PROFILES.to_owned(), profiles),
                        (runconfig::PARAM_PARALLEL.to_owned(), if group.parallel { "1" } else { "0" }.to_owned()),
                    ],
                    allow_parallel: true,
                };
                let id = host::upsert_run_configuration(&draft).map_err(|e| host_error("创建运行配置", &e))?;
                // Remember the configuration so the deploy page can list it
                // (the IDE has no API to enumerate saved run configurations).
                store::upsert_run_config(store::RunConfigRecord {
                    id: Some(id.clone()),
                    name: group.name.clone(),
                    entries: group
                        .entries
                        .iter()
                        .map(|e| store::RunConfigRecordEntry { active: e.active, ssh_id: e.ssh_id, profile_id: e.profile_id })
                        .collect(),
                    parallel: group.parallel,
                    origin: "panel".to_owned(),
                    updated_at: localpath::now_unix(),
                });
                let _ = host::open_edit_configurations(Some(&id));
                Ok(json!({ "id": id }))
            }
            other => Err(OpError::msg("unknown_op", format!("未知操作：{other}"))),
        }
    }

    // -----------------------------------------------------------------------
    // Diagnostics / local file browser
    // -----------------------------------------------------------------------

    fn op_test_connection(&mut self, msg: &Value) -> Result<Value, OpError> {
        let started = Instant::now();
        let out = if let Some(server_val) = msg.get("server").filter(|v| !v.is_null()) {
            // The host editor's "test connection" sends the (possibly unsaved)
            // form fields: build one SSH command from them without saving.
            let mut server: SshServer = serde_json::from_value(server_val.clone())
                .map_err(|e| OpError::invalid(format!("主机数据格式错误：{e}")))?;
            if server.port == 0 {
                server.port = 22;
            }
            if !crate::model::safe_host_token(server.username.trim(), false)
                || !crate::model::safe_host_token(server.ip.trim(), true)
            {
                return Err(OpError::invalid("主机地址或用户名不合法：不能以 - 开头，也不能包含空格或特殊字符。"));
            }
            let password = msg.get("password").and_then(|v| v.as_str()).map(|s| s.to_owned());
            let passphrase = msg.get("passphrase").and_then(|v| v.as_str()).map(|s| s.to_owned());
            self.test_adhoc_host(server, password, passphrase, "echo EasyDeploy-connected")?
        } else {
            let host_id = arg_i32(msg, "hostId")?;
            self.exec_remote_sync(host_id, "echo EasyDeploy-connected", 64 * 1024)?
        };
        let ms = started.elapsed().as_millis() as u64;
        if out.status == Some(0) {
            Ok(json!({ "ok": true, "latencyMs": ms, "output": out.stdout.trim() }))
        } else {
            let detail = format!("{} {}", out.stdout.trim(), out.stderr.trim());
            Ok(json!({
                "ok": false,
                "latencyMs": ms,
                "message": format!("exit code {:?}: {}", out.status, text_tail(&detail, 400)),
            }))
        }
    }

    fn op_pick_file(&mut self, msg: &Value) -> Result<Value, OpError> {
        let title = msg.get("title").and_then(|v| v.as_str()).unwrap_or("选择文件");
        let save = msg.get("save").and_then(|v| v.as_bool()).unwrap_or(false);
        let name = msg.get("name").and_then(|v| v.as_str()).map(|s| s.to_owned());
        let mut filters: Vec<openidea_plugin::FileFilter> = Vec::new();
        if let Some(arr) = msg.get("filters").and_then(|v| v.as_array()) {
            for f in arr {
                let fname = f.get("name").and_then(|v| v.as_str()).unwrap_or("Files").to_owned();
                let exts: Vec<String> = f
                    .get("extensions")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_owned())).collect())
                    .unwrap_or_default();
                filters.push(openidea_plugin::FileFilter { name: fname, extensions: exts });
            }
        }
        let path = host::pick_file(title, &openidea_plugin::FileDialog { save, name, filters }).map_err(|e| host_error("打开文件选择框", &e))?;
        Ok(json!({ "path": path }))
    }

    fn op_pick_directory(&mut self, msg: &Value) -> Result<Value, OpError> {
        let title = msg.get("title").and_then(|v| v.as_str()).unwrap_or("选择目录");
        let initial = msg.get("initial").and_then(|v| v.as_str());
        let path = host::pick_directory(title, initial).map_err(|e| host_error("打开目录选择框", &e))?;
        Ok(json!({ "path": path }))
    }

    fn op_list_local(&mut self, msg: &Value) -> Result<Value, OpError> {
        let raw_input = msg.get("path").and_then(|v| v.as_str()).unwrap_or("").trim().to_owned();
        // `~` / `~/sub` / `~\sub` resolve to the user's home directory so the
        // returned paths are absolute and can be passed straight to upload/download.
        let raw = if raw_input == "~" || raw_input.starts_with("~/") || raw_input.starts_with("~\\") {
            if !self.can_run_powershell() {
                return Err(OpError::msg(
                    "local_home_failed",
                    "无法解析用户主目录 ~：请授予 process:powershell 权限，或在路径栏输入绝对路径。",
                ));
            }
            let home = localfs::home()
                .map_err(|e| OpError::msg("local_home_failed", format!("无法解析用户主目录：{e}")))?;
            if raw_input == "~" {
                home
            } else {
                localpath::join(&home, &raw_input[2..])
            }
        } else {
            raw_input
        };
        let show_hidden = self.settings.sftp_show_hidden;
        if raw.is_empty() {
            // Windows drive letters first; on Unix-like systems this is empty
            // and "/" is listed below.
            let mut roots: Vec<LocalEntry> = Vec::new();
            for letter in b'A'..=b'Z' {
                let p = format!("{}:\\", letter as char);
                if host::fs::read_dir(&p).is_ok() {
                    roots.push(LocalEntry { name: format!("{}:", letter as char), path: p, is_dir: true, is_symlink: false, size: 0, modified: None });
                }
            }
            // Drive roots are normally outside the fs.read grants; with
            // process:powershell granted, enumerate the filesystem drives.
            if roots.is_empty() && self.can_run_powershell() {
                if let Ok(found) = localfs::roots() {
                    for (name, path) in found {
                        roots.push(LocalEntry { name, path, is_dir: true, is_symlink: false, size: 0, modified: None });
                    }
                }
            }
            if !roots.is_empty() {
                return Ok(json!({ "path": "", "parent": Value::Null, "entries": [], "roots": roots, "isRoots": true }));
            }
        }
        let abs = if raw.is_empty() { "/".to_owned() } else { localpath::normalize(&raw) };
        let host_stat = host::fs::stat(&abs);
        if matches!(&host_stat, Err(Error::Denied(_))) && self.can_run_powershell() {
            // Directory outside the fs.read grants: list it through the
            // PowerShell helper instead.
            match localfs::list(&abs) {
                Ok(localfs::Listing::NotDir) => return Err(OpError::invalid(format!("不是目录：{abs}"))),
                Ok(localfs::Listing::Entries(found)) => {
                    let mut entries: Vec<LocalEntry> = Vec::new();
                    for e in found {
                        if !show_hidden && e.name.starts_with('.') {
                            continue;
                        }
                        entries.push(LocalEntry {
                            name: e.name,
                            path: e.path,
                            is_dir: e.kind == openidea_plugin::FileKind::Directory,
                            is_symlink: e.kind == openidea_plugin::FileKind::Symlink,
                            size: e.size,
                            modified: e.modified,
                        });
                    }
                    sort_local_entries(&mut entries);
                    let parent = localpath::parent(&abs);
                    return Ok(json!({ "path": abs, "parent": parent, "entries": entries, "roots": [], "isRoots": false }));
                }
                Err(msg) => return Err(engine::local_ps_error("读取本地目录", &msg, &abs)),
            }
        }
        let st = host_stat.map_err(|e| local_fs_error("读取本地路径", &e, &abs))?;
        if st.kind != openidea_plugin::FileKind::Directory {
            return Err(OpError::invalid(format!("不是目录：{abs}")));
        }
        let mut entries: Vec<LocalEntry> = Vec::new();
        for e in host::fs::read_dir(&abs).map_err(|e| local_fs_error("读取本地目录", &e, &abs))? {
            if !show_hidden && e.name.starts_with('.') {
                continue;
            }
            let p = localpath::join(&abs, &e.name);
            let (mut size, mut modified) = (0u64, None);
            if e.kind != openidea_plugin::FileKind::Directory {
                if let Ok(meta) = host::fs::stat(&p) {
                    size = meta.size;
                    modified = meta.modified;
                }
            }
            entries.push(LocalEntry {
                name: e.name,
                path: p,
                is_dir: e.kind == openidea_plugin::FileKind::Directory,
                is_symlink: e.kind == openidea_plugin::FileKind::Symlink,
                size,
                modified,
            });
        }
        sort_local_entries(&mut entries);
        let parent = localpath::parent(&abs);
        Ok(json!({ "path": abs, "parent": parent, "entries": entries, "roots": [], "isRoots": false }))
    }

    // -----------------------------------------------------------------------
    // SFTP
    // -----------------------------------------------------------------------

    fn op_list_remote(&mut self, msg: &Value) -> Result<Value, OpError> {
        let host_id = arg_i32(msg, "hostId")?;
        let path = msg.get("path").and_then(|v| v.as_str()).unwrap_or("").trim().to_owned();
        let scripts = sftp::batch(&[sftp::list_batch(&path)]);
        let built = self.build_for(host_id, &Purpose::Sftp)?;
        let hc = to_host_command(&built);
        let opts = host::ProcessOptions { max_output_bytes: Some(16 * 1024 * 1024), buffer_bytes: None };
        // The sftp commands go through stdin (`-b` would force BatchMode=yes).
        let out = host::run_captured(&hc, None, Some(scripts.as_str()), Some(opts)).map_err(|e| self.map_spawn_error("读取远程目录", &e))?;
        let combined = format!("{}\n{}", out.stdout, out.stderr);
        if out.status != Some(0) && out.stdout.trim().is_empty() {
            return Err(OpError::msg("sftp_failed", friendly_sftp_error(&combined)));
        }
        match sftp::parse_list_output(&combined, &path) {
            Ok((dir, entries)) => {
                let show_hidden = self.settings.sftp_show_hidden;
                let entries: Vec<sftp::RemoteEntry> = entries.into_iter().filter(|e| show_hidden || !e.name.starts_with('.')).collect();
                let parent = if dir == "/" { None } else { sftp::remote_parent(&dir) };
                Ok(json!({ "path": dir, "parent": parent, "entries": entries }))
            }
            Err(e) => Err(OpError::msg("sftp_failed", friendly_sftp_error(&e))),
        }
    }

    fn op_sftp_mkdir(&mut self, msg: &Value) -> Result<Value, OpError> {
        let host_id = arg_i32(msg, "hostId")?;
        let path = sftp::normalize_remote(arg_string(msg, "path")?);
        if path == "/" || path == "." || path.is_empty() {
            return Err(OpError::invalid("无效的目录名。"));
        }
        let out = self.run_sftp_batch_sync(host_id, &[format!("mkdir {}\n", sftp::sftp_quote(&path))], "mkdir")?;
        if out.status != Some(0) {
            let text = format!("{} {}", out.stdout, out.stderr);
            let low = text.to_ascii_lowercase();
            if low.contains("failure") || low.contains("exists") {
                return Err(OpError::msg("sftp_failed", format!("创建目录失败（目录可能已存在或没有权限）：{path}")));
            }
            return Err(OpError::msg("sftp_failed", friendly_sftp_error(&text)));
        }
        Ok(json!({ "path": path }))
    }

    fn op_sftp_rename(&mut self, msg: &Value) -> Result<Value, OpError> {
        let host_id = arg_i32(msg, "hostId")?;
        let from = sftp::normalize_remote(arg_string(msg, "from")?);
        let to = sftp::normalize_remote(arg_string(msg, "to")?);
        if from == to {
            return Ok(json!({ "from": from, "to": to }));
        }
        let out = self.run_sftp_batch_sync(host_id, &[sftp::cmd_rename(&from, &to)], "rename")?;
        if out.status != Some(0) {
            return Err(OpError::msg("sftp_failed", friendly_sftp_error(&format!("{} {}", out.stdout, out.stderr))));
        }
        Ok(json!({ "from": from, "to": to }))
    }

    fn op_sftp_delete(&mut self, msg: &Value) -> Result<Value, OpError> {
        let host_id = arg_i32(msg, "hostId")?;
        let paths: Vec<String> = msg
            .get("paths")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_owned())).collect())
            .unwrap_or_default();
        if paths.is_empty() {
            return Err(OpError::invalid("未选择要删除的远程路径。"));
        }
        let mut normalized = Vec::new();
        for p in &paths {
            let n = sftp::normalize_remote(p);
            if n == "/" || n == "." || n == "~" || n.is_empty() {
                return Err(OpError::invalid("出于安全考虑，拒绝删除根目录或主目录。"));
            }
            normalized.push(n);
        }
        let quoted: Vec<String> = normalized.iter().map(|p| localpath::shell_quote(p)).collect();
        let cmd = format!("rm -rf -- {}", quoted.join(" "));
        let out = self.exec_remote_sync(host_id, &cmd, 1024 * 1024)?;
        if out.status != Some(0) {
            return Err(OpError::msg("failed", format!("删除失败：{}", text_tail(&format!("{} {}", out.stdout, out.stderr), 400))));
        }
        self.push_op_log_i18n(
            "info",
            format!("Deleted {} remote path(s) on host #{host_id}", normalized.len()),
            format!("已在主机 #{host_id} 删除 {} 个远端路径", normalized.len()),
        );
        Ok(json!({ "deleted": normalized.len() }))
    }

    fn op_sftp_chmod(&mut self, msg: &Value) -> Result<Value, OpError> {
        let host_id = arg_i32(msg, "hostId")?;
        let path = sftp::normalize_remote(arg_string(msg, "path")?);
        let mode = sftp::normalize_chmod(arg_string(msg, "mode")?).map_err(OpError::invalid)?;
        let out = self.run_sftp_batch_sync(host_id, &[sftp::cmd_chmod(&mode, &path)], "chmod")?;
        if out.status != Some(0) {
            return Err(OpError::msg("sftp_failed", friendly_sftp_error(&format!("{} {}", out.stdout, out.stderr))));
        }
        Ok(json!({ "path": path, "mode": mode }))
    }

    fn op_sftp_download(&mut self, msg: &Value, ctx: &Invocation) -> Result<Value, OpError> {
        let host_id = arg_i32(msg, "hostId")?;
        let local_raw = arg_string(msg, "localDir")?;
        let local_dir = self.resolve_local(ctx, local_raw);
        if local_dir.is_empty() {
            return Err(OpError::invalid("请填写本地保存目录。"));
        }
        let items = msg.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if items.is_empty() {
            return Err(OpError::invalid("未选择要下载的远程文件。"));
        }
        let mut lines: Vec<String> = Vec::new();
        let mut count = 0usize;
        for item in &items {
            let remote = item.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();
            let is_dir = item.get("isDir").and_then(|v| v.as_bool()).unwrap_or(false);
            if remote.is_empty() {
                continue;
            }
            let remote = sftp::normalize_remote(remote);
            let name = sftp::remote_name(&remote);
            if name.is_empty() || name == "/" {
                return Err(OpError::invalid(format!("无法下载该路径：{remote}")));
            }
            let target = localpath::join(&local_dir, &name);
            let target_fwd = localpath::to_forward_slashes(&target);
            if is_dir {
                lines.push(sftp::cmd_get_r(&remote, &target_fwd));
            } else {
                lines.push(sftp::cmd_get(&remote, &target_fwd));
            }
            count += 1;
        }
        if count == 0 {
            return Err(OpError::invalid("未选择要下载的远程文件。"));
        }
        let out = self.run_sftp_batch_sync(host_id, &lines, "download")?;
        if out.status != Some(0) {
            return Err(OpError::msg("sftp_failed", format!("下载失败：{}", friendly_sftp_error(&format!("{} {}", out.stdout, out.stderr)))));
        }
        self.push_op_log_i18n("info", format!("Downloaded {count} item(s) to {local_dir}"), format!("已下载 {count} 项到 {local_dir}"));
        Ok(json!({ "count": count, "localDir": local_dir }))
    }

    // -----------------------------------------------------------------------
    // Import / export
    // -----------------------------------------------------------------------

    fn op_export(&mut self, msg: &Value) -> Result<Value, OpError> {
        let password = msg.get("password").and_then(|v| v.as_str()).unwrap_or("");
        if password.is_empty() {
            return Err(OpError::invalid("请输入导出密码（导入时需要输入同一密码解密）。"));
        }
        let exported = self.cfg.export(&self.settings.export_options());
        let json_text = serde_json::to_string(&exported).map_err(|e| OpError::msg("failed", format!("序列化配置失败：{e}")))?;
        let encrypted = crypto::encrypt(&json_text, password);
        let data = base64::engine::general_purpose::STANDARD.encode(&encrypted);
        let file_name = format!("EasyDeploy@{PLUGIN_VERSION}.json");
        let hosts = exported.host_infos.len();
        self.push_op_log_i18n("info", format!("Exported configuration: {hosts} host(s)"), format!("已导出配置：{hosts} 个主机"));
        Ok(json!({
            "fileName": file_name,
            "dataBase64": data,
            "size": encrypted.len(),
            "hosts": hosts,
        }))
    }

    fn op_import_preview(&mut self, msg: &Value) -> Result<Value, OpError> {
        let password = msg.get("password").and_then(|v| v.as_str()).unwrap_or("");
        if password.is_empty() {
            return Err(OpError::invalid("请输入导入密码。"));
        }
        let b64 = arg_string(msg, "dataBase64")?;
        let data = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| OpError::msg("decrypt_failed", "文件内容不是有效的 Easy Deploy 导出文件。"))?;
        if data.is_empty() {
            return Err(OpError::invalid("导入文件为空。"));
        }
        let plain = crypto::decrypt(&data, password).map_err(|_| OpError::msg("decrypt_failed", "解密失败：密码错误，或文件已损坏。"))?;
        let incoming: ExportConfig =
            serde_json::from_str(&plain).map_err(|e| OpError::msg("invalid_import", format!("导入文件格式不正确：{e}")))?;
        let preview: ImportPreview = Config::preview_import(&incoming);
        self.pending_import = Some(incoming);
        Ok(json!({ "preview": preview }))
    }

    fn op_import_commit(&mut self, ctx: &Invocation) -> Result<Value, OpError> {
        let Some(incoming) = self.pending_import.take() else {
            return Err(OpError::invalid("没有待导入的配置，请先选择文件并解密预览。"));
        };
        let summary: ImportSummary = self.cfg.import(&incoming);
        self.cfg.normalize();
        self.persist()?;
        self.sanitize_ui();
        store::save_ui(&self.ui);
        self.push_op_log_i18n(
            "info",
            format!(
                "Imported configuration: {} host(s), {} command(s), {} upload profile(s), {} tag(s)",
                summary.servers, summary.commands, summary.profiles, summary.tags
            ),
            format!(
                "已导入配置：{} 个主机、{} 个命令、{} 个上传配置、{} 个标签",
                summary.servers, summary.commands, summary.profiles, summary.tags
            ),
        );
        let state = self.state_json(ctx);
        Ok(json!({ "summary": summary, "state": state }))
    }
}

impl Plugin for EasyDeploy {
    fn activate(&mut self, ctx: &Context) -> Result<(), Error> {
        self.caps = ctx.capabilities.clone();
        self.cfg = store::load_config();
        self.reload_settings();
        let _ = host::subscribe(EventKind::SettingsChanged);
        self.ui = store::load_ui();
        self.hot = HotState::load();
        self.saved_secrets = vault::SavedSecrets::load();
        self.askpass_checked = false;
        let _ = self.askpass_helper();
        self.sanitize_ui();
        host::log(
            LogLevel::Info,
            &format!(
                "Easy Deploy {PLUGIN_VERSION} activated: {} host(s), {} command(s), {} upload profile(s), {} deploy group(s)",
                self.cfg.ssh_servers.len(),
                self.cfg.commands.len(),
                self.cfg.upload_profiles.len(),
                self.cfg.deploy_groups.len()
            ),
        );
        Ok(())
    }

    fn deactivate(&mut self) {}

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        // Commands may arrive as `open-panel` or namespaced (`easy-deploy.open-panel`).
        let short = id.rsplit('.').next().unwrap_or(id);
        self.run_ide_command(short, ctx, arg)
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        let mut tick = false;
        let mut settings_changed = false;
        for e in events {
            match e {
                Event::Timer(id) if id == TICK_TIMER => tick = true,
                Event::Other { kind, .. } if kind == "settings-changed" => settings_changed = true,
                _ => {}
            }
        }
        if settings_changed {
            self.reload_settings();
            let _ = host::post_view_message(
                VIEW_ID,
                &json!({
                    "op": "settings-changed",
                    "settings": self.settings,
                    "effectiveTzOffset": localpath::tz_offset(),
                })
                .to_string(),
            );
        }
        if tick {
            self.tick_jobs(ctx);
        }
    }
}

impl Views for EasyDeploy {
    fn render(&mut self, view: &str, _viewport: Option<Viewport>, _ctx: &Invocation) -> Result<View, Error> {
        if view == VIEW_ID {
            // The panel itself is the web page `web/index.html`; this body is
            // only a fallback for hosts that ask for a declarative view.
            Ok(View::new(Body::Message("Easy Deploy".into())).status("web/index.html"))
        } else {
            Err(Error::NotFound(format!("view {view}")))
        }
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        // The run configuration form (`[[contributes.runConfigTypes]]`) is a
        // web page too; its messages arrive under its own view id.
        if view == VIEW_ID || view == RUN_CONFIG_VIEW {
            if let ViewEvent::Message(text) = event {
                self.handle_web_message(view, &text, ctx);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Small parsing / formatting helpers
// ---------------------------------------------------------------------------

fn arg_i32(msg: &Value, key: &str) -> Result<i32, OpError> {
    msg.get(key)
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .ok_or_else(|| OpError::invalid(format!("缺少参数：{key}")))
}

fn arg_string<'a>(msg: &'a Value, key: &str) -> Result<&'a str, OpError> {
    msg.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| OpError::invalid(format!("缺少参数：{key}")))
}

fn parse_pair(arg: Option<&str>) -> Option<(i32, i32)> {
    let (a, b) = arg?.split_once('@')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn text_tail(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.len() <= max {
        return t.to_owned();
    }
    let mut start = t.len() - max;
    while !t.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &t[start..])
}

fn sort_local_entries(entries: &mut [LocalEntry]) {
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
}

fn local_fs_error(context: &str, e: &Error, path: &str) -> OpError {
    if let Error::Denied(cap) = e {
        return OpError {
            message: format!(
                "没有读取本地路径 [{path}] 的权限（{cap}）。插件的 fs.read 声明覆盖当前项目、插件目录和用户目录（~，含桌面、文档、下载等；~ 是 Windows 用户目录，不跟随“下载”等文件夹被重定向到其他盘）。在 Windows 上授予 process:powershell 权限后，可直接浏览任意本地目录；上传配置中填写的文件路径由 sftp/scp 读取，不需要 fs.read。"
            ),
            code: "denied".to_owned(),
            auth: None,
            missing_capability: Some(cap.clone()),
        };
    }
    host_error(context, e)
}

fn friendly_sftp_error(raw: &str) -> String {
    let t = raw.trim();
    let low = t.to_ascii_lowercase();
    if low.contains("no such file") || low.contains("not found") {
        return format!("远程路径不存在：{}", text_tail(t, 300));
    }
    if low.contains("permission denied") {
        return format!("权限不足：{}", text_tail(t, 300));
    }
    if t.is_empty() {
        return "SFTP 操作失败（没有输出）。".to_owned();
    }
    format!("SFTP 操作失败：{}", text_tail(t, 400))
}

// Re-export for tests / other modules.
pub use engine::auth_error as auth_error_public;

openidea_plugin::register_plugin!(EasyDeploy, views);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_helpers_parse_pairs_and_errors() {
        assert_eq!(parse_pair(Some("1@2")), Some((1, 2)));
        assert_eq!(parse_pair(Some(" 3 @ 4 ")), Some((3, 4)));
        assert_eq!(parse_pair(Some("bad")), None);
        let msg = json!({"id": 5, "text": "hi"});
        assert_eq!(arg_i32(&msg, "id").unwrap(), 5);
        assert_eq!(arg_string(&msg, "text").unwrap(), "hi");
        assert_eq!(arg_i32(&msg, "missing").unwrap_err().code, "invalid");
    }

    #[test]
    fn friendly_errors_translate_common_sftp_messages() {
        assert!(friendly_sftp_error("stat /x: No such file or directory").contains("不存在"));
        assert!(friendly_sftp_error("remote open(\"/x\"): Permission denied").contains("权限不足"));
        assert!(friendly_sftp_error("   ").contains("没有输出"));
    }

    #[test]
    fn local_entries_sort_directories_first() {
        let mk = |name: &str, is_dir: bool| LocalEntry { name: name.into(), path: name.into(), is_dir, is_symlink: false, size: 0, modified: None };
        let mut v = vec![mk("b.txt", false), mk("zdir", true), mk("a.txt", false), mk("Adir", true)];
        sort_local_entries(&mut v);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Adir", "zdir", "a.txt", "b.txt"]);
    }

    #[test]
    fn sftp_host_ratio_allows_extreme_widths_but_stays_sane() {
        let mut p = EasyDeploy::default();
        // Wide panels can shrink the tag area to its 90px minimum (~0.89 selector share);
        // that value must survive a save/load round-trip.
        p.ui.sftp_host_ratio = Some(0.89);
        p.sanitize_ui();
        assert_eq!(p.ui.sftp_host_ratio, Some(0.89));
        // The remote/local split keeps its own 0.15..=0.85 window.
        p.ui.sftp_split_ratio = Some(0.89);
        p.sanitize_ui();
        assert_eq!(p.ui.sftp_split_ratio, Some(0.85));
        p.ui.sftp_host_ratio = Some(0.99);
        p.sanitize_ui();
        assert_eq!(p.ui.sftp_host_ratio, Some(0.95));
        p.ui.sftp_host_ratio = Some(f64::NAN);
        p.sanitize_ui();
        assert_eq!(p.ui.sftp_host_ratio, None);
    }

    #[test]
    fn default_plugin_state_is_empty() {
        let p = EasyDeploy::default();
        assert!(p.cfg.ssh_servers.is_empty());
        assert_eq!(p.settings.transfer_mode, "sftp");
        assert!(p.pending_import.is_none());
    }

    #[test]
    fn op_log_follows_ide_language() {
        let mock = openidea_plugin::mock::MockHost::install();
        let mut p = EasyDeploy::default();
        mock.set_locale("zh-CN");
        p.push_op_log_i18n("info", "Host saved: demo".into(), "主机已保存：demo".into());
        assert_eq!(p.op_log.last().map(|l| l.text.as_str()), Some("主机已保存：demo"));
        assert!(EasyDeploy::locale_is_zh());
        mock.set_locale("en-US");
        p.push_op_log_i18n("info", "Host saved: demo".into(), "主机已保存：demo".into());
        assert_eq!(p.op_log.last().map(|l| l.text.as_str()), Some("Host saved: demo"));
        assert!(!EasyDeploy::locale_is_zh());
        mock.set_locale("zh-TW");
        assert!(EasyDeploy::locale_is_zh());
    }

    #[test]
    fn path_history_is_deduped_and_trimmed() {
        let mut v: Vec<String> = vec!["/b".into(), " /a ".into(), "/b".into(), "".into(), "/c".into()];
        EasyDeploy::trim_history(&mut v, 2);
        assert_eq!(v, vec!["/b".to_owned(), "/a".to_owned()]);
        EasyDeploy::trim_history(&mut v, 0);
        assert!(v.is_empty());
    }

    /// Validates `dist/plugin.wasm` (built with `cargo build --release --target wasm32-wasip2`)
    /// as a WebAssembly component and checks that the plugin world's entry points are exported.
    /// Skipped when the artifact has not been built yet.
    #[test]
    fn dist_component_is_valid_and_exports_plugin_api() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/plugin.wasm");
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("skipping: {} does not exist yet", path.display());
            return;
        };
        let mut validator = wasmparser::Validator::new_with_features(wasmparser::WasmFeatures::default());
        validator.validate_all(&bytes).expect("dist/plugin.wasm must be a valid component");
        let mut funcs: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for payload in wasmparser::Parser::new(0).parse_all(&bytes) {
            if let wasmparser::Payload::ComponentExportSection(reader) = payload.expect("parse payload") {
                for export in reader {
                    let export = export.expect("component export");
                    let name = export.name.name.to_owned();
                    if matches!(export.kind, wasmparser::ComponentExternalKind::Func) {
                        funcs.push(name.clone());
                    }
                    names.push(name);
                }
            }
        }
        // World-level function exports of `openidea:plugin@1.25.0`.
        for expected in ["activate", "deactivate", "run", "render", "handle"] {
            assert!(funcs.iter().any(|f| f == expected), "component export `{expected}` missing; funcs={funcs:?}");
        }
        // The exported plugin interfaces.
        for expected in [
            "openidea:plugin/lifecycle@1.25.0",
            "openidea:plugin/commands@1.25.0",
            "openidea:plugin/event-handler@1.25.0",
            "openidea:plugin/view-provider@1.25.0",
        ] {
            assert!(names.iter().any(|n| n == expected), "component export `{expected}` missing; names={names:?}");
        }
    }
}

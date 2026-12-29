//! Deployment engine: transfer planning, job state machines and the shared
//! helpers used by the web panel for configuration, SFTP and diagnostics.
//!
//! Log lines and the step order mirror easy-deploy's `CommandUtil.executeUpload`
//! so that existing muscle memory and log searches keep working.

use crate::filter::{self, NameRegex};
use crate::localpath;
use crate::model::{
    Command, Config, LocalFileEntry, SshServer, UploadProfile, AUTH_PASSWORD,
};
use crate::sftp;
use crate::ssh_args::{self, AuthError, BuiltCommand, Purpose, Secrets};
use crate::{EasyDeploy, TICK_TIMER, VIEW_ID};
use openidea_plugin::{host, Error, Invocation, NotificationLevel};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

// ---------------------------------------------------------------------------
// Transfer progress constants
// ---------------------------------------------------------------------------

/// Files at least this large get their own SFTP/SCP step so the plugin can
/// poll the remote file size and print a live progress bar.
const LARGE_FILE_BYTES: u64 = 1024 * 1024;
/// Small files are batched into one SFTP step to keep connection overhead low.
const SFTP_BATCH_MAX_FILES: usize = 64;
const SFTP_BATCH_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Directory/regex uploads with more files than this skip per-file size probing.
const SIZE_PROBE_LIMIT: usize = 200;
/// One-shot remote size probes: delay after the previous probe, timeout.
const TRANSFER_POLL_INTERVAL_MS: u64 = 500;
const TRANSFER_POLL_FIRST_DELAY_MS: u64 = 150;
const TRANSFER_POLL_TIMEOUT_MS: u64 = 6000;
const PROGRESS_BAR_WIDTH: usize = 20;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Extra information the web panel needs to ask for a missing credential.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthPrompt {
    pub host_id: i32,
    /// Display name of the host that needs attention.
    pub host: String,
    /// `password`, `sshpass`, `multiple_passwords`, `key` or `proxy`.
    pub kind: String,
    pub auth_type: u8,
}

/// A user-facing operation error with a stable machine-readable code.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpError {
    pub message: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_capability: Option<String>,
}

impl OpError {
    pub fn msg(code: &str, message: impl Into<String>) -> Self {
        Self { message: message.into(), code: code.to_owned(), auth: None, missing_capability: None }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::msg("invalid", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::msg("not_found", message)
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({"message": self.message, "code": self.code}))
    }
}

impl From<OpError> for Error {
    fn from(e: OpError) -> Error {
        Error::Failed(e.message)
    }
}

/// Translates an OpenIDEA host error into an [`OpError`], with actionable
/// guidance for denied capabilities and missing programs.
pub fn host_error(context: &str, e: &Error) -> OpError {
    match e {
        // `fs.read` / `fs.write` grants are fixed in plugin.toml, so telling the
        // user to tick them in the settings page is misleading: a path outside
        // the declared directories can never be granted there.
        Error::Denied(cap) if cap.starts_with("fs.read:") || cap.starts_with("fs.write:") => OpError {
            message: format!(
                "缺少权限 {cap}。该路径超出插件声明的可读写范围（当前项目、插件目录以及 plugin.toml 中声明的 fs.read 目录，默认是用户目录 ~）。在 Windows 上授予可选的 process:powershell 权限后，上传和本地浏览可覆盖任意本地路径；也可以把目标目录加入 plugin.toml 的 fs.read 能力后重新打包安装。"
            ),
            code: "denied".to_owned(),
            auth: None,
            missing_capability: Some(cap.clone()),
        },
        Error::Denied(cap) => OpError {
            message: format!(
                "缺少权限 {cap}。请在 设置 → 插件 → Easy Deploy → 权限 中授权后重试。"
            ),
            code: "denied".to_owned(),
            auth: None,
            missing_capability: Some(cap.clone()),
        },
        Error::NotFound(m) => OpError::not_found(format!("{context}：未找到（{m}）")),
        Error::Invalid(m) => OpError::invalid(format!("{context}：{m}")),
        Error::Cancelled => OpError::msg("cancelled", format!("{context}：操作已取消")),
        Error::Stale => OpError::msg("stale", format!("{context}：内容已变化，请重试")),
        Error::Failed(m) => OpError::msg("failed", format!("{context}：{m}")),
    }
}

/// Maps an error from the local-filesystem fallback (`localfs`) to an
/// [`OpError`]; missing paths are reported as `not_found` like `fs.stat` does,
/// everything else as a failure with the helper's detail.
pub(crate) fn local_ps_error(context: &str, msg: &str, path: &str) -> OpError {
    let low = msg.to_ascii_lowercase();
    let missing = low.contains("does not exist")
        || low.contains("cannot find path")
        || low.contains("could not find")
        || low.contains("no such file")
        || msg.contains("找不到路径")
        || msg.contains("不存在")
        || msg.contains("无法找到");
    if missing {
        OpError::not_found(format!("{context}：路径不存在（{path}）"))
    } else {
        OpError::msg("failed", format!("{context}：[{path}] {msg}"))
    }
}

/// Turns an authentication failure into an [`OpError`] carrying a prompt.
pub fn auth_error(err: &AuthError, cfg: &Config) -> OpError {
    let host_id = match err {
        AuthError::PasswordMissing { host_id, .. }
        | AuthError::SshpassUnavailable { host_id, .. }
        | AuthError::EmptyKeyPath { host_id, .. }
        | AuthError::PassphraseProxyUnavailable { host_id, .. }
        | AuthError::PasswordProxyUnavailable { host_id, .. }
        | AuthError::ProxyMissing { host_id } => Some(*host_id),
        AuthError::MultiplePasswords | AuthError::ProxyCycle | AuthError::InvalidHostIdentity { .. } => None,
    };
    let server = host_id.and_then(|id| cfg.server(id));
    let host_name = server.map(|s| s.display_name()).unwrap_or_default();
    let (kind, message) = match err {
        AuthError::PasswordMissing { host, .. } => (
            "password",
            format!("主机 [{host}] 使用密码认证，但当前会话还没有输入密码。请输入密码后重试（密码只保存在本次会话的内存中，不会写入磁盘）。"),
        ),
        AuthError::SshpassUnavailable { host, .. } => (
            "sshpass",
            format!("主机 [{host}] 使用密码认证，但当前环境无法自动输入密码（未安装 sshpass 或未授予 process:sshpass 权限，且系统没有可用的 OpenSSH askpass）。请改用私钥认证、安装 sshpass，或打开交互式终端手动输入密码。"),
        ),
        AuthError::MultiplePasswords => (
            "multiple_passwords",
            "代理链中的主机使用了不同的密码；sshpass 一次只能提供一个密码。".to_owned(),
        ),
        AuthError::EmptyKeyPath { host, .. } => (
            "key",
            format!("主机 [{host}] 选择了私钥认证，但尚未配置私钥文件路径。"),
        ),
        AuthError::PassphraseProxyUnavailable { host, .. } => (
            "sshpass",
            format!("主机 [{host}] 使用带口令的私钥并经过代理链：为避免跳板机收到本机私钥口令，代理链下不会自动填充私钥口令。请在交互式终端中手动输入口令，或改用 ssh-agent / 无口令私钥。"),
        ),
        AuthError::PasswordProxyUnavailable { host, password_host, .. } => (
            "sshpass",
            format!("主机 [{host}] 的代理链同时包含密码认证（[{password_host}]）与私钥认证的主机：共享的密码自动输入可能被另一跳的密码提示接收（例如私钥被拒后回退到密码认证），因此混合认证的代理链不会自动填充密码。请在交互式终端中手动输入，或让链上所有主机使用同一种认证方式（全部密码且密码相同，或全部私钥 / ssh-agent）。"),
        ),
        AuthError::InvalidHostIdentity { host } => (
            "invalid_host",
            format!("主机 [{host}] 的地址或用户名不合法：不能以 `-` 开头，也不能包含空格或特殊字符。请检查主机配置。"),
        ),
        AuthError::ProxyMissing { host_id: id } => ("proxy", format!("代理主机 #{id} 不存在。")),
        AuthError::ProxyCycle => ("proxy", "主机代理链存在循环依赖，请检查代理（Proxy）配置。".to_owned()),
    };
    OpError {
        message,
        code: "auth".to_owned(),
        auth: host_id.map(|id| AuthPrompt {
            host_id: id,
            host: host_name,
            kind: kind.to_owned(),
            auth_type: server.map(|s| s.auth_type).unwrap_or(AUTH_PASSWORD),
        }),
        missing_capability: None,
    }
}

/// Resolves the secrets map used by the host editor's "test connection".
///
/// The form host usually carries the id of the host being edited, so a blank
/// password / passphrase would otherwise fall back to the saved / cached secret
/// hydrated for that host. That is only valid while the form still targets the
/// same endpoint as the saved host: when the address, port or user name
/// changed, the old secret belongs to a different server and must not be sent
/// there. In that case only credentials typed in the form are used, while jump
/// hosts keep their own session secrets.
pub(crate) fn adhoc_test_secrets(
    cached: &HashMap<i32, Secrets>,
    target: &SshServer,
    saved: Option<&SshServer>,
    password: Option<String>,
    passphrase: Option<String>,
) -> (HashMap<i32, Secrets>, bool) {
    let target_id = target.id;
    let identity_changed = saved.is_some_and(|saved| !saved.same_identity(target));
    let mut secrets = cached.clone();
    if identity_changed {
        secrets.remove(&target_id);
    }
    let mut sec = secrets.get(&target_id).cloned().unwrap_or_default();
    if let Some(pw) = password.filter(|p| !p.is_empty()) {
        sec.password = Some(pw);
    }
    if let Some(pp) = passphrase.filter(|p| !p.is_empty()) {
        sec.passphrase = Some(pp);
    }
    if !sec.is_empty() {
        secrets.insert(target_id, sec);
    }
    (secrets, identity_changed)
}

// ---------------------------------------------------------------------------
// Logs, jobs and steps
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogLine {
    pub seq: u64,
    pub ts: u64,
    /// `info`, `warn`, `error`, `out` (stdout) or `err` (stderr).
    pub level: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Pending,
    Running,
    Success,
    Failed,
    Cancelled,
    Skipped,
}

impl RunStatus {
    pub fn is_finished(self) -> bool {
        !matches!(self, RunStatus::Pending | RunStatus::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Pending => "pending",
            RunStatus::Running => "running",
            RunStatus::Success => "success",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::Skipped => "skipped",
        }
    }
}

/// What happens when a command step ends successfully.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Announce {
    /// Internal helper (for example `mkdir -p`): no announcement.
    None,
    /// A user command: notify on completion.
    Command,
    /// Pre-upload command of an upload profile.
    PreUpload,
    /// Post-upload command of an upload profile.
    PostUpload,
}

/// One file handled by a transfer step (used for progress reporting).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferFile {
    /// Display name (file name).
    pub name: String,
    /// Local absolute path as resolved for the upload.
    pub local: String,
    /// Remote file path (for scp directory targets this is the full remote
    /// file path even though the scp argument is a directory).
    pub remote: String,
    /// Local file size when it could be determined cheaply.
    pub size: Option<u64>,
}

/// One unit of work inside a job target, executed strictly in order.
#[derive(Clone, Debug)]
pub enum Step {
    Note { level: &'static str, text: String },
    Fail { message: String },
    /// A shell command run on this machine (e.g. a pre-deploy build step).
    Local { command: String, label: String },
    Exec { host_id: i32, command: String, label: String, expected: i32, announce: Announce },
    Sftp { host_id: i32, lines: Vec<String>, label: String, files: Vec<TransferFile> },
    Scp { host_id: i32, recursive: bool, sources: Vec<String>, target: String, label: String, files: Vec<TransferFile> },
}

impl Step {
    fn is_action(&self) -> bool {
        !matches!(self, Step::Note { .. } | Step::Fail { .. })
    }
}

fn note(level: &'static str, text: impl Into<String>) -> Step {
    Step::Note { level, text: text.into() }
}

fn info(text: impl Into<String>) -> Step {
    note("info", text)
}

fn warn(text: impl Into<String>) -> Step {
    note("warn", text)
}

fn fail(message: impl Into<String>) -> Step {
    Step::Fail { message: message.into() }
}

/// How a transfer step ended (or `Running` while it is in flight).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferOutcome {
    Running,
    Success,
    Failed,
    Cancelled,
}

/// Renders `n` bytes with binary units (`1.0 KB`, `43.2 MB`, ...).
pub fn format_bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let v = n as f64;
    if n < 1024 {
        format!("{n} B")
    } else if v < K * K {
        format!("{:.1} KB", v / K)
    } else if v < K * K * K {
        format!("{:.1} MB", v / (K * K))
    } else {
        format!("{:.2} GB", v / (K * K * K))
    }
}

fn format_elapsed(ms: u64) -> String {
    if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let secs = ms / 1000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// A fixed-width text progress bar, e.g. `[##########----------]`.
///
/// Pure ASCII is used on purpose: the Unicode block elements (`█` / `░`) are
/// rendered full-width or as tofu boxes by CJK font fallbacks in the IDE
/// webview on Chinese Windows, which breaks the bar's alignment.
pub fn progress_bar(percent: u32) -> String {
    let pct = percent.min(100) as usize;
    let filled = ((pct * PROGRESS_BAR_WIDTH + 50) / 100).min(PROGRESS_BAR_WIDTH);
    format!("{}{}", "#".repeat(filled), "-".repeat(PROGRESS_BAR_WIDTH - filled))
}

fn elide_name(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_owned();
    }
    let mut out: String = name.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Live progress of one SFTP/SCP transfer step.
///
/// For a single large file a one-shot `sftp ls -l` probe is started at a
/// short interval (connected OpenSSH `sftp` buffers stdout when it is not a
/// terminal, so the uploading process itself cannot report byte counts). For
/// batches the bar advances at step boundaries (batches are deliberately
/// small). Probing is best effort: failures just leave the bar at 0% until
/// the step finishes.
pub struct ActiveTransfer {
    pub host_id: i32,
    pub base: String,
    pub files: Vec<TransferFile>,
    pub total_bytes: u64,
    pub all_sized: bool,
    /// True for a single known-size file whose remote size can be polled.
    pub live: bool,
    pub remote: String,
    pub expected: u64,
    pub remote_bytes: u64,
    pub started_ms: u64,
    /// Last 5% block written as a progress log line (0..=19).
    pub last_block: i32,
    pub poller: Option<host::Child>,
    pub poller_out: String,
    pub poller_err: String,
    pub poll_next_ms: u64,
    pub poll_started_ms: u64,
    pub poll_failures: u32,
    pub poller_dead: bool,
    /// First remote size observed by a probe. When overwriting an existing
    /// file the probe may see the old size before the upload truncates it;
    /// treating the first value as a baseline avoids a bogus 99% jump.
    pub baseline_known: bool,
    pub baseline_size: Option<u64>,
}

impl ActiveTransfer {
    fn from_files(host_id: i32, base: &str, files: Vec<TransferFile>, now_ms: u64) -> Option<Self> {
        if files.is_empty() {
            return None;
        }
        let all_sized = files.iter().all(|f| f.size.is_some());
        let total_bytes: u64 = files.iter().filter_map(|f| f.size).sum();
        let single = files.len() == 1;
        let live = single
            && files[0].size.is_some_and(|s| s >= LARGE_FILE_BYTES)
            && !files[0].remote.is_empty()
            && !files[0].remote.ends_with('/');
        let remote = if single { files[0].remote.clone() } else { String::new() };
        let expected = if single { files[0].size.unwrap_or(0) } else { 0 };
        Some(Self {
            host_id,
            base: base.to_owned(),
            files,
            total_bytes,
            all_sized,
            live,
            remote,
            expected,
            remote_bytes: 0,
            started_ms: now_ms,
            last_block: 0,
            poller: None,
            poller_out: String::new(),
            poller_err: String::new(),
            poll_next_ms: now_ms + TRANSFER_POLL_FIRST_DELAY_MS,
            poll_started_ms: now_ms,
            poll_failures: 0,
            poller_dead: !live,
            baseline_known: false,
            baseline_size: None,
        })
    }

    fn stop_poller(&mut self) {
        if let Some(p) = self.poller.take() {
            let _ = p.kill();
        }
    }

    fn done_bytes(&self) -> u64 {
        if self.live {
            self.remote_bytes.min(self.total_bytes)
        } else {
            0
        }
    }

    fn current_percent(&self) -> u32 {
        if self.live && self.total_bytes > 0 {
            ((self.remote_bytes.min(self.total_bytes) * 100) / self.total_bytes).min(99) as u32
        } else {
            0
        }
    }

    /// Progress inside the current step in permille (0..=999).
    fn permille(&self) -> u32 {
        if self.live && self.total_bytes > 0 {
            ((self.remote_bytes.min(self.total_bytes) * 1000) / self.total_bytes).min(999) as u32
        } else {
            0
        }
    }

    fn elapsed_ms(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.started_ms)
    }

    fn speed_text(&self, now_ms: u64) -> String {
        let elapsed = self.elapsed_ms(now_ms);
        let done = self.done_bytes();
        if elapsed < 300 || done == 0 {
            return String::new();
        }
        format!("{}/s", format_bytes(done.saturating_mul(1000) / elapsed.max(1)))
    }

    /// Short text used as `activeLabel` in the task row.
    fn short_label(&self, now_ms: u64) -> String {
        let pct = self.current_percent();
        if self.live && self.total_bytes > 0 {
            let speed = self.speed_text(now_ms);
            let mut text = format!(
                "{} · {}% · {} / {}",
                self.base,
                pct,
                format_bytes(self.done_bytes()),
                format_bytes(self.total_bytes)
            );
            if !speed.is_empty() {
                text.push_str(" · ");
                text.push_str(&speed);
            }
            text
        } else if self.files.len() > 1 {
            format!("{} · {}% · 0/{} 个文件", self.base, pct, self.files.len())
        } else {
            format!("{} · 上传中", self.base)
        }
    }

    /// Text progress bar written to the task log (and mirrored to the Run
    /// console for run configurations).
    fn bar_line(&self, now_ms: u64, outcome: TransferOutcome) -> String {
        let pct = match outcome {
            TransferOutcome::Success => 100,
            _ => self.current_percent(),
        };
        let elapsed = self.elapsed_ms(now_ms);
        let mut parts: Vec<String> = Vec::new();
        parts.push(format!("[{}] {}%", progress_bar(pct), pct));
        if self.files.len() > 1 {
            let done_files = match outcome {
                TransferOutcome::Success => self.files.len(),
                _ => 0,
            };
            parts.push(format!("{}/{} 个文件", done_files, self.files.len()));
        }
        if self.total_bytes > 0 && self.all_sized {
            let done = match outcome {
                TransferOutcome::Success => self.total_bytes,
                _ => self.done_bytes(),
            };
            parts.push(format!("{} / {}", format_bytes(done), format_bytes(self.total_bytes)));
        }
        if self.files.len() == 1 {
            parts.push(elide_name(&self.files[0].name, 48));
        }
        match outcome {
            TransferOutcome::Running => {
                let speed = self.speed_text(now_ms);
                if !speed.is_empty() {
                    parts.push(speed);
                }
            }
            TransferOutcome::Success => parts.push(format!("用时 {}", format_elapsed(elapsed))),
            TransferOutcome::Failed => parts.push("失败".to_owned()),
            TransferOutcome::Cancelled => parts.push("已取消".to_owned()),
        }
        parts.join(" · ")
    }
}

pub struct ActiveStep {
    pub step: Step,
    pub label: String,
    pub child: host::Child,
    pub stdout: String,
    pub stderr: String,
    pub started: u64,
    pub transfer: Option<ActiveTransfer>,
}

impl ActiveStep {
    fn progress_permille(&self) -> u32 {
        self.transfer.as_ref().map(|t| t.permille()).unwrap_or(0)
    }

    /// Kills the step process and any in-flight progress probe.
    fn kill(&self) {
        let _ = self.child.kill();
        if let Some(tr) = self.transfer.as_ref() {
            if let Some(p) = tr.poller.as_ref() {
                let _ = p.kill();
            }
        }
    }
}

pub struct JobTarget {
    pub id: i32,
    pub host_id: i32,
    pub host_label: String,
    /// Tags of the target host (empty for synthetic local targets or
    /// untagged hosts), so the panel can draw colored tag badges next to it.
    pub host_tags: Vec<String>,
    pub profile_id: Option<i32>,
    pub name: String,
    pub status: RunStatus,
    /// True for the synthetic "pre-deploy tasks" target: while it is unfinished
    /// no other target of the job may start (and if it fails, the rest are
    /// skipped).
    pub prelude: bool,
    pub steps: VecDeque<Step>,
    pub total_steps: usize,
    pub done_steps: usize,
    pub percent: u32,
    pub error: Option<String>,
    pub logs: Vec<LogLine>,
    pub log_sent: usize,
    pub started: Option<u64>,
    pub finished: Option<u64>,
    pub active: Option<ActiveStep>,
    pub active_label: Option<String>,
}

impl JobTarget {
    pub fn new(id: i32, host_id: i32, host_label: String, profile_id: Option<i32>, name: String, steps: Vec<Step>) -> Self {
        let total = steps.iter().filter(|s| s.is_action()).count();
        Self {
            id,
            host_id,
            host_label,
            host_tags: Vec::new(),
            profile_id,
            name,
            status: RunStatus::Pending,
            prelude: false,
            steps: VecDeque::from(steps),
            total_steps: total,
            done_steps: 0,
            percent: 0,
            error: None,
            logs: Vec::new(),
            log_sent: 0,
            started: None,
            finished: None,
            active: None,
            active_label: None,
        }
    }

    /// Placeholder used while a target is temporarily moved out of its job.
    fn placeholder() -> Self {
        Self {
            id: 0,
            host_id: 0,
            host_label: String::new(),
            host_tags: Vec::new(),
            profile_id: None,
            name: String::new(),
            status: RunStatus::Pending,
            prelude: false,
            steps: VecDeque::new(),
            total_steps: 0,
            done_steps: 0,
            percent: 0,
            error: None,
            logs: Vec::new(),
            log_sent: 0,
            started: None,
            finished: None,
            active: None,
            active_label: None,
        }
    }

    /// Percent for the task including `step_permille` (0..=999) of the step
    /// currently in flight; finished tasks are 100, running tasks stay below
    /// 99 until their last step ends.
    fn percent_with_permille(&self, step_permille: u32) -> u32 {
        if self.status == RunStatus::Success {
            return 100;
        }
        if self.total_steps == 0 {
            return 0;
        }
        let step_permille = step_permille.min(999) as u64;
        let permille = self.done_steps as u64 * 1000 + step_permille;
        let denom = self.total_steps as u64 * 10;
        ((permille / denom) as u32).min(99)
    }

    fn percent_with_step(&self, active: Option<&ActiveStep>) -> u32 {
        let step_permille = active.map(|a| a.progress_permille()).unwrap_or(0);
        self.percent_with_permille(step_permille)
    }

    fn recompute_percent(&mut self) {
        let percent = self.percent_with_step(self.active.as_ref());
        self.percent = percent;
    }
}

pub struct Job {
    pub id: i32,
    /// `upload`, `sftp-upload`, `command` or `deploy`.
    pub kind: &'static str,
    pub title: String,
    pub group: Option<String>,
    pub parallel: bool,
    pub targets: Vec<JobTarget>,
    pub status: RunStatus,
    pub created: u64,
    pub started: Option<u64>,
    pub finished: Option<u64>,
    pub cancel: bool,
    pub max_parallel: usize,
    pub done_sent: bool,
    /// Run configurations mirror every log line to this file so the IDE Run
    /// console (or any tailer) can follow the job; `None` for panel jobs.
    pub run_log_path: Option<String>,
    /// Written with `0` or `1` when a run-configuration job finishes.
    pub run_done_path: Option<String>,
}

impl Job {
    pub fn new(kind: &'static str, title: String, group: Option<String>, parallel: bool, targets: Vec<JobTarget>, max_parallel: usize) -> Self {
        Self {
            id: 0,
            kind,
            title,
            group,
            parallel,
            targets,
            status: RunStatus::Running,
            created: localpath::now_unix(),
            started: None,
            finished: None,
            cancel: false,
            max_parallel: max_parallel.max(1),
            done_sent: false,
            run_log_path: None,
            run_done_path: None,
        }
    }

    fn placeholder() -> Self {
        Self {
            id: 0,
            kind: "upload",
            title: String::new(),
            group: None,
            parallel: false,
            targets: Vec::new(),
            status: RunStatus::Pending,
            created: 0,
            started: None,
            finished: None,
            cancel: false,
            max_parallel: 1,
            done_sent: true,
            run_log_path: None,
            run_done_path: None,
        }
    }
}

#[derive(Default)]
pub struct Jobs {
    pub next_id: i32,
    pub list: Vec<Job>,
}

impl Jobs {
    pub fn next(&mut self) -> i32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn get(&self, id: i32) -> Option<&Job> {
        self.list.iter().find(|j| j.id == id)
    }

    pub fn has_running(&self) -> bool {
        self.list.iter().any(|j| j.status == RunStatus::Running)
    }
}

impl Jobs {
    /// Removes a finished job from the list so the panel can release its log
    /// lines. Running / pending jobs cannot be closed. Returns `Ok(true)` when
    /// a job was removed, `Ok(false)` when it was already gone.
    pub fn close_finished(&mut self, id: i32) -> Result<bool, &'static str> {
        let Some(job) = self.list.iter().find(|j| j.id == id) else { return Ok(false) };
        if !job.status.is_finished() {
            return Err("running");
        }
        self.list.retain(|j| j.id != id);
        Ok(true)
    }
}

pub fn job_summary(job: &Job) -> Value {
    let targets: Vec<Value> = job
        .targets
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "hostId": t.host_id,
                "host": t.host_label,
                "hostTags": t.host_tags,
                "profileId": t.profile_id,
                "name": t.name,
                "status": t.status,
                "percent": t.percent,
                "doneSteps": t.done_steps,
                "totalSteps": t.total_steps,
                "error": t.error,
                "lineCount": t.logs.len(),
                "activeLabel": t.active_label,
            })
        })
        .collect();
    json!({
        "id": job.id,
        "kind": job.kind,
        "title": job.title,
        "group": job.group,
        "parallel": job.parallel,
        "status": job.status,
        "createdAt": job.created,
        "startedAt": job.started,
        "finishedAt": job.finished,
        "cancelRequested": job.cancel,
        "targets": targets,
    })
}

/// Complete job with every log line (used by the job detail view).
pub fn job_detail(job: &Job) -> Value {
    let mut v = job_summary(job);
    let targets: Vec<Value> = job
        .targets
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "hostId": t.host_id,
                "host": t.host_label,
                "hostTags": t.host_tags,
                "name": t.name,
                "status": t.status,
                "percent": t.percent,
                "error": t.error,
                "activeLabel": t.active_label,
                "logs": t.logs,
            })
        })
        .collect();
    v["targetLogs"] = json!(targets);
    v
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Converts a built SSH command into a host process command.
pub fn to_host_command(b: &BuiltCommand) -> host::Command {
    let mut c = host::Command::new(&b.program);
    c.args = b.args.clone();
    c.env = b.env.clone();
    c
}

/// Splits off complete lines from `buf`, leaving the trailing partial line.
pub fn drain_complete_lines(buf: &mut String) -> Vec<String> {
    let mut lines = Vec::new();
    loop {
        let Some(pos) = buf.find('\n') else { break };
        let line: String = buf.drain(..=pos).collect();
        let line = line.trim_end_matches('\n').trim_end_matches('\r').to_owned();
        lines.push(line);
    }
    lines
}

/// Splits every remaining line (including a last one without a newline).
/// Lines sftp prints in stdin mode that are not failures: echoed batch commands
/// (`sftp> ...`), the connection banner and best-effort `-mkdir` results.
fn sftp_noise(sftp_step: bool, stream: &str, line: &str) -> bool {
    if !sftp_step {
        return false;
    }
    let t = line.trim();
    if stream == "out" {
        return t.starts_with("sftp> ");
    }
    t.starts_with("Connected to ") || (t.starts_with("remote mkdir ") && t.ends_with(": Failure"))
}

pub fn drain_all_lines(buf: &mut String) -> Vec<String> {
    let mut lines = drain_complete_lines(buf);
    let rest = buf.trim_end_matches('\r').trim_end();
    if !rest.is_empty() {
        lines.push(rest.to_owned());
    }
    buf.clear();
    lines
}

/// Splits an argument vector into chunks so that no single `scp` invocation
/// gets too long.
pub fn chunk_scp_sources(sources: Vec<String>) -> Vec<Vec<String>> {
    const MAX_BYTES: usize = 24_000;
    let mut chunks = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut bytes = 0usize;
    for s in sources {
        if !cur.is_empty() && bytes + s.len() + 1 > MAX_BYTES {
            chunks.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        bytes += s.len() + 1;
        cur.push(s);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// `sftp` batch line that creates `path` and ignores an existing directory.
fn cmd_mkdir_ignore(path: &str) -> String {
    format!("-mkdir {}\n", sftp::sftp_quote(path))
}

/// `-mkdir` lines for every ancestor of `remote_dir` (top-down, without the
/// root itself).
pub fn mkdir_chain(remote_dir: &str) -> Vec<String> {
    let d = sftp::normalize_remote(remote_dir);
    let mut lines = Vec::new();
    if d == "/" || d == "." || d == "~" {
        return lines;
    }
    if let Some(rest) = d.strip_prefix('/') {
        let mut cur = String::new();
        for part in rest.split('/').filter(|p| !p.is_empty()) {
            cur.push('/');
            cur.push_str(part);
            lines.push(cur.clone());
        }
    } else {
        let mut cur = String::new();
        for part in d.split('/').filter(|p| !p.is_empty()) {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(part);
            lines.push(cur.clone());
        }
    }
    lines
}

#[derive(Clone, Copy, Debug)]
pub struct StatInfo {
    pub kind: openidea_plugin::FileKind,
    pub size: u64,
    pub modified: Option<u64>,
}

/// A local directory entry sent to the web panel.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<u64>,
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

fn mkdir_step(host_id: i32, dir: &str) -> Step {
    Step::Exec {
        host_id,
        command: format!("mkdir -p {}", localpath::shell_quote(dir)),
        label: "mkdir".to_owned(),
        expected: 0,
        announce: Announce::None,
    }
}

/// Steps that copy one local file to `remote_file`. When `ensure_dir` is set
/// the destination directory is created first (`-mkdir` never fails in sftp
/// batch mode and `mkdir -p` is idempotent for scp).
fn transfer_file_steps(
    server: &SshServer,
    local_abs: &str,
    remote_file: &str,
    ensure_dir: Option<&str>,
    mode_scp: bool,
    size: Option<u64>,
) -> Vec<Step> {
    let tf = TransferFile {
        name: localpath::file_name(local_abs),
        local: local_abs.to_owned(),
        remote: remote_file.to_owned(),
        size,
    };
    if mode_scp {
        let mut v = Vec::new();
        if let Some(dir) = ensure_dir {
            v.push(mkdir_step(server.id, dir));
        }
        v.push(Step::Scp {
            host_id: server.id,
            recursive: false,
            sources: vec![localpath::to_forward_slashes(local_abs)],
            target: remote_file.to_owned(),
            label: "SCP transfer".to_owned(),
            files: vec![tf],
        });
        v
    } else {
        let mut lines = Vec::new();
        if let Some(dir) = ensure_dir {
            lines.push(cmd_mkdir_ignore(dir));
        }
        lines.push(sftp::cmd_put(&localpath::to_forward_slashes(local_abs), remote_file));
        vec![Step::Sftp { host_id: server.id, lines, label: "SFTP transfer".to_owned(), files: vec![tf] }]
    }
}

/// Groups SFTP files into steps: large files (>= 1 MiB) get a step of their
/// own so the progress bar can poll their remote size; small files are
/// batched to keep SSH connection overhead low.
fn group_sftp_files(files: Vec<TransferFile>) -> Vec<Vec<TransferFile>> {
    let mut groups: Vec<Vec<TransferFile>> = Vec::new();
    let mut cur: Vec<TransferFile> = Vec::new();
    let mut cur_bytes = 0u64;
    for f in files {
        let fbytes = f.size.unwrap_or(0);
        if fbytes >= LARGE_FILE_BYTES {
            if !cur.is_empty() {
                groups.push(std::mem::take(&mut cur));
                cur_bytes = 0;
            }
            groups.push(vec![f]);
            continue;
        }
        if !cur.is_empty() && (cur.len() >= SFTP_BATCH_MAX_FILES || cur_bytes + fbytes > SFTP_BATCH_MAX_BYTES) {
            groups.push(std::mem::take(&mut cur));
            cur_bytes = 0;
        }
        cur_bytes = cur_bytes.saturating_add(fbytes);
        cur.push(f);
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    groups
}

/// Builds SFTP steps for `files`; `mkdir_lines` (when non-empty) are put at
/// the front of the first step, preserving the original "create all
/// directories before the first put" ordering.
fn emit_sftp_steps(server_id: i32, files: Vec<TransferFile>, mkdir_lines: Vec<String>) -> Vec<Step> {
    let groups = group_sftp_files(files);
    let mut steps = Vec::new();
    let mut pending_dirs = mkdir_lines;
    if groups.is_empty() {
        if !pending_dirs.is_empty() {
            steps.push(Step::Sftp {
                host_id: server_id,
                lines: pending_dirs,
                label: "SFTP transfer".to_owned(),
                files: Vec::new(),
            });
        }
        return steps;
    }
    for group in groups {
        let mut lines = std::mem::take(&mut pending_dirs);
        for f in &group {
            lines.push(sftp::cmd_put(&localpath::to_forward_slashes(&f.local), &f.remote));
        }
        steps.push(Step::Sftp {
            host_id: server_id,
            lines,
            label: "SFTP transfer".to_owned(),
            files: group,
        });
    }
    steps
}

/// Splits `(scp source argument, TransferFile)` pairs so that no single `scp`
/// invocation gets an argument vector that is too long.
fn chunk_scp_entries(entries: Vec<(String, TransferFile)>) -> Vec<Vec<(String, TransferFile)>> {
    const MAX_BYTES: usize = 24_000;
    let mut chunks = Vec::new();
    let mut cur: Vec<(String, TransferFile)> = Vec::new();
    let mut bytes = 0usize;
    for (src, tf) in entries {
        let len = src.len() + 1;
        if !cur.is_empty() && bytes + len > MAX_BYTES {
            chunks.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        bytes += len;
        cur.push((src, tf));
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

impl EasyDeploy {
    /// Resolves a user-entered local path: `~` stays as-is, absolute paths are
    /// normalized and relative paths are resolved against the open project.
    pub fn resolve_local(&self, ctx: &Invocation, raw: &str) -> String {
        let t = raw.trim();
        if t.is_empty() {
            return String::new();
        }
        if t == "~" || t.starts_with("~/") || t.starts_with("~\\") {
            return t.replace('\\', "/");
        }
        if localpath::is_absolute(t) {
            return localpath::normalize(t);
        }
        match self.project_root_of(ctx) {
            Some(root) => localpath::normalize(&localpath::join(&root, t)),
            None => localpath::normalize(t),
        }
    }

    pub fn project_root_of(&self, ctx: &Invocation) -> Option<String> {
        let p = ctx.project()?;
        p.root().ok()
    }

    /// Metadata of a local path. Paths inside the open project go through the
    /// project API; everything else uses the (optional) `fs.read` grant.
    pub fn local_stat(&self, ctx: &Invocation, abs: &str) -> Result<StatInfo, OpError> {
        if let (Some(root), Some(p)) = (self.project_root_of(ctx), ctx.project()) {
            if let Some(rel) = localpath::relative_to(abs, &root) {
                if rel.is_empty() {
                    return Ok(StatInfo { kind: openidea_plugin::FileKind::Directory, size: 0, modified: None });
                }
                return match p.stat(&rel) {
                    Ok(st) => Ok(StatInfo { kind: st.kind, size: st.size, modified: st.modified }),
                    Err(Error::NotFound(_)) => Err(OpError::not_found(format!("路径不存在：{abs}"))),
                    Err(e) => Err(host_error("无法读取路径信息", &e)),
                };
            }
        }
        match host::fs::stat(abs) {
            Ok(st) => Ok(StatInfo { kind: st.kind, size: st.size, modified: st.modified }),
            Err(Error::NotFound(_)) => Err(OpError::not_found(format!("路径不存在或无法访问：{abs}"))),
            // Outside the manifest's `fs.read` grants (for example a Downloads
            // folder relocated to another drive, which `~/Downloads` does not
            // cover): use the local helper when the user granted the optional
            // process:powershell capability.
            Err(Error::Denied(_)) if self.can_run_powershell() => match crate::localfs::stat(abs) {
                Ok(e) => Ok(StatInfo { kind: e.kind, size: e.size, modified: e.modified }),
                Err(msg) => Err(local_ps_error("无法读取路径信息", &msg, abs)),
            },
            Err(e) => Err(host_error(&format!("无法读取路径信息 [{abs}]"), &e)),
        }
    }

    /// Recursively lists files and sub-directories under `dir_abs`. Entries
    /// are `(absolute, relative-with-forward-slashes)`.
    pub fn walk_local_dir(&self, dir_abs: &str) -> Result<(Vec<(String, String)>, Vec<String>), OpError> {
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        let mut stack: Vec<(String, String)> = vec![(dir_abs.to_owned(), String::new())];
        while let Some((dir, rel_base)) = stack.pop() {
            let mut entries = match host::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(Error::Denied(_)) if self.can_run_powershell() => {
                    return match crate::localfs::walk(dir_abs) {
                        Ok(w) => Ok((w.files, w.dirs)),
                        Err(msg) => Err(local_ps_error("无法读取目录", &msg, dir_abs)),
                    };
                }
                Err(e) => return Err(host_error(&format!("无法读取目录 [{dir}]"), &e)),
            };
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for e in entries {
                let abs = localpath::join(&dir, &e.name);
                let rel = if rel_base.is_empty() { e.name.clone() } else { format!("{rel_base}/{}", e.name) };
                match e.kind {
                    openidea_plugin::FileKind::Directory => {
                        dirs.push(rel.clone());
                        stack.push((abs, rel));
                    }
                    _ => files.push((abs, rel)),
                }
            }
        }
        files.sort_by(|a, b| a.1.cmp(&b.1));
        dirs.sort();
        Ok((files, dirs))
    }

    /// Like [`walk_local_dir`] but falls back to the project file index when
    /// the directory cannot be read directly (for example a workspace folder
    /// outside the `fs.read` grants).
    pub fn walk_dir_files(&self, ctx: &Invocation, dir_abs: &str) -> Result<(Vec<(String, String)>, Vec<String>), OpError> {
        match self.walk_local_dir(dir_abs) {
            Ok(v) => Ok(v),
            Err(err) => {
                if let (Some(root), Some(p)) = (self.project_root_of(ctx), ctx.project()) {
                    if let Some(rel) = localpath::relative_to(dir_abs, &root) {
                        let glob = if rel.is_empty() { "**/*".to_owned() } else { format!("{rel}/**/*") };
                        if let Ok(mut found) = p.find_files(&glob, 5000) {
                            found.sort();
                            let mut files = Vec::new();
                            for abs in found {
                                let abs = localpath::normalize(&abs);
                                if let Some(r) = localpath::relative_to(&abs, dir_abs) {
                                    if r.is_empty() {
                                        continue;
                                    }
                                    files.push((abs, r));
                                }
                            }
                            return Ok((files, Vec::new()));
                        }
                    }
                }
                Err(err)
            }
        }
    }

    /// Builds the transfer steps of an upload profile, closely following
    /// easy-deploy's `CommandUtil.executeUpload`.
    pub fn upload_steps(&self, ctx: &Invocation, server: &SshServer, profile: &UploadProfile) -> Vec<Step> {
        let mut steps: Vec<Step> = Vec::new();
        let upload_dir = {
            let location = profile.location.trim();
            (!location.is_empty()).then_some(location)
        };
        // Pre-upload command (synchronous, aborts the upload when it fails).
        if let Some(pre_id) = profile.pre_command_id {
            match self.cfg.command(pre_id) {
                Some(cmd) => {
                    let dir = if profile.pre_uses_upload_path(cmd) { upload_dir } else { None };
                    let line = cmd.generate_cmd_line(dir);
                    steps.push(Step::Exec {
                        host_id: server.id,
                        command: line,
                        label: "pre-upload".to_owned(),
                        expected: server.success_command_exit_code,
                        announce: Announce::PreUpload,
                    });
                }
                None => {
                    let msg = format!("Pre-upload command #{pre_id} does not exist");
                    steps.push(note("error", &msg));
                    steps.push(fail(msg));
                    return steps;
                }
            }
        }
        let mode = if self.settings.is_scp() { "SCP" } else { "SFTP" };
        steps.push(info(format!("Transfer in {mode} mode")));
        let entries = profile.file_entries();
        if entries.is_empty() {
            steps.push(warn("No local files or directories are configured in this upload profile."));
        } else {
            steps.extend(self.plan_transfer(ctx, server, &profile.location, &entries, &profile.exclude));
        }
        // Post-upload command (asynchronous in easy-deploy; here it simply runs
        // after the transfer finished successfully).
        if let Some(post_id) = profile.effective_post_command_id() {
            match self.cfg.command(post_id) {
                Some(cmd) => {
                    let dir = if profile.post_uses_upload_path(cmd) { upload_dir } else { None };
                    let line = cmd.generate_cmd_line(dir);
                    steps.push(Step::Exec {
                        host_id: server.id,
                        command: line,
                        label: "post-upload".to_owned(),
                        expected: server.success_command_exit_code,
                        announce: Announce::PostUpload,
                    });
                }
                None => {
                    let msg = format!("Post-upload command #{post_id} does not exist");
                    steps.push(note("error", &msg));
                    steps.push(fail(msg));
                }
            }
        }
        steps
    }

    /// Plans the upload of `entries` into `location_raw` on `server`.
    pub fn plan_transfer(
        &self,
        ctx: &Invocation,
        server: &SshServer,
        location_raw: &str,
        entries: &[LocalFileEntry],
        exclude: &str,
    ) -> Vec<Step> {
        let mut steps: Vec<Step> = Vec::new();
        let location = if location_raw.trim().is_empty() {
            "/".to_owned()
        } else {
            sftp::normalize_remote(location_raw.trim())
        };
        let mode_scp = self.settings.is_scp();
        let exts = filter::exclude_extensions(exclude);

        for entry in entries {
            if entry.use_regex {
                self.plan_regex_entry(ctx, server, &location, entry, mode_scp, &mut steps);
                continue;
            }
            let abs = self.resolve_local(ctx, &entry.path);
            if abs.is_empty() {
                steps.push(fail("Empty local path in upload profile"));
                continue;
            }
            // A path outside the fs.read grants cannot be inspected here, but
            // the sftp/scp child processes read local files themselves and are
            // not limited by fs.read: hand a plain file path over directly.
            let st = match self.local_stat(ctx, &abs) {
                Ok(st) => Some(st),
                Err(e) if e.code == "denied" && !self.can_run_powershell() => {
                    let mode = if mode_scp { "SCP" } else { "SFTP" };
                    steps.push(warn(format!(
                        "无法预读 [{abs}] 的本地信息（缺少 fs.read），将路径直接交给 {mode} 作为文件读取并上传；若它是目录，请在 Windows 上授予 process:powershell 权限。"
                    )));
                    None
                }
                Err(e) => {
                    steps.push(note("error", format!("Upload [{}] failed: {}", entry.path, e.message)));
                    steps.push(fail(format!("无法上传 [{}]：{}", entry.path, e.message)));
                    continue;
                }
            };
            let is_dir = st.as_ref().is_some_and(|s| s.kind == openidea_plugin::FileKind::Directory);
            if is_dir {
                let name = localpath::file_name(&abs);
                if name.is_empty() {
                    steps.push(fail(format!("不能直接上传根目录：{abs}")));
                    continue;
                }
                let remote_dir = sftp::remote_join(&location, &name);
                steps.push(info(format!("Upload [{abs}] to [{remote_dir}]")));
                match self.walk_dir_files(ctx, &abs) {
                    Ok((files, sub_dirs)) => {
                        let mut kept: Vec<(String, String)> = Vec::new();
                        for (fabs, rel) in files {
                            let fname = localpath::file_name(&fabs);
                            if let Some(ext) = filter::excluded_extension(&fname, &exts) {
                                steps.push(info(format!("[{fabs}] excluded by 'exts' (.{ext})")));
                                continue;
                            }
                            kept.push((fabs, rel));
                        }
                        // Per-file size probing is cheap for ordinary folders;
                        // very large trees skip it (progress falls back to file
                        // counts so planning stays fast).
                        let probe_sizes = kept.len() <= SIZE_PROBE_LIMIT;
                        let metas: Vec<TransferFile> = kept
                            .iter()
                            .map(|(fabs, rel)| {
                                let remote_file = sftp::remote_join(&remote_dir, rel);
                                let size = if probe_sizes {
                                    self.local_stat(ctx, fabs).ok().map(|s| s.size)
                                } else {
                                    None
                                };
                                TransferFile {
                                    name: localpath::file_name(fabs),
                                    local: fabs.clone(),
                                    remote: remote_file,
                                    size,
                                }
                            })
                            .collect();
                        if mode_scp {
                            let mut all_dirs: Vec<String> = vec![remote_dir.clone()];
                            for d in &sub_dirs {
                                all_dirs.push(sftp::remote_join(&remote_dir, d));
                            }
                            let quoted: Vec<String> = all_dirs.iter().map(|d| localpath::shell_quote(d)).collect();
                            steps.push(Step::Exec {
                                host_id: server.id,
                                command: format!("mkdir -p {}", quoted.join(" ")),
                                label: "mkdir".to_owned(),
                                expected: 0,
                                announce: Announce::None,
                            });
                            let mut groups: BTreeMap<String, Vec<(String, TransferFile)>> = BTreeMap::new();
                            for tf in metas {
                                let parent = sftp::remote_parent(&tf.remote).unwrap_or_else(|| remote_dir.clone());
                                groups
                                    .entry(parent)
                                    .or_default()
                                    .push((localpath::to_forward_slashes(&tf.local), tf));
                            }
                            for (dir, items) in groups {
                                let target = format!("{}/", dir.trim_end_matches('/'));
                                for chunk in chunk_scp_entries(items) {
                                    let sources: Vec<String> = chunk.iter().map(|(s, _)| s.clone()).collect();
                                    let files: Vec<TransferFile> = chunk.into_iter().map(|(_, f)| f).collect();
                                    steps.push(Step::Scp {
                                        host_id: server.id,
                                        recursive: false,
                                        sources,
                                        target: target.clone(),
                                        label: "SCP transfer".to_owned(),
                                        files,
                                    });
                                }
                            }
                        } else {
                            let mut lines: Vec<String> = Vec::new();
                            let mut created: HashSet<String> = HashSet::new();
                            let mut ensure_chain = |dir: &str, lines: &mut Vec<String>| {
                                for d in mkdir_chain(dir) {
                                    if created.insert(d.clone()) {
                                        lines.push(cmd_mkdir_ignore(&d));
                                    }
                                }
                            };
                            ensure_chain(&remote_dir, &mut lines);
                            for d in &sub_dirs {
                                ensure_chain(&sftp::remote_join(&remote_dir, d), &mut lines);
                            }
                            steps.extend(emit_sftp_steps(server.id, metas, lines));
                        }
                    }
                    Err(e) => {
                        // The directory cannot be listed (its `fs.read` grant may be
                        // missing): fall back to one recursive copy.
                        steps.push(warn(format!(
                            "Cannot list [{abs}] ({}); uploading the directory as a whole.",
                            e.message
                        )));
                        let tf = TransferFile {
                            name: localpath::file_name(&abs),
                            local: abs.clone(),
                            remote: location.clone(),
                            size: None,
                        };
                        if mode_scp {
                            steps.push(mkdir_step(server.id, &location));
                            steps.push(Step::Scp {
                                host_id: server.id,
                                recursive: true,
                                sources: vec![localpath::to_forward_slashes(&abs)],
                                target: format!("{}/", location.trim_end_matches('/')),
                                label: "SCP transfer".to_owned(),
                                files: vec![tf],
                            });
                        } else {
                            steps.push(Step::Sftp {
                                host_id: server.id,
                                lines: vec![cmd_mkdir_ignore(&location), sftp::cmd_put_r(&localpath::to_forward_slashes(&abs), &location)],
                                label: "SFTP transfer".to_owned(),
                                files: vec![tf],
                            });
                        }
                    }
                }
            } else {
                let name = localpath::file_name(&abs);
                let remote = sftp::remote_join(&location, &name);
                steps.push(info(format!("Upload [{abs}] to [{remote}]")));
                let size = st.as_ref().map(|s| s.size);
                steps.extend(transfer_file_steps(server, &abs, &remote, Some(&location), mode_scp, size));
            }
        }
        steps
    }

    fn plan_regex_entry(
        &self,
        ctx: &Invocation,
        server: &SshServer,
        location: &str,
        entry: &LocalFileEntry,
        mode_scp: bool,
        steps: &mut Vec<Step>,
    ) {
        let raw = entry.path.trim();
        let pattern = localpath::file_name(raw);
        let parent_raw = localpath::parent(raw).unwrap_or_default();
        let parent_display = if parent_raw.is_empty() { ".".to_owned() } else { parent_raw.clone() };
        steps.push(info(format!("Upload [{parent_display}] to [{location}], regex: true")));
        let regex = match NameRegex::new(&pattern) {
            Ok(r) => r,
            Err(e) => {
                steps.push(fail(format!("无效的正则表达式 '{pattern}'：{e}")));
                return;
            }
        };
        let parent_abs = if parent_raw.is_empty() {
            self.project_root_of(ctx).unwrap_or_else(|| self.resolve_local(ctx, "."))
        } else {
            self.resolve_local(ctx, &parent_raw)
        };
        let (files, _) = match self.walk_dir_files(ctx, &parent_abs) {
            Ok(v) => v,
            Err(e) => {
                steps.push(fail(format!("无法读取目录 [{parent_abs}]：{}", e.message)));
                return;
            }
        };
        let mut matched = 0usize;
        let mut matched_files: Vec<TransferFile> = Vec::new();
        for (abs, rel) in files {
            let name = localpath::file_name(&abs);
            if regex.is_match(&name) {
                matched += 1;
                steps.push(info(format!("[{abs}] matches pattern '{}'", regex.pattern())));
                let remote = sftp::remote_join(location, &rel);
                matched_files.push(TransferFile { name, local: abs, remote, size: None });
            }
        }
        if matched == 0 {
            steps.push(warn(format!("No files match pattern '{}' in {parent_abs}", regex.pattern())));
            return;
        }
        // Regex uploads assume the remote directory already exists
        // (easy-deploy sets `createRemoteDir = !useRegex`), so no mkdir lines.
        if matched_files.len() <= SIZE_PROBE_LIMIT {
            for f in matched_files.iter_mut() {
                f.size = self.local_stat(ctx, &f.local).ok().map(|s| s.size);
            }
        }
        if mode_scp {
            for f in matched_files {
                steps.push(Step::Scp {
                    host_id: server.id,
                    recursive: false,
                    sources: vec![localpath::to_forward_slashes(&f.local)],
                    target: f.remote.clone(),
                    label: "SCP transfer".to_owned(),
                    files: vec![f],
                });
            }
        } else {
            steps.extend(emit_sftp_steps(server.id, matched_files, Vec::new()));
        }
    }

    // -----------------------------------------------------------------------
    // Auth / command execution helpers
    // -----------------------------------------------------------------------

    /// Probes for `sshpass` once per plugin instance.
    pub fn sshpass_available(&mut self) -> bool {
        if let Some(v) = self.sshpass {
            return v;
        }
        let ok = host::run_process("sshpass", &["-V".to_owned()], None).is_ok();
        self.sshpass = Some(ok);
        ok
    }

    /// Builds the OpenSSH command for `host_id`/`purpose` from the current
    /// settings and session secrets.
    pub fn build_for(&mut self, host_id: i32, purpose: &Purpose) -> Result<BuiltCommand, OpError> {
        let chain = ssh_args::resolve_chain(&self.cfg.ssh_servers, host_id).map_err(|e| auth_error(&e, &self.cfg))?;
        let ids: Vec<i32> = chain.hosts().iter().map(|h| h.id).collect();
        self.hydrate_secrets(&ids);
        let sshpass = self.sshpass_available();
        let askpass = self.askpass_helper();
        let io = self.settings.io_options(sshpass, askpass);
        ssh_args::build(&chain, purpose, &self.secrets.by_host, &io).map_err(|e| auth_error(&e, &self.cfg))
    }

    /// Fails early with an auth prompt when a host cannot be used for a
    /// non-interactive command right now.
    pub fn check_auth(&mut self, host_id: i32) -> Result<(), OpError> {
        self.build_for(host_id, &Purpose::Exec(":".to_owned())).map(|_| ())
    }

    pub fn map_spawn_error(&self, context: &str, e: &Error) -> OpError {
        if let Error::Failed(m) = e {
            let low = m.to_ascii_lowercase();
            if low.contains("not found") || low.contains("no such file") || low.contains("cannot find") || low.contains("找不到") {
                return OpError {
                    message: format!(
                        "{context}失败：找不到程序（{m}）。请确认已安装 OpenSSH 客户端（ssh、scp、sftp 在 PATH 中）并授予相应的 process 权限。"
                    ),
                    code: "program_not_found".to_owned(),
                    auth: None,
                    missing_capability: None,
                };
            }
        }
        host_error(context, e)
    }

    /// Runs a remote command synchronously and captures its output. Used for
    /// SFTP listings, connection tests and the Arthas workflow.
    pub fn exec_remote_sync(&mut self, host_id: i32, command: &str, max_bytes: u32) -> Result<openidea_plugin::ProcessOutput, OpError> {
        let built = self.build_for(host_id, &Purpose::Exec(command.to_owned()))?;
        let hc = to_host_command(&built);
        let opts = host::ProcessOptions { max_output_bytes: Some(max_bytes.min(64 * 1024 * 1024)), buffer_bytes: None };
        host::run_captured(&hc, None, None, Some(opts)).map_err(|e| self.map_spawn_error("执行远程命令", &e))
    }

    /// Tests a host described by the editor form (it may be unsaved), using
    /// `password` / `passphrase` when provided. Nothing is persisted: the form
    /// host is only used to build this one SSH command.
    pub fn test_adhoc_host(
        &mut self,
        server: SshServer,
        password: Option<String>,
        passphrase: Option<String>,
        command: &str,
    ) -> Result<openidea_plugin::ProcessOutput, OpError> {
        // The proxy itself is always a saved host; the target is the form host.
        let chain = match server.proxy {
            Some(pid) => {
                let pc = ssh_args::resolve_chain(&self.cfg.ssh_servers, pid).map_err(|e| auth_error(&e, &self.cfg))?;
                let mut jumps = pc.jumps;
                jumps.push(pc.target);
                ssh_args::Chain { jumps, target: server }
            }
            None => ssh_args::Chain { jumps: Vec::new(), target: server },
        };
        let saved = self.cfg.server(chain.target.id).cloned();
        let target_changed = saved.as_ref().is_some_and(|s| !s.same_identity(&chain.target));
        // Never hydrate the saved secret of an edited host whose endpoint
        // changed: it belongs to the old address / user, not the new one.
        let ids: Vec<i32> = chain
            .hosts()
            .iter()
            .filter(|h| !(target_changed && h.id == chain.target.id))
            .map(|h| h.id)
            .collect();
        self.hydrate_secrets(&ids);
        let (secrets, identity_changed) =
            adhoc_test_secrets(&self.secrets.by_host, &chain.target, saved.as_ref(), password, passphrase);
        if identity_changed
            && chain.target.is_password_auth()
            && secrets.get(&chain.target.id).and_then(|s| s.password.as_deref()).map_or(true, str::is_empty)
        {
            return Err(OpError::invalid(
                "主机地址、端口或用户名已修改：不会复用原主机已保存的密码，请重新输入密码后再测试连接。",
            ));
        }
        let sshpass = self.sshpass_available();
        let askpass = self.askpass_helper();
        let io = self.settings.io_options(sshpass, askpass);
        let built = ssh_args::build(&chain, &Purpose::Exec(command.to_owned()), &secrets, &io)
            .map_err(|e| auth_error(&e, &self.cfg))?;
        let hc = to_host_command(&built);
        let opts = host::ProcessOptions { max_output_bytes: Some(64 * 1024), buffer_bytes: None };
        host::run_captured(&hc, None, None, Some(opts)).map_err(|e| self.map_spawn_error("执行远程命令", &e))
    }

    /// Runs an `sftp` batch synchronously, feeding the commands through its
    /// standard input (`-b` would imply BatchMode=yes and skip password or
    /// passphrase authentication).
    pub fn run_sftp_batch_sync(&mut self, host_id: i32, lines: &[String], _tag: &str) -> Result<openidea_plugin::ProcessOutput, OpError> {
        let content = sftp::batch(lines);
        let built = self.build_for(host_id, &Purpose::Sftp)?;
        let hc = to_host_command(&built);
        let opts = host::ProcessOptions { max_output_bytes: Some(16 * 1024 * 1024), buffer_bytes: None };
        host::run_captured(&hc, None, Some(content.as_str()), Some(opts)).map_err(|e| self.map_spawn_error("执行 SFTP", &e))
    }

    // -----------------------------------------------------------------------
    // Job creation
    // -----------------------------------------------------------------------

    pub fn start_upload_job(&mut self, ctx: &Invocation, host_id: i32, profile_id: i32) -> Result<i32, OpError> {
        let server = self.cfg.server(host_id).cloned().ok_or_else(|| OpError::not_found(format!("主机 #{host_id} 不存在")))?;
        let profile = self
            .cfg
            .profile(profile_id)
            .cloned()
            .ok_or_else(|| OpError::not_found(format!("上传配置 #{profile_id} 不存在")))?;
        self.check_auth(host_id)?;
        let steps = self.upload_steps(ctx, &server, &profile);
        let mut target = JobTarget::new(1, server.id, server.label(), Some(profile.id), profile.name.clone(), steps);
        target.host_tags = server.tags.clone();
        let job = Job::new("upload", format!("Upload [{}] to [{}]", profile.name, server.label()), None, false, vec![target], 1);
        Ok(self.enqueue_job(job, ctx))
    }

    pub fn start_sftp_upload_job(&mut self, ctx: &Invocation, host_id: i32, local_paths: Vec<String>, remote_dir: String) -> Result<i32, OpError> {
        let server = self.cfg.server(host_id).cloned().ok_or_else(|| OpError::not_found(format!("主机 #{host_id} 不存在")))?;
        let remote_dir = if remote_dir.trim().is_empty() { "/".to_owned() } else { sftp::normalize_remote(remote_dir.trim()) };
        let mut entries = Vec::new();
        for p in &local_paths {
            let abs = self.resolve_local(ctx, p);
            if abs.is_empty() {
                continue;
            }
            entries.push(LocalFileEntry { path: abs, use_regex: false });
        }
        if entries.is_empty() {
            return Err(OpError::invalid("没有选择要上传的本地文件或目录。"));
        }
        self.check_auth(host_id)?;
        let mut steps = vec![info(format!(
            "Transfer in {} mode",
            if self.settings.is_scp() { "SCP" } else { "SFTP" }
        ))];
        steps.extend(self.plan_transfer(ctx, &server, &remote_dir, &entries, ""));
        let name = entries
            .iter()
            .map(|e| localpath::file_name(&e.path))
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let mut target = JobTarget::new(1, server.id, server.label(), None, name, steps);
        target.host_tags = server.tags.clone();
        let job = Job::new(
            "sftp-upload",
            format!("Upload to [{}] on [{}]", remote_dir, server.label()),
            None,
            false,
            vec![target],
            1,
        );
        Ok(self.enqueue_job(job, ctx))
    }

    pub fn start_command_job(&mut self, ctx: &Invocation, host_id: i32, command_id: i32) -> Result<i32, OpError> {
        let server = self.cfg.server(host_id).cloned().ok_or_else(|| OpError::not_found(format!("主机 #{host_id} 不存在")))?;
        let command = self
            .cfg
            .command(command_id)
            .cloned()
            .ok_or_else(|| OpError::not_found(format!("命令 #{command_id} 不存在")))?;
        if command.ssh_id != host_id && !command.sharable {
            return Err(OpError::invalid("该命令属于其他主机且未设置为共享命令，不能在此主机上执行。"));
        }
        let line = command.generate_cmd_line(None);
        self.check_auth(host_id)?;
        let steps = vec![Step::Exec {
            host_id: server.id,
            command: line.clone(),
            label: "command".to_owned(),
            expected: server.success_command_exit_code,
            announce: Announce::Command,
        }];
        let target_name = if command.title.trim().is_empty() { line.clone() } else { command.title.clone() };
        let mut target = JobTarget::new(1, server.id, server.label(), None, target_name, steps);
        target.host_tags = server.tags.clone();
        let job = Job::new("command", format!("Command on [{}] : {}", server.label(), line), None, false, vec![target], 1);
        Ok(self.enqueue_job(job, ctx))
    }

    pub fn start_deploy_job(&mut self, ctx: &Invocation, group_id: Option<i32>) -> Result<i32, OpError> {
        let group = match group_id {
            Some(id) => self.cfg.group(id).cloned().ok_or_else(|| OpError::not_found(format!("部署分组 #{id} 不存在")))?,
            None => self
                .cfg
                .deploy_groups
                .iter()
                .find(|g| g.active)
                .or_else(|| self.cfg.deploy_groups.first())
                .cloned()
                .ok_or_else(|| OpError::invalid("尚未配置部署分组，请先在 Deploy 页创建分组并添加主机与上传配置。"))?,
        };
        let active: Vec<_> = group.entries.iter().filter(|e| e.active).cloned().collect();
        if active.is_empty() {
            return Err(OpError::invalid(format!("部署分组 [{}] 没有启用任何条目（active）。", group.name)));
        }
        // Every host must be ready before the parallel job starts, otherwise a
        // missing password would only surface mid-deploy.
        let mut targets = Vec::new();
        // Group-level local pre-deploy tasks (e.g. `mvn clean package`) run as
        // a synthetic first target: nothing else starts until it succeeds, and
        // a failure skips all remaining targets.
        let pre_tasks: Vec<String> = group
            .pre_tasks
            .iter()
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect();
        if !pre_tasks.is_empty() {
            let mut steps = vec![info(format!("启动前任务：在本机按顺序执行 {} 条命令", pre_tasks.len()))];
            for (i, cmd) in pre_tasks.iter().enumerate() {
                steps.push(Step::Local { command: cmd.clone(), label: format!("启动前任务 {}/{}", i + 1, pre_tasks.len()) });
            }
            let mut t = JobTarget::new(0, 0, "本机".to_owned(), None, "启动前任务".to_owned(), steps);
            t.prelude = true;
            targets.push(t);
        }
        for (i, entry) in active.iter().enumerate() {
            let tid = (i + 1) as i32;
            let server = self.cfg.server(entry.ssh_id).cloned();
            let profile = self.cfg.profile(entry.profile_id).cloned();
            match (server, profile) {
                (Some(server), Some(profile)) => {
                    self.check_auth(server.id)?;
                    let steps = self.upload_steps(ctx, &server, &profile);
                    let mut target = JobTarget::new(tid, server.id, server.label(), Some(profile.id), profile.name.clone(), steps);
                    target.host_tags = server.tags.clone();
                    targets.push(target);
                }
                (server, profile) => {
                    let msg = match (server, profile) {
                        (None, _) => format!("Host #{} of this entry does not exist", entry.ssh_id),
                        (_, None) => format!("Upload profile #{} of this entry does not exist", entry.profile_id),
                        _ => unreachable!(),
                    };
                    let steps = vec![note("error", &msg), fail(msg)];
                    let host_label = self
                        .cfg
                        .server(entry.ssh_id)
                        .map(|s| s.label())
                        .unwrap_or_else(|| format!("host #{}", entry.ssh_id));
                    let host_tags = self.cfg.server(entry.ssh_id).map(|s| s.tags.clone()).unwrap_or_default();
                    let mut target = JobTarget::new(tid, entry.ssh_id, host_label, Some(entry.profile_id), format!("profile #{}", entry.profile_id), steps);
                    target.host_tags = host_tags;
                    targets.push(target);
                }
            }
        }
        let max_parallel = if group.parallel { self.settings.parallelism.max(1) as usize } else { 1 };
        let job = Job::new(
            "deploy",
            format!("Deploy [{}]", group.name),
            Some(group.name.clone()),
            group.parallel,
            targets,
            max_parallel,
        );
        Ok(self.enqueue_job(job, ctx))
    }

    pub fn enqueue_job(&mut self, mut job: Job, ctx: &Invocation) -> i32 {
        let id = self.jobs.next();
        job.id = id;
        job.created = localpath::now_unix();
        job.status = RunStatus::Running;
        job.started = Some(job.created);
        self.jobs.list.push(job);
        // Keep the most recent 12 jobs (prefer dropping finished ones first).
        while self.jobs.list.len() > 12 {
            if let Some(pos) = self.jobs.list.iter().position(|j| j.status.is_finished()) {
                self.jobs.list.remove(pos);
            } else {
                break;
            }
        }
        let _ = host::schedule(TICK_TIMER, 250);
        self.tick_jobs(ctx);
        id
    }

    pub fn cancel_job(&mut self, job_id: i32, ctx: &Invocation) {
        if let Some(job) = self.jobs.list.iter_mut().find(|j| j.id == job_id) {
            if !job.status.is_finished() {
                job.cancel = true;
            }
        }
        self.tick_jobs(ctx);
    }

    // -----------------------------------------------------------------------
    // Job state machine
    // -----------------------------------------------------------------------

    pub fn tick_jobs(&mut self, ctx: &Invocation) {
        let ids: Vec<i32> = self.jobs.list.iter().filter(|j| j.status == RunStatus::Running).map(|j| j.id).collect();
        for id in ids {
            let Some(idx) = self.jobs.list.iter().position(|j| j.id == id) else { continue };
            let mut job = std::mem::replace(&mut self.jobs.list[idx], Job::placeholder());
            self.advance_job(&mut job, ctx);
            self.jobs.list[idx] = job;
        }
        self.flush_jobs();
        if self.jobs.has_running() {
            let _ = host::schedule(TICK_TIMER, 250);
        }
    }

    fn advance_job(&mut self, job: &mut Job, _ctx: &Invocation) {
        if job.status != RunStatus::Running {
            return;
        }
        if job.cancel {
            for t in job.targets.iter_mut() {
                if let Some(mut active) = t.active.take() {
                    active.kill();
                    self.finish_transfer_log(&mut active, t, TransferOutcome::Cancelled);
                }
                if matches!(t.status, RunStatus::Pending | RunStatus::Running) {
                    t.status = RunStatus::Cancelled;
                    t.error = Some("Cancelled by user".to_owned());
                    t.finished = Some(localpath::now_unix());
                    t.active_label = None;
                    self.push_target_log(t, "warn", "Cancelled by user");
                }
            }
            job.status = RunStatus::Cancelled;
            job.finished = Some(localpath::now_unix());
            return;
        }
        let limit = if job.parallel { job.max_parallel.max(1) } else { 1 };
        for _ in 0..4 {
            // Launch pending targets.
            loop {
                let running = job.targets.iter().filter(|t| t.status == RunStatus::Running).count();
                if running >= limit {
                    break;
                }
                // A failed/cancelled pre-deploy target aborts the whole deploy:
                // skip every remaining target (serial and parallel alike).
                if job.targets.iter().any(|t| t.prelude && matches!(t.status, RunStatus::Failed | RunStatus::Cancelled)) {
                    for t in job.targets.iter_mut() {
                        if t.status == RunStatus::Pending {
                            t.status = RunStatus::Skipped;
                        }
                    }
                    break;
                }
                if !job.parallel && job.targets.iter().any(|t| matches!(t.status, RunStatus::Failed | RunStatus::Cancelled)) {
                    for t in job.targets.iter_mut() {
                        if t.status == RunStatus::Pending {
                            t.status = RunStatus::Skipped;
                        }
                    }
                    break;
                }
                // While the pre-deploy target is unfinished nothing else may start.
                let prelude_gate = job.targets.iter().any(|t| t.prelude && !t.status.is_finished());
                let Some(idx) = job.targets.iter().position(|t| t.status == RunStatus::Pending && (!prelude_gate || t.prelude)) else { break };
                let mut target = std::mem::replace(&mut job.targets[idx], JobTarget::placeholder());
                target.status = RunStatus::Running;
                if target.started.is_none() {
                    target.started = Some(localpath::now_unix());
                }
                self.pump_target(job.id, &mut target);
                job.targets[idx] = target;
                if !job.parallel {
                    break;
                }
            }
            // Poll running targets.
            let mut polled = false;
            for idx in 0..job.targets.len() {
                if job.targets[idx].status != RunStatus::Running || job.targets[idx].active.is_none() {
                    continue;
                }
                polled = true;
                let mut target = std::mem::replace(&mut job.targets[idx], JobTarget::placeholder());
                self.poll_target(job.id, &mut target);
                job.targets[idx] = target;
            }
            if !polled {
                break;
            }
        }
        if job.targets.iter().all(|t| t.status.is_finished()) {
            self.finalize_job(job);
        }
    }

    fn finalize_job(&mut self, job: &mut Job) {
        if job.status.is_finished() {
            return;
        }
        let any_failed = job.targets.iter().any(|t| t.status == RunStatus::Failed);
        let any_cancelled = job.targets.iter().any(|t| t.status == RunStatus::Cancelled);
        job.status = if job.cancel || any_cancelled {
            RunStatus::Cancelled
        } else if any_failed {
            RunStatus::Failed
        } else {
            RunStatus::Success
        };
        job.finished = Some(localpath::now_unix());
    }

    /// Processes `Note`/`Fail` steps and starts the next process step.
    fn pump_target(&mut self, job_id: i32, target: &mut JobTarget) {
        while target.active.is_none() && target.status == RunStatus::Running {
            let Some(step) = target.steps.pop_front() else {
                target.status = RunStatus::Success;
                target.finished = Some(localpath::now_unix());
                target.active_label = None;
                target.recompute_percent();
                // Local wall-clock time when the webview reported the machine's
                // timezone; falls back to UTC otherwise.
                let line = format!("Finished at: {}", localpath::format_local(localpath::now_unix()));
                self.push_target_log(target, "info", &line);
                return;
            };
            match step {
                Step::Note { level, text } => self.push_target_log(target, level, &text),
                Step::Fail { message } => {
                    self.push_target_log(target, "error", &message);
                    target.status = RunStatus::Failed;
                    target.error = Some(message);
                    target.finished = Some(localpath::now_unix());
                    target.active_label = None;
                }
                other => match self.start_step(job_id, target, &other) {
                    Ok(active) => {
                        target.active_label = Some(active.label.clone());
                        target.active = Some(active);
                        return;
                    }
                    Err(e) => {
                        self.push_target_log(target, "error", &e.message);
                        target.status = RunStatus::Failed;
                        target.error = Some(e.message);
                        target.finished = Some(localpath::now_unix());
                        target.active_label = None;
                        return;
                    }
                },
            }
        }
    }

    /// Starts a one-shot `sftp` probe printing `ls -l <remote>`; the process
    /// exits by itself because its stdin is closed right after the command.
    /// OpenSSH buffers stdout when it is not a terminal, so a long-lived probe
    /// would not report sizes in time.
    fn spawn_transfer_poller(&mut self, host_id: i32, remote: &str) -> Option<host::Child> {
        let built = self.build_for(host_id, &Purpose::Sftp).ok()?;
        let hc = to_host_command(&built);
        let child = host::start(&hc, None).ok()?;
        let _ = child.write(&format!("ls -l {}\n", sftp::sftp_quote(remote)));
        let _ = child.close_stdin();
        Some(child)
    }

    /// Advances the live progress of a single large file by running one probe
    /// at a time, and logs a progress line whenever another 5% block fills.
    fn poll_transfer(&mut self, active: &mut ActiveStep, target: &mut JobTarget) {
        if active.transfer.is_none() {
            return;
        }
        let now = localpath::now_millis();
        let mut changed = false;
        {
            let Some(tr) = active.transfer.as_mut() else { return };
            if tr.live && !tr.poller_dead {
                if tr.poller.is_none() && now >= tr.poll_next_ms {
                    match self.spawn_transfer_poller(tr.host_id, &tr.remote) {
                        Some(child) => {
                            tr.poller = Some(child);
                            tr.poll_started_ms = now;
                        }
                        None => {
                            tr.poll_failures += 1;
                            if tr.poll_failures >= 2 {
                                tr.poller_dead = true;
                            } else {
                                tr.poll_next_ms = now + TRANSFER_POLL_INTERVAL_MS;
                            }
                        }
                    }
                }
                if tr.poller.is_some() && now.saturating_sub(tr.poll_started_ms) > TRANSFER_POLL_TIMEOUT_MS {
                    tr.stop_poller();
                    tr.poll_failures += 1;
                    if tr.poll_failures >= 3 {
                        tr.poller_dead = true;
                    }
                    tr.poll_next_ms = now + TRANSFER_POLL_INTERVAL_MS;
                } else if tr.poller.is_some() {
                    let result = tr.poller.as_ref().map(|p| p.poll(131_072));
                    let mut finished: Option<Option<i32>> = None;
                    match result {
                        Some(Ok(chunk)) => {
                            if !chunk.stdout.is_empty() {
                                tr.poller_out.push_str(&chunk.stdout);
                            }
                            if !chunk.stderr.is_empty() {
                                tr.poller_err.push_str(&chunk.stderr);
                            }
                            if chunk.status.is_some() {
                                finished = Some(chunk.status);
                            }
                        }
                        Some(Err(_)) => finished = Some(Some(-1)),
                        None => {}
                    }
                    if let Some(code) = finished {
                        if let Some(p) = tr.poller.take() {
                            let _ = p.kill();
                        }
                        let mut seen_size: Option<u64> = None;
                        for line in drain_all_lines(&mut tr.poller_out) {
                            if let Some(size) = sftp::parse_remote_size_line(&line) {
                                seen_size = Some(size);
                            }
                        }
                        if let Some(size) = seen_size {
                            if !tr.baseline_known {
                                tr.baseline_known = true;
                                tr.baseline_size = Some(size);
                            } else if !(Some(size) == tr.baseline_size && tr.remote_bytes == 0) {
                                let clamped = size.min(tr.expected).min(tr.total_bytes);
                                if clamped != tr.remote_bytes {
                                    tr.remote_bytes = clamped;
                                    changed = true;
                                }
                            }
                        }
                        let reached = tr.poller_out.contains("sftp>");
                        tr.poller_out.clear();
                        tr.poller_err.clear();
                        // A missing file still ends with the sftp prompt (and
                        // usually exit code 0); only a probe that never got a
                        // session counts as a failure.
                        if code == Some(0) || reached {
                            tr.poll_failures = 0;
                        } else {
                            tr.poll_failures += 1;
                            if tr.poll_failures >= 3 {
                                tr.poller_dead = true;
                            }
                        }
                        tr.poll_next_ms = localpath::now_millis() + TRANSFER_POLL_INTERVAL_MS;
                    }
                }
            }
        }
        if changed {
            let now = localpath::now_millis();
            let (label, line, block) = {
                let tr = active.transfer.as_ref().unwrap();
                let pct = tr.current_percent();
                let block = (pct / 5) as i32;
                let line = if block > tr.last_block && pct > 0 {
                    Some(tr.bar_line(now, TransferOutcome::Running))
                } else {
                    None
                };
                (tr.short_label(now), line, block)
            };
            active.label = label.clone();
            target.active_label = Some(label);
            if let Some(line) = line {
                if let Some(tr) = active.transfer.as_mut() {
                    tr.last_block = block;
                }
                self.push_target_log(target, "progress", &line);
            }
            let pct = target.percent_with_step(Some(active));
            target.percent = pct;
        }
    }

    /// Stops any probe and writes the final progress line of a transfer step.
    fn finish_transfer_log(&mut self, active: &mut ActiveStep, target: &mut JobTarget, outcome: TransferOutcome) {
        let Some(mut tr) = active.transfer.take() else { return };
        tr.stop_poller();
        let line = tr.bar_line(localpath::now_millis(), outcome);
        let level = match outcome {
            TransferOutcome::Success => "progress",
            TransferOutcome::Cancelled => "warn",
            _ => "error",
        };
        self.push_target_log(target, level, &line);
    }

    fn start_step(&mut self, _job_id: i32, target: &mut JobTarget, step: &Step) -> Result<ActiveStep, OpError> {
        let now = localpath::now_unix();
        let now_ms = localpath::now_millis();
        match step {
            Step::Local { command, label } => {
                let is_windows = self.host_is_windows();
                if is_windows && !self.can_run_powershell() {
                    return Err(OpError::msg(
                        "denied",
                        "启动前任务需要可选权限 process:powershell（用于在本机执行部署前的命令）。请在 设置 → 插件 → Easy Deploy → 权限 中授权后重试。",
                    ));
                }
                if !is_windows && !self.caps.iter().any(|c| c == "process:sh") {
                    return Err(OpError::msg(
                        "denied",
                        "启动前任务需要可选权限 process:sh（用于在本机执行部署前的命令）。请在 设置 → 插件 → Easy Deploy → 权限 中授权后重试。",
                    ));
                }
                let cmd = if is_windows {
                    let mut c = host::Command::new("powershell");
                    c.args = vec![
                        "-NoLogo".to_owned(),
                        "-NoProfile".to_owned(),
                        "-NonInteractive".to_owned(),
                        "-ExecutionPolicy".to_owned(),
                        "Bypass".to_owned(),
                        "-Command".to_owned(),
                        command.clone(),
                    ];
                    c
                } else {
                    let mut c = host::Command::new("sh");
                    c.args = vec!["-c".to_owned(), command.clone()];
                    c
                };
                self.push_target_log(target, "info", &format!("{label}: {command}"));
                let child = host::start(&cmd, None).map_err(|e| self.map_spawn_error("启动本机命令", &e))?;
                Ok(ActiveStep {
                    step: step.clone(),
                    label: label.clone(),
                    child,
                    stdout: String::new(),
                    stderr: String::new(),
                    started: now,
                    transfer: None,
                })
            }
            Step::Exec { host_id, command, label, .. } => {
                let server = self
                    .cfg
                    .server(*host_id)
                    .cloned()
                    .ok_or_else(|| OpError::not_found(format!("主机 #{host_id} 不存在")))?;
                let built = self.build_for(*host_id, &Purpose::Exec(command.clone()))?;
                let line = match label.as_str() {
                    "pre-upload" => format!("Execute pre-upload command on {} : {command}", server.address()),
                    "post-upload" => format!("Execute post-upload command on {} : {command}", server.address()),
                    _ => format!("Execute command on {} : {command}", server.address()),
                };
                self.push_target_log(target, "info", &line);
                let hc = to_host_command(&built);
                let child = host::start(&hc, None).map_err(|e| self.map_spawn_error("启动 SSH 命令", &e))?;
                Ok(ActiveStep {
                    step: step.clone(),
                    label: label.clone(),
                    child,
                    stdout: String::new(),
                    stderr: String::new(),
                    started: now,
                    transfer: None,
                })
            }
            Step::Sftp { host_id, lines, label, files } => {
                let content = sftp::batch(lines);
                let built = self.build_for(*host_id, &Purpose::Sftp)?;
                let hc = to_host_command(&built);
                let child = host::start(&hc, None).map_err(|e| self.map_spawn_error("启动 SFTP", &e))?;
                // The batch commands go to sftp's stdin. Write failures are ignored here:
                // when authentication fails the process exits early and poll() reports its
                // stderr and exit code.
                let _ = child.write(&content);
                let _ = child.close_stdin();
                self.push_target_log(target, "info", &format!("{label}: {} command(s)", lines.len()));
                let transfer = ActiveTransfer::from_files(*host_id, label, files.clone(), now_ms);
                if let Some(tr) = transfer.as_ref() {
                    self.push_target_log(target, "progress", &tr.bar_line(now_ms, TransferOutcome::Running));
                }
                let active_label = transfer.as_ref().map(|t| t.short_label(now_ms)).unwrap_or_else(|| label.clone());
                Ok(ActiveStep {
                    step: step.clone(),
                    label: active_label,
                    child,
                    stdout: String::new(),
                    stderr: String::new(),
                    started: now,
                    transfer,
                })
            }
            Step::Scp { host_id, recursive, sources, target: remote_target, label, files } => {
                let server = self
                    .cfg
                    .server(*host_id)
                    .cloned()
                    .ok_or_else(|| OpError::not_found(format!("主机 #{host_id} 不存在")))?;
                let purpose = Purpose::Scp {
                    recursive: *recursive,
                    sources: sources.clone(),
                    target: ssh_args::scp_remote_spec(&server, remote_target),
                };
                let built = self.build_for(*host_id, &purpose)?;
                let hc = to_host_command(&built);
                let child = host::start(&hc, None).map_err(|e| self.map_spawn_error("启动 SCP", &e))?;
                self.push_target_log(target, "info", &format!("{label}: {} file(s) -> {remote_target}", sources.len()));
                let transfer = ActiveTransfer::from_files(*host_id, label, files.clone(), now_ms);
                if let Some(tr) = transfer.as_ref() {
                    self.push_target_log(target, "progress", &tr.bar_line(now_ms, TransferOutcome::Running));
                }
                let active_label = transfer.as_ref().map(|t| t.short_label(now_ms)).unwrap_or_else(|| label.clone());
                Ok(ActiveStep {
                    step: step.clone(),
                    label: active_label,
                    child,
                    stdout: String::new(),
                    stderr: String::new(),
                    started: now,
                    transfer,
                })
            }
            _ => Err(OpError::invalid("Internal error: not a process step")),
        }
    }

    fn poll_target(&mut self, job_id: i32, target: &mut JobTarget) {
        let Some(mut active) = target.active.take() else { return };
        let sftp_step = matches!(active.step, Step::Sftp { .. });
        self.poll_transfer(&mut active, target);
        let mut exit: Option<Option<i32>> = None;
        match active.child.poll(262_144) {
            Ok(chunk) => {
                if !chunk.stdout.is_empty() {
                    active.stdout.push_str(&chunk.stdout);
                }
                if !chunk.stderr.is_empty() {
                    active.stderr.push_str(&chunk.stderr);
                }
                for l in drain_complete_lines(&mut active.stdout) {
                    if sftp_noise(sftp_step, "out", &l) {
                        continue;
                    }
                    self.push_target_log(target, "out", &l);
                }
                for l in drain_complete_lines(&mut active.stderr) {
                    if sftp_noise(sftp_step, "err", &l) {
                        continue;
                    }
                    self.push_target_log(target, "err", &l);
                }
                if chunk.status.is_some() {
                    exit = Some(chunk.status);
                }
            }
            Err(e) => {
                let base_label = active.transfer.as_ref().map(|t| t.base.clone()).unwrap_or_else(|| active.label.clone());
                active.kill();
                self.finish_transfer_log(&mut active, target, TransferOutcome::Failed);
                let msg = format!("{base_label} failed: {e}");
                self.push_target_log(target, "error", &msg);
                target.status = RunStatus::Failed;
                target.error = Some(msg);
                target.finished = Some(localpath::now_unix());
                target.active_label = None;
                return;
            }
        }
        let Some(status) = exit else {
            target.active = Some(active);
            return;
        };
        for l in drain_all_lines(&mut active.stdout) {
            if sftp_noise(sftp_step, "out", &l) {
                continue;
            }
            self.push_target_log(target, "out", &l);
        }
        for l in drain_all_lines(&mut active.stderr) {
            if sftp_noise(sftp_step, "err", &l) {
                continue;
            }
            self.push_target_log(target, "err", &l);
        }
        let (expected, label, announce) = match &active.step {
            Step::Exec { expected, label, announce, .. } => (*expected, label.clone(), announce.clone()),
            Step::Local { label, .. } => (0, label.clone(), Announce::None),
            Step::Sftp { label, .. } | Step::Scp { label, .. } => (0, label.clone(), Announce::None),
            _ => (0, active.label.clone(), Announce::None),
        };
        let code = status.unwrap_or(-1);
        let ok = status.is_some() && code == expected;
        self.finish_transfer_log(
            &mut active,
            target,
            if ok { TransferOutcome::Success } else { TransferOutcome::Failed },
        );
        target.active_label = None;
        if ok {
            target.done_steps += 1;
            target.recompute_percent();
            match &announce {
                Announce::Command => {
                    self.push_target_log(target, "info", "Command completed successfully");
                    host::notify(NotificationLevel::Info, "Easy Deploy", &format!("Command execution successful: {}", target.host_label));
                }
                Announce::PreUpload => self.push_target_log(target, "info", "pre-upload command completed successfully"),
                Announce::PostUpload => self.push_target_log(target, "info", "post-upload command completed successfully"),
                Announce::None => {}
            }
            self.pump_target(job_id, target);
        } else {
            let msg = if status.is_none() {
                format!("{label} was terminated")
            } else {
                match &announce {
                    Announce::Command => format!("Command exited with code {code}"),
                    Announce::PreUpload => format!("pre-upload command failed: exit code {code}"),
                    Announce::PostUpload => format!("post-upload command failed: exit code {code}"),
                    Announce::None => format!("{label} failed: exit code {code}"),
                }
            };
            self.push_target_log(target, "error", &msg);
            target.status = RunStatus::Failed;
            target.error = Some(msg.clone());
            target.finished = Some(localpath::now_unix());
            let body = match &announce {
                Announce::Command => format!("Command execution failed: {} ({msg})", target.host_label),
                Announce::PreUpload => format!("Execute pre-upload command failed: {} ({msg})", target.host_label),
                Announce::PostUpload => format!("Execute post-upload command failed: {} ({msg})", target.host_label),
                Announce::None => format!("{} failed on {}: {msg}", target.name, target.host_label),
            };
            host::notify(NotificationLevel::Error, "Easy Deploy", &body);
        }
    }

    /// Pushes all pending job summaries, log lines and completion events to
    /// the web panel and sends the completion notification.
    pub fn flush_jobs(&mut self) {
        for job in self.jobs.list.iter_mut() {
            if job.done_sent {
                continue;
            }
            let summary = job_summary(job);
            let _ = host::post_view_message(VIEW_ID, &json!({"op": "job", "job": summary}).to_string());
            for t in job.targets.iter_mut() {
                if t.log_sent < t.logs.len() {
                    let lines: Vec<&LogLine> = t.logs[t.log_sent..].iter().collect();
                    t.log_sent = t.logs.len();
                    let msg = json!({"op": "job-lines", "jobId": job.id, "targetId": t.id, "lines": lines});
                    let _ = host::post_view_message(VIEW_ID, &msg.to_string());
                }
            }
            mirror_run_log(job);
            if job.status.is_finished() {
                job.done_sent = true;
                let summary = job_summary(job);
                let status = job.status.as_str();
                let _ = host::post_view_message(
                    VIEW_ID,
                    &json!({"op": "job-done", "jobId": job.id, "status": status, "job": summary}).to_string(),
                );
                let title = job.title.clone();
                match job.status {
                    RunStatus::Success => host::notify(NotificationLevel::Info, "Easy Deploy", &format!("{title} 执行成功")),
                    RunStatus::Failed => {
                        let detail = job
                            .targets
                            .iter()
                            .find(|t| t.status == RunStatus::Failed)
                            .map(|t| format!("{}: {}", t.host_label, t.error.clone().unwrap_or_default()))
                            .unwrap_or_default();
                        host::notify(NotificationLevel::Error, "Easy Deploy", &format!("{title} 执行失败 — {detail}"));
                    }
                    RunStatus::Cancelled => host::notify(NotificationLevel::Warning, "Easy Deploy", &format!("{title} 已取消")),
                    _ => {}
                }
            }
        }
    }
}

/// Mirrors a run-configuration job's log into its log file (lines ordered by
/// their global sequence so the file only ever grows) and writes the exit
/// marker the waiter process reads when the job finishes.
fn mirror_run_log(job: &Job) {
    let (Some(log_path), Some(done_path)) = (job.run_log_path.as_deref(), job.run_done_path.as_deref()) else {
        return;
    };
    let multi = job.targets.len() > 1;
    let mut rows: Vec<(u64, &str, &str)> = Vec::new();
    for t in &job.targets {
        for line in &t.logs {
            rows.push((line.seq, t.host_label.as_str(), line.text.as_str()));
        }
    }
    rows.sort_by_key(|(seq, _, _)| *seq);
    let mut text = String::new();
    for (_, host, line) in rows {
        if multi {
            text.push('[');
            text.push_str(host);
            text.push_str("] ");
        }
        text.push_str(line);
        text.push('\n');
    }
    let _ = host::fs::write_file(log_path, &text);
    if job.status.is_finished() {
        let code = if job.status == RunStatus::Success { "0" } else { "1" };
        let _ = host::fs::write_file(done_path, code);
    }
}

/// An empty but valid copy of a [`Command`] (used when the web view sends
/// partial payloads).
pub fn blank_command() -> Command {
    Command::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adhoc_test_connection_does_not_reuse_secrets_after_identity_change() {
        let saved = SshServer {
            id: 9,
            ip: "10.0.0.9".into(),
            port: 22,
            username: "ops".into(),
            auth_type: AUTH_PASSWORD,
            ..Default::default()
        };
        let mut cached = HashMap::new();
        cached.insert(1, Secrets { password: Some("jump-secret".into()), passphrase: None });
        cached.insert(9, Secrets { password: Some("saved-secret".into()), passphrase: Some("saved-pass".into()) });
        // Same endpoint (even with surrounding spaces / default port) keeps the hydrated secret.
        let same = SshServer { ip: " 10.0.0.9 ".into(), username: "ops".into(), port: 0, ..saved.clone() };
        let (secrets, changed) = adhoc_test_secrets(&cached, &same, Some(&saved), None, None);
        assert!(!changed);
        assert_eq!(secrets.get(&9).and_then(|s| s.password.as_deref()), Some("saved-secret"));
        // Changed address: the old secret must not be reused; jump secrets stay.
        let changed_ip = SshServer { ip: "10.0.0.10".into(), ..saved.clone() };
        let (secrets, changed) = adhoc_test_secrets(&cached, &changed_ip, Some(&saved), None, None);
        assert!(changed);
        assert!(secrets.get(&9).is_none());
        assert_eq!(secrets.get(&1).and_then(|s| s.password.as_deref()), Some("jump-secret"));
        let chain = ssh_args::Chain { jumps: Vec::new(), target: changed_ip.clone() };
        let io = ssh_args::IoOptions { sshpass: true, ..Default::default() };
        let err = ssh_args::build(&chain, &Purpose::Exec("id".into()), &secrets, &io).unwrap_err();
        assert_eq!(err.code(), "password_missing");
        // Newly typed credentials are used for the new endpoint.
        let (secrets, _) = adhoc_test_secrets(
            &cached,
            &changed_ip,
            Some(&saved),
            Some("typed".into()),
            Some("typed-pass".into()),
        );
        assert_eq!(secrets.get(&9).and_then(|s| s.password.as_deref()), Some("typed"));
        assert_eq!(secrets.get(&9).and_then(|s| s.passphrase.as_deref()), Some("typed-pass"));
        // Changing the port or the user name is a different identity too.
        for alt in [SshServer { port: 2222, ..saved.clone() }, SshServer { username: "root".into(), ..saved.clone() }] {
            let (secrets, changed) = adhoc_test_secrets(&cached, &alt, Some(&saved), None, None);
            assert!(changed, "port / user change must invalidate saved secrets");
            assert!(secrets.get(&9).is_none());
        }
    }

    #[test]
    fn closing_a_finished_job_removes_it_but_refuses_running_jobs() {
        let mut jobs = Jobs::default();
        let mut done = Job::new("upload", "done".into(), None, false, vec![], 1);
        done.id = 1;
        done.status = RunStatus::Success;
        let mut running = Job::new("upload", "running".into(), None, false, vec![], 1);
        running.id = 2;
        running.status = RunStatus::Running;
        jobs.list.push(done);
        jobs.list.push(running);
        assert_eq!(jobs.close_finished(2), Err("running"));
        assert_eq!(jobs.list.len(), 2);
        assert_eq!(jobs.close_finished(1), Ok(true));
        assert_eq!(jobs.list.iter().map(|j| j.id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(jobs.close_finished(1), Ok(false));
    }

    #[test]
    fn test_connection_mixed_auth_chain_never_exports_jump_password() {
        // Mirrors the host editor's "Test Connection": the proxy jump has a
        // cached password, the (unsaved) form target uses an unencrypted key.
        // Building the command must refuse shared password autofill so the
        // jump's password can never answer a password fallback prompt on the
        // target.
        let jump = SshServer {
            id: 1,
            ip: "10.0.0.1".into(),
            port: 22,
            username: "jump".into(),
            auth_type: AUTH_PASSWORD,
            ..Default::default()
        };
        let target = SshServer {
            id: 0,
            ip: "10.0.0.2".into(),
            port: 22,
            username: "ops".into(),
            proxy: Some(1),
            auth_type: crate::model::AUTH_PRIVATE_KEY,
            pem_private_key: "/keys/ops".into(),
            ..Default::default()
        };
        let chain = ssh_args::resolve_chain(&[jump, target.clone()], 0).unwrap();
        assert_eq!(chain.jumps.len(), 1);
        let mut cached = HashMap::new();
        cached.insert(1, Secrets { password: Some("jump-secret".into()), passphrase: None });
        let (secrets, _) = adhoc_test_secrets(&cached, &target, None, None, None);
        // Without sshpass (Windows askpass helper) and with sshpass both must
        // refuse rather than hand jump-secret to the chain.
        let askpass = ssh_args::IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() };
        for io in [askpass, ssh_args::IoOptions { sshpass: true, ..Default::default() }] {
            let err = ssh_args::build(&chain, &Purpose::Exec("echo ok".into()), &secrets, &io).unwrap_err();
            assert_eq!(err.code(), "password_proxy_unavailable");
            assert_eq!(err.to_string().contains("jump-secret"), false);
        }
        // The interactive terminal still opens without any autofill.
        let term = ssh_args::build(
            &chain,
            &Purpose::Interactive,
            &secrets,
            &ssh_args::IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() },
        )
        .unwrap();
        assert!(!term.via_askpass && !term.via_sshpass);
        assert!(term.env.is_empty());
    }

    #[test]
    fn mkdir_chain_lists_every_ancestor() {
        assert_eq!(mkdir_chain("/data/app/lib"), vec!["/data", "/data/app", "/data/app/lib"]);
        assert_eq!(mkdir_chain("/data/app/"), vec!["/data", "/data/app"]);
        assert!(mkdir_chain("/").is_empty());
        assert_eq!(mkdir_chain("a/b"), vec!["a", "a/b"]);
    }

    #[test]
    fn complete_and_partial_lines_are_split() {
        let mut buf = String::from("one\ntwo\r\npart");
        assert_eq!(drain_complete_lines(&mut buf), vec!["one", "two"]);
        assert_eq!(buf, "part");
        buf.push_str("ial\nlast");
        assert_eq!(drain_all_lines(&mut buf), vec!["partial", "last"]);
        assert!(buf.is_empty());
    }

    #[test]
    fn scp_sources_are_chunked_by_size() {
        let sources: Vec<String> = (0..3000).map(|i| format!("C:/some/very/long/path/number/{i}/file.jar")).collect();
        let chunks = chunk_scp_sources(sources);
        assert!(chunks.len() > 1);
        assert_eq!(chunks.iter().map(|c| c.len()).sum::<usize>(), 3000);
    }

    #[test]
    fn percent_and_status_helpers() {
        let mut t = JobTarget::new(1, 1, "h".into(), None, "n".into(), vec![info("a"), info("b")]);
        assert_eq!(t.total_steps, 0);
        t.status = RunStatus::Running;
        assert_eq!(t.percent, 0);
        let mut t2 = JobTarget::new(
            2,
            1,
            "h".into(),
            None,
            "n".into(),
            vec![
                fail("x"),
                Step::Exec { host_id: 1, command: "true".into(), label: "command".into(), expected: 0, announce: Announce::None },
            ],
        );
        assert_eq!(t2.total_steps, 1);
        t2.status = RunStatus::Success;
        t2.recompute_percent();
        assert_eq!(t2.percent, 100);
        assert!(RunStatus::Failed.is_finished());
        assert!(!RunStatus::Running.is_finished());
    }

    #[test]
    fn sftp_noise_lines_are_filtered_only_for_sftp_steps() {
        assert!(sftp_noise(true, "out", "sftp> put a b"));
        assert!(sftp_noise(true, "err", "remote mkdir \"/tmp/ceshi\": Failure"));
        assert!(sftp_noise(true, "err", "Connected to 192.0.2.10."));
        assert!(!sftp_noise(true, "err", "remote open(\"/x\"): No such file or directory"));
        assert!(!sftp_noise(false, "out", "sftp> put a b"));
    }

    #[test]
    fn progress_bar_has_fixed_width_and_rounds() {
        assert_eq!(progress_bar(0), "--------------------");
        assert_eq!(progress_bar(50), "##########----------");
        assert_eq!(progress_bar(100), "####################");
        assert_eq!(progress_bar(150), "####################");
        assert_eq!(progress_bar(5), "#-------------------");
        assert_eq!(progress_bar(42).chars().count(), 20);
    }

    #[test]
    fn byte_and_elapsed_formatting() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(4 * 1024 * 1024 * 1024), "4.00 GB");
        assert_eq!(format_elapsed(420), "0.4s");
        assert_eq!(format_elapsed(65_000), "1m 05s");
    }

    #[test]
    fn sftp_files_are_split_into_batches_and_large_files() {
        let f = |name: &str, size: u64| TransferFile {
            name: name.into(),
            local: format!("/p/{name}"),
            remote: format!("/r/{name}"),
            size: Some(size),
        };
        let files = vec![
            f("a.txt", 100),
            f("b.txt", 200),
            f("big.jar", 2 * 1024 * 1024),
            f("c.txt", 300),
            f("d.txt", 100),
        ];
        let groups = group_sftp_files(files);
        let names: Vec<Vec<String>> = groups.iter().map(|g| g.iter().map(|f| f.name.clone()).collect()).collect();
        assert_eq!(
            names,
            vec![
                vec!["a.txt".to_owned(), "b.txt".to_owned()],
                vec!["big.jar".to_owned()],
                vec!["c.txt".to_owned(), "d.txt".to_owned()],
            ]
        );
        // mkdir lines stay in front of the first step only
        let steps = emit_sftp_steps(1, vec![f("x.txt", 1), f("y.txt", 1)], vec!["-mkdir /r\n".into()]);
        assert_eq!(steps.len(), 1);
        match &steps[0] {
            Step::Sftp { lines, files, .. } => {
                assert_eq!(lines[0], "-mkdir /r\n");
                assert_eq!(lines.len(), 3);
                assert_eq!(files.len(), 2);
            }
            _ => panic!("expected sftp step"),
        }
        // directory with no files still creates the directories
        let only_dirs = emit_sftp_steps(1, Vec::new(), vec!["-mkdir /r\n".into()]);
        assert_eq!(only_dirs.len(), 1);
        assert!(matches!(&only_dirs[0], Step::Sftp { files, .. } if files.is_empty()));
    }

    #[test]
    fn scp_entries_are_chunked_with_their_metadata() {
        let entries: Vec<(String, TransferFile)> = (0..2000)
            .map(|i| {
                (
                    format!("C:/some/very/long/path/number/{i}/file.jar"),
                    TransferFile { name: format!("f{i}.jar"), local: String::new(), remote: String::new(), size: Some(i) },
                )
            })
            .collect();
        let chunks = chunk_scp_entries(entries);
        assert!(chunks.len() > 1);
        let flat: Vec<&(String, TransferFile)> = chunks.iter().flat_map(|c| c.iter()).collect();
        assert_eq!(flat.len(), 2000);
        assert_eq!(flat[42].1.name, "f42.jar");
        assert_eq!(flat[42].1.size, Some(42));
        // every chunk can execute in one argument list
        assert!(chunks.iter().all(|c| c.iter().map(|(s, _)| s.len() + 1).sum::<usize>() <= 24_001));
    }

    #[test]
    fn transfer_progress_drives_label_bar_and_percent() {
        let big = TransferFile { name: "app.jar".into(), local: "C:/app.jar".into(), remote: "/srv/app.jar".into(), size: Some(4 * 1024 * 1024) };
        let mut tr = ActiveTransfer::from_files(1, "SFTP transfer", vec![big.clone()], 0).unwrap();
        assert!(tr.live);
        tr.remote_bytes = 2 * 1024 * 1024;
        assert_eq!(tr.current_percent(), 50);
        assert_eq!(tr.permille(), 500);
        let label = tr.short_label(1000);
        assert!(label.contains("50%") && label.contains("2.0 MB / 4.0 MB") && label.contains("2.0 MB/s"), "label={label}");
        let running = tr.bar_line(1000, TransferOutcome::Running);
        assert!(running.contains("[##########----------] 50%"), "bar={running}");
        assert!(running.contains("app.jar") && running.contains("2.0 MB/s"), "bar={running}");
        let done = tr.bar_line(1000, TransferOutcome::Success);
        assert!(done.contains("100%") && done.contains("用时 1.0s") && done.contains("4.0 MB / 4.0 MB"), "bar={done}");
        // never 100% while the process is still running
        tr.remote_bytes = tr.expected;
        assert_eq!(tr.current_percent(), 99);
        assert_eq!(tr.permille(), 999);

        // Small files are not polled live; batches report file counts.
        let small = TransferFile { name: "a.txt".into(), local: "C:/a.txt".into(), remote: "/srv/a.txt".into(), size: Some(100) };
        let batch = ActiveTransfer::from_files(
            1,
            "SFTP transfer",
            vec![
                small.clone(),
                TransferFile { name: "b.txt".into(), local: "C:/b.txt".into(), remote: "/srv/b.txt".into(), size: Some(20 * 1024 * 1024) },
            ],
            0,
        )
        .unwrap();
        assert!(!batch.live);
        let start = batch.bar_line(500, TransferOutcome::Running);
        assert!(start.contains("0/2 个文件") && start.contains("0%"), "bar={start}");
        let finish = batch.bar_line(1500, TransferOutcome::Success);
        assert!(finish.contains("2/2 个文件") && finish.contains("100%") && finish.contains("用时 1.5s"), "bar={finish}");

        // Unknown sizes fall back to file counts only.
        let unknown = vec![
            TransferFile { name: "x".into(), local: "C:/x".into(), remote: "/r/x".into(), size: None },
            TransferFile { name: "y".into(), local: "C:/y".into(), remote: "/r/y".into(), size: None },
        ];
        let mut u = ActiveTransfer::from_files(1, "SFTP transfer", unknown, 0).unwrap();
        assert!(!u.live && !u.all_sized);
        assert!(u.bar_line(100, TransferOutcome::Running).contains("0/2 个文件"));
        assert!(u.bar_line(100, TransferOutcome::Success).contains("2/2 个文件"));
        u.remote_bytes = 999;
        assert_eq!(u.current_percent(), 0);
    }

    #[test]
    fn percent_with_step_progress_stays_below_100_until_success() {
        let exec = || Step::Exec { host_id: 1, command: "true".into(), label: "command".into(), expected: 0, announce: Announce::None };
        let mut t = JobTarget::new(1, 1, "h".into(), None, "n".into(), vec![exec(), exec(), exec()]);
        t.status = RunStatus::Running;
        assert_eq!(t.total_steps, 3);
        assert_eq!(t.percent_with_permille(0), 0);
        t.done_steps = 1;
        assert_eq!(t.percent_with_permille(500), 50);
        assert_eq!(t.percent_with_permille(999), 66);
        t.done_steps = 3;
        assert_eq!(t.percent_with_permille(999), 99);
        t.status = RunStatus::Success;
        t.recompute_percent();
        assert_eq!(t.percent, 100);
    }

    #[test]
    fn command_json_treats_use_upload_path_as_optional() {
        let legacy: Command = serde_json::from_str(r#"{"id":1,"sshId":1,"title":"t","dir":"/opt","content":"ls"}"#).unwrap();
        assert!(!legacy.use_upload_path);
        let saved: Command = serde_json::from_str(
            r#"{"id":1,"sshId":1,"title":"t","dir":"/opt","content":"ls","useUploadPath":true}"#,
        )
        .unwrap();
        assert!(saved.use_upload_path);
        let text = serde_json::to_string(&saved).unwrap();
        assert!(text.contains("\"useUploadPath\":true"));
    }
}

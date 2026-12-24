//! Easy Deploy run configurations (`[[contributes.runConfigTypes]]`).
//!
//! The custom form (`web/runconfig.html`) stores its data in the run
//! configuration's `params`:
//!
//! * `deployProfiles`: JSON array of `{ "active": bool, "sshId": i32, "profileId": i32 }`
//!   (the legacy easy-deploy string form `"active@sshId@profileId"` is accepted too);
//! * `parallelExec`: `"1"` or `"0"`.
//!
//! The type deliberately leaves `ownsBeforeLaunch` unset, so the IDE's own
//! "Before launch" list (Run Maven Goal, Run Gradle Task, Run Shell Command,
//! Build Project, ...) runs first. When the configuration is launched the IDE
//! calls the `run-config-run` command (`prepareCommand`) with a JSON snapshot.
//! That starts a normal Easy Deploy job and returns a tiny waiter process as
//! the launch command: the waiter follows the job's log file into the Run
//! console and exits with the job's result.

use crate::engine::{Job, JobTarget, OpError};
use crate::localpath;
use crate::model::Command;
use crate::store;
use crate::EasyDeploy;
use crate::VIEW_ID;
use openidea_plugin::{host, Invocation};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// `params` key holding the selected deploy entries.
pub const PARAM_PROFILES: &str = "deployProfiles";
/// `params` key holding the "Allow parallel upload" flag.
pub const PARAM_PARALLEL: &str = "parallelExec";
/// File name of the Windows waiter script in the plugin's private directory.
pub const WAIT_SCRIPT_PS1: &str = "easydeploy-run-wait.ps1";
/// File name of the POSIX waiter script in the plugin's private directory.
pub const WAIT_SCRIPT_SH: &str = "easydeploy-run-wait.sh";

/// One row of the run configuration's "Deploy profile" table.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigEntry {
    #[serde(default = "default_active")]
    pub active: bool,
    pub ssh_id: i32,
    pub profile_id: i32,
}

fn default_active() -> bool {
    true
}

/// Snapshot sent by the IDE when it invokes `prepareCommand` (only the fields
/// this plugin needs are declared; unknown fields are ignored).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Snapshot {
    name: String,
    params: BTreeMap<String, String>,
}

/// Parses the entries stored in `params.deployProfiles`. Accepts the JSON the
/// form writes as well as easy-deploy's legacy `active@sshId@profileId`
/// strings, so imported values keep working.
pub fn parse_entries(raw: &str) -> Result<Vec<RunConfigEntry>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|e| format!("deployProfiles 不是有效的 JSON：{e}"))?;
    let Some(items) = value.as_array() else {
        return Err("deployProfiles 应该是数组".to_owned());
    };
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) => out.push(parse_legacy_entry(s).map_err(|e| format!("无效的部署项 '{s}'：{e}"))?),
            Value::Object(_) => {
                let entry: RunConfigEntry =
                    serde_json::from_value(item.clone()).map_err(|e| format!("无效的部署项：{e}"))?;
                out.push(entry);
            }
            _ => return Err("deployProfiles 的条目应该是对象或字符串".to_owned()),
        }
    }
    Ok(out)
}

/// Parses easy-deploy's `DeployProfile.toString()` form: `active@sshId@profileId`
/// where `active` may be omitted (defaults to active), as in `sshId@profileId`.
fn parse_legacy_entry(s: &str) -> Result<RunConfigEntry, String> {
    let parts: Vec<&str> = s.trim().split('@').collect();
    let (active, ssh, profile) = match parts.as_slice() {
        [ssh, profile] => (true, *ssh, *profile),
        [active, ssh, profile] => (parse_active(active)?, *ssh, *profile),
        _ => return Err("应为 active@sshId@profileId 或 sshId@profileId".to_owned()),
    };
    Ok(RunConfigEntry {
        active,
        ssh_id: ssh.trim().parse::<i32>().map_err(|_| "主机 ID 不是数字".to_owned())?,
        profile_id: profile.trim().parse::<i32>().map_err(|_| "上传配置 ID 不是数字".to_owned())?,
    })
}

fn parse_active(s: &str) -> Result<bool, String> {
    match s.trim() {
        "1" | "true" | "TRUE" => Ok(true),
        "0" | "false" | "FALSE" => Ok(false),
        _ => Err("active 应为 0/1".to_owned()),
    }
}

/// The Windows waiter script: pure ASCII so Windows PowerShell 5.1 reads it
/// correctly without a BOM. It follows `$Log` from its current offset, writes
/// the new UTF-8 bytes straight to stdout (so non-ASCII log text is preserved)
/// and, once `$Done` exists with `0` or `1`, exits with that code.
pub const WAIT_PS1: &str = r#"param([string]$Done, [string]$Log)
$ErrorActionPreference = 'SilentlyContinue'
$out = [Console]::OpenStandardOutput()
$script:offset = [int64]0
function Write-New {
    if (-not (Test-Path -LiteralPath $Log)) { return }
    try {
        $fs = [System.IO.File]::Open($Log, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
        $len = $fs.Length
        if ($len -lt $script:offset) { $script:offset = [int64]0 }
        if ($len -gt $script:offset) {
            [void]$fs.Seek($script:offset, [System.IO.SeekOrigin]::Begin)
            $count = [int]($len - $script:offset)
            $buf = New-Object byte[] $count
            $read = 0
            while ($read -lt $count) {
                $n = $fs.Read($buf, $read, $count - $read)
                if ($n -le 0) { break }
                $read += $n
            }
            if ($read -gt 0) {
                $out.Write($buf, 0, $read)
                $out.Flush()
                $script:offset += $read
            }
        }
        $fs.Close()
    } catch {}
}
while ($true) {
    Write-New
    if (Test-Path -LiteralPath $Done) { break }
    Start-Sleep -Milliseconds 200
}
Write-New
$code = 1
try { $code = [int]((Get-Content -Raw -LiteralPath $Done).Trim()) } catch { $code = 1 }
if ($code -eq 0) { exit 0 } else { exit 1 }
"#;

/// The POSIX waiter script (`sh`), same contract as [`WAIT_PS1`].
pub const WAIT_SH: &str = r#"#!/bin/sh
done="$1"
log="$2"
off=0
while :; do
    if [ -f "$log" ]; then
        size=$(wc -c < "$log" | tr -d ' ')
        if [ "$size" -lt "$off" ]; then off=0; fi
        if [ "$size" -gt "$off" ]; then
            tail -c "+$((off + 1))" "$log"
            off=$size
        fi
    fi
    if [ -f "$done" ]; then break; fi
    sleep 0.2 2>/dev/null || sleep 1
done
if [ -f "$log" ]; then
    size=$(wc -c < "$log" | tr -d ' ')
    if [ "$size" -gt "$off" ]; then tail -c "+$((off + 1))" "$log"; fi
fi
code=$(tr -d ' \r\n' < "$done" 2>/dev/null)
[ "$code" = "0" ] && exit 0 || exit 1
"#;

impl EasyDeploy {
    /// Data the run configuration form needs: hosts, upload profiles and the
    /// command title shown in the "Command" column.
    pub fn runconfig_state(&self) -> Value {
        let servers: Vec<Value> = self
            .cfg
            .ssh_servers
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "label": s.label(),
                    "ip": s.ip,
                    "port": s.port,
                    "username": s.username,
                    "tags": s.tags,
                    "description": s.description,
                })
            })
            .collect();
        let profiles: Vec<Value> = self
            .cfg
            .upload_profiles
            .iter()
            .map(|p| {
                let post_id = p.effective_post_command_id();
                let cmd: Option<&Command> = post_id.and_then(|id| self.cfg.command(id));
                json!({
                    "id": p.id,
                    "name": p.name,
                    "sshId": p.ssh_id,
                    "file": p.file,
                    "location": p.location,
                    "exclude": p.exclude,
                    "preCommandId": p.pre_command_id,
                    "postCommandId": p.post_command_id,
                    "commandId": p.command_id,
                    "effectivePostCommandId": post_id,
                    "postCommandTitle": cmd.map(|c| c.title.clone()).unwrap_or_default(),
                    "postCommandSharable": cmd.map(|c| c.sharable).unwrap_or(false),
                })
            })
            .collect();
        json!({
            "servers": servers,
            "profiles": profiles,
            // Tag colors (`tag -> #rrggbb`) so the form can draw colored tag badges.
            "tagColors": self.cfg.tag_colors,
            // The IDE's UI language as a BCP 47 tag (`en`, `zh-CN`, ...); the
            // embedded form follows it so its labels match the host dialog.
            "locale": host::locale(),
        })
    }

    /// `prepareCommand` of the Easy Deploy run configuration: starts the
    /// deployment job and returns the launch patch the IDE should run (the
    /// waiter script).
    pub fn run_config_prepare(&mut self, ctx: &Invocation, arg: Option<&str>) -> Result<String, OpError> {
        let raw = arg.ok_or_else(|| OpError::invalid("运行配置参数缺失：该命令只由 Run/Debug Configurations 调用。"))?;
        let snap: Snapshot = serde_json::from_str(raw).map_err(|e| OpError::invalid(format!("运行配置数据格式错误：{e}")))?;
        let entries = parse_entries(snap.params.get(PARAM_PROFILES).map(String::as_str).unwrap_or("")).map_err(OpError::invalid)?;
        let active: Vec<RunConfigEntry> = entries.iter().filter(|e| e.active).cloned().collect();
        if active.is_empty() {
            return Err(OpError::invalid(
                "运行配置没有启用任何部署项：请在“Deploy profile”表格中添加主机与上传配置，并勾选 Active 后重试。",
            ));
        }
        let parallel = match snap.params.get(PARAM_PARALLEL).map(|s| s.trim().to_ascii_lowercase()) {
            Some(v) if v == "1" || v == "true" => true,
            _ => false,
        };
        // Remember this configuration in the deploy page's list (the IDE has
        // no API to list saved run configurations; the snapshot is what we see).
        let title_for_record = if snap.name.trim().is_empty() { "Run configuration".to_owned() } else { snap.name.trim().to_owned() };
        let run_configs = store::upsert_run_config(store::RunConfigRecord {
            id: None,
            name: title_for_record,
            entries: entries
                .iter()
                .map(|e| store::RunConfigRecordEntry { active: e.active, ssh_id: e.ssh_id, profile_id: e.profile_id })
                .collect(),
            parallel,
            origin: "run".to_owned(),
            updated_at: localpath::now_unix(),
        });
        // Push the refreshed registry to an open panel right away, so the
        // deploy page shows the configuration without a manual refresh.
        let _ = host::post_view_message(
            VIEW_ID,
            &json!({ "op": "run-configs", "runConfigs": run_configs }).to_string(),
        );
        let is_windows = self.host_is_windows();
        if is_windows && !self.can_run_powershell() {
            return Err(OpError::msg(
                "denied",
                "运行配置需要可选权限 process:powershell（用于在 Run 控制台实时显示部署日志并返回退出码）。请在 设置 → 插件 → Easy Deploy → 权限 中授权后重试。",
            ));
        }
        if !is_windows && !self.caps.iter().any(|c| c == "process:sh") {
            return Err(OpError::msg(
                "denied",
                "运行配置需要可选权限 process:sh（用于在 Run 控制台等待并显示部署日志）。请在 设置 → 插件 → Easy Deploy → 权限 中授权后重试。",
            ));
        }

        let mut targets: Vec<JobTarget> = Vec::new();
        for (i, entry) in active.iter().enumerate() {
            let server = self
                .cfg
                .server(entry.ssh_id)
                .cloned()
                .ok_or_else(|| OpError::invalid(format!("运行配置引用的主机 #{} 不存在，请重新选择部署项。", entry.ssh_id)))?;
            let profile = self
                .cfg
                .profile(entry.profile_id)
                .cloned()
                .ok_or_else(|| OpError::invalid(format!("运行配置引用的上传配置 #{} 不存在，请重新选择部署项。", entry.profile_id)))?;
            if profile.ssh_id != server.id {
                return Err(OpError::invalid(format!(
                    "上传配置 [{}] 不属于主机 [{}]，请重新选择部署项。",
                    profile.name,
                    server.label()
                )));
            }
            self.check_auth(server.id)?;
            let steps = self.upload_steps(ctx, &server, &profile);
            targets.push(JobTarget::new(
                (i + 1) as i32,
                server.id,
                server.label(),
                Some(profile.id),
                profile.name.clone(),
                steps,
            ));
        }

        let title = if snap.name.trim().is_empty() { "Run configuration".to_owned() } else { snap.name.trim().to_owned() };
        let max_parallel = if parallel { self.settings.parallelism.max(1) as usize } else { 1 };
        let mut job = Job::new("run-config", format!("Run [{title}]"), None, parallel, targets, max_parallel);

        self.run_seq += 1;
        let dir = host::fs::plugin_dir().map_err(|e| OpError::msg("io", format!("无法访问插件私有目录：{e}")))?;
        let stamp = format!("{}-{}", localpath::now_unix(), self.run_seq);
        let log_path = localpath::join(&dir, &format!("run-{stamp}.log"));
        let done_path = localpath::join(&dir, &format!("run-{stamp}.done"));
        let script_path = localpath::join(&dir, if is_windows { WAIT_SCRIPT_PS1 } else { WAIT_SCRIPT_SH });
        let script = if is_windows { WAIT_PS1 } else { WAIT_SH };
        host::fs::write_file(&script_path, script).map_err(|e| OpError::msg("io", format!("无法写入运行配置等待脚本：{e}")))?;
        let _ = host::fs::write_file(&log_path, "");
        job.run_log_path = Some(log_path.clone());
        job.run_done_path = Some(done_path.clone());
        let job_id = self.enqueue_job(job, ctx);

        let patch = if is_windows {
            json!({
                "command": "powershell",
                "args": [
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-WindowStyle",
                    "Hidden",
                    "-File",
                    script_path,
                    done_path,
                    log_path,
                ],
                "params": { "easyDeployRunJob": job_id.to_string() },
            })
        } else {
            json!({
                "command": "sh",
                "args": [script_path, done_path, log_path],
                "params": { "easyDeployRunJob": job_id.to_string() },
            })
        };
        Ok(patch.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_parse_from_json_and_legacy_strings() {
        let entries = parse_entries(
            r#"[{"active": true, "sshId": 2, "profileId": 5}, {"active": false, "sshId": 3, "profileId": 9}]"#,
        )
        .unwrap();
        assert_eq!(
            entries,
            vec![
                RunConfigEntry { active: true, ssh_id: 2, profile_id: 5 },
                RunConfigEntry { active: false, ssh_id: 3, profile_id: 9 },
            ]
        );
        // Legacy easy-deploy strings: active@ssh@profile and ssh@profile (active by default).
        let legacy = parse_entries(r#"["1@4@7", "8@9", "0@1@2"]"#).unwrap();
        assert_eq!(
            legacy,
            vec![
                RunConfigEntry { active: true, ssh_id: 4, profile_id: 7 },
                RunConfigEntry { active: true, ssh_id: 8, profile_id: 9 },
                RunConfigEntry { active: false, ssh_id: 1, profile_id: 2 },
            ]
        );
        assert!(parse_entries("").unwrap().is_empty());
        assert!(parse_entries("not json").is_err());
        assert!(parse_entries("{}").is_err());
        assert!(parse_entries(r#"["1@x@2"]"#).is_err());
        assert!(parse_entries(r#"[{"sshId": 1}]"#).is_err());
    }

    #[test]
    fn waiter_scripts_are_ascii_and_reference_their_arguments() {
        assert!(WAIT_PS1.is_ascii(), "PowerShell 5.1 reads BOM-less scripts as ANSI");
        assert!(WAIT_PS1.contains("$Done") && WAIT_PS1.contains("$Log"));
        assert!(WAIT_PS1.contains("param([string]$Done, [string]$Log)"));
        assert!(WAIT_SH.is_ascii());
        assert!(WAIT_SH.contains("exit 0") && WAIT_SH.contains("exit 1"));
        assert!(WAIT_SCRIPT_PS1.ends_with(".ps1") && WAIT_SCRIPT_SH.ends_with(".sh"));
    }

    #[test]
    fn snapshot_tolerates_extra_fields_and_missing_params() {
        let snap: Snapshot = serde_json::from_str(
            r#"{"id":"user:1","name":"部署","kind":"plugin:moyisuosheng.easy-deploy:easy-deploy-run","mode":"run","params":{"parallelExec":"1"},"beforeLaunch":[]}"#,
        )
        .unwrap();
        assert_eq!(snap.name, "部署");
        assert_eq!(snap.params.get(PARAM_PARALLEL).map(String::as_str), Some("1"));
        assert!(snap.params.get(PARAM_PROFILES).is_none());
    }
}

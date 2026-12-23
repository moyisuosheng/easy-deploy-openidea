//! Arthas based hot reload, mirroring easy-deploy's `HotReloadServiceImpl`:
//! the tool pack lives in `/tmp/EasyDeploy/tool/arthas-bin`, attached process
//! ports in `/tmp/EasyDeploy/proc/<pid>` and uploaded classes in
//! `/tmp/EasyDeploy/classes/<module>/<package>/`.

use crate::engine::{mkdir_chain, OpError};
use crate::localpath;
use crate::model::PLUGIN_VERSION;
use crate::sftp;
use crate::store;
use crate::EasyDeploy;
use openidea_plugin::{host, HttpRequest, Invocation, NotificationLevel};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const TOOL_DIR: &str = "/tmp/EasyDeploy/tool";
pub const ARTHAS_BIN_DIR: &str = "/tmp/EasyDeploy/tool/arthas-bin";
pub const ARTHAS_JAR: &str = "/tmp/EasyDeploy/tool/arthas-bin/arthas-boot.jar";
pub const PROC_DIR: &str = "/tmp/EasyDeploy/proc";
pub const CLASSES_DIR: &str = "/tmp/EasyDeploy/classes";
pub const DEFAULT_HTTP_PORT: u32 = 3658;
const ARTHAS_DOWNLOAD_URL: &str = "https://arthas.aliyun.com/download/latest_version?mirror=aliyun";
const PART_LIMIT: usize = 8 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 48 * 1024 * 1024;

/// Persisted hot reload preferences and tool locations.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HotState {
    /// A locally chosen archive (`.zip` or `.tar.gz`).
    pub tool_archive: String,
    /// Local parts of the archive downloaded from the Arthas mirror.
    pub tool_parts: Vec<String>,
    pub last_host_id: Option<i32>,
    pub last_pid: String,
    pub http_port: u32,
}

impl Default for HotState {
    fn default() -> Self {
        Self { tool_archive: String::new(), tool_parts: Vec::new(), last_host_id: None, last_pid: String::new(), http_port: 0 }
    }
}

impl HotState {
    pub fn load() -> Self {
        host::storage::get(store::KEY_HOT).ok().flatten().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string(self) {
            let _ = host::storage::set(store::KEY_HOT, &text);
        }
    }

    pub fn suggested_port(&self) -> u32 {
        if self.http_port >= 1024 { self.http_port } else { DEFAULT_HTTP_PORT }
    }
}

/// Where a compiled class lives relative to the build output and how it maps
/// onto `/tmp/EasyDeploy/classes`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassTarget {
    pub abs: String,
    pub rel: String,
    pub module: String,
    pub package_dir: String,
    pub file_name: String,
    pub class_name: String,
}

/// Derives the module / package of a compiled class from its path.
/// Understands Maven (`target/classes`), Gradle (`build/classes/java/main`,
/// `build/classes/kotlin/main`) and a plain `classes/` folder.
pub fn analyze_class_path(abs: &str, project_root: Option<&str>) -> Option<ClassTarget> {
    let norm = localpath::normalize(abs);
    let fwd = norm.replace('\\', "/");
    let (prefix, mut rel): (&str, &str) = if let Some(pos) = fwd.find("/target/classes/") {
        (&fwd[..pos], &fwd[pos + "/target/classes/".len()..])
    } else if let Some(pos) = fwd.find("/build/classes/") {
        (&fwd[..pos], &fwd[pos + "/build/classes/".len()..])
    } else if let Some(pos) = fwd.find("/classes/") {
        (&fwd[..pos], &fwd[pos + "/classes/".len()..])
    } else {
        return None;
    };
    for skip in ["java/main/", "kotlin/main/", "java/test/", "kotlin/test/"] {
        if let Some(rest) = rel.strip_prefix(skip) {
            rel = rest;
            break;
        }
    }
    let rel = rel.trim_start_matches('/').to_owned();
    if !rel.ends_with(".class") {
        return None;
    }
    let file_name = localpath::file_name(&rel);
    let package_dir = match rel.rfind('/') {
        Some(pos) => rel[..pos].to_owned(),
        None => String::new(),
    };
    let module = match project_root.and_then(|r| localpath::relative_to(prefix, r)) {
        Some(r) if r.is_empty() => "root".to_owned(),
        Some(r) => r.replace('/', "_"),
        None => {
            let name = localpath::file_name(prefix);
            if name.is_empty() { "root".to_owned() } else { name }
        }
    };
    let class_name = rel.trim_end_matches(".class").replace('/', ".");
    let display_rel = match project_root.and_then(|r| localpath::relative_to(&norm, r)) {
        Some(r) if !r.is_empty() => r,
        _ => norm.clone(),
    };
    Some(ClassTarget { abs: norm, rel: display_rel, module, package_dir, file_name, class_name })
}

impl ClassTarget {
    pub fn remote_dir(&self) -> String {
        if self.package_dir.is_empty() {
            format!("{CLASSES_DIR}/{}", self.module)
        } else {
            format!("{CLASSES_DIR}/{}/{}", self.module, self.package_dir)
        }
    }

    pub fn remote_file(&self) -> String {
        format!("{}/{}", self.remote_dir(), self.file_name)
    }
}

fn tail(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.len() <= max {
        return t.to_owned();
    }
    // Cut on a char boundary.
    let mut start = t.len() - max;
    while !t.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &t[start..])
}

fn combined_output(out: &openidea_plugin::ProcessOutput) -> String {
    let mut s = out.stdout.trim().to_owned();
    if !out.stderr.trim().is_empty() {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(out.stderr.trim());
    }
    s
}

fn sftp_mkdir_ignore(path: &str) -> String {
    format!("-mkdir {}\n", sftp::sftp_quote(path))
}

impl EasyDeploy {
    // -----------------------------------------------------------------------
    // Tool pack management
    // -----------------------------------------------------------------------

    /// Downloads the Arthas distribution from the Aliyun mirror and stores it
    /// in the plugin's private directory as parts of at most 8 MiB (the host
    /// limits single file writes to 16 MiB while the archive is ~17 MB).
    pub fn hot_download(&mut self) -> Result<Value, OpError> {
        let dir = host::fs::plugin_dir().map_err(|e| crate::engine::host_error("无法访问插件数据目录", &e))?;
        let mut url = ARTHAS_DOWNLOAD_URL.to_owned();
        let mut stream = None;
        for _ in 0..5 {
            let mut req = HttpRequest::get(&url);
            req.timeout_ms = Some(60_000);
            let s = host::fetch_stream(&req).map_err(|e| crate::engine::host_error("下载 Arthas 工具包", &e))?;
            let status = s.status();
            if (300..400).contains(&status) {
                let headers = s.headers();
                s.close();
                let location = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                    .map(|(_, v)| v.trim().to_owned());
                match location {
                    Some(loc) if loc.starts_with("https://") => url = loc,
                    Some(loc) if loc.starts_with('/') => {
                        let host_part = url.split('/').nth(2).unwrap_or("arthas.aliyun.com").to_owned();
                        url = format!("https://{host_part}{loc}");
                    }
                    _ => {
                        return Err(OpError::msg(
                            "download_failed",
                            format!("下载地址返回了重定向（HTTP {status}），但没有可用的 Location 头。"),
                        ))
                    }
                }
                continue;
            }
            if status != 200 {
                s.close();
                return Err(OpError::msg("download_failed", format!("下载 Arthas 工具包失败：HTTP {status}（{url}）。")));
            }
            stream = Some(s);
            break;
        }
        let Some(stream) = stream else {
            return Err(OpError::msg("download_failed", "下载 Arthas 工具包失败：重定向次数过多。"));
        };

        let mut parts: Vec<String> = Vec::new();
        let mut current: Vec<u8> = Vec::new();
        let mut total = 0usize;
        loop {
            let chunk = stream
                .read(262_144, 60_000)
                .map_err(|e| crate::engine::host_error("下载 Arthas 工具包", &e))?;
            total += chunk.bytes.len();
            if total > MAX_ARCHIVE_BYTES {
                stream.close();
                return Err(OpError::msg("download_failed", "Arthas 工具包超过 48 MiB，已中止下载。"));
            }
            current.extend_from_slice(&chunk.bytes);
            if current.len() >= PART_LIMIT {
                let path = flush_part(&dir, parts.len(), &current)?;
                parts.push(path);
                current.clear();
            }
            if chunk.done {
                break;
            }
        }
        stream.close();
        if !current.is_empty() || parts.is_empty() {
            let path = flush_part(&dir, parts.len(), &current)?;
            parts.push(path);
        }
        if total == 0 {
            return Err(OpError::msg("download_failed", "下载 Arthas 工具包失败：服务器返回了空内容。"));
        }
        self.hot.tool_archive.clear();
        self.hot.tool_parts = parts.clone();
        self.hot.save();
        self.push_op_log_i18n(
            "info",
            format!("Arthas tool pack downloaded ({total} bytes, {} part(s))", parts.len()),
            format!("Arthas 工具包已下载（{total} 字节，{} 个分片）", parts.len()),
        );
        Ok(json!({
            "size": total,
            "parts": parts.len(),
            "path": parts.first().cloned().unwrap_or_default(),
            "tool": self.hot,
        }))
    }

    /// Remembers a user-picked local archive.
    pub fn hot_set_archive(&mut self, path: &str) -> Result<Value, OpError> {
        let p = localpath::normalize(path);
        if p.is_empty() {
            return Err(OpError::invalid("未选择文件。"));
        }
        self.hot.tool_archive = p.clone();
        self.hot.tool_parts.clear();
        self.hot.save();
        Ok(json!({ "archive": p, "tool": self.hot }))
    }

    pub fn hot_clear_archive(&mut self) -> Value {
        self.hot.tool_archive.clear();
        self.hot.tool_parts.clear();
        self.hot.save();
        json!({ "tool": self.hot })
    }

    /// Uploads the prepared tool pack to the host and initializes
    /// `/tmp/EasyDeploy/tool/arthas-bin`.
    pub fn hot_upload(&mut self, host_id: i32) -> Result<Value, OpError> {
        if self.cfg.server(host_id).is_none() {
            return Err(OpError::not_found(format!("主机 #{host_id} 不存在")));
        }
        self.check_auth(host_id)?;
        let uses_parts = !self.hot.tool_parts.is_empty();
        let extract: &'static str;
        if uses_parts {
            let parts = self.hot.tool_parts.clone();
            let mut lines: Vec<String> = Vec::new();
            lines.push(sftp_mkdir_ignore(TOOL_DIR));
            for (i, p) in parts.iter().enumerate() {
                lines.push(sftp::cmd_put(&localpath::to_forward_slashes(p), &format!("{TOOL_DIR}/.arthas.part{i}")));
            }
            let out = self.run_sftp_batch_sync(host_id, &lines, "arthas-upload")?;
            if out.status != Some(0) {
                return Err(OpError::msg("sftp_failed", format!("上传 Arthas 工具包失败：{}", tail(&combined_output(&out), 600))));
            }
            let cats: Vec<String> = (0..parts.len()).map(|i| format!(".arthas.part{i}")).collect();
            let join_cmd = format!("cd {TOOL_DIR} && cat {} > arthas.zip && rm -f .arthas.part* && echo JOINED", cats.join(" "));
            let joined = self.exec_remote_sync(host_id, &join_cmd, 1024 * 1024)?;
            if joined.status != Some(0) || !joined.stdout.contains("JOINED") {
                return Err(OpError::msg("failed", format!("合并 Arthas 工具包分片失败：{}", tail(&combined_output(&joined), 600))));
            }
            extract = "(unzip -o -q arthas.zip -d extract_tmp 2>/dev/null || (cd extract_tmp && jar xf ../arthas.zip))";
        } else if !self.hot.tool_archive.is_empty() {
            let local = self.hot.tool_archive.clone();
            let low = local.to_ascii_lowercase();
            let (remote_name, kind) = if low.ends_with(".zip") {
                ("arthas.zip", "zip")
            } else if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
                ("arthas.tar.gz", "tar")
            } else {
                return Err(OpError::invalid("仅支持 .zip 或 .tar.gz 格式的 Arthas 工具包（例如 arthas-packaging-*-bin.zip）。"));
            };
            extract = if kind == "zip" {
                "(unzip -o -q arthas.zip -d extract_tmp 2>/dev/null || (cd extract_tmp && jar xf ../arthas.zip))"
            } else {
                "tar -xzf arthas.tar.gz -C extract_tmp"
            };
            let lines: Vec<String> = vec![
                sftp_mkdir_ignore(TOOL_DIR),
                sftp::cmd_put(&localpath::to_forward_slashes(&local), &format!("{TOOL_DIR}/{remote_name}")),
            ];
            let out = self.run_sftp_batch_sync(host_id, &lines, "arthas-upload")?;
            if out.status != Some(0) {
                return Err(OpError::msg("sftp_failed", format!("上传 Arthas 工具包失败：{}", tail(&combined_output(&out), 600))));
            }
        } else {
            return Err(OpError::invalid("尚未准备 Arthas 工具包：请先点击“下载 Arthas 工具包”（约 17 MB），或选择本地 arthas-packaging zip/tar.gz 压缩包。"));
        }

        let cmd = format!(
            "cd {TOOL_DIR} && rm -rf extract_tmp arthas-bin && mkdir -p extract_tmp && {extract} && J=$(find extract_tmp -name arthas-boot.jar | head -n 1) && test -n \"$J\" && mv \"$(dirname \"$J\")\" arthas-bin && rm -rf extract_tmp && test -f {ARTHAS_JAR} && echo ARTHAS_OK"
        );
        let out = self.exec_remote_sync(host_id, &cmd, 2 * 1024 * 1024)?;
        let text = combined_output(&out);
        if out.status == Some(0) && out.stdout.contains("ARTHAS_OK") {
            let _ = host::notify(NotificationLevel::Info, "Arthas Pack", "Tool kit initialization successful");
            self.push_op_log_i18n("info", format!("Arthas tool pack ready on host #{host_id}"), format!("Arthas 工具包已在主机 #{host_id} 就绪"));
            Ok(json!({ "ready": true, "message": "Tool kit initialization successful" }))
        } else {
            let _ = host::notify(NotificationLevel::Error, "Arthas Pack", "Tool kit initialization failed");
            Err(OpError::msg(
                "failed",
                format!("Arthas 工具包初始化失败（远端可能既没有 unzip 也没有 jar）：{}", tail(&text, 600)),
            ))
        }
    }

    // -----------------------------------------------------------------------
    // Remote inspection
    // -----------------------------------------------------------------------

    /// Checks whether Arthas is installed and lists the Java processes (`jps`).
    pub fn hot_env(&mut self, host_id: i32) -> Result<Value, OpError> {
        if self.cfg.server(host_id).is_none() {
            return Err(OpError::not_found(format!("主机 #{host_id} 不存在")));
        }
        self.check_auth(host_id)?;
        let jar = self.exec_remote_sync(host_id, &format!("test -f {ARTHAS_JAR} && echo ARTHAS_OK || echo ARTHAS_MISSING"), 64 * 1024)?;
        let arthas_ready = jar.stdout.contains("ARTHAS_OK");

        let ports_out = self.exec_remote_sync(
            host_id,
            &format!("for f in {PROC_DIR}/*; do [ -f \"$f\" ] && echo \"$(basename \"$f\")=$(cat \"$f\")\"; done; true"),
            256 * 1024,
        )?;
        let mut ports: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        for line in ports_out.stdout.lines() {
            if let Some((pid, port)) = line.trim().split_once('=') {
                if let Ok(p) = port.trim().parse::<u32>() {
                    ports.insert(pid.trim().to_owned(), p);
                }
            }
        }

        let jps = self.exec_remote_sync(host_id, "bash -lc 'jps -l'", 1024 * 1024)?;
        let mut processes: Vec<Value> = Vec::new();
        let mut warning = String::new();
        if jps.status != Some(0) && jps.stdout.trim().is_empty() {
            warning = format!("无法执行 jps（需要 JDK）：{}", tail(&combined_output(&jps), 300));
        }
        for line in jps.stdout.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut it = line.splitn(2, char::is_whitespace);
            let pid = it.next().unwrap_or("").trim();
            let name = it.next().unwrap_or("").trim();
            if pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if name.contains("Jps") || name == "jps" {
                continue;
            }
            let http_port = ports.get(pid).copied();
            processes.push(json!({
                "pid": pid,
                "name": if name.is_empty() { "-" } else { name },
                "httpPort": http_port,
                "attached": http_port.is_some(),
            }));
        }
        Ok(json!({
            "arthasReady": arthas_ready,
            "processes": processes,
            "warning": warning,
            "tool": self.hot,
            "suggestedPort": self.hot.suggested_port(),
            "defaultPort": DEFAULT_HTTP_PORT,
        }))
    }

    fn read_http_port(&mut self, host_id: i32, pid: &str) -> Result<Option<u32>, OpError> {
        let out = self.exec_remote_sync(host_id, &format!("cat {PROC_DIR}/{pid} 2>/dev/null; true"), 16 * 1024)?;
        Ok(out.stdout.trim().lines().next().and_then(|l| l.trim().parse::<u32>().ok()))
    }

    fn is_attached(&mut self, host_id: i32, pid: &str, http_port: u32) -> Result<bool, OpError> {
        let cmd = format!(
            "curl -Ss -XPOST http://127.0.0.1:{http_port}/api -d '{{\"action\": \"exec\",\"command\": \"session\"}}' | awk -F 'javaPid\":' '{{print $2}}' | awk -F ',' '{{print $1}}'"
        );
        let out = self.exec_remote_sync(host_id, &cmd, 512 * 1024)?;
        let wanted = pid.trim();
        Ok(out.stdout.lines().any(|l| l.trim() == wanted))
    }

    /// Reports whether `pid` is attached and on which HTTP port.
    pub fn hot_status(&mut self, host_id: i32, pid: &str) -> Result<Value, OpError> {
        let pid = pid.trim();
        if self.cfg.server(host_id).is_none() {
            return Err(OpError::not_found(format!("主机 #{host_id} 不存在")));
        }
        let Some(port) = self.read_http_port(host_id, pid)? else {
            return Ok(json!({ "attached": false, "httpPort": Value::Null }));
        };
        let attached = self.is_attached(host_id, pid, port)?;
        Ok(json!({ "attached": attached, "httpPort": port }))
    }

    /// Attaches Arthas to a Java process (`-attach-only`) and remembers the
    /// HTTP port in `/tmp/EasyDeploy/proc/<pid>`.
    pub fn hot_attach(&mut self, host_id: i32, pid: &str, http_port: Option<u32>) -> Result<Value, OpError> {
        let pid = pid.trim().to_owned();
        if pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
            return Err(OpError::invalid("无效的进程号（pid）。"));
        }
        if self.cfg.server(host_id).is_none() {
            return Err(OpError::not_found(format!("主机 #{host_id} 不存在")));
        }
        self.check_auth(host_id)?;
        let port = http_port.unwrap_or_else(|| self.hot.suggested_port());
        if !(1024..=60000).contains(&port) {
            return Err(OpError::invalid("HTTP 端口必须在 1024–60000 之间（Telnet 端口为 HTTP 端口 + 1）。"));
        }

        // Already attached (tracked in the proc dir)?
        if let Some(existing) = self.read_http_port(host_id, &pid)? {
            if self.is_attached(host_id, &pid, existing)? {
                self.hot.last_host_id = Some(host_id);
                self.hot.last_pid = pid.clone();
                self.hot.http_port = existing;
                self.hot.save();
                return Ok(json!({ "attached": true, "already": true, "httpPort": existing }));
            }
        }

        let jar = self.exec_remote_sync(host_id, &format!("test -f {ARTHAS_JAR} && echo ARTHAS_OK || echo ARTHAS_MISSING"), 64 * 1024)?;
        if !jar.stdout.contains("ARTHAS_OK") {
            return Err(OpError::invalid("远端尚未安装 Arthas 工具包：请先在 Hot Reload 页完成工具包的下载/上传与初始化。"));
        }
        let attach_cmd = format!(
            "bash -lc 'java -jar {ARTHAS_JAR} -attach-only {pid} --telnet-port {} --http-port {port}'",
            port + 1
        );
        let out = self.exec_remote_sync(host_id, &attach_cmd, 4 * 1024 * 1024)?;
        let text = combined_output(&out);
        let attached = out.status == Some(0) && self.is_attached(host_id, &pid, port).unwrap_or(false);
        if !attached {
            let _ = host::notify(NotificationLevel::Error, "Arthas", "Attach Process Failed");
            return Err(OpError::msg(
                "attach_failed",
                format!(
                    "Attach Process Failed: {}",
                    if text.is_empty() { format!("exit code {:?}", out.status) } else { tail(&text, 600) }
                ),
            ));
        }
        let mark = self.exec_remote_sync(host_id, &format!("mkdir -p {PROC_DIR} && echo '{port}' > {PROC_DIR}/{pid}"), 64 * 1024)?;
        if mark.status != Some(0) {
            return Err(OpError::msg("failed", format!("记录 Arthas 端口失败：{}", tail(&combined_output(&mark), 300))));
        }
        self.hot.last_host_id = Some(host_id);
        self.hot.last_pid = pid.clone();
        self.hot.http_port = port;
        self.hot.save();
        let _ = host::notify(NotificationLevel::Info, "Arthas", &format!("Attach process [{pid}] successful"));
        self.push_op_log_i18n(
            "info",
            format!("Attach process [{pid}] successful, http port {port}"),
            format!("附加进程 [{pid}] 成功，HTTP 端口 {port}"),
        );
        Ok(json!({ "attached": true, "already": false, "httpPort": port }))
    }

    // -----------------------------------------------------------------------
    // Hot reload (retransform)
    // -----------------------------------------------------------------------

    /// Uploads a compiled class file to `/tmp/EasyDeploy/classes/...` and asks
    /// Arthas to `retransform` it.
    pub fn hot_retransform(
        &mut self,
        ctx: &Invocation,
        host_id: i32,
        pid: &str,
        class_file: &str,
        http_port: Option<u32>,
    ) -> Result<Value, OpError> {
        let pid = pid.trim().to_owned();
        if pid.is_empty() {
            return Err(OpError::invalid("请先选择要热更新的 Java 进程。"));
        }
        if self.cfg.server(host_id).is_none() {
            return Err(OpError::not_found(format!("主机 #{host_id} 不存在")));
        }
        self.check_auth(host_id)?;
        let port = match http_port {
            Some(p) => p,
            None => match self.read_http_port(host_id, &pid)? {
                Some(p) => p,
                None => return Err(OpError::invalid(format!("进程 {pid} 尚未 attach，请先执行 Attach。"))),
            },
        };
        if !(1024..=60000).contains(&port) {
            return Err(OpError::invalid("无效的 HTTP 端口。"));
        }
        let abs = self.resolve_local(ctx, class_file);
        let st = self.local_stat(ctx, &abs)?;
        if st.kind == openidea_plugin::FileKind::Directory {
            return Err(OpError::invalid("请选择具体的 .class 文件，而不是目录。"));
        }
        let root = self.project_root_of(ctx);
        let target = analyze_class_path(&abs, root.as_deref()).ok_or_else(|| {
            OpError::invalid("类文件必须位于编译输出目录下（target/classes、build/classes 或 classes）。请先编译项目并选择对应的 .class 文件。")
        })?;
        let remote_dir = target.remote_dir();
        let remote_file = target.remote_file();

        // Upload the class file.
        let mut lines: Vec<String> = Vec::new();
        for d in mkdir_chain(&remote_dir) {
            lines.push(sftp_mkdir_ignore(&d));
        }
        lines.push(sftp::cmd_put(&localpath::to_forward_slashes(&abs), &remote_file));
        let out = self.run_sftp_batch_sync(host_id, &lines, "arthas-class")?;
        if out.status != Some(0) {
            return Err(OpError::msg("sftp_failed", format!("上传 class 文件失败：{}", tail(&combined_output(&out), 600))));
        }

        // Retransform through the Arthas HTTP API.
        let payload = format!("{{\"action\": \"exec\",\"command\": \"retransform {remote_file}\"}}");
        let curl_cmd = format!("curl -Ss -XPOST http://127.0.0.1:{port}/api -d '{}'", payload.replace('\'', "'\\''"));
        let res = self.exec_remote_sync(host_id, &curl_cmd, 4 * 1024 * 1024)?;
        let text = combined_output(&res);
        let succeeded = res.status == Some(0) && text.contains("SUCCEEDED") && !text.contains("\"FAILED\"");
        if !succeeded {
            let _ = host::notify(NotificationLevel::Error, "Arthas", "Arthas Retransform Failed");
            let detail = if text.is_empty() { format!("exit code {:?}", res.status) } else { tail(&text, 600) };
            return Err(OpError::msg("retransform_failed", format!("Arthas Retransform Failed: {detail}")));
        }
        self.hot.last_host_id = Some(host_id);
        self.hot.last_pid = pid.clone();
        self.hot.http_port = port;
        self.hot.save();
        let _ = host::notify(NotificationLevel::Info, "Arthas", "Class update successfully");
        self.push_op_log_i18n(
            "info",
            format!("Class update successfully: {} -> {remote_file}", target.class_name),
            format!("类更新成功：{} -> {remote_file}", target.class_name),
        );
        Ok(json!({
            "message": "Class update successfully",
            "className": target.class_name,
            "remotePath": remote_file,
            "module": target.module,
            "httpPort": port,
        }))
    }

    /// Lists compiled classes of the open project matching `query`.
    pub fn hot_classes(&self, ctx: &Invocation, query: &str) -> Result<Value, OpError> {
        let Some(p) = ctx.project() else {
            return Err(OpError::invalid("没有打开的项目：请先打开项目并完成编译。"));
        };
        let query = query.trim();
        if query.is_empty() {
            return Ok(json!({ "files": [] }));
        }
        let root = self.project_root_of(ctx);
        let mut all: Vec<String> = Vec::new();
        for glob in ["**/target/classes/**/*.class", "**/build/classes/**/*.class", "**/classes/**/*.class"] {
            if let Ok(found) = p.find_files(glob, 4000) {
                all.extend(found);
            }
        }
        all.sort();
        all.dedup();
        let q = query.to_ascii_lowercase();
        let mut files: Vec<ClassTarget> = Vec::new();
        for abs in all {
            let Some(t) = analyze_class_path(&abs, root.as_deref()) else { continue };
            let cn = t.class_name.to_ascii_lowercase();
            let simple = cn.rsplit('.').next().unwrap_or(&cn);
            if cn.contains(&q) || simple.starts_with(&q) {
                files.push(t);
            }
            if files.len() >= 200 {
                break;
            }
        }
        files.sort_by(|a, b| a.class_name.cmp(&b.class_name));
        Ok(json!({ "files": files }))
    }
}

fn flush_part(dir: &str, index: usize, bytes: &[u8]) -> Result<String, OpError> {
    let path = localpath::join(dir, &format!("arthas-packaging-{PLUGIN_VERSION}.part{index}"));
    host::fs::write_bytes(&path, bytes).map_err(|e| crate::engine::host_error("写入 Arthas 工具包缓存", &e))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_gradle_and_plain_class_paths_are_understood() {
        let t = analyze_class_path("D:/proj/order-service/target/classes/com/acme/Order.class", Some("D:/proj")).unwrap();
        assert_eq!(t.module, "order-service");
        assert_eq!(t.package_dir, "com/acme");
        assert_eq!(t.file_name, "Order.class");
        assert_eq!(t.class_name, "com.acme.Order");
        assert_eq!(t.remote_dir(), "/tmp/EasyDeploy/classes/order-service/com/acme");
        assert_eq!(t.remote_file(), "/tmp/EasyDeploy/classes/order-service/com/acme/Order.class");

        let g = analyze_class_path("/work/app/build/classes/java/main/com/acme/web/User.class", Some("/work/app")).unwrap();
        assert_eq!(g.module, "root");
        assert_eq!(g.package_dir, "com/acme/web");
        assert_eq!(g.class_name, "com.acme.web.User");

        let k = analyze_class_path("/work/app/build/classes/kotlin/main/com/acme/Kt.class", Some("/work/app")).unwrap();
        assert_eq!(k.package_dir, "com/acme");

        let plain = analyze_class_path("/tmp/out/classes/DefaultPkg.class", None).unwrap();
        assert_eq!(plain.package_dir, "");
        assert_eq!(plain.class_name, "DefaultPkg");
        assert_eq!(plain.remote_file(), "/tmp/EasyDeploy/classes/out/DefaultPkg.class");
        // "DefaultPkg.class" alone has no classes directory.
        assert!(analyze_class_path("/tmp/DefaultPkg.class", None).is_none());
    }

    #[test]
    fn hot_state_suggests_default_port() {
        let s = HotState::default();
        assert_eq!(s.suggested_port(), DEFAULT_HTTP_PORT);
        let s = HotState { http_port: 4000, ..Default::default() };
        assert_eq!(s.suggested_port(), 4000);
    }

    #[test]
    fn tail_truncates_on_char_boundary() {
        let s = "错误信息";
        let t = tail(s, 7);
        assert!(t.starts_with('…'));
        assert!(t.ends_with("信息"));
        assert_eq!(tail("short", 100), "short");
    }
}

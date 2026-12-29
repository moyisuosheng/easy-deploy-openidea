//! Builds system OpenSSH command lines (`ssh`, `sftp`, `scp`, optionally wrapped
//! by `sshpass`) from the stored host configuration.
//!
//! Passwords and passphrases are supplied by the caller from the in-memory
//! session cache and are never put on the command line:
//!
//! * with `sshpass` they travel through `SSHPASS` (`sshpass -e`);
//! * otherwise, on Windows, they are handed to OpenSSH's own askpass hook:
//!   `SSH_ASKPASS` points to a `.cmd` helper that echoes the
//!   `EASYDEPLOY_ASKPASS_SECRET` environment variable, and
//!   `SSH_ASKPASS_REQUIRE=force` makes ssh/scp/sftp always use it. Interactive
//!   terminals (`Purpose::Interactive`) use the same hook so a cached secret
//!   signs in automatically; with no cached secret the terminal prompts the
//!   user as usual.
//!
//! Private-key passphrases need extra care: the askpass helper returns the one
//! secret it is given for *any* prompt. A passphrase is therefore only
//! autofilled for a direct (single-hop) connection, with authentication
//! restricted to public keys (`PreferredAuthentications=publickey`,
//! `PasswordAuthentication=no`, `KbdInteractiveAuthentication=no`) so a
//! declined key can never fall back to a remote password or
//! keyboard-interactive prompt that would receive the local passphrase.
//! Proxy chains (`-J`) do not forward `-o` options to jump hops and share the
//! same helper, so passphrases are not autofilled across jump hosts at all.
//!
//! Passwords have a similar hazard on a proxy chain: `-J` runs the jump
//! connections under the same `sshpass` pty / inherited askpass helper, so a
//! password meant for one hop also answers prompts of every other hop. A
//! password is therefore only autofilled when every host on the chain uses
//! password authentication with that same password. A mixed chain (password
//! plus key authentication) never autofills: a key host could decline its key
//! and fall back to a password prompt, which would otherwise receive the
//! other hop's password. Interactive terminals still open; the user types
//! each hop's credentials there.
//!
//! `sftp` commands are read from standard input instead of `-b batchfile`:
//! `-b` turns on BatchMode, which skips password/passphrase authentication
//! entirely (so neither sshpass nor askpass could answer the prompt).

use crate::model::{safe_host_token, AUTH_PASSWORD, SshServer};
use std::collections::HashMap;
use std::fmt;

/// Secrets cached in memory for the current plugin session, per host id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Secrets {
    pub password: Option<String>,
    pub passphrase: Option<String>,
}

impl Secrets {
    pub fn is_empty(&self) -> bool {
        self.password.as_deref().unwrap_or("").is_empty() && self.passphrase.as_deref().unwrap_or("").is_empty()
    }
}

/// Connection options derived from the plugin settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IoOptions {
    /// `accept-new` (default), `strict` or `off`.
    pub host_key_policy: String,
    pub connect_timeout: u32,
    pub keepalive: bool,
    pub heartbeat_interval: u32,
    /// Whether `process:sshpass` is granted and `sshpass` is installed.
    pub sshpass: bool,
    /// Path of the OpenSSH askpass helper (a `.cmd` script on Windows), when
    /// the built-in askpass fallback is available.
    pub askpass: Option<String>,
}

impl Default for IoOptions {
    fn default() -> Self {
        Self {
            host_key_policy: "accept-new".into(),
            connect_timeout: 10,
            keepalive: true,
            heartbeat_interval: 30,
            sshpass: false,
            askpass: None,
        }
    }
}

/// Why a command could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// The host uses password authentication but no password is cached for
    /// this session.
    PasswordMissing { host_id: i32, host: String },
    /// A password is needed, `sshpass` is not available for non-interactive
    /// use. The UI offers to open an interactive terminal instead.
    SshpassUnavailable { host_id: i32, host: String },
    /// More than one distinct password is required along the proxy chain.
    MultiplePasswords,
    /// Private-key authentication is selected but no key file is configured.
    EmptyKeyPath { host_id: i32, host: String },
    /// The private key has a cached passphrase, but the host is reached
    /// through a proxy chain; passphrase autofill is disabled across hops.
    PassphraseProxyUnavailable { host_id: i32, host: String },
    /// The proxy chain mixes password and key authentication. A shared
    /// password (sshpass or askpass) could be answered to a prompt from the
    /// other hop (e.g. a key host falling back to password authentication),
    /// leaking it across hosts; password autofill is disabled for such chains.
    PasswordProxyUnavailable { host_id: i32, host: String, password_host: String },
    /// A host's address or user name (target or a jump hop) would be parsed by
    /// OpenSSH as a command-line option or extra argument (option injection).
    InvalidHostIdentity { host: String },
    ProxyMissing { host_id: i32 },
    ProxyCycle,
}

impl AuthError {
    /// A stable machine-readable code for the web UI.
    pub fn code(&self) -> &'static str {
        match self {
            AuthError::PasswordMissing { .. } => "password_missing",
            AuthError::SshpassUnavailable { .. } => "sshpass_unavailable",
            AuthError::MultiplePasswords => "multiple_passwords",
            AuthError::EmptyKeyPath { .. } => "empty_key_path",
            AuthError::PassphraseProxyUnavailable { .. } => "passphrase_proxy_unavailable",
            AuthError::PasswordProxyUnavailable { .. } => "password_proxy_unavailable",
            AuthError::InvalidHostIdentity { .. } => "invalid_host_identity",
            AuthError::ProxyMissing { .. } => "proxy_missing",
            AuthError::ProxyCycle => "proxy_cycle",
        }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthError::PasswordMissing { host, .. } => write!(
                f,
                "No password is cached for this session for host [{host}]. Enter the password to continue."
            ),
            AuthError::SshpassUnavailable { host, .. } => write!(
                f,
                "Host [{host}] uses password authentication, but sshpass is not available. Use a private key, install sshpass, or open an interactive terminal and type the password there."
            ),
            AuthError::MultiplePasswords => {
                write!(f, "The proxy chain uses different passwords; only one sshpass password can be supplied.")
            }
            AuthError::EmptyKeyPath { host, .. } => {
                write!(f, "Private key authentication is selected for host [{host}] but no key file is configured.")
            }
            AuthError::PassphraseProxyUnavailable { host, .. } => write!(
                f,
                "Host [{host}] uses a passphrase-protected private key through a proxy chain. The passphrase is not filled automatically across jump hosts; type it in an interactive terminal or load the key into ssh-agent."
            ),
            AuthError::PasswordProxyUnavailable { host, password_host, .. } => write!(
                f,
                "Host [{host}] is reached through a proxy chain that mixes password authentication (host [{password_host}]) with private-key authentication. The password is not filled automatically across such a chain, because a key host could fall back to a password prompt and receive it; type the credentials in an interactive terminal or use the same authentication method on every hop."
            ),
            AuthError::InvalidHostIdentity { host } => {
                write!(f, "Host [{host}] has an invalid address or user name (it must not start with '-', or contain spaces or special characters).")
            }
            AuthError::ProxyMissing { host_id } => write!(f, "Proxy host #{host_id} does not exist."),
            AuthError::ProxyCycle => {
                write!(f, "Circular dependency in the host chain. Please check the proxy chain.")
            }
        }
    }
}

/// The proxy chain for a target host: `jumps` runs from the outermost jump host
/// to the jump host directly in front of the target.
#[derive(Clone, Debug)]
pub struct Chain {
    pub jumps: Vec<SshServer>,
    pub target: SshServer,
}

impl Chain {
    /// All hosts in connection order (outermost proxy first, target last).
    pub fn hosts(&self) -> Vec<&SshServer> {
        self.jumps.iter().chain(std::iter::once(&self.target)).collect()
    }
}

/// Resolves the proxy chain of `target_id`. Mirrors easy-deploy's
/// `SshConnectionManager`: the chain is followed through `proxy` links and a
/// cycle raises an error.
pub fn resolve_chain(servers: &[SshServer], target_id: i32) -> Result<Chain, AuthError> {
    let find = |id: i32| servers.iter().find(|s| s.id == id).cloned();
    let target = find(target_id).ok_or(AuthError::ProxyMissing { host_id: target_id })?;
    let mut jumps: Vec<SshServer> = Vec::new();
    let mut seen: Vec<i32> = vec![target.id];
    let mut cursor = target.proxy;
    while let Some(pid) = cursor {
        if seen.contains(&pid) {
            return Err(AuthError::ProxyCycle);
        }
        let hop = find(pid).ok_or(AuthError::ProxyMissing { host_id: pid })?;
        seen.push(pid);
        cursor = hop.proxy;
        jumps.push(hop);
    }
    jumps.reverse();
    Ok(Chain { jumps, target })
}

/// What the built command will do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Run a command string on the remote host through its login shell.
    Exec(String),
    /// Run `sftp` with its batch commands fed through standard input.
    Sftp,
    /// `scp` transfer: `sources` are local paths (upload) or `user@host:path`
    /// specs (download), `target` is `user@host:path` or a local directory.
    Scp { recursive: bool, sources: Vec<String>, target: String },
    /// Interactive login shell for a terminal tab (no BatchMode). When a
    /// password / passphrase is cached and the askpass helper is available it
    /// is injected too, so opening the terminal signs in automatically;
    /// otherwise the user types the secret in the terminal.
    Interactive,
}

/// A fully resolved command ready for `host::Command`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// True when the command was wrapped by sshpass (a password/passphrase was
    /// supplied through `SSHPASS`).
    pub via_sshpass: bool,
    /// True when the password/passphrase is supplied through OpenSSH askpass
    /// (`SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force`).
    pub via_askpass: bool,
}

/// Environment variable read by the generated askpass helper. The helper has
/// no secret baked in; the value is only present in the child environment.
pub const ASKPASS_SECRET_ENV: &str = "EASYDEPLOY_ASKPASS_SECRET";
/// Environment variable telling the helper which value to print (same name as
/// the child variable; kept separate for readability).
pub const ASKPASS_PATH_ENV: &str = "SSH_ASKPASS";
/// Forces OpenSSH to use the askpass helper even when a console is attached.
pub const ASKPASS_REQUIRE_ENV: &str = "SSH_ASKPASS_REQUIRE";

/// `user@host` for OpenSSH.
pub fn destination(server: &SshServer) -> String {
    format!("{}@{}", server.username.trim(), server.ip.trim())
}

/// `user@host:path` for scp.
pub fn scp_remote_spec(server: &SshServer, remote_path: &str) -> String {
    format!("{}:{}", destination(server), remote_path)
}

/// Prefixes relative local scp paths that begin with `-` with `./` so they are
/// never parsed as options. Remote specs (`user@host:path`) contain `:` and
/// absolute local paths start with `/` or a drive letter, so neither is touched;
/// the `--` terminator added by [`build`] already protects them from option
/// injection.
fn scp_safe_path(path: &str) -> String {
    if !path.contains(':') && path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_owned()
    }
}

/// Returns a copy of an interactive `ssh` command that runs `remote_command`
/// on the remote host (used to open a terminal in a given directory).
pub fn with_remote_command(mut cmd: BuiltCommand, remote_command: &str) -> BuiltCommand {
    cmd.args.push(remote_command.to_owned());
    cmd
}

fn host_list_for_chain(chain: &Chain) -> Vec<&SshServer> {
    // target first, then the jump hosts from the one nearest to the target outwards
    let mut v: Vec<&SshServer> = vec![&chain.target];
    v.extend(chain.jumps.iter().rev());
    v
}

/// Builds the command for `purpose` on `chain`.
pub fn build(
    chain: &Chain,
    purpose: &Purpose,
    secrets: &HashMap<i32, Secrets>,
    io: &IoOptions,
) -> Result<BuiltCommand, AuthError> {
    let hosts_for_auth = host_list_for_chain(chain);
    let interactive = matches!(purpose, Purpose::Interactive);

    let mut password_value: Option<String> = None;
    let mut passphrase_value: Option<String> = None;
    let mut passphrase_host: Option<(i32, String)> = None;
    let mut key_paths: Vec<String> = Vec::new();
    let mut first_password_host: Option<(i32, String)> = None;
    // Authentication methods present on the chain: mixing password and key
    // hosts means one hop's password could answer another hop's fallback
    // password prompt, so shared password autofill is refused (see below).
    let mut password_hops = 0usize;
    let mut key_hops = 0usize;
    // Interactive terminal: true when a password hop has no cached secret.
    // Then every prompt is left to the user (no partial askpass injection).
    let mut interactive_missing_password = false;

    for h in &hosts_for_auth {
        // Defence in depth: refuse identities that OpenSSH would parse as
        // options or extra arguments (e.g. `-oProxyCommand=...`), even if a
        // hand-edited config bypassed save/import validation.
        if !safe_host_token(h.username.trim(), false) || !safe_host_token(h.ip.trim(), true) {
            return Err(AuthError::InvalidHostIdentity { host: h.display_name() });
        }
        let sec = secrets.get(&h.id);
        if h.auth_kind() == AUTH_PASSWORD {
            password_hops += 1;
            let pw = sec.and_then(|s| s.password.clone()).filter(|p| !p.is_empty());
            match pw {
                // An interactive terminal lets the user type the password when none is cached.
                None if interactive => {
                    interactive_missing_password = true;
                    continue;
                }
                None => {
                    return Err(AuthError::PasswordMissing { host_id: h.id, host: h.display_name() });
                }
                Some(pw) => match &password_value {
                    None => {
                        password_value = Some(pw);
                        first_password_host = Some((h.id, h.display_name()));
                    }
                    Some(prev) if *prev != pw => return Err(AuthError::MultiplePasswords),
                    _ => {}
                },
            }
        } else {
            key_hops += 1;
            let key = h.pem_private_key.trim();
            if key.is_empty() {
                return Err(AuthError::EmptyKeyPath { host_id: h.id, host: h.display_name() });
            }
            if !key_paths.iter().any(|k| k == key) {
                key_paths.push(key.to_owned());
            }
            if let Some(pp) = sec.and_then(|s| s.passphrase.clone()).filter(|p| !p.is_empty()) {
                if passphrase_value.is_none() {
                    passphrase_value = Some(pp);
                    passphrase_host = Some((h.id, h.display_name()));
                }
            }
        }
    }

    // `-J` does not forward `-o` options to jump hops and every hop shares the
    // same sshpass pty / inherited askpass helper. When the chain mixes
    // password and key hosts, a password belonging to one hop must never be
    // offered to another hop's prompt (a declined key can fall back to
    // password authentication), so shared password autofill is refused.
    let mixed_auth_chain = !chain.jumps.is_empty() && password_hops > 0 && key_hops > 0;

    // Decide how authentication prompts are answered.
    //  * password auth anywhere in the chain -> sshpass (SSHPASS), else askpass on Windows
    //  * only passphrase-protected keys        -> sshpass (-P passphrase), else askpass
    //  * interactive terminal                  -> sshpass if usable, else askpass when
    //                                             every needed secret is cached, else the
    //                                             user types it in the terminal
    //  * otherwise                             -> BatchMode=yes (agent or plain key)
    let mut secret_for_askpass: Option<String> = None;
    // True when a private-key passphrase is being supplied automatically;
    // authentication must then be restricted to public keys (see below).
    let mut passphrase_autofilled = false;
    let interactive_askpass = interactive && !interactive_missing_password && io.askpass.is_some();
    let wrapper: Option<(Vec<String>, String)> = if let Some(pw) = &password_value {
        if mixed_auth_chain {
            if interactive {
                // Interactive terminal: the user types each hop's credential.
                None
            } else {
                let (host_id, host) = (chain.target.id, chain.target.display_name());
                let password_host = first_password_host
                    .map(|(_, name)| name)
                    .unwrap_or_else(|| host.clone());
                return Err(AuthError::PasswordProxyUnavailable { host_id, host, password_host });
            }
        } else if interactive && interactive_missing_password {
            // Interactive terminal with a password hop that has no cached
            // secret: sharing the cached password through sshpass could send
            // it to that hop when its password differs. Let the user type.
            None
        } else if io.sshpass {
            Some((vec!["-e".to_owned()], pw.clone()))
        } else if interactive {
            if interactive_askpass {
                secret_for_askpass = Some(pw.clone());
            }
            None
        } else if io.askpass.is_some() {
            secret_for_askpass = Some(pw.clone());
            None
        } else {
            let (host_id, host) = first_password_host
                .unwrap_or_else(|| (chain.target.id, chain.target.display_name()));
            return Err(AuthError::SshpassUnavailable { host_id, host });
        }
    } else if let Some(pp) = &passphrase_value {
        let (host_id, host) =
            passphrase_host.clone().unwrap_or_else(|| (chain.target.id, chain.target.display_name()));
        if !chain.jumps.is_empty() {
            // `-J` does not forward `-o` options to jump hops and every hop
            // inherits the same askpass helper / terminal, so a passphrase
            // cannot be isolated per hop. Never autofill it across a proxy
            // chain: the interactive terminal lets the user type it instead.
            if interactive {
                None
            } else {
                return Err(AuthError::PassphraseProxyUnavailable { host_id, host });
            }
        } else if io.sshpass {
            passphrase_autofilled = true;
            Some((vec!["-P".to_owned(), "passphrase".to_owned(), "-e".to_owned()], pp.clone()))
        } else if interactive {
            if interactive_askpass {
                passphrase_autofilled = true;
                secret_for_askpass = Some(pp.clone());
            }
            None
        } else if io.askpass.is_some() {
            passphrase_autofilled = true;
            secret_for_askpass = Some(pp.clone());
            None
        } else {
            return Err(AuthError::SshpassUnavailable { host_id, host });
        }
    } else {
        None
    };
    let via_sshpass = wrapper.is_some();
    let via_askpass = secret_for_askpass.is_some();
    let batch_mode = !via_sshpass && !via_askpass && !interactive;

    let mut opts: Vec<String> = Vec::new();
    fn push_opt(opts: &mut Vec<String>, s: String) {
        opts.push("-o".to_owned());
        opts.push(s);
    }
    push_opt(&mut opts, format!("ConnectTimeout={}", io.connect_timeout.clamp(1, 600)));
    push_opt(&mut opts, "LogLevel=ERROR".to_owned());
    match io.host_key_policy.as_str() {
        "strict" => push_opt(&mut opts, "StrictHostKeyChecking=yes".to_owned()),
        "off" => push_opt(&mut opts, "StrictHostKeyChecking=no".to_owned()),
        _ => push_opt(&mut opts, "StrictHostKeyChecking=accept-new".to_owned()),
    }
    if io.keepalive && io.heartbeat_interval > 0 {
        push_opt(&mut opts, format!("ServerAliveInterval={}", io.heartbeat_interval.clamp(5, 3600)));
        push_opt(&mut opts, "ServerAliveCountMax=3".to_owned());
    }
    if passphrase_autofilled {
        // The askpass helper returns the same secret for any prompt. Restrict
        // the connection to public-key authentication so a declined key cannot
        // fall back to a remote password / keyboard-interactive prompt, which
        // would otherwise receive the local key passphrase.
        push_opt(&mut opts, "PubkeyAuthentication=yes".to_owned());
        push_opt(&mut opts, "PreferredAuthentications=publickey".to_owned());
        push_opt(&mut opts, "PasswordAuthentication=no".to_owned());
        push_opt(&mut opts, "KbdInteractiveAuthentication=no".to_owned());
        // No jump hosts are present here; make sure a user ssh_config
        // ProxyCommand / ProxyJump cannot add a hidden hop that would inherit
        // the askpass helper without these restrictions.
        push_opt(&mut opts, "ProxyCommand=none".to_owned());
        push_opt(&mut opts, "ProxyJump=none".to_owned());
    }
    if batch_mode {
        push_opt(&mut opts, "BatchMode=yes".to_owned());
    } else if password_value.is_some() && (via_sshpass || via_askpass) {
        push_opt(&mut opts, "NumberOfPasswordPrompts=1".to_owned());
    }
    for key in &key_paths {
        opts.push("-i".to_owned());
        opts.push(key.clone());
    }
    if !key_paths.is_empty() {
        push_opt(&mut opts, "IdentitiesOnly=yes".to_owned());
    }
    if !chain.jumps.is_empty() {
        let jump = chain
            .jumps
            .iter()
            .map(|j| format!("{}@{}:{}", j.username.trim(), j.ip.trim(), j.port))
            .collect::<Vec<_>>()
            .join(",");
        opts.push("-J".to_owned());
        opts.push(jump);
    }

    let dest = destination(&chain.target);
    let (program, mut args) = match purpose {
        Purpose::Exec(remote_cmd) => {
            let mut a = opts;
            a.push("-p".to_owned());
            a.push(chain.target.port.to_string());
            a.push("--".to_owned());
            a.push(dest);
            a.push(remote_cmd.clone());
            ("ssh".to_owned(), a)
        }
        Purpose::Sftp => {
            // Batch commands go to stdin (see module docs: `-b` implies BatchMode=yes).
            let mut a = opts;
            a.push("-P".to_owned());
            a.push(chain.target.port.to_string());
            a.push("--".to_owned());
            a.push(dest);
            ("sftp".to_owned(), a)
        }
        Purpose::Scp { recursive, sources, target } => {
            let mut a = opts;
            a.push("-P".to_owned());
            a.push(chain.target.port.to_string());
            if *recursive {
                a.push("-r".to_owned());
            }
            // `--` ends option parsing so a source/target that begins with `-`
            // is treated as a path; relative local paths are still prefixed with
            // `./` so they are never mistaken for options by scp.
            a.push("--".to_owned());
            a.extend(sources.iter().map(|s| scp_safe_path(s)));
            a.push(scp_safe_path(target));
            ("scp".to_owned(), a)
        }
        Purpose::Interactive => {
            let mut a = opts;
            a.push("-t".to_owned());
            a.push("-p".to_owned());
            a.push(chain.target.port.to_string());
            a.push("--".to_owned());
            a.push(dest);
            ("ssh".to_owned(), a)
        }
    };
    let _ = &mut args;

    match wrapper {
        Some((prefix, secret)) => {
            let mut full = prefix;
            full.push(program);
            full.extend(args);
            Ok(BuiltCommand {
                program: "sshpass".to_owned(),
                args: full,
                env: vec![("SSHPASS".to_owned(), secret)],
                via_sshpass: true,
                via_askpass: false,
            })
        }
        None => {
            let mut env: Vec<(String, String)> = Vec::new();
            if let (Some(secret), Some(helper)) = (secret_for_askpass, io.askpass.as_ref()) {
                env.push((ASKPASS_PATH_ENV.to_owned(), helper.clone()));
                env.push((ASKPASS_REQUIRE_ENV.to_owned(), "force".to_owned()));
                env.push((ASKPASS_SECRET_ENV.to_owned(), secret));
            }
            Ok(BuiltCommand { program, args, env, via_sshpass: false, via_askpass })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AUTH_PRIVATE_KEY;

    fn servers() -> Vec<SshServer> {
        vec![
            SshServer { id: 1, ip: "10.0.0.1".into(), port: 22, username: "jump".into(), auth_type: AUTH_PRIVATE_KEY, pem_private_key: "/keys/jump".into(), ..Default::default() },
            SshServer { id: 2, ip: "10.0.0.2".into(), port: 2200, username: "ops".into(), proxy: Some(1), auth_type: AUTH_PRIVATE_KEY, pem_private_key: "/keys/ops".into(), ..Default::default() },
            SshServer { id: 3, ip: "10.0.0.3".into(), port: 22, username: "root".into(), auth_type: AUTH_PASSWORD, ..Default::default() },
        ]
    }

    fn io(sshpass: bool) -> IoOptions {
        IoOptions { sshpass, ..Default::default() }
    }

    fn opt_value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
        args.windows(2).find(|w| w[0] == "-o" && w[1].starts_with(&format!("{key}="))).map(|w| w[1].as_str())
    }

    #[test]
    fn chain_follows_proxy_links_outermost_first() {
        let chain = resolve_chain(&servers(), 2).unwrap();
        assert_eq!(chain.jumps.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(chain.target.id, 2);
        let chain3 = resolve_chain(&servers(), 3).unwrap();
        assert!(chain3.jumps.is_empty());
    }

    #[test]
    fn chain_detects_cycles_and_missing_hosts() {
        let mut s = servers();
        s[0].proxy = Some(2);
        s[2].proxy = Some(1);
        let err = resolve_chain(&s, 2).unwrap_err();
        assert_eq!(err, AuthError::ProxyCycle);
        assert_eq!(err.code(), "proxy_cycle");
        let mut s2 = servers();
        s2[1].proxy = Some(99);
        assert_eq!(resolve_chain(&s2, 2).unwrap_err(), AuthError::ProxyMissing { host_id: 99 });
        assert_eq!(resolve_chain(&s2, 42).unwrap_err(), AuthError::ProxyMissing { host_id: 42 });
    }

    #[test]
    fn key_exec_uses_batch_mode_and_proxy_jump() {
        let chain = resolve_chain(&servers(), 2).unwrap();
        let cmd = build(&chain, &Purpose::Exec("uptime".into()), &HashMap::new(), &io(false)).unwrap();
        assert_eq!(cmd.program, "ssh");
        assert_eq!(cmd.args.last().unwrap(), "uptime");
        assert_eq!(cmd.args[cmd.args.len() - 2], "ops@10.0.0.2");
        assert_eq!(opt_value(&cmd.args, "BatchMode"), Some("BatchMode=yes"));
        assert_eq!(opt_value(&cmd.args, "StrictHostKeyChecking"), Some("StrictHostKeyChecking=accept-new"));
        assert_eq!(opt_value(&cmd.args, "ConnectTimeout"), Some("ConnectTimeout=10"));
        assert_eq!(opt_value(&cmd.args, "ServerAliveInterval"), Some("ServerAliveInterval=30"));
        let i = cmd.args.iter().position(|a| a == "-J").unwrap();
        assert_eq!(cmd.args[i + 1], "jump@10.0.0.1:22");
        // key paths: target first, then jumps
        let keys: Vec<&String> = cmd.args.windows(2).filter(|w| w[0] == "-i").map(|w| &w[1]).collect();
        assert_eq!(keys, vec!["/keys/ops", "/keys/jump"]);
        let p = cmd.args.iter().position(|a| a == "-p").unwrap();
        assert_eq!(cmd.args[p + 1], "2200");
        assert!(cmd.env.is_empty());
        assert!(!cmd.via_sshpass);
    }

    #[test]
    fn sftp_and_scp_use_uppercase_port_and_target_specs() {
        let chain = resolve_chain(&servers(), 2).unwrap();
        let sftp = build(&chain, &Purpose::Sftp, &HashMap::new(), &io(false)).unwrap();
        assert_eq!(sftp.program, "sftp");
        let p = sftp.args.iter().position(|a| a == "-P").unwrap();
        assert_eq!(sftp.args[p + 1], "2200");
        // Batch commands are fed through stdin: `-b` would force BatchMode=yes and
        // break password / passphrase authentication.
        assert!(!sftp.args.contains(&"-b".to_owned()));
        assert_eq!(sftp.args.last().unwrap(), "ops@10.0.0.2");
        assert_eq!(opt_value(&sftp.args, "BatchMode"), Some("BatchMode=yes"));

        let target = scp_remote_spec(&chain.target, "/opt/app/");
        let scp = build(
            &chain,
            &Purpose::Scp { recursive: true, sources: vec!["C:/proj/dist".into()], target: target.clone() },
            &HashMap::new(),
            &io(false),
        )
        .unwrap();
        assert_eq!(scp.program, "scp");
        assert!(scp.args.contains(&"-r".to_owned()));
        assert!(scp.args.contains(&"C:/proj/dist".to_owned()));
        assert_eq!(scp.args.last().unwrap(), "ops@10.0.0.2:/opt/app/");
        assert_eq!(target, "ops@10.0.0.2:/opt/app/");
    }

    #[test]
    fn password_and_passphrase_use_builtin_askpass_without_sshpass() {
        let chain = resolve_chain(&servers(), 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: Some("p@ss w0rd".into()), passphrase: None });
        let askpass = IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() };
        let cmd = build(&chain, &Purpose::Exec("id".into()), &secrets, &askpass).unwrap();
        assert_eq!(cmd.program, "ssh");
        assert!(cmd.via_askpass);
        assert!(!cmd.via_sshpass);
        assert!(!cmd.args.iter().any(|a| a.contains("p@ss")));
        assert!(opt_value(&cmd.args, "BatchMode").is_none());
        assert_eq!(opt_value(&cmd.args, "NumberOfPasswordPrompts"), Some("NumberOfPasswordPrompts=1"));
        assert_eq!(
            cmd.env,
            vec![
                ("SSH_ASKPASS".to_owned(), r"C:/data/easydeploy-askpass.cmd".to_owned()),
                ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
                ("EASYDEPLOY_ASKPASS_SECRET".to_owned(), "p@ss w0rd".to_owned()),
            ]
        );
        // sftp works the same way and keeps BatchMode off.
        let sftp = build(&chain, &Purpose::Sftp, &secrets, &askpass).unwrap();
        assert_eq!(sftp.program, "sftp");
        assert!(sftp.via_askpass);
        assert!(opt_value(&sftp.args, "BatchMode").is_none());
        assert_eq!(sftp.env.len(), 3);
        // An interactive terminal with a cached password also signs in through
        // the askpass helper (SSH_ASKPASS_REQUIRE=force overrides the tty).
        let term = build(&chain, &Purpose::Interactive, &secrets, &askpass).unwrap();
        assert_eq!(term.program, "ssh");
        assert!(term.via_askpass);
        assert!(!term.args.iter().any(|a| a.contains("p@ss")));
        assert!(term.args.contains(&"-t".to_owned()));
        assert!(opt_value(&term.args, "BatchMode").is_none());
        assert_eq!(opt_value(&term.args, "NumberOfPasswordPrompts"), Some("NumberOfPasswordPrompts=1"));
        assert_eq!(term.env.len(), 3);
        assert_eq!(
            term.env.iter().find(|(k, _)| k == "EASYDEPLOY_ASKPASS_SECRET").map(|(_, v)| v.as_str()),
            Some("p@ss w0rd")
        );
        // No cached password, or no askpass helper: the terminal prompts the user.
        let typed = build(&chain, &Purpose::Interactive, &HashMap::new(), &askpass).unwrap();
        assert!(!typed.via_askpass);
        assert!(typed.env.is_empty());
        let no_helper = IoOptions { sshpass: false, askpass: None, ..Default::default() };
        let typed2 = build(&chain, &Purpose::Interactive, &secrets, &no_helper).unwrap();
        assert!(!typed2.via_askpass);
        assert!(typed2.env.is_empty());

        // Passphrase-protected key with askpass instead of sshpass.
        let mut s = servers();
        s[2].auth_type = AUTH_PRIVATE_KEY;
        s[2].pem_private_key = r"C:/keys/id_ed25519".into();
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: None, passphrase: Some("key-secret".into()) });
        let cmd = build(
            &chain,
            &Purpose::Scp { recursive: false, sources: vec!["a".into()], target: "b".into() },
            &secrets,
            &askpass,
        )
        .unwrap();
        assert_eq!(cmd.program, "scp");
        assert!(cmd.via_askpass);
        assert!(cmd.args.iter().any(|a| a == "-i"));
        assert_eq!(cmd.env.iter().find(|(k, _)| k == "EASYDEPLOY_ASKPASS_SECRET").map(|(_, v)| v.as_str()), Some("key-secret"));
        assert!(opt_value(&cmd.args, "BatchMode").is_none());
        assert_eq!(opt_value(&cmd.args, "PreferredAuthentications"), Some("PreferredAuthentications=publickey"));
    }

    #[test]
    fn password_auth_needs_sshpass_or_returns_typed_error() {
        let chain = resolve_chain(&servers(), 3).unwrap();
        let mut secrets = HashMap::new();
        // no password cached yet
        let err = build(&chain, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap_err();
        assert_eq!(err.code(), "password_missing");
        secrets.insert(3, Secrets { password: Some("p@ss w0rd".into()), passphrase: None });
        // sshpass not available
        let err = build(&chain, &Purpose::Exec("id".into()), &secrets, &io(false)).unwrap_err();
        assert_eq!(err.code(), "sshpass_unavailable");
        assert!(err.to_string().contains("sshpass"));
        // with sshpass the secret travels through the environment, never argv
        let cmd = build(&chain, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap();
        assert_eq!(cmd.program, "sshpass");
        assert_eq!(cmd.args[..2], ["-e".to_owned(), "ssh".to_owned()]);
        assert!(!cmd.args.iter().any(|a| a.contains("p@ss")));
        assert_eq!(cmd.env, vec![("SSHPASS".to_owned(), "p@ss w0rd".to_owned())]);
        assert_eq!(opt_value(&cmd.args, "NumberOfPasswordPrompts"), Some("NumberOfPasswordPrompts=1"));
        assert!(opt_value(&cmd.args, "BatchMode").is_none());
        assert!(cmd.via_sshpass);
        // interactive terminal never needs sshpass (the user types the password)
        let term = build(&chain, &Purpose::Interactive, &HashMap::new(), &io(false)).unwrap();
        assert_eq!(term.program, "ssh");
        assert!(term.args.contains(&"-t".to_owned()));
        assert!(opt_value(&term.args, "BatchMode").is_none());
        // an interactive terminal works for password hosts before a password is cached
        let term_pw = build(&chain, &Purpose::Interactive, &HashMap::new(), &io(true)).unwrap();
        assert_eq!(term_pw.program, "ssh");
        assert!(!term_pw.via_sshpass);
        assert!(opt_value(&term_pw.args, "BatchMode").is_none());
        // a remote command can be appended for terminals opened in a directory
        let term_dir = with_remote_command(term_pw, "cd '/opt/app' && exec $SHELL -l");
        assert_eq!(term_dir.args.last().unwrap(), "cd '/opt/app' && exec $SHELL -l");
    }

    #[test]
    fn key_passphrase_uses_passphrase_prompt_with_sshpass() {
        let mut s = servers();
        s[2].auth_type = AUTH_PRIVATE_KEY;
        s[2].pem_private_key = "~/.ssh/id_rsa".into();
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: None, passphrase: Some("key-secret".into()) });
        let cmd = build(&chain, &Purpose::Exec("hostname".into()), &secrets, &io(true)).unwrap();
        assert_eq!(cmd.program, "sshpass");
        assert_eq!(cmd.args[..4], ["-P".to_owned(), "passphrase".to_owned(), "-e".to_owned(), "ssh".to_owned()]);
        assert_eq!(cmd.env[0].1, "key-secret");
        assert_eq!(opt_value(&cmd.args, "PreferredAuthentications"), Some("PreferredAuthentications=publickey"));
        assert_eq!(opt_value(&cmd.args, "PasswordAuthentication"), Some("PasswordAuthentication=no"));
        assert_eq!(opt_value(&cmd.args, "KbdInteractiveAuthentication"), Some("KbdInteractiveAuthentication=no"));
        // without sshpass a plain key relies on the agent
        let plain = build(&chain, &Purpose::Exec("hostname".into()), &HashMap::new(), &io(false)).unwrap();
        assert_eq!(plain.program, "ssh");
        assert_eq!(opt_value(&plain.args, "BatchMode"), Some("BatchMode=yes"));
        // passphrase set but sshpass missing -> typed error (non-interactive)
        let err = build(&chain, &Purpose::Exec("hostname".into()), &secrets, &io(false)).unwrap_err();
        assert_eq!(err.code(), "sshpass_unavailable");
    }

    #[test]
    fn interactive_terminal_askpass_requires_every_password_hop() {
        let askpass = IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() };
        // Proxy chain: jump #1 (password) -> target #3 (password).
        let mut s = servers();
        s[0].auth_type = AUTH_PASSWORD;
        s[0].pem_private_key.clear();
        s[2].proxy = Some(1);
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: Some("shared".into()), passphrase: None });
        // Only the target has a cached password: no partial askpass injection.
        let term = build(&chain, &Purpose::Interactive, &secrets, &askpass).unwrap();
        assert!(!term.via_askpass);
        assert!(term.env.is_empty());
        assert!(opt_value(&term.args, "BatchMode").is_none());
        // Both hops share the cached password: the terminal logs in automatically.
        secrets.insert(1, Secrets { password: Some("shared".into()), passphrase: None });
        let term = build(&chain, &Purpose::Interactive, &secrets, &askpass).unwrap();
        assert!(term.via_askpass);
        assert_eq!(term.env.len(), 3);
        assert_eq!(opt_value(&term.args, "NumberOfPasswordPrompts"), Some("NumberOfPasswordPrompts=1"));
        // Passphrase-protected key: the same askpass injection carries the passphrase.
        let mut s = servers();
        s[2].auth_type = AUTH_PRIVATE_KEY;
        s[2].pem_private_key = r"C:/keys/id_ed25519".into();
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: None, passphrase: Some("key-secret".into()) });
        let term = build(&chain, &Purpose::Interactive, &secrets, &askpass).unwrap();
        assert!(term.via_askpass);
        assert_eq!(term.env.len(), 3);
        assert_eq!(
            term.env.iter().find(|(k, _)| k == "EASYDEPLOY_ASKPASS_SECRET").map(|(_, v)| v.as_str()),
            Some("key-secret")
        );
        assert_eq!(opt_value(&term.args, "PreferredAuthentications"), Some("PreferredAuthentications=publickey"));
        assert_eq!(opt_value(&term.args, "PasswordAuthentication"), Some("PasswordAuthentication=no"));
        assert_eq!(opt_value(&term.args, "KbdInteractiveAuthentication"), Some("KbdInteractiveAuthentication=no"));
    }

    #[test]
    fn passphrase_autofill_restricts_auth_to_publickey_and_never_answers_remote_prompts() {
        let mut s = servers();
        s[2].auth_type = AUTH_PRIVATE_KEY;
        s[2].pem_private_key = r"C:/keys/id_ed25519".into();
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: None, passphrase: Some("dummy-passphrase".into()) });
        let askpass = IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() };
        for purpose in [Purpose::Exec("id".into()), Purpose::Sftp, Purpose::Interactive] {
            let cmd = build(&chain, &purpose, &secrets, &askpass).unwrap();
            assert!(cmd.via_askpass, "{purpose:?}");
            // With these options OpenSSH only attempts public-key auth, so the
            // shared askpass helper is never asked for a remote password or
            // keyboard-interactive answer; it only serves the local key prompt.
            assert_eq!(opt_value(&cmd.args, "PubkeyAuthentication"), Some("PubkeyAuthentication=yes"));
            assert_eq!(opt_value(&cmd.args, "PreferredAuthentications"), Some("PreferredAuthentications=publickey"));
            assert_eq!(opt_value(&cmd.args, "PasswordAuthentication"), Some("PasswordAuthentication=no"));
            assert_eq!(opt_value(&cmd.args, "KbdInteractiveAuthentication"), Some("KbdInteractiveAuthentication=no"));
            assert_eq!(opt_value(&cmd.args, "IdentitiesOnly"), Some("IdentitiesOnly=yes"));
            // User ssh_config must not inject an extra hop that shares the helper.
            assert_eq!(opt_value(&cmd.args, "ProxyCommand"), Some("ProxyCommand=none"));
            assert_eq!(opt_value(&cmd.args, "ProxyJump"), Some("ProxyJump=none"));
            // The dummy passphrase travels only in the askpass environment.
            assert!(!cmd.args.iter().any(|a| a.contains("dummy-passphrase")));
            assert!(cmd.env.iter().any(|(k, v)| k == ASKPASS_SECRET_ENV && v == "dummy-passphrase"));
        }
        // The sshpass passphrase path (`-P passphrase` only matches passphrase
        // prompts) gets the same publickey-only restriction.
        let cmd = build(&chain, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap();
        assert!(cmd.via_sshpass);
        assert_eq!(opt_value(&cmd.args, "PreferredAuthentications"), Some("PreferredAuthentications=publickey"));
        assert_eq!(opt_value(&cmd.args, "PasswordAuthentication"), Some("PasswordAuthentication=no"));
        assert_eq!(opt_value(&cmd.args, "KbdInteractiveAuthentication"), Some("KbdInteractiveAuthentication=no"));
    }

    #[test]
    fn passphrase_autofill_is_disabled_across_proxy_hops() {
        let askpass = IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() };
        // Jump #1 (key) -> target #2 (key with a cached passphrase).
        let chain = resolve_chain(&servers(), 2).unwrap();
        assert_eq!(chain.jumps.len(), 1);
        let mut secrets = HashMap::new();
        secrets.insert(2, Secrets { password: None, passphrase: Some("jump-or-target-pass".into()) });
        // `-J` does not forward -o options to jump hops, so askpass passphrases
        // are not injected at all for non-interactive commands.
        let err = build(&chain, &Purpose::Exec("id".into()), &secrets, &askpass).unwrap_err();
        assert_eq!(err.code(), "passphrase_proxy_unavailable");
        assert!(err.to_string().contains("proxy chain"));
        // sshpass passphrase autofill is disabled across hops as well.
        let err = build(&chain, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap_err();
        assert_eq!(err.code(), "passphrase_proxy_unavailable");
        // An interactive terminal still opens; the user types the passphrase.
        let term = build(&chain, &Purpose::Interactive, &secrets, &askpass).unwrap();
        assert!(!term.via_askpass);
        assert!(term.env.is_empty());
        assert!(opt_value(&term.args, "BatchMode").is_none());
        assert!(opt_value(&term.args, "PreferredAuthentications").is_none());
    }

    #[test]
    fn password_autofill_is_disabled_in_mixed_auth_proxy_chains() {
        let askpass = IoOptions { sshpass: false, askpass: Some(r"C:/data/easydeploy-askpass.cmd".into()), ..Default::default() };

        // Order 1: jump J (password, cached) -> target T (unencrypted key).
        // Regression: T could decline its key and ask for a password; the
        // shared askpass helper / sshpass pty would answer with J's password.
        let mut s = servers();
        s[0].auth_type = AUTH_PASSWORD;
        s[0].pem_private_key.clear();
        let chain = resolve_chain(&s, 2).unwrap();
        assert_eq!(chain.jumps.len(), 1);
        let mut secrets = HashMap::new();
        secrets.insert(1, Secrets { password: Some("jump-secret".into()), passphrase: None });
        for purpose in [Purpose::Exec("id".into()), Purpose::Sftp, Purpose::Interactive] {
            if matches!(purpose, Purpose::Interactive) {
                // The terminal still opens; the user types each hop's credential.
                for opts in [&askpass, &io(true)] {
                    let term = build(&chain, &purpose, &secrets, opts).unwrap();
                    assert!(!term.via_askpass && !term.via_sshpass, "{opts:?}");
                    assert!(term.env.is_empty(), "no secret may be exported for a mixed chain");
                    assert!(opt_value(&term.args, "BatchMode").is_none());
                    assert!(opt_value(&term.args, "PreferredAuthentications").is_none());
                }
                continue;
            }
            for opts in [&askpass, &io(true), &io(false)] {
                let err = build(&chain, &purpose, &secrets, opts).unwrap_err();
                assert_eq!(err.code(), "password_proxy_unavailable", "{purpose:?} {opts:?}");
                assert_eq!(
                    err,
                    AuthError::PasswordProxyUnavailable {
                        host_id: 2,
                        host: "ops@10.0.0.2:2200".into(),
                        password_host: "jump@10.0.0.1:22".into(),
                    }
                );
                assert!(!err.to_string().contains("jump-secret"));
            }
        }

        // Order 2: jump J (unencrypted key) -> target T (password, cached).
        // T's password must not reach J if J's key is declined.
        let mut s = servers();
        s[2].proxy = Some(1);
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: Some("target-secret".into()), passphrase: None });
        for opts in [&askpass, &io(true), &io(false)] {
            let err = build(&chain, &Purpose::Exec("id".into()), &secrets, opts).unwrap_err();
            assert_eq!(err.code(), "password_proxy_unavailable");
            assert_eq!(
                err,
                AuthError::PasswordProxyUnavailable {
                    host_id: 3,
                    host: "root@10.0.0.3:22".into(),
                    password_host: "root@10.0.0.3:22".into(),
                }
            );
        }
        for opts in [&askpass, &io(true)] {
            let term = build(&chain, &Purpose::Interactive, &secrets, opts).unwrap();
            assert!(!term.via_askpass && !term.via_sshpass);
            assert!(term.env.is_empty());
        }

        // Mixed chain where the jump hop has a cached password and the key hop
        // also carries a cached passphrase is refused the same way.
        let mut s = servers();
        s[0].auth_type = AUTH_PASSWORD;
        s[0].pem_private_key.clear();
        // chain for host #2: jump #1 (password) -> target #2 (key, "/keys/ops")
        let chain = resolve_chain(&s, 2).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(1, Secrets { password: Some("jump-secret".into()), passphrase: None });
        secrets.insert(2, Secrets { password: None, passphrase: Some("key-pass".into()) });
        for opts in [&askpass, &io(true)] {
            let err = build(&chain, &Purpose::Exec("id".into()), &secrets, opts).unwrap_err();
            assert_eq!(err.code(), "password_proxy_unavailable");
        }

        // A pure password chain with one shared password still autofills.
        let mut s = servers();
        s[0].auth_type = AUTH_PASSWORD;
        s[0].pem_private_key.clear();
        s[2].proxy = Some(1);
        let chain = resolve_chain(&s, 3).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert(1, Secrets { password: Some("shared".into()), passphrase: None });
        secrets.insert(3, Secrets { password: Some("shared".into()), passphrase: None });
        let cmd = build(&chain, &Purpose::Exec("id".into()), &secrets, &askpass).unwrap();
        assert!(cmd.via_askpass);
        assert_eq!(cmd.env.iter().find(|(k, _)| k == ASKPASS_SECRET_ENV).map(|(_, v)| v.as_str()), Some("shared"));
        let cmd = build(&chain, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap();
        assert!(cmd.via_sshpass);
        assert_eq!(cmd.env, vec![("SSHPASS".to_owned(), "shared".to_owned())]);
        // In an interactive terminal sshpass is only used when every password
        // hop has the same cached password; with one hop missing it must not
        // answer that hop's prompt with the other host's cached password.
        let mut secrets = HashMap::new();
        secrets.insert(3, Secrets { password: Some("target-only".into()), passphrase: None });
        let term = build(&chain, &Purpose::Interactive, &secrets, &io(true)).unwrap();
        assert!(!term.via_sshpass && !term.via_askpass);
        assert!(term.env.is_empty());
        assert!(opt_value(&term.args, "BatchMode").is_none());
        let term = build(&chain, &Purpose::Interactive, &secrets, &askpass).unwrap();
        assert!(!term.via_sshpass && !term.via_askpass);
        assert!(term.env.is_empty());
    }

    #[test]
    fn multiple_distinct_passwords_in_chain_are_rejected() {
        let mut s = servers();
        s[0].auth_type = AUTH_PASSWORD;
        s[0].pem_private_key.clear();
        let chain = resolve_chain(&s, 2).unwrap();
        // host 2 uses key; make host 1 password and add target 3 chained through it
        s[2].proxy = Some(1);
        let chain3 = resolve_chain(&s, 3).unwrap();
        assert_eq!(chain3.jumps.len(), 1);
        let mut secrets = HashMap::new();
        secrets.insert(1, Secrets { password: Some("one".into()), passphrase: None });
        secrets.insert(3, Secrets { password: Some("two".into()), passphrase: None });
        let err = build(&chain3, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap_err();
        assert_eq!(err, AuthError::MultiplePasswords);
        // same password works for both hops
        secrets.insert(3, Secrets { password: Some("one".into()), passphrase: None });
        let cmd = build(&chain3, &Purpose::Exec("id".into()), &secrets, &io(true)).unwrap();
        assert!(cmd.via_sshpass);
        let _ = chain;
    }

    #[test]
    fn missing_key_path_is_reported() {
        let mut s = servers();
        s[2].auth_type = AUTH_PRIVATE_KEY;
        let chain = resolve_chain(&s, 3).unwrap();
        let err = build(&chain, &Purpose::Exec("id".into()), &HashMap::new(), &io(false)).unwrap_err();
        assert_eq!(err.code(), "empty_key_path");
    }

    #[test]
    fn io_options_are_reflected_in_ssh_options() {
        let chain = resolve_chain(&servers(), 2).unwrap();
        let opts = IoOptions { host_key_policy: "strict".into(), connect_timeout: 0, keepalive: false, heartbeat_interval: 30, sshpass: false, askpass: None };
        let cmd = build(&chain, &Purpose::Exec("id".into()), &HashMap::new(), &opts).unwrap();
        assert_eq!(opt_value(&cmd.args, "ConnectTimeout"), Some("ConnectTimeout=1"));
        assert_eq!(opt_value(&cmd.args, "StrictHostKeyChecking"), Some("StrictHostKeyChecking=yes"));
        assert!(opt_value(&cmd.args, "ServerAliveInterval").is_none());
        let opts = IoOptions { host_key_policy: "off".into(), connect_timeout: 25, keepalive: true, heartbeat_interval: 60, sshpass: false, askpass: None };
        let cmd = build(&chain, &Purpose::Exec("id".into()), &HashMap::new(), &opts).unwrap();
        assert_eq!(opt_value(&cmd.args, "StrictHostKeyChecking"), Some("StrictHostKeyChecking=no"));
        assert_eq!(opt_value(&cmd.args, "ServerAliveInterval"), Some("ServerAliveInterval=60"));
        assert_eq!(opt_value(&cmd.args, "ConnectTimeout"), Some("ConnectTimeout=25"));
    }

    #[test]
    fn option_terminator_precedes_destination_and_scp_paths() {
        let chain = resolve_chain(&servers(), 2).unwrap();
        // ssh Exec
        let exec = build(&chain, &Purpose::Exec("id".into()), &HashMap::new(), &io(false)).unwrap();
        assert_eq!(exec.args[exec.args.len() - 3], "--");
        assert_eq!(exec.args[exec.args.len() - 2], "ops@10.0.0.2");
        assert_eq!(exec.args[exec.args.len() - 1], "id");
        // sftp
        let sftp = build(&chain, &Purpose::Sftp, &HashMap::new(), &io(false)).unwrap();
        assert_eq!(sftp.args[sftp.args.len() - 2], "--");
        assert_eq!(sftp.args[sftp.args.len() - 1], "ops@10.0.0.2");
        // ssh Interactive
        let term = build(&chain, &Purpose::Interactive, &HashMap::new(), &io(false)).unwrap();
        assert_eq!(term.args[term.args.len() - 2], "--");
        assert_eq!(term.args[term.args.len() - 1], "ops@10.0.0.2");
        // scp: `--` sits before the sources and target
        let scp = build(
            &chain,
            &Purpose::Scp { recursive: true, sources: vec!["C:/proj/dist".into()], target: "ops@10.0.0.2:/opt/app/".into() },
            &HashMap::new(),
            &io(false),
        )
        .unwrap();
        let i = scp.args.iter().position(|a| a == "--").unwrap();
        assert_eq!(&scp.args[i + 1..], &["C:/proj/dist".to_owned(), "ops@10.0.0.2:/opt/app/".to_owned()]);
    }

    #[test]
    fn build_rejects_host_identities_that_are_option_payloads() {
        let mut s = servers();
        s[2].username = "-oProxyCommand=echo PWNED_LOCAL_EXEC >&2; exit 1 #".into();
        s[2].ip = "x".into();
        let chain = resolve_chain(&s, 3).unwrap();
        let err = build(&chain, &Purpose::Exec("id".into()), &HashMap::new(), &io(true)).unwrap_err();
        assert_eq!(err.code(), "invalid_host_identity");
        // A jump hop is validated too.
        let mut s2 = servers();
        s2[0].ip = "-oProxyCommand=x".into();
        let chain2 = resolve_chain(&s2, 2).unwrap();
        assert_eq!(build(&chain2, &Purpose::Exec("id".into()), &HashMap::new(), &io(false)).unwrap_err().code(), "invalid_host_identity");
    }

    #[test]
    fn scp_relative_local_paths_with_leading_dash_get_dot_slash() {
        assert_eq!(scp_safe_path("-oProxyCommand=x"), "./-oProxyCommand=x");
        assert_eq!(scp_safe_path("notes.txt"), "notes.txt");
        assert_eq!(scp_safe_path("/abs/path"), "/abs/path");
        assert_eq!(scp_safe_path("C:/proj/dist"), "C:/proj/dist");
        assert_eq!(scp_safe_path("ops@10.0.0.2:/opt/app"), "ops@10.0.0.2:/opt/app");
    }
}

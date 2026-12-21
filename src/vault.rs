//! "Remember password" support for Windows: secrets are encrypted with the
//! Windows Data Protection API (DPAPI, `CurrentUser` scope) before being
//! written to plugin storage, so only the same Windows user on the same
//! machine can decrypt them.
//!
//! DPAPI is accessed through Windows PowerShell (`ProtectedData` in
//! `System.Security`), which requires the optional `process:powershell`
//! capability. Plaintext only ever travels as base64 through a child process
//! environment variable and base64 on stdout; nothing is passed on the command
//! line and nothing is written to disk in plaintext.

use base64::Engine as _;
use openidea_plugin::{host, LogLevel};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const KEY_SAVED_SECRETS: &str = "easydeploy.secrets.v1";
/// Name of the environment variable carrying base64 input for the PowerShell script.
pub const DPAPI_IN_ENV: &str = "EASYDEPLOY_DPAPI_IN";

const ENCRYPT_SCRIPT: &str = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; $b=[Convert]::FromBase64String($env:EASYDEPLOY_DPAPI_IN); $p=[Security.Cryptography.ProtectedData]::Protect($b,$null,[Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($p))";
const DECRYPT_SCRIPT: &str = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; $b=[Convert]::FromBase64String($env:EASYDEPLOY_DPAPI_IN); $p=[Security.Cryptography.ProtectedData]::Unprotect($b,$null,[Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($p))";

/// Saved encrypted values for one host (base64 DPAPI blobs).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedHostSecrets {
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

impl SavedHostSecrets {
    pub fn is_empty(&self) -> bool {
        self.password.is_none() && self.passphrase.is_none()
    }
}

/// All saved encrypted secrets, keyed by host id.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedSecrets {
    #[serde(default)]
    pub by_host: HashMap<i32, SavedHostSecrets>,
}

impl SavedSecrets {
    pub fn load() -> Self {
        host::storage::get(KEY_SAVED_SECRETS)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|e| format!("Cannot serialize saved secrets: {e}"))?;
        host::storage::set(KEY_SAVED_SECRETS, &text).map_err(|e| format!("Cannot save secrets: {e}"))
    }

    pub fn get(&self, host_id: i32) -> Option<&SavedHostSecrets> {
        self.by_host.get(&host_id)
    }

    pub fn has_password(&self, host_id: i32) -> bool {
        self.by_host.get(&host_id).and_then(|s| s.password.as_deref()).is_some_and(|p| !p.is_empty())
    }

    pub fn has_passphrase(&self, host_id: i32) -> bool {
        self.by_host.get(&host_id).and_then(|s| s.passphrase.as_deref()).is_some_and(|p| !p.is_empty())
    }

    pub fn password_hosts(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.by_host.iter().filter(|(_, s)| s.password.as_deref().is_some_and(|p| !p.is_empty())).map(|(id, _)| *id).collect();
        v.sort_unstable();
        v
    }

    pub fn passphrase_hosts(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.by_host.iter().filter(|(_, s)| s.passphrase.as_deref().is_some_and(|p| !p.is_empty())).map(|(id, _)| *id).collect();
        v.sort_unstable();
        v
    }

    fn entry(&mut self, host_id: i32) -> &mut SavedHostSecrets {
        self.by_host.entry(host_id).or_default()
    }

    fn tidy(&mut self, host_id: i32) {
        if self.by_host.get(&host_id).is_some_and(SavedHostSecrets::is_empty) {
            self.by_host.remove(&host_id);
        }
    }

    pub fn set_password(&mut self, host_id: i32, blob: Option<String>) {
        self.entry(host_id).password = blob.filter(|b| !b.is_empty());
        self.tidy(host_id);
    }

    pub fn set_passphrase(&mut self, host_id: i32, blob: Option<String>) {
        self.entry(host_id).passphrase = blob.filter(|b| !b.is_empty());
        self.tidy(host_id);
    }

    /// Removes every saved secret of `host_id`; returns whether anything changed.
    pub fn remove_host(&mut self, host_id: i32) -> bool {
        self.by_host.remove(&host_id).is_some()
    }

    pub fn clear(&mut self) -> bool {
        let had = !self.by_host.is_empty();
        self.by_host.clear();
        had
    }
}

/// Encrypts `plain` with DPAPI (CurrentUser) and returns the base64 blob.
pub fn protect(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Err("Cannot save an empty secret".to_owned());
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(plain.as_bytes());
    let out = run_dpapi(ENCRYPT_SCRIPT, &b64)?;
    let blob = out.trim().to_owned();
    if blob.is_empty() {
        return Err("PowerShell returned an empty value".to_owned());
    }
    Ok(blob)
}

/// Decrypts a base64 DPAPI blob produced by [`protect`].
pub fn unprotect(blob: &str) -> Result<String, String> {
    let out = run_dpapi(DECRYPT_SCRIPT, blob.trim())?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(out.trim())
        .map_err(|e| format!("The decrypted value is not valid base64: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("The decrypted value is not valid UTF-8: {e}"))
}

fn run_dpapi(script: &str, base64_input: &str) -> Result<String, String> {
    // -EncodedCommand takes base64 of UTF-16LE, so no spaces, quotes or `$`
    // ever reach Windows command-line quoting.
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
    cmd.env = vec![(DPAPI_IN_ENV.to_owned(), base64_input.to_owned())];
    let opts = host::ProcessOptions { max_output_bytes: Some(256 * 1024), buffer_bytes: None };
    let out = host::run_captured(&cmd, None, None, Some(opts)).map_err(|e| format!("Cannot run PowerShell for DPAPI: {e}"))?;
    if out.status != Some(0) {
        let err: String = out.stderr.trim().chars().take(400).collect();
        let detail = if err.is_empty() { format!("exit code {:?}", out.status) } else { err };
        host::log(LogLevel::Warn, &format!("Easy Deploy: DPAPI helper failed: {detail}"));
        return Err(format!("PowerShell DPAPI failed: {detail}"));
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_reference_the_env_var() {
        assert!(ENCRYPT_SCRIPT.contains(DPAPI_IN_ENV));
        assert!(DECRYPT_SCRIPT.contains(DPAPI_IN_ENV));
    }

    #[test]
    fn saved_store_tracks_hosts_and_tidies_empty_entries() {
        let mut saved = SavedSecrets::default();
        saved.set_password(7, Some("blob-pw".into()));
        saved.set_passphrase(7, Some("blob-pp".into()));
        saved.set_password(8, Some("other".into()));
        assert!(saved.has_password(7) && saved.has_passphrase(7));
        assert_eq!(saved.password_hosts(), vec![7, 8]);
        assert_eq!(saved.passphrase_hosts(), vec![7]);
        saved.set_password(7, None);
        saved.set_passphrase(7, None);
        assert!(saved.get(7).is_none(), "empty entries are removed");
        assert!(saved.remove_host(8));
        assert!(!saved.remove_host(8));
        assert!(saved.by_host.is_empty());
    }

    #[test]
    fn empty_secret_is_rejected_before_running_the_helper() {
        assert!(protect("").is_err());
    }

    #[test]
    fn encoded_command_is_utf16le_base64_of_the_script() {
        let utf16: Vec<u8> = ENCRYPT_SCRIPT.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
        let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
        let units: Vec<u16> = decoded.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), ENCRYPT_SCRIPT);
    }
}

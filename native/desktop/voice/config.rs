use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Config {
    pub provider: String,
    pub language: String,
    pub cli_binary_path: String,
    pub server_url: String,
    pub api_key: String,
    pub codex_auth_file: String,
    pub timeout_ms: u64,
    #[serde(skip_serializing)]
    pub codex_access_token: String,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            provider: "codex-asr-builtin".into(),
            language: "auto".into(),
            cli_binary_path: String::new(),
            server_url: String::new(),
            api_key: String::new(),
            codex_auth_file: String::new(),
            timeout_ms: 120_000,
            codex_access_token: String::new(),
            extra: Default::default(),
        }
    }
}
impl Config {
    pub fn load(value: Option<&Value>) -> Self {
        let mut c: Self = value
            .and_then(Value::as_object)
            .map(|v| {
                let mut v = v.clone();
                v.retain(|_, value| !value.is_null());
                Value::Object(v)
            })
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if c.provider == "none" {
            c.provider = "codex-asr-builtin".into();
        }
        for key in [
            "codexAccessTokenSet",
            "codexAccessTokenPreserved",
            "codexAccessTokenPreview",
        ] {
            c.extra.remove(key);
        }
        c
    }
    pub fn validate(&self) -> Result<()> {
        match self.provider.as_str() {
            "codex-asr-serve" => {
                let url =
                    url::Url::parse(self.server_url.trim()).context("Enter an HTTP service URL")?;
                ensure!(
                    matches!(url.scheme(), "http" | "https")
                        && url.host_str().is_some()
                        && url.password().is_none()
                        && url.username().is_empty()
                        && url.query().is_none()
                        && url.fragment().is_none(),
                    "Expected an HTTP service URL"
                );
            }
            "codex-asr-cli" | "codex-asr-builtin" => (),
            _ => anyhow::bail!("Unknown voice provider"),
        }
        ensure!(
            matches!(self.language.as_str(), "auto" | "zh" | "en"),
            "Unsupported language"
        );
        ensure!(
            self.timeout_ms > 0 && self.timeout_ms <= 600_000,
            "Timeout must be 1–600000 ms"
        );
        Ok(())
    }
    pub fn cli(&self) -> &str {
        if self.cli_binary_path.trim().is_empty() {
            "codex-asr"
        } else {
            self.cli_binary_path.trim()
        }
    }
    fn auth_path(&self) -> Result<PathBuf> {
        if !self.codex_auth_file.trim().is_empty() {
            return Ok(PathBuf::from(self.codex_auth_file.trim()));
        }
        if let Some(p) = env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(p).join("auth.json"));
        }
        Ok(dirs::home_dir()
            .context("Home directory unavailable")?
            .join(".codex/auth.json"))
    }
    pub fn file_token(&self) -> Result<String> {
        let path = self.auth_path()?;
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .context("Codex sign-in file unavailable")?
            .take(262_145)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 262_144, "Invalid sign-in file");
        let v: Value = serde_json::from_slice(&bytes).context("Invalid sign-in file")?;
        let mode = v["auth_mode"].as_str().or(v["authMode"].as_str());
        ensure!(
            matches!(mode, None | Some("chatgpt" | "chatgpt_auth_tokens")),
            "Sign in using a ChatGPT account"
        );
        v.pointer("/tokens/access_token")
            .or(v.get("access_token"))
            .and_then(Value::as_str)
            .filter(|t| t.len() > 20)
            .map(str::to_owned)
            .context("No ChatGPT access token in the selected sign-in file")
    }
    pub fn token(&self, profile: &Path) -> Result<String> {
        if !self.codex_access_token.trim().is_empty() {
            return Ok(self.codex_access_token.trim().to_owned());
        }
        if self
            .extra
            .get("nativeVoiceTokenSaved")
            .and_then(Value::as_bool)
            == Some(true)
        {
            match entry(profile)?.get_password() {
                Ok(s) => return Ok(s),
                Err(keyring::Error::NoEntry) => (),
                Err(e) => return Err(e.into()),
            }
        }
        self.file_token()
    }
    pub fn has_saved_token(&self) -> bool {
        self.extra
            .get("nativeVoiceTokenSaved")
            .and_then(Value::as_bool)
            == Some(true)
    }
    pub fn store(&mut self, profile: &Path, clear: bool) -> Result<Value> {
        self.validate()?;
        if clear && self.has_saved_token() {
            match entry(profile)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(e) => return Err(e.into()),
            }
            self.extra.remove("nativeVoiceTokenSaved");
        } else if !self.codex_access_token.trim().is_empty() {
            ensure!(
                self.codex_access_token.trim().len() >= 20,
                "Access token is too short"
            );
            entry(profile)?
                .set_password(self.codex_access_token.trim())
                .context("Cannot save the access token to the system credential store")?;
            self.extra
                .insert("nativeVoiceTokenSaved".into(), Value::Bool(true));
        }
        self.codex_access_token.clear();
        Ok(serde_json::to_value(self)?)
    }
}
fn entry(profile: &Path) -> Result<keyring::Entry> {
    use sha1::{Digest, Sha1};
    let digest = Sha1::digest(profile.as_os_str().as_encoded_bytes());
    Ok(keyring::Entry::new(
        "Pi Desktop Voice",
        &format!("profile-{digest:x}"),
    )?)
}

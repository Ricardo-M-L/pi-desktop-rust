use super::crypto::{self, DeviceHello};
use crate::storage;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
};
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey, StaticSecret};

const TTL: i64 = 300_000;
pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn id(prefix: &str) -> Result<String> {
    Ok(format!(
        "{prefix}_{}",
        crypto::encode(crypto::random::<12>()?)
    ))
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Role {
    #[default]
    Viewer,
    Operator,
}
impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub public_key: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub revoked_at: Option<i64>,
    #[serde(default)]
    pub role: Role,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Config {
    pub enabled: bool,
    pub address: IpAddr,
    pub port: u16,
    pub host_id: String,
    pub host_pub: String,
    pub devices: Vec<Device>,
    pub projects: Vec<super::library::Grant>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            address: Ipv4Addr::LOCALHOST.into(),
            port: 47900,
            host_id: String::new(),
            host_pub: String::new(),
            devices: vec![],
            projects: vec![],
        }
    }
}
pub(super) fn update(path: &Path, f: impl FnOnce(&mut Config)) -> Result<Config> {
    storage::edit_json(path, |c| {
        f(c);
        Ok(())
    })
}
fn new_key() -> Result<StaticSecret> {
    crypto::random::<32>().map(StaticSecret::from)
}
fn load_key(path: &Path, config: &Config) -> Result<(StaticSecret, bool)> {
    #[cfg(feature = "qa-input")]
    if std::env::var_os("PI_DESKTOP_QA_MOBILE_EPHEMERAL").is_some() {
        return Ok((new_key()?, false));
    }
    let account = crypto::encode(<sha2::Sha256 as sha2::Digest>::digest(
        path.to_string_lossy().as_bytes(),
    ));
    let Ok(entry) = keyring::Entry::new("pi-desktop-native.mobile.host", &account) else {
        return Ok((new_key()?, false));
    };
    key_from_entry(&entry, config)
}
fn key_from_entry(entry: &keyring::Entry, config: &Config) -> Result<(StaticSecret, bool)> {
    match entry.get_secret() {
        Ok(bytes) => {
            let raw: [u8; 32] = bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("Invalid saved mobile host identity"))?;
            let key = StaticSecret::from(raw);
            ensure!(
                config.host_pub.is_empty()
                    || config.host_pub == crypto::encode(PublicKey::from(&key).as_bytes()),
                "Saved mobile host identity does not match this profile"
            );
            Ok((key, true))
        }
        Err(keyring::Error::NoEntry) if config.host_pub.is_empty() => {
            let key = new_key()?;
            let stored = entry.set_secret(key.as_bytes()).is_ok();
            Ok((key, stored))
        }
        Err(_) => Ok((new_key()?, false)),
    }
}
pub(super) struct Permit {
    pub device: Device,
    previous: Option<(String, Option<i64>)>,
}
pub(super) struct Auth {
    pub key: StaticSecret,
    pub persistent: bool,
    pub host_id: String,
    pub host_name: String,
    pub devices: Vec<Device>,
    pub file: PathBuf,
    offer: Option<(String, i64)>,
    spent: VecDeque<String>,
}
impl Auth {
    pub(super) fn new(file: PathBuf, config: &Config) -> Result<Self> {
        let (key, persistent) = load_key(&file, config)?;
        let host_id = if persistent && !config.host_id.is_empty() {
            config.host_id.clone()
        } else {
            id("h")?
        };
        let devices = if persistent {
            config.devices.clone()
        } else {
            vec![]
        };
        if persistent {
            let public = crypto::encode(PublicKey::from(&key).as_bytes());
            update(&file, |c| {
                c.host_id = host_id.clone();
                c.host_pub = public;
            })?;
        }
        Ok(Self {
            key,
            persistent,
            host_id,
            host_name: gethostname::gethostname().to_string_lossy().into_owned(),
            devices,
            file,
            offer: None,
            spent: Default::default(),
        })
    }
    fn spend(&mut self, token: String) {
        if self.spent.len() >= 20 {
            self.spent.pop_front();
        }
        self.spent.push_back(token);
    }
    pub(super) fn offer(&mut self, endpoint: &str) -> Result<(String, i64)> {
        if let Some((prev, _)) = self.offer.take() {
            self.spend(prev);
        }
        let token = format!("pt_{}", crypto::encode(crypto::random::<24>()?));
        let exp = now() + TTL;
        let link = serde_json::json!({"v":1,"hostId":self.host_id,"hostName":self.host_name,"hostPub":crypto::encode(PublicKey::from(&self.key).as_bytes()),"endpoints":[endpoint],"pairToken":token,"exp":exp});
        self.offer = Some((token, exp));
        Ok((
            format!(
                "pidesk://pair#{}",
                crypto::encode(serde_json::to_vec(&link)?)
            ),
            exp,
        ))
    }
    pub(super) fn offer_active(&self) -> bool {
        self.offer
            .as_ref()
            .is_some_and(|(_, expiry)| *expiry > now())
    }
    fn token(&mut self, t: &str, time: i64) -> Result<(), &'static str> {
        let equals = |s: &str| bool::from(s.as_bytes().ct_eq(t.as_bytes()));
        if self.offer.as_ref().is_some_and(|(s, _)| equals(s)) {
            let (s, exp) = self.offer.take().unwrap();
            self.spend(s);
            return if exp > time {
                Ok(())
            } else {
                Err("pair_expired")
            };
        }
        if self.spent.iter().any(|s| equals(s)) {
            Err("pair_used")
        } else {
            Err("unpaired")
        }
    }
    fn save_devices(&self, list: &[Device]) -> Result<()> {
        if self.persistent {
            update(&self.file, |c| c.devices = list.to_vec())?;
        }
        Ok(())
    }
    pub(super) fn prepare(&mut self, hello: &DeviceHello) -> Result<Permit, &'static str> {
        let time = now();
        let existing = self.devices.iter().position(|d| d.public_key == hello.s);
        let result = hello.pair.as_deref().map(|t| self.token(t, time));
        let new_pair = result == Some(Ok(()));
        if !new_pair {
            if let Some(Err(reason)) = result
                && existing.is_none_or(|i| self.devices[i].revoked_at.is_some())
            {
                return Err(reason);
            }
            let i = existing.ok_or("unpaired")?;
            if self.devices[i].revoked_at.is_some() {
                return Err("revoked");
            }
        }
        let prior = existing.map(|i| &self.devices[i]);
        let mut device = match prior {
            Some(record) => record.clone(),
            None if self.devices.len() < 128 => Device {
                id: id("d").map_err(|_| "bad")?,
                name: "Phone".into(),
                platform: String::new(),
                public_key: hello.s.clone(),
                created_at: time,
                last_seen_at: time,
                revoked_at: None,
                role: Role::Operator,
            },
            None => return Err("bad"),
        };
        if new_pair {
            device.revoked_at = None;
            if !hello.name.trim().is_empty() {
                device.name = hello.name.trim().into();
            }
            if !hello.platform.trim().is_empty() {
                device.platform = hello.platform.trim().into();
            }
        }
        Ok(Permit {
            device,
            previous: prior.map(|d| (d.id.clone(), d.revoked_at)),
        })
    }
    // HS1 authenticates the host key to the peer. Only an encrypted application
    // frame under the traffic keys proves possession of the peer's static key.
    pub(super) fn confirm(&mut self, mut permit: Permit) -> Result<()> {
        permit.device.last_seen_at = now();
        let mut devices = self.devices.clone();
        let has_room = devices.len() < 128;
        let slot = devices
            .iter_mut()
            .find(|d| d.public_key == permit.device.public_key);
        match (slot, permit.previous) {
            (Some(slot), Some((id, revoked))) if slot.id == id && slot.revoked_at == revoked => {
                permit.device.role = slot.role;
                *slot = permit.device;
            }
            (None, None) if has_room => devices.push(permit.device),
            _ => anyhow::bail!("Device authorization changed"),
        }
        self.save_devices(&devices)?;
        self.devices = devices;
        Ok(())
    }
    pub(super) fn set_role(&mut self, id: &str, role: Role) -> Result<()> {
        let mut devices = self.devices.clone();
        let device = devices
            .iter_mut()
            .find(|d| d.id == id && d.revoked_at.is_none())
            .context("Device is not paired")?;
        device.role = role;
        self.save_devices(&devices)?;
        self.devices = devices;
        Ok(())
    }
    pub(super) fn change(&mut self, id: &str, forget: bool) -> Result<()> {
        let mut devices = self.devices.clone();
        let i = devices
            .iter()
            .position(|d| d.id == id)
            .context("Device not found")?;
        if forget {
            ensure!(devices[i].revoked_at.is_some(), "Unpair the device first");
            devices.remove(i);
        } else {
            devices[i].revoked_at = Some(now());
        }
        self.save_devices(&devices)?;
        self.devices = devices;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated(path: &Path) -> Auth {
        Auth {
            key: StaticSecret::from([1; 32]),
            persistent: true,
            host_id: "test".into(),
            host_name: "Desktop".into(),
            devices: vec![],
            file: path.to_owned(),
            offer: None,
            spent: Default::default(),
        }
    }
    fn hello(pair: Option<&str>) -> DeviceHello {
        DeviceHello {
            s: crypto::encode(PublicKey::from(&StaticSecret::from([2; 32])).as_bytes()),
            name: "Test phone".into(),
            platform: "android".into(),
            pair: pair.map(str::to_owned),
        }
    }
    #[test]
    fn profile_recovers_its_own_identity_and_retains_old_pairings_when_vault_is_unavailable() {
        let entry =
            keyring::Entry::new_with_credential(Box::new(keyring::mock::MockCredential::default()));
        let empty = Config::default();
        let (key, stored) = key_from_entry(&entry, &empty).unwrap();
        assert!(stored);
        let saved = Config {
            host_pub: crypto::encode(PublicKey::from(&key).as_bytes()),
            ..empty
        };
        let (again, stored) = key_from_entry(&entry, &saved).unwrap();
        assert!(stored);
        assert!(PublicKey::from(&again) == PublicKey::from(&key));
        entry.delete_credential().unwrap();
        let (temporary, stored) = key_from_entry(&entry, &saved).unwrap();
        assert!(!stored);
        assert!(PublicKey::from(&temporary) != PublicKey::from(&key));
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
        entry.set_secret(temporary.as_bytes()).unwrap();
        assert!(key_from_entry(&entry, &saved).is_err());
    }
    #[test]
    fn proof_persists_trust_and_pending_reconnect_respects_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native-mobile.json");
        let mut auth = isolated(&path);
        auth.offer = Some(("test-offer".into(), now() + TTL));
        let permit = auth.prepare(&hello(Some("test-offer"))).unwrap();
        assert!(auth.devices.is_empty());
        assert!(!path.exists());
        let id = permit.device.id.clone();
        auth.confirm(permit).unwrap();
        let restored = storage::read_json::<Config>(&path).unwrap().devices;
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].id, id);
        let pending = auth.prepare(&hello(None)).unwrap();
        auth.change(&id, false).unwrap();
        assert!(auth.confirm(pending).is_err());
        assert_eq!(auth.prepare(&hello(None)).err(), Some("revoked"));
        auth.offer = Some(("new-offer".into(), now() + TTL));
        let permit = auth.prepare(&hello(Some("new-offer"))).unwrap();
        assert!(auth.devices[0].revoked_at.is_some());
        auth.confirm(permit).unwrap();
        assert!(auth.devices[0].revoked_at.is_none());
        assert!(auth.change(&id, true).is_err());
        auth.change(&id, false).unwrap();
        auth.change(&id, true).unwrap();
        assert!(
            storage::read_json::<Config>(&path)
                .unwrap()
                .devices
                .is_empty()
        );
    }
    #[test]
    fn legacy_devices_start_read_only_and_reconnect_cannot_revert_a_role_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mobile.json");
        let mut auth = isolated(&path);
        auth.offer = Some(("invite".into(), now() + TTL));
        let permit = auth.prepare(&hello(Some("invite"))).unwrap();
        let id = permit.device.id.clone();
        auth.confirm(permit).unwrap();
        assert_eq!(auth.devices[0].role, Role::Operator);

        let mut legacy = serde_json::to_value(&auth.devices[0]).unwrap();
        legacy.as_object_mut().unwrap().remove("role");
        auth.devices[0] = serde_json::from_value(legacy).unwrap();
        assert_eq!(auth.devices[0].role, Role::Viewer);
        let pending = auth.prepare(&hello(None)).unwrap();
        auth.set_role(&id, Role::Operator).unwrap();
        auth.confirm(pending).unwrap();
        let pending = auth.prepare(&hello(None)).unwrap();
        auth.set_role(&id, Role::Viewer).unwrap();
        auth.confirm(pending).unwrap();
        assert_eq!(
            storage::read_json::<Config>(&path).unwrap().devices[0].role,
            Role::Viewer
        );
    }
    #[test]
    fn a_replaced_or_expired_offer_cannot_register_a_peer() {
        let dir = tempfile::tempdir().unwrap();
        let mut auth = isolated(&dir.path().join("mobile.json"));
        auth.offer = Some(("old".into(), now() + TTL));
        auth.offer("ws://127.0.0.1:47900").unwrap();
        assert_eq!(auth.prepare(&hello(Some("old"))).err(), Some("pair_used"));
        auth.offer = Some(("expired".into(), now() - 1));
        assert!(!auth.offer_active());
        assert_eq!(
            auth.prepare(&hello(Some("expired"))).err(),
            Some("pair_expired")
        );
        assert_eq!(
            auth.prepare(&hello(Some("expired"))).err(),
            Some("pair_used")
        );
        assert!(auth.devices.is_empty());
    }
}

//! Android companion v1 host handshake and authenticated message framing.
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use flate2::read::DeflateDecoder;
use hkdf::Hkdf;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use std::io::{Read, Write};
use x25519_dalek::{PublicKey, StaticSecret};

pub(super) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("OS random source unavailable"))?;
    Ok(bytes)
}
pub(super) fn encode(v: impl AsRef<[u8]>) -> String {
    B64.encode(v)
}
pub(super) fn key_bytes(s: &str) -> Result<[u8; 32]> {
    B64.decode(s)?
        .try_into()
        .map_err(|_| anyhow!("Invalid key length"))
}
fn shared(key: &StaticSecret, partner: [u8; 32]) -> Result<[u8; 32]> {
    let value = key.diffie_hellman(&PublicKey::from(partner));
    ensure!(value.was_contributory(), "Invalid public key");
    Ok(value.to_bytes())
}
fn hkdf<const N: usize>(material: &[u8], label: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    Hkdf::<Sha256>::new(Some(b"pi-remote/v1"), material)
        .expand(label, &mut out)
        .expect("fixed output length");
    out
}
fn key(bytes: &[u8]) -> Result<aead::LessSafeKey> {
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, bytes)
            .map_err(|_| anyhow!("Invalid traffic key"))?,
    ))
}
fn nonce(n: u64) -> aead::Nonce {
    let mut b = [0; 12];
    b[..8].copy_from_slice(&n.to_le_bytes());
    aead::Nonce::assume_unique_for_key(b)
}
fn seal(k: &aead::LessSafeKey, n: u64, aad: &[u8], mut data: Vec<u8>) -> Result<Vec<u8>> {
    k.seal_in_place_append_tag(nonce(n), aead::Aad::from(aad), &mut data)
        .map_err(|_| anyhow!("Cannot encrypt frame"))?;
    Ok(data)
}
fn open<'a>(k: &aead::LessSafeKey, n: u64, aad: &[u8], data: &'a mut [u8]) -> Result<&'a [u8]> {
    k.open_in_place(nonce(n), aead::Aad::from(aad), data)
        .map(|p| &*p)
        .map_err(|_| anyhow!("Invalid authenticated frame"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handshake {
    t: String,
    v: u32,
    e: String,
    ct: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeviceHello {
    pub s: String,
    pub name: String,
    pub platform: String,
    pub pair: Option<String>,
}
pub(super) struct Opened {
    pub device: DeviceHello,
    client: [u8; 32],
    ephemeral: [u8; 32],
    first: [u8; 32],
    static_shared: [u8; 32],
}
pub(super) fn handshake(host: &StaticSecret, text: &str) -> Result<Opened> {
    ensure!(text.len() <= 8192, "Handshake too long");
    let hs: Handshake = serde_json::from_str(text)?;
    ensure!(hs.t == "hs1" && hs.v == 1, "Unknown handshake version");
    let ephemeral = key_bytes(&hs.e)?;
    let first = shared(host, ephemeral)?;
    let k = key(&hkdf::<32>(&first, b"hs1"))?;
    let mut ct = B64.decode(&hs.ct)?;
    let aad = [ephemeral, PublicKey::from(host).to_bytes()].concat();
    let device: DeviceHello = serde_json::from_slice(open(&k, 0, &aad, &mut ct)?)?;
    ensure!(
        device.name.encode_utf16().count() <= 80
            && device.platform.encode_utf16().count() <= 40
            && !device
                .name
                .chars()
                .chain(device.platform.chars())
                .any(char::is_control),
        "Oversized device information"
    );
    let client = key_bytes(&device.s)?;
    let static_shared = shared(host, client)?;
    Ok(Opened {
        static_shared,
        device,
        client,
        ephemeral,
        first,
    })
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Identity<'a> {
    pub device_id: &'a str,
    pub host_id: &'a str,
    pub host_name: &'a str,
    pub epoch: &'a str,
    pub role: &'a str,
}
pub(super) fn finish(
    opened: &Opened,
    reply: &Identity<'_>,
    ephemeral: StaticSecret,
) -> Result<(Value, Channel)> {
    let pubkey = PublicKey::from(&ephemeral).to_bytes();
    let material = [
        opened.first,
        shared(&ephemeral, opened.ephemeral)?,
        shared(&ephemeral, opened.client)?,
        opened.static_shared,
    ]
    .concat();
    let session = hkdf::<96>(&material, b"keys");
    let ct = seal(
        &key(&session[64..])?,
        0,
        &pubkey,
        serde_json::to_vec(reply)?,
    )?;
    Ok((
        json!({"t":"hs2","e":encode(pubkey),"ct":encode(ct)}),
        Channel {
            send: key(&session[32..64])?,
            recv: key(&session[..32])?,
            sent: 0,
            received: 0,
        },
    ))
}

pub(super) struct Channel {
    send: aead::LessSafeKey,
    recv: aead::LessSafeKey,
    sent: u64,
    received: u64,
}
impl Channel {
    pub fn encrypt(&mut self, value: &Value) -> Result<Vec<u8>> {
        let mut plain = serde_json::to_vec(value)?;
        if plain.len() > 16 * 1024 * 1024 {
            plain = serde_json::to_vec(
                &json!({"v":1,"k":"res","id":value["id"],"ok":false,"err":{"code":"busy","message":"Page exceeds the mobile frame limit","retryable":false}}),
            )?;
        }
        let mut flag = 0;
        if plain.len() >= 1024 {
            let mut writer =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
            writer.write_all(&plain)?;
            let compressed = writer.finish()?;
            if compressed.len() < plain.len() {
                flag = 1;
                plain = compressed;
            }
        }
        let n = self.sent;
        self.sent = n.checked_add(1).context("Traffic key exhausted")?;
        let mut out = vec![flag];
        out.extend(seal(&self.send, n, &[flag], plain)?);
        Ok(out)
    }
    pub fn decrypt(&mut self, mut frame: Vec<u8>) -> Result<Value> {
        ensure!(frame.len() >= 17 && frame[0] <= 1, "Invalid message frame");
        let flag = frame[0];
        let plain = open(&self.recv, self.received, &[flag], &mut frame[1..])?;
        self.received = self
            .received
            .checked_add(1)
            .context("Traffic key exhausted")?;
        if flag == 0 {
            return Ok(serde_json::from_slice(plain)?);
        }
        let mut body = Vec::new();
        DeflateDecoder::new(plain)
            .take(65537)
            .read_to_end(&mut body)?;
        ensure!(body.len() <= 65536, "Remote control frame too large");
        Ok(serde_json::from_slice(&body)?)
    }
}
#[test]
fn android_reference_vectors_open_handshake_and_both_compression_forms() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../packages/shared/remote/fixtures/crypto-vectors.json"
    ))
    .unwrap();
    let secret = |k: &str| StaticSecret::from(key_bytes(v[k].as_str().unwrap()).unwrap());
    let host = secret("hostStaticPriv");
    let parsed = handshake(&host, &v["hs1"].to_string()).unwrap();
    assert_eq!(parsed.device.name, v["hs1Payload"]["name"]);
    let r = &v["hs2Payload"];
    let id = Identity {
        device_id: r["deviceId"].as_str().unwrap(),
        host_id: r["hostId"].as_str().unwrap(),
        host_name: r["hostName"].as_str().unwrap(),
        epoch: r["epoch"].as_str().unwrap(),
        role: r["role"].as_str().unwrap(),
    };
    let (response, mut channel) = finish(&parsed, &id, secret("hostEphemeralPriv")).unwrap();
    assert_eq!(response, v["hs2"]);
    for f in v["c2sFrames"].as_array().unwrap() {
        let bytes = B64.decode(f["frame"].as_str().unwrap()).unwrap();
        assert_eq!(channel.decrypt(bytes.clone()).unwrap(), f["plaintext"]);
        assert!(channel.decrypt(bytes).is_err());
    }
}

use super::{B64, Channel, encode, hkdf, key, key_bytes, open, random, seal, shared};
use anyhow::{Result, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use x25519_dalek::{PublicKey, StaticSecret};

/// Keep the ephemeral secret only until the host authenticates its reply.
pub struct ClientHandshake<'a> {
    identity: &'a StaticSecret,
    ephemeral: StaticSecret,
    host_key: [u8; 32],
    first: [u8; 32],
}

#[derive(Serialize)]
struct Hello<'a> {
    s: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pair: Option<&'a str>,
    name: &'a str,
    platform: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    t: String,
    e: String,
    ct: String,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HostIdentity {
    pub device_id: String,
    pub host_id: String,
    pub host_name: String,
    pub epoch: String,
    pub role: String,
}

impl<'a> ClientHandshake<'a> {
    pub fn start(
        identity: &'a StaticSecret,
        host_key: [u8; 32],
        name: &str,
        platform: &str,
        pair: Option<&str>,
    ) -> Result<(Value, Self)> {
        Self::initiate(
            identity,
            StaticSecret::from(random::<32>()?),
            host_key,
            name,
            platform,
            pair,
        )
    }

    fn initiate(
        identity: &'a StaticSecret,
        ephemeral: StaticSecret,
        host_key: [u8; 32],
        name: &str,
        platform: &str,
        pair: Option<&str>,
    ) -> Result<(Value, Self)> {
        ensure!(
            name.encode_utf16().count() <= 80 && platform.encode_utf16().count() <= 40,
            "Device information too long"
        );
        let first = shared(&ephemeral, host_key)?;
        let public = PublicKey::from(&ephemeral).to_bytes();
        let hello = Hello {
            s: encode(PublicKey::from(identity).as_bytes()),
            name,
            platform,
            pair,
        };
        let aad = [public, host_key].concat();
        let ct = seal(
            &key(&hkdf::<32>(&first, b"hs1"))?,
            0,
            &aad,
            serde_json::to_vec(&hello)?,
        )?;
        Ok((
            json!({"t":"hs1","v":1,"e":encode(public),"ct":encode(ct)}),
            Self {
                identity,
                ephemeral,
                host_key,
                first,
            },
        ))
    }

    pub fn finish(self, text: &str) -> Result<(HostIdentity, Channel)> {
        ensure!(text.len() <= 8192, "Handshake too long");
        let reply: Reply = serde_json::from_str(text)?;
        ensure!(reply.t == "hs2", "Expected a host handshake");
        let host_ephemeral = key_bytes(&reply.e)?;
        let material = [
            self.first,
            shared(&self.ephemeral, host_ephemeral)?,
            shared(self.identity, host_ephemeral)?,
            shared(self.identity, self.host_key)?,
        ]
        .concat();
        let keys = hkdf::<96>(&material, b"keys");
        let mut ct = B64.decode(&reply.ct)?;
        let peer: HostIdentity =
            serde_json::from_slice(open(&key(&keys[64..])?, 0, &host_ephemeral, &mut ct)?)?;
        ensure!(
            matches!(peer.role.as_str(), "viewer" | "operator"),
            "Unknown device role"
        );
        Ok((
            peer,
            Channel::new(&keys[..32], &keys[32..64], 16 * 1024 * 1024)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_client_matches_the_original_handshake_and_traffic_vectors() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../../packages/shared/remote/fixtures/crypto-vectors.json"
        ))
        .unwrap();
        let secret = |k: &str| StaticSecret::from(key_bytes(v[k].as_str().unwrap()).unwrap());
        let host = key_bytes(v["hostStaticPub"].as_str().unwrap()).unwrap();
        let device = secret("clientStaticPriv");
        let input = &v["hs1Payload"];
        let (hello, pending) = ClientHandshake::initiate(
            &device,
            secret("clientEphemeralPriv"),
            host,
            input["name"].as_str().unwrap(),
            input["platform"].as_str().unwrap(),
            input["pair"].as_str(),
        )
        .unwrap();
        assert_eq!(hello, v["hs1"]);
        let (identity, mut channel) = pending.finish(&v["hs2"].to_string()).unwrap();
        assert_eq!(identity.host_id, v["hs2Payload"]["hostId"]);
        for frame in v["s2cFrames"].as_array().unwrap() {
            let bytes = B64.decode(frame["frame"].as_str().unwrap()).unwrap();
            assert_eq!(channel.decrypt(bytes.clone()).unwrap(), frame["plaintext"]);
            assert!(channel.decrypt(bytes).is_err());
        }
        let opened = crate::handshake(&secret("hostStaticPriv"), &hello.to_string()).unwrap();
        let (_, mut host_channel) = crate::finish(
            &opened,
            &crate::Identity {
                host_id: "h",
                host_name: "host",
                device_id: "d",
                role: "viewer",
                epoch: "e",
            },
            secret("hostEphemeralPriv"),
        )
        .unwrap();
        for frame in v["c2sFrames"].as_array().unwrap() {
            let encoded = channel.encrypt(&frame["plaintext"]).unwrap().unwrap();
            assert_eq!(host_channel.decrypt(encoded).unwrap(), frame["plaintext"]);
        }
    }
}

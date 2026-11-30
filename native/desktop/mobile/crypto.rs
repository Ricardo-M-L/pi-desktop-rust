pub(super) use pi_remote_protocol::{
    Channel, DeviceHello, Identity, encode, finish, handshake, random,
};

#[cfg(test)]
use {
    base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64},
    pi_remote_protocol::key_bytes,
    serde_json::Value,
    x25519_dalek::StaticSecret,
};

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

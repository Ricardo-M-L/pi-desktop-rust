//! Seal the per-install X25519 identity using the OS-owned AES key.
use anyhow::{Context, Result, ensure};
use jni::{
    Env, JValue, JavaVM, jni_sig, jni_str,
    objects::{JByteArray, JObject},
};
use std::{fs, path::Path, sync::Mutex};
use x25519_dalek::StaticSecret;

static VAULT: Mutex<()> = Mutex::new(());

pub(super) fn identity(dir: &Path) -> Result<StaticSecret> {
    let _guard = VAULT
        .lock()
        .map_err(|_| anyhow::anyhow!("Device identity is busy"))?;
    let path = dir.join("identity.bin");
    let existing = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<_> {
        let transformation = env.new_string("AES/GCM/NoPadding")?;
        let cipher = env
            .call_static_method(
                jni_str!("javax/crypto/Cipher"),
                jni_str!("getInstance"),
                jni_sig!("(Ljava/lang/String;)Ljavax/crypto/Cipher;"),
                &[JValue::Object(&transformation)],
            )?
            .l()?;
        let key = keystore_key(env, existing.is_none())?;
        if let Some(sealed) = existing {
            ensure!(
                sealed.len() == 12 + 32 + 16,
                "Invalid stored device identity"
            );
            let iv = env.byte_array_from_slice(&sealed[..12])?;
            let params = env.new_object(
                jni_str!("javax/crypto/spec/GCMParameterSpec"),
                jni_sig!("(I[B)V"),
                &[JValue::Int(128), JValue::Object(&iv)],
            )?;
            env.call_method(
                &cipher,
                jni_str!("init"),
                jni_sig!("(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V"),
                &[
                    JValue::Int(2),
                    JValue::Object(&key),
                    JValue::Object(&params),
                ],
            )?;
            let plain = finish(env, &cipher, &sealed[12..])?;
            let bytes: [u8; 32] = plain
                .try_into()
                .ok()
                .context("Invalid unsealed device identity")?;
            Ok(StaticSecret::from(bytes))
        } else {
            let private = StaticSecret::from(pi_remote_protocol::random::<32>()?);
            env.call_method(
                &cipher,
                jni_str!("init"),
                jni_sig!("(ILjava/security/Key;)V"),
                &[JValue::Int(1), JValue::Object(&key)],
            )?;
            let iv = env
                .call_method(&cipher, jni_str!("getIV"), jni_sig!("()[B"), &[])?
                .l()?;
            let iv = env.cast_local::<JByteArray>(iv)?;
            let mut sealed = env.convert_byte_array(iv)?;
            ensure!(sealed.len() == 12, "Unexpected Keystore IV");
            sealed.extend(finish(env, &cipher, private.as_bytes())?);
            super::write_file(&path, &sealed)?;
            Ok(private)
        }
    })
}

fn finish(env: &mut Env, cipher: &JObject, input: &[u8]) -> Result<Vec<u8>> {
    let input = env.byte_array_from_slice(input)?;
    let output = env
        .call_method(
            cipher,
            jni_str!("doFinal"),
            jni_sig!("([B)[B"),
            &[JValue::Object(&input)],
        )?
        .l()?;
    let output = env.cast_local::<JByteArray>(output)?;
    Ok(env.convert_byte_array(output)?)
}

fn keystore_key<'local>(env: &mut Env<'local>, create: bool) -> Result<JObject<'local>> {
    let provider = env.new_string("AndroidKeyStore")?;
    let alias = env.new_string("pi-remote-identity")?;
    let store = env
        .call_static_method(
            jni_str!("java/security/KeyStore"),
            jni_str!("getInstance"),
            jni_sig!("(Ljava/lang/String;)Ljava/security/KeyStore;"),
            &[JValue::Object(&provider)],
        )?
        .l()?;
    let null = JObject::null();
    env.call_method(
        &store,
        jni_str!("load"),
        jni_sig!("(Ljava/io/InputStream;[C)V"),
        &[JValue::Object(&null), JValue::Object(&null)],
    )?;
    let key = env
        .call_method(
            &store,
            jni_str!("getKey"),
            jni_sig!("(Ljava/lang/String;[C)Ljava/security/Key;"),
            &[JValue::Object(&alias), JValue::Object(&null)],
        )?
        .l()?;
    if !key.is_null() {
        return Ok(key);
    }
    ensure!(
        create,
        "Android Keystore cannot find the key for this device identity"
    );
    let aes = env.new_string("AES")?;
    let generator = env
        .call_static_method(
            jni_str!("javax/crypto/KeyGenerator"),
            jni_str!("getInstance"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;"),
            &[JValue::Object(&aes), JValue::Object(&provider)],
        )?
        .l()?;
    let builder = env.new_object(
        jni_str!("android/security/keystore/KeyGenParameterSpec$Builder"),
        jni_sig!("(Ljava/lang/String;I)V"),
        &[JValue::Object(&alias), JValue::Int(3)],
    )?;
    let gcm = env.new_string("GCM")?;
    let padding = env.new_string("NoPadding")?;
    let modes = env.new_object_array(1, jni_str!("java/lang/String"), gcm)?;
    let paddings = env.new_object_array(1, jni_str!("java/lang/String"), padding)?;
    let strings =
        jni_sig!("([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;");
    env.call_method(
        &builder,
        jni_str!("setBlockModes"),
        &strings,
        &[JValue::Object(&modes)],
    )?;
    env.call_method(
        &builder,
        jni_str!("setEncryptionPaddings"),
        &strings,
        &[JValue::Object(&paddings)],
    )?;
    env.call_method(
        &builder,
        jni_str!("setKeySize"),
        jni_sig!("(I)Landroid/security/keystore/KeyGenParameterSpec$Builder;"),
        &[JValue::Int(256)],
    )?;
    let spec = env
        .call_method(
            &builder,
            jni_str!("build"),
            jni_sig!("()Landroid/security/keystore/KeyGenParameterSpec;"),
            &[],
        )?
        .l()?;
    env.call_method(
        &generator,
        jni_str!("init"),
        jni_sig!("(Ljava/security/spec/AlgorithmParameterSpec;)V"),
        &[JValue::Object(&spec)],
    )?;
    Ok(env
        .call_method(
            &generator,
            jni_str!("generateKey"),
            jni_sig!("()Ljavax/crypto/SecretKey;"),
            &[],
        )?
        .l()?)
}

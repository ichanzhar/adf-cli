//! AES-256-GCM for tokens. The site, email and purpose of a token are part of
//! the seal, so a token stops decrypting if someone edits them in the config.

use crate::error::{fail, Code, Fail, Res};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{aead, pbkdf2, rand::{SecureRandom, SystemRandom}};
use serde_json::{json, Value};
use std::num::NonZeroU32;
use zeroize::Zeroizing;

pub type Key = Zeroizing<[u8; 32]>;
pub type Secret = Zeroizing<String>;

#[cfg_attr(target_os = "macos", allow(dead_code))]
/// OWASP's recommended minimum for PBKDF2-HMAC-SHA256.
pub const ITERATIONS: u32 = 600_000;

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).expect("the system random generator failed");
    b
}

pub fn random_hex() -> String {
    random::<4>().iter().map(|b| format!("{b:02x}")).collect()
}

// Used only with a passphrase, which is a Linux option.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn derive(passphrase: &str, salt: &[u8], iterations: u32) -> Res<Key> {
    let n = NonZeroU32::new(iterations).filter(|n| n.get() >= 100_000);
    let Some(n) = n else { return fail(Code::Auth, "the config asks for a weak key derivation; run `adf configure`") };
    let mut k = Key::default();
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, n, salt, passphrase.as_bytes(), k.as_mut());
    Ok(k)
}

fn aes(key: &Key) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key.as_ref()).expect("32 byte key"))
}

pub fn seal(key: &Key, bind: &str, secret: &str) -> Value {
    let nonce = random::<12>();
    let mut buf = secret.as_bytes().to_vec();
    aes(key)
        .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(bind.as_bytes()), &mut buf)
        .expect("a token is far below the AES-GCM size limit");
    json!({"alg": "AES-256-GCM", "nonce": STANDARD.encode(nonce), "data": STANDARD.encode(buf)})
}

pub fn open(key: &Key, bind: &str, sealed: &Value) -> Res<Secret> {
    let bad = || Fail {
        code: Code::Auth,
        msg: "cannot decrypt the token: wrong key, or site/email was changed by hand. Run `adf configure`.".into(),
    };
    let part = |k: &str| STANDARD.decode(sealed[k].as_str().unwrap_or("")).map_err(|_| bad());
    let nonce: [u8; 12] = part("nonce")?.try_into().map_err(|_| bad())?;
    let mut buf = Zeroizing::new(part("data")?);
    let plain = aes(key)
        .open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(bind.as_bytes()), &mut buf)
        .map_err(|_| bad())?;
    let s = std::str::from_utf8(plain).map_err(|_| bad())?;
    Ok(Zeroizing::new(s.to_string()))
}

pub fn encode(b: &[u8]) -> String {
    STANDARD.encode(b)
}

pub fn decode(s: &str) -> Option<Vec<u8>> {
    STANDARD.decode(s).ok()
}

/// Short fingerprint of a document, to notice that it changed on the server.
pub fn fingerprint(s: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, s.as_bytes());
    d.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_opens() {
        let k = Zeroizing::new(random::<32>());
        let v = seal(&k, "site|me", "token-123");
        assert!(!v.to_string().contains("token-123"));
        assert_eq!(open(&k, "site|me", &v).unwrap().as_str(), "token-123");
        assert!(open(&k, "evil|me", &v).is_err(), "bound to the site");
        assert!(open(&Zeroizing::new(random::<32>()), "site|me", &v).is_err(), "bound to the key");
        assert_ne!(seal(&k, "a", "x")["nonce"], seal(&k, "a", "x")["nonce"]);
    }

    #[test]
    fn passphrase_key_is_repeatable() {
        let a = derive("correct horse battery", b"salt", ITERATIONS).unwrap();
        assert_eq!(a, derive("correct horse battery", b"salt", ITERATIONS).unwrap());
        assert_ne!(a, derive("correct horse batterz", b"salt", ITERATIONS).unwrap());
        assert!(derive("x", b"salt", 1000).is_err());
    }
}

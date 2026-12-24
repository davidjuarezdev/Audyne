//! qbz-1 key handling, ported from the Phase 0 probe, which ported it from SofusA/qobine
//! (GPL-3.0), `qobuz-client/src/stream/crypto.rs`.
//!
//! 1. `session/start` returns `infos` = `"salt.info"`, both base64url.
//! 2. HKDF-SHA256(salt, input key = Qobuz's constant, info) gives the 16-byte session key.
//! 3. `file/url` returns `key` = `"qbz-1.wrapped.iv"`, both base64url. AES-128-CBC with
//!    PKCS#7 padding, under the session key, unwraps the 16-byte track (content) key.
//! 4. Each encrypted FLAC frame is AES-128-CTR under the content key, with the frame's
//!    8-byte IV zero-padded to 16 bytes as the counter block.
//!
//! Error messages name what is wrong, never the key material.

use aes::cipher::{BlockModeDecrypt, KeyIvInit, StreamCipher};
use audyne_plugin_api::ServiceError;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hkdf::{GenericHkdf, hmac::Hmac};
use sha2::Sha256;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;
type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
type HkdfSha256 = GenericHkdf<Hmac<Sha256>>;

/// From the web player. The HKDF input key material (and, in the request signatures of
/// `session/start` and `file/url`, the trailing secret).
const QBZ_IKM: [u8; 16] = [
    0xab, 0xb2, 0x13, 0x64, 0x94, 0x5c, 0x05, 0x83, 0x30, 0x96, 0x67, 0xd1, 0x3c, 0xa3, 0xd9, 0x3a,
];

fn fail(message: impl Into<String>) -> ServiceError {
    ServiceError::Decrypt(format!("qbz-1: {}", message.into()))
}

fn base64url(part: Option<&str>, what: &str) -> Result<Vec<u8>, ServiceError> {
    let part = part
        .filter(|p| !p.is_empty())
        .ok_or_else(|| fail(format!("{what} is missing")))?;
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| fail(format!("{what} is not base64url")))
}

/// The session key, from `session/start`'s `infos`.
pub(crate) fn derive_session_key(infos: &str) -> Result<[u8; 16], ServiceError> {
    let mut parts = infos.split('.');
    let salt = base64url(parts.next(), "the salt in infos")?;
    let info = base64url(parts.next(), "the info in infos")?;
    if parts.next().is_some() {
        // A field we don't know could change the meaning; never guess with key material.
        return Err(fail("infos has more than two fields"));
    }
    let mut key = [0u8; 16];
    HkdfSha256::new(Some(&salt), &QBZ_IKM)
        .expand(&info, &mut key)
        .map_err(|_| fail("could not derive the session key"))?;
    Ok(key)
}

/// The track key, unwrapped from `file/url`'s `key` with the session key.
pub(crate) fn unwrap_content_key(
    session_key: &[u8; 16],
    key: &str,
) -> Result<[u8; 16], ServiceError> {
    let mut parts = key.split('.');
    let scheme = parts.next().unwrap_or_default();
    if scheme != "qbz-1" {
        // Never echo the scheme: a key with no dots at all is the whole key.
        return Err(fail("the track key does not use the qbz-1 scheme"));
    }
    let mut wrapped = base64url(parts.next(), "the wrapped track key")?;
    let iv: [u8; 16] = base64url(parts.next(), "the track key's IV")?
        .try_into()
        .map_err(|_| fail("the track key's IV is not 16 bytes"))?;
    if parts.next().is_some() {
        return Err(fail("the track key has more than three fields"));
    }
    let plain = Aes128CbcDec::new(session_key.into(), (&iv).into())
        .decrypt_padded::<aes::cipher::block_padding::Pkcs7>(&mut wrapped)
        .map_err(|_| fail("could not unwrap the track key (wrong session key?)"))?;
    plain
        .try_into()
        .map_err(|_| fail("the unwrapped track key is not 16 bytes"))
}

/// Decrypts (or, being CTR, encrypts) one frame in place.
pub(crate) fn decrypt_frame(content_key: &[u8; 16], iv: &[u8; 8], frame: &mut [u8]) {
    let mut counter = [0u8; 16];
    counter[..8].copy_from_slice(iv);
    Aes128Ctr::new(content_key.into(), &counter.into()).apply_keystream(frame);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_key_matches_a_value_computed_elsewhere() {
        // HKDF-SHA256 of base64url("made-up-salt") . base64url("made-up-info"), computed
        // with Python's hmac module.
        let key = derive_session_key("bWFkZS11cC1zYWx0.bWFkZS11cC1pbmZv").unwrap();
        assert_eq!(
            key,
            [
                0x07, 0xef, 0x84, 0xda, 0xc4, 0x40, 0x7f, 0x5f, 0x10, 0x7b, 0xf2, 0x4f, 0x5f, 0x29,
                0xa1, 0x9c
            ]
        );
    }

    #[test]
    fn infos_need_both_parts() {
        for infos in [
            "",
            ".",
            "bWFkZS11cC1zYWx0",
            "bWFkZS11cC1zYWx0.",
            ".bWFkZS11cC1pbmZv",
        ] {
            assert!(derive_session_key(infos).is_err(), "{infos:?}");
        }
    }

    #[test]
    fn ctr_is_its_own_inverse() {
        let key = [9u8; 16];
        let iv = [1u8; 8];
        let original = b"\xff\xf8 pretend flac frame".to_vec();
        let mut data = original.clone();
        decrypt_frame(&key, &iv, &mut data);
        assert_ne!(data, original);
        decrypt_frame(&key, &iv, &mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn a_key_without_its_iv_is_refused() {
        let message = unwrap_content_key(&[0u8; 16], "qbz-1.AAAA")
            .unwrap_err()
            .to_string();
        assert!(message.contains("IV"), "{message}");
    }
}

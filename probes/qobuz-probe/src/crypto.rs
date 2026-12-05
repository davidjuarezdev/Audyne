//! qbz-1 key handling, ported from SofusA/qobine (GPL-3.0), qobuz-client/src/stream/crypto.rs.
//!
//! Flow:
//! 1. `session/start` returns `infos` = "salt_b64url.info_b64url".
//! 2. HKDF-SHA256(salt, IKM = hex(QBZ_IKM_HEX), info) -> 16-byte session key.
//! 3. `file/url` returns `key` = "qbz-1.wrapped_b64url.iv_b64url".
//!    AES-128-CBC/PKCS7 decrypt with the session key -> 16-byte content key.
//! 4. Each encrypted FLAC frame is AES-128-CTR with an 8-byte IV zero-padded to 16.

use aes::cipher::{BlockModeDecrypt, KeyIvInit, StreamCipher};
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hkdf::{GenericHkdf, hmac::Hmac};
use sha2::Sha256;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;
type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
type HkdfSha256 = GenericHkdf<Hmac<Sha256>>;

/// Constant from the web player. Used both as the HKDF input key material and as the
/// trailing "secret" in `session/start` / `file/url` request signatures.
pub const QBZ_IKM_HEX: &str = "abb21364945c0583309667d13ca3d93a";

pub fn derive_session_key(infos: &str) -> Result<[u8; 16]> {
    let mut parts = infos.split('.');
    let salt = URL_SAFE_NO_PAD
        .decode(parts.next().context("infos: missing salt part")?)
        .context("infos: salt is not base64url")?;
    let info = URL_SAFE_NO_PAD
        .decode(parts.next().context("infos: missing info part")?)
        .context("infos: info is not base64url")?;
    let ikm = hex_decode(QBZ_IKM_HEX)?;

    let hk = HkdfSha256::new(Some(&salt), &ikm);
    let mut okm = [0u8; 16];
    hk.expand(&info, &mut okm)
        .map_err(|e| anyhow!("HKDF expand failed: {e}"))?;
    Ok(okm)
}

pub fn unwrap_content_key(session_key: &[u8; 16], key_str: &str) -> Result<[u8; 16]> {
    let mut parts = key_str.split('.');
    let prefix = parts.next().context("key: empty")?;
    if prefix != "qbz-1" {
        bail!("key: unexpected scheme {prefix:?} (expected qbz-1)");
    }
    let mut wrapped = URL_SAFE_NO_PAD
        .decode(parts.next().context("key: missing wrapped part")?)
        .context("key: wrapped part is not base64url")?;
    let iv: [u8; 16] = URL_SAFE_NO_PAD
        .decode(parts.next().context("key: missing iv part")?)
        .context("key: iv is not base64url")?
        .try_into()
        .map_err(|v: Vec<u8>| anyhow!("key: iv must be 16 bytes, got {}", v.len()))?;

    let plain = Aes128CbcDec::new(session_key.into(), (&iv).into())
        .decrypt_padded::<aes::cipher::block_padding::Pkcs7>(&mut wrapped)
        .map_err(|e| anyhow!("key: AES-CBC unwrap failed (wrong session key?): {e}"))?;
    plain
        .try_into()
        .map_err(|_| anyhow!("key: unwrapped key must be 16 bytes, got {}", plain.len()))
}

pub fn decrypt_frame(content_key: &[u8; 16], iv_8: &[u8; 8], data: &mut [u8]) {
    let mut nonce = [0u8; 16];
    nonce[..8].copy_from_slice(iv_8);
    let mut cipher = Aes128Ctr::new(content_key.into(), &nonce.into());
    cipher.apply_keystream(data);
}

fn hex_decode(hex: &str) -> Result<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        bail!("hex string must have even length");
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).context("bad hex"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockModeEncrypt;

    type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

    #[test]
    fn session_key_is_deterministic_and_16_bytes() {
        let infos = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(b"some-salt"),
            URL_SAFE_NO_PAD.encode(b"some-info")
        );
        let a = derive_session_key(&infos).unwrap();
        let b = derive_session_key(&infos).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, [0u8; 16]);
    }

    #[test]
    fn unwrap_round_trips_a_wrapped_key() {
        let session_key = [7u8; 16];
        let content_key = *b"0123456789abcdef";
        let iv = [3u8; 16];
        let mut buf = [0u8; 32];
        let ct = Aes128CbcEnc::new((&session_key).into(), (&iv).into())
            .encrypt_padded_b2b::<aes::cipher::block_padding::Pkcs7>(&content_key, &mut buf)
            .unwrap();
        let key_str = format!(
            "qbz-1.{}.{}",
            URL_SAFE_NO_PAD.encode(ct),
            URL_SAFE_NO_PAD.encode(iv)
        );
        assert_eq!(
            unwrap_content_key(&session_key, &key_str).unwrap(),
            content_key
        );
    }

    #[test]
    fn ctr_decrypt_is_its_own_inverse() {
        let key = [9u8; 16];
        let iv = [1u8; 8];
        let original = b"\xff\xf8 pretend flac frame".to_vec();
        let mut data = original.clone();
        decrypt_frame(&key, &iv, &mut data);
        assert_ne!(data, original);
        decrypt_frame(&key, &iv, &mut data);
        assert_eq!(data, original);
    }
}

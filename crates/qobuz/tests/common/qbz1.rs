//! Builds qbz-1 streams for the decryptor tests (AUD-12).
//!
//! No recorded audio is committed and the fixtures' real keys are redacted, so the tests
//! make their own stream: a small made-up FLAC, encrypted with made-up keys, packed into an
//! init segment and audio segments laid out the way Qobuz lays them out (see
//! `src/qbz1/cmaf.rs`). The encryption here is written independently of the plugin's
//! decryption, straight from the `aes`, `cbc` and `ctr` crates.

use aes::cipher::{BlockModeEncrypt, KeyIvInit, StreamCipher};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

/// Made-up `infos` from `session/start`: base64url("made-up-salt") "." base64url("made-up-info").
pub const INFOS: &str = "bWFkZS11cC1zYWx0.bWFkZS11cC1pbmZv";

/// HKDF-SHA256 of [`INFOS`] with Qobuz's constant, computed separately (Python's `hmac`), so
/// the test does not check the plugin's key derivation against itself.
pub const SESSION_KEY: [u8; 16] = [
    0x07, 0xef, 0x84, 0xda, 0xc4, 0x40, 0x7f, 0x5f, 0x10, 0x7b, 0xf2, 0x4f, 0x5f, 0x29, 0xa1, 0x9c,
];

/// The made-up track key that encrypts the frames.
pub const CONTENT_KEY: [u8; 16] = *b"made-up-content!";

const INIT_UUID: [u8; 16] = [
    0xc7, 0xc7, 0x5d, 0xf0, 0xfd, 0xd9, 0x51, 0xe9, 0x8f, 0xc2, 0x29, 0x71, 0xe4, 0xac, 0xf8, 0xd2,
];
const SEGMENT_UUID: [u8; 16] = [
    0x3b, 0x42, 0x12, 0x92, 0x56, 0xf3, 0x5f, 0x75, 0x92, 0x36, 0x63, 0xb6, 0x9a, 0x1f, 0x52, 0xb2,
];

/// `file/url`'s `key`: the content key, AES-128-CBC encrypted with the session key.
pub fn wrapped_key(content_key: &[u8; 16], session_key: &[u8; 16]) -> String {
    let iv = [0x24u8; 16];
    let mut buf = [0u8; 32];
    let wrapped = cbc::Encryptor::<aes::Aes128>::new(session_key.into(), (&iv).into())
        .encrypt_padded_b2b::<aes::cipher::block_padding::Pkcs7>(content_key, &mut buf)
        .unwrap();
    format!(
        "qbz-1.{}.{}",
        URL_SAFE_NO_PAD.encode(wrapped),
        URL_SAFE_NO_PAD.encode(iv)
    )
}

/// The FLAC stream header: `fLaC` and one STREAMINFO block (44.1 kHz, 16-bit, stereo).
pub fn flac_header() -> Vec<u8> {
    let mut header = b"fLaC".to_vec();
    // Metadata block header: last-block flag + type 0 (STREAMINFO), length 34.
    header.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
    // Block sizes, frame sizes, then 44100 Hz / 2 channels / 16 bits, then the MD5.
    header.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0]);
    header.extend_from_slice(&[0x0a, 0xc4, 0x42, 0xf0, 0, 0, 0, 0]);
    header.extend_from_slice(&[0u8; 16]);
    header
}

/// A made-up FLAC frame: the frame sync code, then filler that differs per frame.
pub fn frame(n: u8, len: usize) -> Vec<u8> {
    let mut frame = vec![0xff, 0xf8];
    frame.extend((0..len.saturating_sub(2)).map(|i| n.wrapping_mul(31).wrapping_add(i as u8)));
    frame
}

/// One frame inside an audio segment, and whether Qobuz encrypted it.
pub struct Frame {
    pub plain: Vec<u8>,
    pub encrypted: bool,
}

pub fn encrypted(plain: Vec<u8>) -> Frame {
    Frame {
        plain,
        encrypted: true,
    }
}

pub fn clear(plain: Vec<u8>) -> Frame {
    Frame {
        plain,
        encrypted: false,
    }
}

fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

/// Segment 0: an `ftyp` box, then Qobuz's init `uuid` box holding the FLAC header and the
/// decrypted length of every audio segment.
pub fn init_segment(header: &[u8], segment_lens: &[u32]) -> Vec<u8> {
    let mut p = INIT_UUID.to_vec();
    // [4 version][4 track id][4 file id][4 sample rate][1 bits][1 channels][2 pad][6 samples]
    p.extend_from_slice(&[0u8; 12]);
    p.extend_from_slice(&44_100u32.to_be_bytes());
    p.extend_from_slice(&[16, 2]);
    p.extend_from_slice(&[0u8; 8]);
    p.extend_from_slice(&(header.len() as u16).to_be_bytes());
    p.extend_from_slice(header);
    let key_id = b"made-up-key-id";
    p.push(key_id.len() as u8);
    p.extend_from_slice(key_id);
    p.extend_from_slice(&(segment_lens.len() as u16).to_be_bytes());
    for len in segment_lens {
        p.extend_from_slice(&len.to_be_bytes());
        p.extend_from_slice(&4096u32.to_be_bytes()); // sample count, unused
    }
    let mut segment = bx(b"ftyp", b"cmfc");
    segment.extend(bx(b"uuid", &p));
    segment
}

/// An audio segment: Qobuz's segment `uuid` box (one entry per frame: size, flags, IV), then
/// an `mdat` box holding the frames, each encrypted with AES-128-CTR when flagged.
pub fn audio_segment(frames: &[Frame], content_key: &[u8; 16], segment_no: u8) -> Vec<u8> {
    const IV_SIZE: usize = 8;
    let uuid_box_len = 8 + 16 + 12 + frames.len() * (8 + IV_SIZE);
    let mut p = SEGMENT_UUID.to_vec();
    p.extend_from_slice(&[0u8; 4]); // version
    // Where the first frame starts, counted from the start of this box: past this box and
    // the mdat box's own 8-byte header.
    p.extend_from_slice(&((uuid_box_len + 8) as u32).to_be_bytes());
    p.push(IV_SIZE as u8);
    p.extend_from_slice(&(frames.len() as u32).to_be_bytes()[1..]);
    let mut mdat = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let iv = [segment_no, i as u8, 0xa5, 0, 0, 0, 0, 1];
        p.extend_from_slice(&(frame.plain.len() as u32).to_be_bytes());
        p.extend_from_slice(&[0, 0]);
        p.extend_from_slice(&u16::from(frame.encrypted).to_be_bytes());
        p.extend_from_slice(&iv);
        let mut bytes = frame.plain.clone();
        if frame.encrypted {
            let mut nonce = [0u8; 16];
            nonce[..8].copy_from_slice(&iv);
            ctr::Ctr128BE::<aes::Aes128>::new(content_key.into(), &nonce.into())
                .apply_keystream(&mut bytes);
        }
        mdat.extend_from_slice(&bytes);
    }
    let mut segment = bx(b"uuid", &p);
    assert_eq!(segment.len(), uuid_box_len);
    segment.extend(bx(b"mdat", &mdat));
    segment
}

/// A whole stream: segment 0 (init) then the audio segments, and the FLAC they decrypt to.
pub struct Stream {
    pub segments: Vec<Vec<u8>>,
    pub flac: Vec<u8>,
}

/// Three audio segments of a few frames each, mostly encrypted, one frame left clear.
pub fn stream() -> Stream {
    let groups = [
        vec![encrypted(frame(1, 40)), encrypted(frame(2, 37))],
        vec![
            encrypted(frame(3, 50)),
            clear(frame(4, 21)),
            encrypted(frame(5, 33)),
        ],
        vec![encrypted(frame(6, 18))],
    ];
    let header = flac_header();
    let lens: Vec<u32> = groups
        .iter()
        .map(|g| g.iter().map(|f| f.plain.len() as u32).sum())
        .collect();
    let mut segments = vec![init_segment(&header, &lens)];
    let mut flac = header;
    for (i, group) in groups.iter().enumerate() {
        segments.push(audio_segment(group, &CONTENT_KEY, i as u8 + 1));
        for frame in group {
            flac.extend_from_slice(&frame.plain);
        }
    }
    Stream { segments, flac }
}

//! Reads Qobuz's qbz-1 CMAF segments, ported from the Phase 0 probe, which ported it from
//! SofusA/qobine (GPL-3.0), `qobuz-client/src/stream/cmaf.rs`.
//!
//! Segments are ISO-BMFF boxes. Qobuz puts what the decryptor needs in its own `uuid` boxes:
//!
//! - **Init segment** (segment 0): the FLAC stream header and a table with the decrypted
//!   length of every audio segment.
//! - **Audio segment** (1, 2, ...): one entry per frame (size, encrypted flag, 8-byte IV),
//!   then the frames themselves in an `mdat` box. Frames are read only from inside that box.
//!
//! Nothing here trusts a length from the input: every read is bounds-checked and a bad
//! segment comes back as `ServiceError::Decrypt`, never a panic.

use super::crypto;
use audyne_plugin_api::ServiceError;

const QBZ_INIT_UUID: [u8; 16] = [
    0xc7, 0xc7, 0x5d, 0xf0, 0xfd, 0xd9, 0x51, 0xe9, 0x8f, 0xc2, 0x29, 0x71, 0xe4, 0xac, 0xf8, 0xd2,
];
const QBZ_SEGMENT_UUID: [u8; 16] = [
    0x3b, 0x42, 0x12, 0x92, 0x56, 0xf3, 0x5f, 0x75, 0x92, 0x36, 0x63, 0xb6, 0x9a, 0x1f, 0x52, 0xb2,
];

fn fail(message: impl Into<String>) -> ServiceError {
    ServiceError::Decrypt(format!("qbz-1: {}", message.into()))
}

/// What the init segment says about the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InitInfo {
    /// Starts with `fLaC`: the stream header that goes before the decrypted frames.
    pub flac_header: Vec<u8>,
    /// The decrypted length of each audio segment, segment 1 first.
    pub segment_lens: Vec<u32>,
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let bytes = self.buf.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(bytes)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u24(&mut self) -> Option<u32> {
        let b = self.take(3)?;
        Some(u32::from_be_bytes([0, b[0], b[1], b[2]]))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// Top-level boxes as (start, end, type). Stops at the first box that doesn't fit.
fn boxes(data: &[u8]) -> Vec<(usize, usize, [u8; 4])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(header) = data.get(pos..pos + 8) {
        let declared = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let size = if declared == 0 {
            data.len() - pos
        } else {
            declared
        };
        let Some(end) = pos
            .checked_add(size)
            .filter(|&end| size >= 8 && end <= data.len())
        else {
            break;
        };
        out.push((pos, end, [header[4], header[5], header[6], header[7]]));
        pos = end;
    }
    out
}

/// The payload of the `uuid` box with this UUID: the bytes after its 8-byte header and the
/// 16-byte UUID. Returns the box's start too.
fn uuid_payload<'a>(data: &'a [u8], uuid: &[u8; 16]) -> Option<(usize, &'a [u8])> {
    boxes(data)
        .into_iter()
        .find(|&(start, end, kind)| {
            &kind == b"uuid"
                && start + 24 <= end
                && data.get(start + 8..start + 24) == Some(uuid.as_slice())
        })
        .map(|(start, end, _)| (start, &data[start + 24..end]))
}

pub(crate) fn parse_init_segment(data: &[u8]) -> Result<InitInfo, ServiceError> {
    let (_, payload) = uuid_payload(data, &QBZ_INIT_UUID)
        .ok_or_else(|| fail("the init segment has no Qobuz init box"))?;
    let mut c = Cursor {
        buf: payload,
        pos: 0,
    };
    let short = || fail("the init segment's header is cut short");
    // [4 version][4 track id][4 file id][4 sample rate][1 bits][1 channels][2 pad][6 samples]
    c.take(26).ok_or_else(short)?;
    let header_len = usize::from(c.u16().ok_or_else(short)?);
    let header = c.take(header_len).ok_or_else(short)?;
    let flac_start = header
        .windows(4)
        .position(|w| w == b"fLaC")
        .ok_or_else(|| fail("the init segment has no fLaC header (not a FLAC stream)"))?;

    let key_id_len = usize::from(c.u8().ok_or_else(short)?);
    c.take(key_id_len).ok_or_else(short)?;
    let count = c
        .u16()
        .ok_or_else(|| fail("the init segment's segment table is missing"))?;
    let mut segment_lens = Vec::with_capacity(usize::from(count));
    for i in 0..count {
        let truncated = || {
            fail(format!(
                "the init segment's segment table is cut short at entry {i}"
            ))
        };
        let len = c.u32().ok_or_else(truncated)?;
        c.u32().ok_or_else(truncated)?; // sample count, unused
        segment_lens.push(len);
    }
    Ok(InitInfo {
        flac_header: header[flac_start..].to_vec(),
        segment_lens,
    })
}

/// The only IV size Qobuz uses. Any other value is a damaged or unknown segment: padding
/// or cutting the IV to fit would decrypt to the wrong audio without an error.
const IV_SIZE: usize = 8;

/// Decrypts one audio segment into plain FLAC frames.
///
/// Every frame must lie inside the `mdat` box's payload: a frame table that points before
/// it or past its end is an error, even when the bytes it points at exist in the segment.
pub(crate) fn decrypt_segment(
    data: &[u8],
    content_key: &[u8; 16],
) -> Result<Vec<u8>, ServiceError> {
    let (mdat_payload_start, mdat_end) = boxes(data)
        .into_iter()
        .find(|(_, _, kind)| kind == b"mdat")
        .map(|(start, end, _)| (start + 8, end))
        .ok_or_else(|| fail("the audio segment has no complete mdat box"))?;
    let (box_start, payload) = uuid_payload(data, &QBZ_SEGMENT_UUID)
        .ok_or_else(|| fail("the audio segment has no Qobuz segment box"))?;
    let mut c = Cursor {
        buf: payload,
        pos: 0,
    };
    let short = || fail("the audio segment's frame table is cut short");
    // [4 version][4 data offset, from the box start][1 IV size][3 frame count]
    c.take(4).ok_or_else(short)?;
    let offset = c.u32().ok_or_else(short)? as usize;
    let iv_size = usize::from(c.u8().ok_or_else(short)?);
    let count = c.u24().ok_or_else(short)?;
    if iv_size != IV_SIZE {
        return Err(fail(format!(
            "the audio segment's IV size is {iv_size} bytes, not {IV_SIZE}"
        )));
    }

    let mut pos = box_start
        .checked_add(offset)
        .filter(|pos| (mdat_payload_start..=mdat_end).contains(pos))
        .ok_or_else(|| fail("the audio segment's data offset is outside its mdat box"))?;
    let mut out = Vec::new();
    for i in 0..count {
        // [4 size][2 unused][2 flags][IV]
        let size = c.u32().ok_or_else(short)? as usize;
        c.take(2).ok_or_else(short)?;
        let flags = c.u16().ok_or_else(short)?;
        let iv: [u8; IV_SIZE] = c
            .take(IV_SIZE)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(short)?;

        let end = pos
            .checked_add(size)
            .filter(|&end| end <= mdat_end)
            .ok_or_else(|| fail(format!("frame {i} runs past the end of the mdat box")))?;
        let start = out.len();
        out.extend_from_slice(&data[pos..end]);
        if flags != 0 {
            crypto::decrypt_frame(content_key, &iv, &mut out[start..]);
        }
        pos = end;
    }
    // Anything after the listed frames is clear and belongs to the stream too.
    out.extend_from_slice(&data[pos..mdat_end]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_too_short_for_its_uuid_is_not_read() {
        let mut data = 8u32.to_be_bytes().to_vec();
        data.extend_from_slice(b"uuid");
        data.extend_from_slice(&QBZ_INIT_UUID);
        assert!(parse_init_segment(&data).is_err());
    }

    #[test]
    fn boxes_stop_at_one_that_does_not_fit() {
        let mut data = 16u32.to_be_bytes().to_vec();
        data.extend_from_slice(b"ftyp12345678");
        data.extend_from_slice(&u32::MAX.to_be_bytes());
        data.extend_from_slice(b"mdat");
        let found = boxes(&data);
        assert_eq!(found.len(), 1);
        assert_eq!(&found[0].2, b"ftyp");
    }
}

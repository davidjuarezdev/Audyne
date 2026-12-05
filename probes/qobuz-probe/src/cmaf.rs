//! Minimal parser for Qobuz qbz-1 CMAF segments, ported from SofusA/qobine (GPL-3.0),
//! qobuz-client/src/stream/cmaf.rs. Only what the probe needs to verify decryption.

use anyhow::{Context, Result, bail};

const QBZ_INIT_UUID: [u8; 16] = [
    0xc7, 0xc7, 0x5d, 0xf0, 0xfd, 0xd9, 0x51, 0xe9, 0x8f, 0xc2, 0x29, 0x71, 0xe4, 0xac, 0xf8, 0xd2,
];
const QBZ_SEGMENT_UUID: [u8; 16] = [
    0x3b, 0x42, 0x12, 0x92, 0x56, 0xf3, 0x5f, 0x75, 0x92, 0x36, 0x63, 0xb6, 0x9a, 0x1f, 0x52, 0xb2,
];

#[derive(Debug)]
pub struct InitInfo {
    pub sample_rate: u32,
    pub bits_per_sample: u8,
    pub channels: u8,
    /// Starts with "fLaC": the stream header to prepend to the decrypted frames.
    pub flac_header: Vec<u8>,
    /// Decrypted byte length of each audio segment (segments 1..=n).
    pub segment_lens: Vec<u32>,
}

pub struct FrameEntry {
    pub size: u32,
    pub flags: u16,
    pub iv: [u8; 8],
}

pub struct SegmentCrypto {
    pub data_offset: usize,
    pub mdat_end: usize,
    pub entries: Vec<FrameEntry>,
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.buf.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u24(&mut self) -> Option<u32> {
        let b = self.take(3)?;
        Some((u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// Iterate top-level ISO-BMFF boxes: (start, end, type).
fn boxes(data: &[u8]) -> Vec<(usize, usize, [u8; 4])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let size = if size == 0 { data.len() - pos } else { size };
        if size < 8 || pos + size > data.len() {
            break;
        }
        out.push((pos, pos + size, data[pos + 4..pos + 8].try_into().unwrap()));
        pos += size;
    }
    out
}

fn find_uuid_box(data: &[u8], uuid: &[u8; 16]) -> Option<(usize, usize)> {
    boxes(data)
        .into_iter()
        // The box must be big enough to hold its own 16-byte UUID.
        .find(|(s, e, t)| {
            t == b"uuid" && s + 24 <= *e && data.get(s + 8..s + 24) == Some(uuid.as_slice())
        })
        .map(|(s, e, _)| (s, e))
}

pub fn parse_init_segment(data: &[u8]) -> Result<InitInfo> {
    let (start, end) =
        find_uuid_box(data, &QBZ_INIT_UUID).context("init segment: qbz init uuid box not found")?;
    let mut c = Cursor {
        buf: &data[start + 24..end],
        pos: 0,
    };
    // [4 version][4 track_id][4 file_id][4 sample_rate][1 bps][1 channels][2 pad][6 total_samples]
    c.take(12).context("init payload too short")?;
    let sample_rate = c.u32().context("init: sample_rate")?;
    let bits_per_sample = c.u8().context("init: bps")?;
    let channels = c.u8().context("init: channels")?;
    c.take(8).context("init: padding/total_samples")?;
    let raw_len = usize::from(c.u16().context("init: raw_len")?);
    let raw = c.take(raw_len).context("init: header data truncated")?;
    let flac_pos = raw
        .windows(4)
        .position(|w| w == b"fLaC")
        .context("init: fLaC magic not found")?;
    let flac_header = raw[flac_pos..].to_vec();

    let key_id_len = c.u8().context("init: key_id length missing")?;
    c.take(usize::from(key_id_len))
        .context("init: key_id truncated")?;
    let n = c.u16().context("init: segment count missing")?;
    let mut segment_lens = Vec::with_capacity(usize::from(n));
    for i in 0..n {
        let len = c
            .u32()
            .with_context(|| format!("init: segment table entry {i} truncated"))?;
        c.u32()
            .with_context(|| format!("init: segment table entry {i} truncated"))?;
        segment_lens.push(len);
    }
    Ok(InitInfo {
        sample_rate,
        bits_per_sample,
        channels,
        flac_header,
        segment_lens,
    })
}

pub fn parse_segment_crypto(data: &[u8]) -> Result<SegmentCrypto> {
    let all = boxes(data);
    let mdat_end = all
        .iter()
        .find(|(_, _, t)| t == b"mdat")
        .map_or(data.len(), |(_, e, _)| *e);
    let (start, end) = find_uuid_box(data, &QBZ_SEGMENT_UUID)
        .context("audio segment: qbz segment uuid box not found")?;
    let mut c = Cursor {
        buf: &data[start + 24..end],
        pos: 0,
    };
    // [4 version][4 data_offset (from box start)][1 iv_size][3 frame_count]
    c.take(4).context("segment header")?;
    let data_offset = start + c.u32().context("segment: data_offset")? as usize;
    let iv_size = usize::from(c.u8().context("segment: iv_size")?);
    let count = c.u24().context("segment: frame_count")?;
    let mut entries = Vec::with_capacity(count as usize);
    for _ in 0..count {
        // [4 size][2 skip][2 flags][iv_size iv]
        let size = c.u32().context("segment: truncated entry")?;
        c.take(2).context("segment: truncated entry")?;
        let flags = c.u16().context("segment: truncated entry")?;
        let iv_bytes = c.take(iv_size).context("segment: truncated entry")?;
        let mut iv = [0u8; 8];
        let n = iv_bytes.len().min(8);
        iv[..n].copy_from_slice(&iv_bytes[..n]);
        entries.push(FrameEntry { size, flags, iv });
    }
    Ok(SegmentCrypto {
        data_offset,
        mdat_end,
        entries,
    })
}

/// Decrypt one audio segment into plain FLAC frame bytes.
pub fn decrypt_segment(data: &[u8], content_key: &[u8; 16]) -> Result<Vec<u8>> {
    let sc = parse_segment_crypto(data)?;
    let mut out = Vec::new();
    let mut pos = sc.data_offset;
    for e in &sc.entries {
        let end = pos
            .checked_add(e.size as usize)
            .context("segment: frame size overflow")?;
        let Some(frame) = data.get(pos..end) else {
            bail!("segment: frame runs past end of data");
        };
        let mut frame = frame.to_vec();
        if e.flags != 0 {
            crate::crypto::decrypt_frame(content_key, &e.iv, &mut frame);
        }
        out.extend_from_slice(&frame);
        pos = end;
    }
    if let Some(trailing) = data.get(pos..sc.mdat_end) {
        out.extend_from_slice(trailing);
    }
    Ok(out)
}

/// FLAC frames start with a 14-bit sync code: 0xFFF8 (fixed block) or 0xFFF9 (variable).
pub fn starts_with_flac_frame_sync(buf: &[u8]) -> bool {
    matches!(buf, [0xFF, 0xF8 | 0xF9, ..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn parses_synthetic_init_segment() {
        let mut p = vec![0u8; 12];
        p.extend_from_slice(&44_100u32.to_be_bytes());
        p.push(16);
        p.push(2);
        p.extend_from_slice(&[0u8; 8]);
        let header = b"fLaC\0\0\0\x22rest";
        p.extend_from_slice(&(header.len() as u16).to_be_bytes());
        p.extend_from_slice(header);
        p.push(2);
        p.extend_from_slice(b"k1");
        p.extend_from_slice(&2u16.to_be_bytes());
        for len in [1000u32, 900] {
            p.extend_from_slice(&len.to_be_bytes());
            p.extend_from_slice(&4096u32.to_be_bytes());
        }
        let mut uuid_payload = QBZ_INIT_UUID.to_vec();
        uuid_payload.extend_from_slice(&p);
        let mut seg = bx(b"ftyp", b"cmfc");
        seg.extend(bx(b"uuid", &uuid_payload));

        let info = parse_init_segment(&seg).unwrap();
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.bits_per_sample, 16);
        assert_eq!(info.channels, 2);
        assert!(info.flac_header.starts_with(b"fLaC"));
        assert_eq!(info.segment_lens, vec![1000, 900]);
    }

    #[test]
    fn decrypts_synthetic_segment() {
        let key = [5u8; 16];
        let iv = [2u8; 8];
        let plain_frame = b"\xff\xf8frame-one".to_vec();
        let mut enc = plain_frame.clone();
        crate::crypto::decrypt_frame(&key, &iv, &mut enc);
        let clear_frame = b"\xff\xf8clear".to_vec();

        // uuid box: header(8) + uuid(16) + [ver 4][data_offset 4][iv_size 1][count 3] + 2*16
        let uuid_box_len = 8 + 16 + 12 + 2 * 16;
        let mut p = QBZ_SEGMENT_UUID.to_vec();
        p.extend_from_slice(&[0u8; 4]);
        // data starts after this uuid box + mdat header (8)
        p.extend_from_slice(&((uuid_box_len + 8) as u32).to_be_bytes());
        p.push(8);
        p.extend_from_slice(&[0, 0, 2]);
        for (len, flags) in [(enc.len(), 1u16), (clear_frame.len(), 0)] {
            p.extend_from_slice(&(len as u32).to_be_bytes());
            p.extend_from_slice(&[0, 0]);
            p.extend_from_slice(&flags.to_be_bytes());
            p.extend_from_slice(&iv);
        }
        let mut seg = bx(b"uuid", &p);
        assert_eq!(seg.len(), uuid_box_len);
        let mut mdat = enc.clone();
        mdat.extend_from_slice(&clear_frame);
        mdat.extend_from_slice(b"tail");
        seg.extend(bx(b"mdat", &mdat));

        let out = decrypt_segment(&seg, &key).unwrap();
        let mut expected = plain_frame;
        expected.extend_from_slice(&clear_frame);
        expected.extend_from_slice(b"tail");
        assert_eq!(out, expected);
        assert!(starts_with_flac_frame_sync(&out));
    }

    #[test]
    fn short_uuid_box_is_rejected_not_a_panic() {
        // An 8-byte uuid box followed by the init UUID bytes: the UUID sits outside the box.
        let mut seg = 8u32.to_be_bytes().to_vec();
        seg.extend_from_slice(b"uuid");
        seg.extend_from_slice(&QBZ_INIT_UUID);
        assert!(parse_init_segment(&seg).is_err());
    }

    #[test]
    fn truncated_segment_table_is_an_error() {
        let mut p = vec![0u8; 26];
        p.extend_from_slice(&4u16.to_be_bytes());
        p.extend_from_slice(b"fLaC");
        p.push(0); // key_id_len
        p.extend_from_slice(&2u16.to_be_bytes()); // declares 2 entries
        p.extend_from_slice(&[0u8; 8]); // only 1 entry present
        let mut uuid_payload = QBZ_INIT_UUID.to_vec();
        uuid_payload.extend_from_slice(&p);
        let seg = bx(b"uuid", &uuid_payload);
        assert!(parse_init_segment(&seg).is_err());
    }
}

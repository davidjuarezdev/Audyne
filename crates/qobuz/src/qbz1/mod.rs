//! The qbz-1 decryptor (AUD-12, R-16): turns Qobuz's encrypted CMAF segments back into one
//! plain FLAC file.
//!
//! The host feeds it the segments of a `Source::Segmented` plan in order. Segment 0, the init
//! segment, gives back the FLAC stream header; each audio segment gives back its decrypted
//! frames, checked against the length the init segment promised; `finish` fails unless
//! every promised segment arrived. So a skipped, repeated or missing segment, or one that is
//! malformed or the wrong length, stops the download with `ServiceError::Decrypt` (the host
//! then tries the next route) instead of leaving a FLAC that cuts out halfway.
//!
//! These checks are structural: no checksum is verified, so a segment swapped with
//! another of the same length, or a same-length change to its bytes, is not detected here.
//!
//! The decryptor is pure computation: bytes in, bytes out, no I/O (contract decision 4).

mod cmaf;
mod crypto;

use audyne_plugin_api::{Decryptor, Secret, ServiceError};
use std::fmt;

/// Decrypts one qbz-1 stream. Make a new one for each download.
pub struct Qbz1Decryptor {
    content_key: [u8; 16],
    /// The init segment's length table, once segment 0 has arrived.
    segment_lens: Option<Vec<u32>>,
    /// The index of the segment expected next.
    next: usize,
}

impl Qbz1Decryptor {
    /// `infos` is `session/start`'s `infos`; `key` is `file/url`'s `key` for this track.
    /// Fails if either is malformed or the key doesn't unwrap with this session.
    pub fn new(infos: &Secret, key: &Secret) -> Result<Self, ServiceError> {
        let session_key = crypto::derive_session_key(infos.expose())?;
        let content_key = crypto::unwrap_content_key(&session_key, key.expose())?;
        Ok(Self {
            content_key,
            segment_lens: None,
            next: 0,
        })
    }
}

fn fail(message: impl Into<String>) -> ServiceError {
    ServiceError::Decrypt(format!("qbz-1: {}", message.into()))
}

impl Decryptor for Qbz1Decryptor {
    fn feed(&mut self, index: usize, piece: &[u8]) -> Result<Vec<u8>, ServiceError> {
        if index != self.next {
            return Err(fail(match &self.segment_lens {
                None if index > 0 => {
                    format!("audio segment {index} arrived before the init segment")
                }
                _ => format!("segment {index} arrived; expected segment {}", self.next),
            }));
        }
        let Some(lens) = &self.segment_lens else {
            // Segment 0: the init segment.
            let init = cmaf::parse_init_segment(piece)?;
            if init.segment_lens.is_empty() {
                return Err(fail("the init segment lists no audio segments"));
            }
            self.segment_lens = Some(init.segment_lens);
            self.next = 1;
            return Ok(init.flac_header);
        };
        let Some(&expected) = lens.get(index - 1) else {
            return Err(fail(format!(
                "segment {index} arrived but the init segment lists only {}",
                lens.len()
            )));
        };
        let plain = cmaf::decrypt_segment(piece, &self.content_key)?;
        if plain.len() != expected as usize {
            return Err(fail(format!(
                "segment {index} decrypted to {} bytes; the init segment says {expected}",
                plain.len()
            )));
        }
        self.next += 1;
        Ok(plain)
    }

    fn finish(&mut self) -> Result<Vec<u8>, ServiceError> {
        let lens = self
            .segment_lens
            .as_ref()
            .ok_or_else(|| fail("the stream ended before the init segment"))?;
        let received = self.next - 1;
        if received != lens.len() {
            return Err(fail(format!(
                "the stream ended after {received} of {} audio segments",
                lens.len()
            )));
        }
        Ok(Vec::new())
    }
}

impl fmt::Debug for Qbz1Decryptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Qbz1Decryptor")
            .field("content_key", &"<redacted>")
            .field("segments", &self.segment_lens.as_ref().map(Vec::len))
            .field("next", &self.next)
            .finish()
    }
}

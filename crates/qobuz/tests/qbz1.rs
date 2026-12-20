//! The qbz-1 decryptor (AUD-12, R-16).
//!
//! Qobuz's qbz-1 route serves an init segment (the FLAC header and a table of segment
//! lengths) and then encrypted CMAF audio segments. The decryptor turns them back into one
//! plain FLAC file, and must fail loudly, never write a broken file, when a segment is
//! missing, out of order or the wrong length. The streams here are built by
//! `common/qbz1.rs` from a made-up FLAC and made-up keys.

mod common;

use audyne_plugin_api::{Decryptor, Secret, ServiceError};
use audyne_qobuz::qbz1::Qbz1Decryptor;
use common::qbz1::{self as q, CONTENT_KEY, INFOS, SESSION_KEY};

fn decryptor() -> Qbz1Decryptor {
    Qbz1Decryptor::new(
        &Secret::new(INFOS),
        &Secret::new(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY)),
    )
    .expect("made-up keys unwrap")
}

/// The message of a `ServiceError::Decrypt`, or a panic naming what came back instead.
fn decrypt_message<T: std::fmt::Debug>(result: Result<T, ServiceError>) -> String {
    match result {
        Err(ServiceError::Decrypt(message)) => message,
        other => panic!("expected ServiceError::Decrypt, got {other:?}"),
    }
}

// ------------------------------------------------------------- a whole stream

#[test]
fn a_whole_stream_decrypts_to_the_original_flac() {
    let stream = q::stream();
    let mut d = decryptor();
    let mut out = Vec::new();
    for (i, segment) in stream.segments.iter().enumerate() {
        out.extend(d.feed(i, segment).unwrap());
    }
    out.extend(d.finish().unwrap());
    assert!(out.starts_with(b"fLaC"));
    assert_eq!(
        out, stream.flac,
        "byte for byte the FLAC that was encrypted"
    );
}

#[test]
fn the_test_stream_really_is_encrypted() {
    // Guards the test above: it would also pass if neither side encrypted anything.
    let stream = q::stream();
    let frame = q::frame(1, 40);
    assert!(!stream.segments[1].windows(frame.len()).any(|w| w == frame));
    // The one frame left clear (frame 4) does appear as is.
    let clear = q::frame(4, 21);
    assert!(stream.segments[2].windows(clear.len()).any(|w| w == clear));
}

#[test]
fn the_init_segment_gives_back_the_flac_header() {
    let stream = q::stream();
    let header = decryptor().feed(0, &stream.segments[0]).unwrap();
    assert_eq!(header, q::flac_header());
}

#[test]
fn each_audio_segment_gives_back_its_own_frames() {
    let stream = q::stream();
    let mut d = decryptor();
    let header = d.feed(0, &stream.segments[0]).unwrap();
    let first = d.feed(1, &stream.segments[1]).unwrap();
    assert_eq!(first[..2], [0xff, 0xf8], "starts with a FLAC frame sync");
    assert_eq!(first, stream.flac[header.len()..header.len() + first.len()]);
}

// ------------------------------------------------------------- incomplete or wrong input

#[test]
fn a_missing_last_segment_fails_at_finish() {
    let stream = q::stream();
    let mut d = decryptor();
    for (i, segment) in stream.segments.iter().enumerate().take(3) {
        d.feed(i, segment).unwrap();
    }
    let message = decrypt_message(d.finish());
    assert!(message.contains("2 of 3"), "{message}");
}

#[test]
fn finish_without_any_segment_fails() {
    let message = decrypt_message(decryptor().finish());
    assert!(message.contains("init"), "{message}");
}

#[test]
fn an_audio_segment_before_the_init_segment_fails() {
    let stream = q::stream();
    let message = decrypt_message(decryptor().feed(1, &stream.segments[1]));
    assert!(message.contains("init"), "{message}");
}

#[test]
fn a_skipped_segment_fails() {
    let stream = q::stream();
    let mut d = decryptor();
    d.feed(0, &stream.segments[0]).unwrap();
    let message = decrypt_message(d.feed(2, &stream.segments[2]));
    assert!(message.contains("expected segment 1"), "{message}");
}

#[test]
fn a_segment_beyond_the_init_table_fails() {
    let stream = q::stream();
    let mut d = decryptor();
    for (i, segment) in stream.segments.iter().enumerate() {
        d.feed(i, segment).unwrap();
    }
    let extra = q::audio_segment(&[q::encrypted(q::frame(9, 10))], &CONTENT_KEY, 4);
    let message = decrypt_message(d.feed(4, &extra));
    assert!(message.contains("only 3"), "{message}");
}

#[test]
fn a_segment_of_the_wrong_length_fails() {
    let frames = [q::encrypted(q::frame(1, 40))];
    // The init table promises 41 bytes; the segment holds 40.
    let init = q::init_segment(&q::flac_header(), &[41]);
    let segment = q::audio_segment(&frames, &CONTENT_KEY, 1);
    let mut d = decryptor();
    d.feed(0, &init).unwrap();
    let message = decrypt_message(d.feed(1, &segment));
    assert!(
        message.contains("40") && message.contains("41"),
        "{message}"
    );
}

#[test]
fn a_frame_running_past_the_segment_fails_not_panics() {
    let stream = q::stream();
    let mut truncated = stream.segments[1].clone();
    truncated.truncate(truncated.len() - 5);
    let mut d = decryptor();
    d.feed(0, &stream.segments[0]).unwrap();
    decrypt_message(d.feed(1, &truncated));
}

#[test]
fn an_init_segment_without_qobuzs_box_fails() {
    let message = decrypt_message(decryptor().feed(0, b"\0\0\0\x0cftypcmfc"));
    assert!(message.contains("init"), "{message}");
}

#[test]
fn an_init_segment_without_a_flac_header_fails() {
    // Format 5 (MP3) over qbz-1 has no FLAC header; this decryptor only makes FLAC.
    let init = q::init_segment(b"ID3 not flac", &[10]);
    let message = decrypt_message(decryptor().feed(0, &init));
    assert!(message.contains("fLaC"), "{message}");
}

#[test]
fn a_truncated_segment_table_fails_not_panics() {
    let mut init = q::init_segment(&q::flac_header(), &[10, 20]);
    // Cut the last table entry in half, and fix up both box sizes so the boxes still parse.
    init.truncate(init.len() - 4);
    let uuid_start = 12; // after the 12-byte ftyp box
    let uuid_len = (init.len() - uuid_start) as u32;
    init[uuid_start..uuid_start + 4].copy_from_slice(&uuid_len.to_be_bytes());
    let message = decrypt_message(decryptor().feed(0, &init));
    assert!(message.contains("table"), "{message}");
}

#[test]
fn garbage_bytes_fail_not_panic() {
    let mut d = decryptor();
    for junk in [&b""[..], b"\xff", b"\0\0\0\x08uuid", &[0xffu8; 64]] {
        decrypt_message(d.feed(0, junk));
    }
}

// ------------------------------------------------------------- keys

#[test]
fn the_wrong_session_infos_cannot_unwrap_the_track_key() {
    let other_infos = "b3RoZXItc2FsdA.b3RoZXItaW5mbw"; // other-salt . other-info
    let result = Qbz1Decryptor::new(
        &Secret::new(other_infos),
        &Secret::new(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY)),
    );
    decrypt_message(result);
}

#[test]
fn a_key_of_another_scheme_is_refused() {
    let key = q::wrapped_key(&CONTENT_KEY, &SESSION_KEY).replace("qbz-1.", "qbz-2.");
    let message = decrypt_message(Qbz1Decryptor::new(&Secret::new(INFOS), &Secret::new(key)));
    assert!(message.contains("qbz-2"), "{message}");
}

#[test]
fn malformed_infos_are_refused() {
    let key = Secret::new(q::wrapped_key(&CONTENT_KEY, &SESSION_KEY));
    for infos in ["", "no-dot", "!!!.???"] {
        decrypt_message(Qbz1Decryptor::new(&Secret::new(infos), &key));
    }
}

#[test]
fn keys_never_show_in_errors_or_debug_output() {
    let key = q::wrapped_key(&CONTENT_KEY, &SESSION_KEY);
    let parts: Vec<&str> = key.split('.').skip(1).collect();
    let d = decryptor();
    let debug = format!("{d:?}");
    for secret in parts.iter().copied().chain(INFOS.split('.')) {
        assert!(!debug.contains(secret), "{debug}");
    }
    assert!(!debug.contains("made-up-content"), "{debug}");

    // A refused key's error names the problem, not the key.
    let message = decrypt_message(Qbz1Decryptor::new(
        &Secret::new("b3RoZXItc2FsdA.b3RoZXItaW5mbw"),
        &Secret::new(key.clone()),
    ));
    for secret in &parts {
        assert!(!message.contains(secret), "{message}");
    }
}

#[test]
fn decrypt_errors_let_the_host_try_the_next_route() {
    let error = decryptor().finish().unwrap_err();
    assert!(error.try_next_route());
}

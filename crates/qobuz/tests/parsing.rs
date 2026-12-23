//! Lenient parsing of Qobuz API responses (AUD-14, R-63).
//!
//! Every recorded fixture must parse. Unknown fields, missing optional fields and optional
//! fields of the wrong type must not stop a parse. A missing required field must come back as
//! `ServiceError::Parse` naming the field, never as a panic.

mod common;

use audyne_plugin_api::{Quality, ServiceError};
use audyne_qobuz::parse;
use serde_json::{Value, json};

/// The `body` of a fixture, as the bytes the HTTP client would hand the plugin.
fn body(name: &str) -> Vec<u8> {
    serde_json::to_vec(&common::load(name)["body"]).unwrap()
}

/// A fixture's body with some changes applied, for the leniency tests.
fn edited(name: &str, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value = common::load(name)["body"].clone();
    edit(&mut value);
    serde_json::to_vec(&value).unwrap()
}

/// The message of a `ServiceError::Parse`, or a panic naming what came back instead.
fn parse_message<T: std::fmt::Debug>(result: Result<T, ServiceError>) -> String {
    match result {
        Err(ServiceError::Parse(message)) => message,
        other => panic!("expected ServiceError::Parse, got {other:?}"),
    }
}

// ------------------------------------------------------------- every recorded fixture

#[test]
fn every_fixture_parses_with_the_parser_for_its_endpoint() {
    for (name, fixture) in common::all() {
        let bytes = serde_json::to_vec(&fixture["body"]).unwrap();
        let status = fixture["status"].as_u64().unwrap();
        let endpoint = fixture["endpoint"].as_str().unwrap();
        if status != 200 {
            assert!(parse::api_error(&bytes).is_some(), "{name}: error body");
            continue;
        }
        let parsed = match endpoint {
            "track/get" => parse::track(&bytes).map(drop),
            "album/get" => parse::album(&bytes).map(drop),
            "track/getFileUrl" => parse::legacy_file(&bytes).map(drop),
            "session/start" => parse::stream_session(&bytes).map(drop),
            "file/url" => parse::segmented_file(&bytes).map(drop),
            other => panic!("{name}: no parser for endpoint {other}"),
        };
        assert!(parsed.is_ok(), "{name}: {parsed:?}");
    }
}

// ------------------------------------------------------------- legacy route: track/getFileUrl

#[test]
fn legacy_file_url_for_24_192() {
    let file = parse::legacy_file(&body("get-file-url-fmt27.json")).unwrap();
    assert_eq!(file.track_id, "394845155");
    assert_eq!(file.format_id, 27);
    assert_eq!(file.quality(), Some(Quality::HiRes192));
    assert!(file.url.starts_with("https://"));
    assert_eq!(file.mime_type.as_deref(), Some("audio/flac"));
    assert_eq!(file.bit_depth, Some(24));
    // getFileUrl gives the rate in kHz; the parser always reports Hz.
    assert_eq!(file.sample_rate_hz, Some(192_000));
    assert_eq!(file.duration_secs, Some(290));
    assert!(!file.sample, "a full track, not a 30-second preview");
}

#[test]
fn legacy_file_reports_the_quality_served_not_the_format_asked() {
    // Format 27 for a track with no 24/192 master: Qobuz serves 24/96 under it.
    let bytes = edited("get-file-url-fmt27.json", |b| {
        b["sampling_rate"] = json!(96)
    });
    let file = parse::legacy_file(&bytes).unwrap();
    assert_eq!(file.format_id, 27);
    assert_eq!(file.quality(), Some(Quality::HiRes96));
    // 16/44.1 under format 7 is CD quality.
    let bytes = edited("get-file-url-fmt7.json", |b| {
        b["bit_depth"] = json!(16);
        b["sampling_rate"] = json!(44.1);
    });
    assert_eq!(
        parse::legacy_file(&bytes).unwrap().quality(),
        Some(Quality::Cd)
    );
}

#[test]
fn quality_never_rises_above_the_format_and_falls_back_to_it() {
    // A format 6 (CD) file that claims 24/192 is still reported as CD.
    let bytes = edited("get-file-url-fmt6.json", |b| {
        b["bit_depth"] = json!(24);
        b["sampling_rate"] = json!(192);
    });
    assert_eq!(
        parse::legacy_file(&bytes).unwrap().quality(),
        Some(Quality::Cd)
    );
    // Without a sample rate there's nothing to measure, so the format decides.
    let bytes = edited("get-file-url-fmt27.json", |b| {
        b["sampling_rate"] = Value::Null
    });
    assert_eq!(
        parse::legacy_file(&bytes).unwrap().quality(),
        Some(Quality::HiRes192)
    );
}

#[test]
fn segmented_file_reports_the_quality_served_not_the_format_asked() {
    let bytes = edited("file-url-fmt27.json", |b| {
        b["sampling_rate"] = json!(96_000)
    });
    let file = parse::segmented_file(&bytes).unwrap();
    assert_eq!(file.format_id, 27);
    assert_eq!(file.quality(), Some(Quality::HiRes96));
}

#[test]
fn a_numeric_url_is_a_parse_error() {
    let bytes = edited("get-file-url-fmt27.json", |b| b["url"] = json!(42));
    let message = parse_message(parse::legacy_file(&bytes));
    assert!(message.contains("`url`"), "{message}");
    let bytes = edited("file-url-fmt27.json", |b| b["url_template"] = json!(42));
    let message = parse_message(parse::segmented_file(&bytes));
    assert!(message.contains("`url_template`"), "{message}");
}

#[test]
fn legacy_file_url_converts_fractional_khz() {
    let file = parse::legacy_file(&body("get-file-url-fmt5.json")).unwrap();
    assert_eq!(file.quality(), Some(Quality::Lossy320));
    assert_eq!(file.sample_rate_hz, Some(44_100));
    assert_eq!(file.mime_type.as_deref(), Some("audio/mpeg"));
}

#[test]
fn legacy_file_url_flags_a_preview() {
    let bytes = edited("get-file-url-fmt6.json", |b| b["sample"] = json!(true));
    assert!(parse::legacy_file(&bytes).unwrap().sample);
}

#[test]
fn legacy_file_url_signature_never_shows_in_debug_output() {
    let bytes = edited("get-file-url-fmt27.json", |b| {
        b["url"] = json!("https://streaming.example/file?uid=made-up-uid&hmac=made-up-sig")
    });
    let file = parse::legacy_file(&bytes).unwrap();
    let debug = format!("{file:?}");
    assert!(debug.contains("https://streaming.example/file"), "{debug}");
    assert!(!debug.contains("made-up-sig"), "{debug}");
    assert!(!debug.contains("made-up-uid"), "{debug}");
    // The field itself still holds the whole URL for the downloader.
    assert!(file.url.ends_with("hmac=made-up-sig"));
}

#[test]
fn legacy_file_url_without_a_url_is_a_parse_error() {
    let bytes = edited("get-file-url-fmt6.json", |b| {
        b.as_object_mut().unwrap().remove("url");
    });
    let message = parse_message(parse::legacy_file(&bytes));
    assert!(message.contains("`url`"), "{message}");
}

#[test]
fn the_bad_signature_error_body() {
    let error = parse::api_error(&body("get-file-url-bad-signature.json")).unwrap();
    assert_eq!(error.code, Some(400));
    assert!(error.message.contains("request_sig"), "{}", error.message);
}

#[test]
fn a_success_body_is_not_an_api_error() {
    assert!(parse::api_error(&body("session-start.json")).is_none());
    assert!(parse::api_error(b"not json").is_none());
    // An explicit success with a message is still a success.
    assert!(parse::api_error(br#"{"status": "success", "message": "OK"}"#).is_none());
    // A message alone, or status "error", still reads as an error.
    assert!(parse::api_error(br#"{"message": "Invalid app id"}"#).is_some());
    assert!(parse::api_error(br#"{"status": "error"}"#).is_some());
}

// ------------------------------------------------------------- qbz-1 route: session/start, file/url

#[test]
fn stream_session() {
    let session = parse::stream_session(&body("session-start.json")).unwrap();
    assert_eq!(session.expires_at_unix, Some(1_796_497_301));
    assert_eq!(session.profile.as_deref(), Some("qbz-1"));
}

#[test]
fn stream_session_id_never_shows_in_debug_output() {
    // The fixture's id is already "<redacted>", so plant a made-up one to test this.
    let bytes = edited("session-start.json", |b| {
        b["session_id"] = json!("made-up-session")
    });
    let session = parse::stream_session(&bytes).unwrap();
    assert_eq!(session.session_id.expose(), "made-up-session");
    assert!(!format!("{session:?}").contains("made-up-session"));
}

#[test]
fn stream_session_keeps_infos_for_the_decryptor() {
    // The qbz-1 decryptor derives the session key from `infos` ("salt.info", both base64url).
    let session = parse::stream_session(&body("session-start.json")).unwrap();
    assert!(session.infos.is_some(), "the fixture records infos");

    let bytes = edited("session-start.json", |b| {
        b["infos"] = json!("made-up-salt.made-up-info")
    });
    let session = parse::stream_session(&bytes).unwrap();
    assert_eq!(
        session.infos.as_ref().unwrap().expose(),
        "made-up-salt.made-up-info"
    );
    assert!(!format!("{session:?}").contains("made-up-salt"));
}

#[test]
fn stream_session_without_infos_still_parses() {
    let bytes = edited("session-start.json", |b| {
        b.as_object_mut().unwrap().remove("infos");
    });
    assert!(parse::stream_session(&bytes).unwrap().infos.is_none());
}

#[test]
fn stream_session_without_an_id_is_a_parse_error() {
    let bytes = edited("session-start.json", |b| b["session_id"] = Value::Null);
    let message = parse_message(parse::stream_session(&bytes));
    assert!(message.contains("`session_id`"), "{message}");
}

#[test]
fn segmented_file_for_24_192() {
    let file = parse::segmented_file(&body("file-url-fmt27.json")).unwrap();
    assert_eq!(file.track_id, "394845155");
    assert_eq!(file.format_id, 27);
    assert_eq!(file.quality(), Some(Quality::HiRes192));
    assert_eq!(file.n_segments, 30);
    assert!(file.url_template.starts_with("https://"));
    assert!(file.key.is_some());
    assert_eq!(
        file.key_id.as_deref(),
        Some("2e141cb4-4078-0741-237b-e0f17c0544e8")
    );
    // file/url spells it `bits_depth` and gives the rate in Hz.
    assert_eq!(file.bit_depth, Some(24));
    assert_eq!(file.sample_rate_hz, Some(192_000));
    // 290.79... seconds, rounded down.
    assert_eq!(file.duration_secs, Some(290));
}

#[test]
fn segmented_file_key_never_shows_in_debug_output() {
    let bytes = edited("file-url-fmt27.json", |b| {
        b["key"] = json!("qbz-1.made-up-key")
    });
    let file = parse::segmented_file(&bytes).unwrap();
    assert_eq!(file.key.as_ref().unwrap().expose(), "qbz-1.made-up-key");
    assert!(!format!("{file:?}").contains("made-up-key"));
}

#[test]
fn segmented_file_url_signature_never_shows_in_debug_output() {
    let bytes = edited("file-url-fmt27.json", |b| {
        b["url_template"] = json!("https://streaming.example/$SEGMENT$?etsp=1&hmac=made-up-sig")
    });
    let file = parse::segmented_file(&bytes).unwrap();
    let debug = format!("{file:?}");
    assert!(
        debug.contains("https://streaming.example/$SEGMENT$"),
        "{debug}"
    );
    assert!(!debug.contains("made-up-sig"), "{debug}");
    assert!(file.url_template.ends_with("hmac=made-up-sig"));
}

#[test]
fn segmented_file_segment_count_differs_by_format() {
    // The same 290-second track has 30 segments in formats 5 and 27 but 29 in 6 and 7, so
    // the count must be read from each file/url response, never assumed. (Whether it
    // includes the init segment, open question 1 in docs/design/plugin-contract.md, needs
    // a live init segment to answer: Jira AUD-39.)
    for (fmt, expected) in [(5, 30), (6, 29), (7, 29), (27, 30)] {
        let file = parse::segmented_file(&body(&format!("file-url-fmt{fmt}.json"))).unwrap();
        assert_eq!(file.n_segments, expected, "format {fmt}");
    }
}

#[test]
fn segmented_file_without_a_segment_count_is_a_parse_error() {
    let bytes = edited("file-url-fmt6.json", |b| b["n_segments"] = json!("many"));
    let message = parse_message(parse::segmented_file(&bytes));
    assert!(message.contains("`n_segments`"), "{message}");
}

// ------------------------------------------------------------- track/get (synthetic fixture)

#[test]
fn track_from_track_get() {
    let track = parse::track(&body("synthetic-track-get.json")).unwrap();
    assert_eq!(track.id, "100000001");
    assert_eq!(track.title, "Example Song");
    assert_eq!(track.version.as_deref(), Some("Remastered 2011"));
    assert_eq!(track.artists.len(), 1);
    assert_eq!(track.artists[0].name, "Example Artist");
    assert_eq!(track.artists[0].id.as_deref(), Some("2000001"));
    assert_eq!(track.album_id.as_deref(), Some("synthalbum01"));
    assert_eq!(track.album_title.as_deref(), Some("Example Album"));
    assert_eq!(track.track_number, Some(3));
    assert_eq!(track.disc_number, Some(1));
    assert_eq!(track.duration_secs, Some(245));
    assert_eq!(track.isrc.as_deref(), Some("USXXX1100001"));
    assert!(track.explicit);
    assert!(track.streamable);
    assert_eq!(track.max_quality, Some(Quality::HiRes96));
    assert_eq!(
        track.extra.get("composer").map(String::as_str),
        Some("Example Composer")
    );
    assert_eq!(
        track.extra.get("copyright").map(String::as_str),
        Some("2011 Example Records")
    );
    // `work` is null in the fixture, so it is left out rather than stored as "null".
    assert!(!track.extra.contains_key("work"));
}

#[test]
fn track_ignores_fields_it_does_not_know() {
    let bytes = edited("synthetic-track-get.json", |b| {
        b["brand_new_field"] = json!({ "nested": [1, 2, 3] });
        b["album"]["another_new_field"] = json!("x");
    });
    assert_eq!(parse::track(&bytes).unwrap().title, "Example Song");
}

#[test]
fn track_survives_missing_optional_fields() {
    let bytes = edited("synthetic-track-get.json", |b| {
        let fields = b.as_object_mut().unwrap();
        for name in [
            "version",
            "isrc",
            "performer",
            "composer",
            "album",
            "duration",
            "track_number",
            "media_number",
            "parental_warning",
            "streamable",
            "maximum_bit_depth",
            "maximum_sampling_rate",
        ] {
            fields.remove(name);
        }
    });
    let track = parse::track(&bytes).unwrap();
    assert_eq!(track.title, "Example Song");
    assert!(track.artists.is_empty());
    assert_eq!(track.album_id, None);
    assert_eq!(track.isrc, None);
    assert_eq!(track.max_quality, None);
    assert!(!track.explicit);
    // A missing flag is no proof the track is blocked; the route will say if it is.
    assert!(track.streamable);
}

#[test]
fn track_survives_optional_fields_of_the_wrong_type() {
    let bytes = edited("synthetic-track-get.json", |b| {
        b["duration"] = json!("245"); // a number sent as a string
        b["track_number"] = json!(3.0); // a whole number sent as a float
        b["performer"] = json!("not an object");
        b["isrc"] = json!(["not", "a", "string"]);
        b["parental_warning"] = json!(1);
        b["maximum_sampling_rate"] = Value::Null;
    });
    let track = parse::track(&bytes).unwrap();
    assert_eq!(track.duration_secs, Some(245));
    assert_eq!(track.track_number, Some(3));
    assert_eq!(track.isrc, None);
    assert!(track.explicit);
    // No performer: the album's artist stands in.
    assert_eq!(track.artists[0].name, "Example Artist");
    // Bit depth alone is not enough to tell 24/96 from 24/192.
    assert_eq!(track.max_quality, None);
}

#[test]
fn track_accepts_a_string_id() {
    let bytes = edited("synthetic-track-get.json", |b| b["id"] = json!("100000001"));
    assert_eq!(parse::track(&bytes).unwrap().id, "100000001");
}

#[test]
fn track_without_a_title_is_a_parse_error_naming_it() {
    let bytes = edited("synthetic-track-get.json", |b| {
        b.as_object_mut().unwrap().remove("title");
    });
    let message = parse_message(parse::track(&bytes));
    assert!(message.contains("track/get"), "{message}");
    assert!(message.contains("`title`"), "{message}");
}

#[test]
fn track_with_an_unusable_id_is_a_parse_error_naming_it() {
    for bad in [Value::Null, json!(""), json!({ "id": 1 }), json!(true)] {
        let bytes = edited("synthetic-track-get.json", |b| b["id"] = bad.clone());
        let message = parse_message(parse::track(&bytes));
        assert!(message.contains("`id`"), "{bad}: {message}");
    }
}

// ------------------------------------------------------------- album/get (synthetic fixture)

#[test]
fn album_from_album_get() {
    let album = parse::album(&body("synthetic-album-get.json")).unwrap();
    assert_eq!(album.id, "synthalbum02");
    assert_eq!(album.title, "Example Double Album");
    assert_eq!(album.version.as_deref(), Some("Deluxe Edition"));
    let names: Vec<&str> = album.artists.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["First Artist", "Second Artist"]);
    assert_eq!(album.release_date.as_deref(), Some("2019-10-18"));
    assert_eq!(album.label.as_deref(), Some("Example Label"));
    assert_eq!(album.upc.as_deref(), Some("0000000000024"));
    assert_eq!(album.genres, ["Jazz"]);
    assert_eq!(
        album.cover_url.as_deref(),
        Some("https://static.qobuz.example/images/covers/02/cd/synthalbum02_600.jpg")
    );
    assert_eq!(album.track_count, Some(3));
    assert_eq!(album.disc_count, Some(2));
}

#[test]
fn album_tracks_keep_their_order_and_know_their_album() {
    let album = parse::album(&body("synthetic-album-get.json")).unwrap();
    let titles: Vec<&str> = album.tracks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Opening", "Interlude", "Closing"]);
    for track in &album.tracks {
        assert_eq!(track.album_id.as_deref(), Some("synthalbum02"));
        assert_eq!(track.album_title.as_deref(), Some("Example Double Album"));
    }
    assert_eq!(album.tracks[2].disc_number, Some(2));
    assert!(!album.tracks[1].streamable);
    assert_eq!(album.tracks[1].max_quality, Some(Quality::Cd));
    // A track with no performer of its own takes the album's main artist.
    assert_eq!(album.tracks[1].artists[0].name, "First Artist");
}

#[test]
fn album_with_a_single_artist_and_no_track_list() {
    let bytes = edited("synthetic-album-get.json", |b| {
        let fields = b.as_object_mut().unwrap();
        fields.remove("artists");
        fields.remove("tracks");
        fields.remove("label");
        fields.remove("image");
        b["genre"] = json!("Jazz as a plain string");
    });
    let album = parse::album(&bytes).unwrap();
    assert_eq!(album.artists.len(), 1);
    assert_eq!(album.artists[0].name, "First Artist");
    assert!(album.tracks.is_empty());
    assert_eq!(album.label, None);
    assert_eq!(album.cover_url, None);
    assert!(album.genres.is_empty());
}

#[test]
fn album_track_without_an_id_is_a_parse_error_naming_its_position() {
    let bytes = edited("synthetic-album-get.json", |b| {
        b["tracks"]["items"][1]
            .as_object_mut()
            .unwrap()
            .remove("id");
    });
    let message = parse_message(parse::album(&bytes));
    assert!(message.contains("album/get"), "{message}");
    assert!(message.contains("`tracks.items[1].id`"), "{message}");
}

// ------------------------------------------------------------- bodies that are not objects

#[test]
fn bodies_that_are_not_json_objects_are_parse_errors() {
    for bytes in [
        &b""[..],
        b"<html>busy</html>",
        b"[1, 2]",
        b"null",
        b"\xff\xfe",
    ] {
        let message = parse_message(parse::track(bytes));
        assert!(message.contains("track/get"), "{message}");
        parse_message(parse::album(bytes));
        parse_message(parse::legacy_file(bytes));
        parse_message(parse::stream_session(bytes));
        parse_message(parse::segmented_file(bytes));
    }
}

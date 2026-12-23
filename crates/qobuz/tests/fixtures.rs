//! Checks on the recorded Qobuz API responses in `tests/fixtures` (AUD-37).
//!
//! - Every fixture the Sprint 1 stories need is present and well formed (R-81).
//! - No fixture holds an unredacted token, signature, session id or key (R-32). The checker
//!   is tested first on made-up leaks, so a green run means something.

mod common;

use common::redaction::find_leaks;
use serde_json::json;

// ------------------------------------------------------------- the checker itself

#[test]
fn a_redacted_response_passes() {
    let fixture = json!({
        "endpoint": "file/url",
        "status": 200,
        "body": {
            "key": "<redacted>",
            "key_id": "f0326913-0c6b-fce6-2df5-9062e632274e",
            "blob": "<redacted>",
            "track_id": 394845155,
            "mime_type": "audio/mp4; codecs=\"flac\"",
            "url_template": "https://s.example/file?uid=<redacted>&fmt=6&profile=sec-1&s=$SEGMENT$&hmac=<redacted>",
        },
    });
    assert_eq!(find_leaks(&fixture), Vec::<String>::new());
}

#[test]
fn catches_a_token() {
    let fixture = json!({ "body": { "user_auth_token": "AbC123" } });
    assert_eq!(
        find_leaks(&fixture),
        ["body.user_auth_token is not redacted"]
    );
}

#[test]
fn catches_a_session_id() {
    let fixture = json!({ "body": { "session_id": "s-42", "profile": "qbz-1" } });
    assert_eq!(find_leaks(&fixture), ["body.session_id is not redacted"]);
}

#[test]
fn catches_a_key_inside_an_array() {
    let fixture = json!({ "body": { "items": [ { "key": "qbz-1.secret" } ] } });
    assert_eq!(find_leaks(&fixture), ["body.items[0].key is not redacted"]);
}

#[test]
fn catches_a_request_signature_field() {
    let fixture = json!({ "body": { "request_sig": "0123abcd" } });
    assert_eq!(find_leaks(&fixture), ["body.request_sig is not redacted"]);
}

#[test]
fn catches_a_signature_in_a_url_query() {
    let fixture = json!({
        "body": { "url": "https://s.example/file?fmt=6&hmac=deadbeef&uid=<redacted>" },
    });
    assert_eq!(
        find_leaks(&fixture),
        ["body.url has an unredacted query value for `hmac`"]
    );
}

#[test]
fn catches_a_long_opaque_string_under_any_name() {
    // A token pasted under a field name nobody thought of still looks like a token.
    let fixture = json!({ "body": { "note": "x Zm9vYmFyYmF6cXV4cXV1eGNvcmdlZ3JhdWx0Z2FycGx5 y" } });
    assert_eq!(
        find_leaks(&fixture),
        ["body.note holds a long opaque string that looks like a secret"]
    );
}

#[test]
fn never_repeats_the_secret_in_its_report() {
    // CI logs are public enough: the report says where, never what.
    let fixture = json!({ "body": { "token": "do-not-print-me" } });
    let report = find_leaks(&fixture).join("\n");
    assert!(!report.contains("do-not-print-me"), "{report}");
}

// ------------------------------------------------------------- the committed fixtures

#[test]
fn committed_fixtures_contain_no_secrets() {
    let mut leaks = Vec::new();
    for (name, fixture) in common::all() {
        leaks.extend(
            find_leaks(&fixture)
                .into_iter()
                .map(|l| format!("{name}: {l}")),
        );
    }
    assert!(leaks.is_empty(), "redact these:\n{}", leaks.join("\n"));
}

#[test]
fn qbz1_url_templates_keep_the_segment_placeholder() {
    // The plugin builds each segment's URL by replacing `$SEGMENT$`. Without it, every
    // segment would expand to the same URL and the expansion could not be tested.
    for fmt in [5, 6, 7, 27] {
        let name = format!("file-url-fmt{fmt}.json");
        let template = common::load(&name)["body"]["url_template"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: no url_template"))
            .to_owned();
        assert_eq!(
            template.matches("$SEGMENT$").count(),
            1,
            "{name}: url_template should hold `$SEGMENT$` exactly once"
        );
    }
}

#[test]
fn the_sprint_1_fixtures_are_present_and_well_formed() {
    let expected = [
        ("get-file-url-fmt5.json", "track/getFileUrl", 200),
        ("get-file-url-fmt6.json", "track/getFileUrl", 200),
        ("get-file-url-fmt7.json", "track/getFileUrl", 200),
        ("get-file-url-fmt27.json", "track/getFileUrl", 200),
        ("get-file-url-bad-signature.json", "track/getFileUrl", 400),
        ("session-start.json", "session/start", 200),
        ("file-url-fmt5.json", "file/url", 200),
        ("file-url-fmt6.json", "file/url", 200),
        ("file-url-fmt7.json", "file/url", 200),
        ("file-url-fmt27.json", "file/url", 200),
    ];
    for (name, endpoint, status) in expected {
        let fixture = common::load(name);
        assert_eq!(fixture["endpoint"], endpoint, "{name}: endpoint");
        assert_eq!(fixture["status"], status, "{name}: status");
        assert!(
            fixture["body"].is_object(),
            "{name}: body is not a JSON object"
        );
    }
}

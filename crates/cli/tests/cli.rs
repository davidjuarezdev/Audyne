//! The `audyne` binary itself: a wrong link or missing argument ends with a clear message
//! and a failing exit code, never a crash. None of these reach the network: the link is
//! checked before sign-in.

use std::process::{Command, Output};

fn audyne(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_audyne"))
        .args(args)
        .env_remove("QOBUZ_EMAIL")
        .env_remove("QOBUZ_PASSWORD")
        .output()
        .expect("the binary runs")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_link_from_another_site_fails_with_a_clear_message() {
    let output = audyne(&[
        "download",
        "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
    ]);

    assert_eq!(output.status.code(), Some(1));
    let message = stderr(&output);
    assert!(message.contains("not a Qobuz track link"), "{message}");
    assert!(!message.contains("panicked"), "{message}");
}

#[test]
fn a_malformed_link_fails_with_a_clear_message() {
    let output = audyne(&["download", "open.qobuz.com/track"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("not a Qobuz track link"));
}

#[test]
fn an_album_link_says_one_track_at_a_time() {
    let output = audyne(&["download", "https://open.qobuz.com/album/0060253780971"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("one track at a time"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn a_missing_link_shows_the_usage() {
    let output = audyne(&["download"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("Usage"), "{}", stderr(&output));
}

#[test]
fn help_describes_the_download_command() {
    let output = audyne(&["download", "--help"]);

    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("Qobuz link"), "{help}");
    assert!(help.contains("--login"), "{help}");
}

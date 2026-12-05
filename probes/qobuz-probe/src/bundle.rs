//! Scrapes app_id and the per-region signing secrets from the play.qobuz.com web player
//! bundle. Regexes follow SofusA/qobine (GPL-3.0) and nathom/streamrip.

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose};
use regex::Regex;
use reqwest::blocking::Client;

const PLAY_URL: &str = "https://play.qobuz.com";

pub struct Bundle {
    pub path: String,
    pub app_id: String,
    /// (region name, secret). Order is the order found in the bundle.
    pub secrets: Vec<(String, String)>,
}

pub fn fetch(client: &Client) -> Result<Bundle> {
    let login_html = client
        .get(format!("{PLAY_URL}/login"))
        .send()?
        .error_for_status()?
        .text()?;
    let path = bundle_path(&login_html)
        .context("could not find bundle.js on play.qobuz.com/login (page layout changed?)")?;

    let script = client
        .get(format!("{PLAY_URL}{path}"))
        .send()?
        .error_for_status()?
        .text()?;
    let app_id =
        Regex::new(r#"production:\{api:\{appId:"(?P<app_id>\d{9})",appSecret:"(\w{32})""#)?
            .captures(&script)
            .or_else(|| {
                // Looser fallback in case the surrounding object shape changed.
                Regex::new(r#"appId:"(?P<app_id>\d{9})""#)
                    .ok()?
                    .captures(&script)
            })
            .and_then(|c| c.name("app_id"))
            .context("app_id not found in bundle (regex outdated?). Pass --app-id to skip this.")?
            .as_str()
            .to_owned();

    Ok(Bundle {
        // Only the legacy route needs these, so a scrape failure must not stop the session route.
        secrets: secrets(&script).unwrap_or_else(|e| {
            println!("  warning: {e:#}");
            Vec::new()
        }),
        app_id,
        path,
    })
}

/// The login page names its bundle either relative ("/resources/x/bundle.js") or, as of
/// web player 8.3 (Dec 2026), absolute ("https://play.qobuz.com/resources/x/bundle.js").
fn bundle_path(login_html: &str) -> Option<String> {
    Regex::new(r#"<script src="(?:https://play\.qobuz\.com)?(/resources/[\w.\-]+/bundle\.js)""#)
        .ok()?
        .captures(login_html)
        .map(|c| c[1].to_string())
}

fn secrets(script: &str) -> Result<Vec<(String, String)>> {
    let seed_re = Regex::new(
        r#"[a-z]\.initialSeed\("(?P<seed>[\w=]+)",window\.utimezone\.(?P<tz>[a-z]+)\)"#,
    )?;
    let mut out = Vec::new();
    for cap in seed_re.captures_iter(script) {
        let seed = &cap["seed"];
        let mut tz = cap["tz"].to_string();
        if let Some(first) = tz.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        let info_re = Regex::new(&format!(
            r#"name:"\w+/(?P<tz>{tz}([a-z]?))",info:"(?P<info>[\w=]+)",extras:"(?P<extras>[\w=]+)""#
        ))?;
        for c in info_re.captures_iter(script) {
            let chars = format!("{seed}{}{}", &c["info"], &c["extras"]);
            if chars.len() <= 44 {
                continue;
            }
            let Ok(decoded) = general_purpose::URL_SAFE.decode(&chars[..chars.len() - 44]) else {
                continue;
            };
            if let Ok(secret) = String::from_utf8(decoded) {
                out.push((c["tz"].to_string(), secret));
            }
        }
    }
    if out.is_empty() {
        bail!("no signing secrets found in bundle (regex outdated?)");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bundle_path_relative_and_absolute() {
        let abs =
            r#"<script src="https://play.qobuz.com/resources/8.3.0-b029/bundle.js"></script>"#;
        let rel = r#"<script src="/resources/7.1.0-b011/bundle.js"></script>"#;
        assert_eq!(
            bundle_path(abs).as_deref(),
            Some("/resources/8.3.0-b029/bundle.js")
        );
        assert_eq!(
            bundle_path(rel).as_deref(),
            Some("/resources/7.1.0-b011/bundle.js")
        );
    }
}

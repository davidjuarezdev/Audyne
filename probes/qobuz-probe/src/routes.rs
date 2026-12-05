//! The two stream routes under test.
//!
//! Legacy:  GET track/getFileUrl, signed with a region secret from the web player bundle.
//!          Returns a direct, unencrypted file URL.
//! Session: POST session/start (profile qbz-1), then GET file/url with X-Session-Id.
//!          Returns a segmented, AES-encrypted CMAF stream. Signed with QBZ_IKM_HEX.

use crate::api::{Api, md5_hex, now_ts, short};
use crate::bundle::Bundle;
use crate::{cmaf, crypto};
use anyhow::{Context, Result, bail};
use reqwest::header::RANGE;
use serde_json::Value;
use std::path::PathBuf;

pub struct Row {
    pub route: &'static str,
    pub format_id: u32,
    pub status: u16,
    pub works: bool,
    pub detail: String,
}

// ---------------- legacy ----------------

fn legacy_sig(track: &str, fmt: &str, ts: &str, secret: &str) -> String {
    md5_hex(&format!(
        "trackgetFileUrlformat_id{fmt}intentstreamtrack_id{track}{ts}{secret}"
    ))
}

fn get_file_url(
    api: &mut Api,
    name: &str,
    track: &str,
    fmt: u32,
    secret: &str,
) -> Result<crate::api::Reply> {
    let ts = now_ts();
    let fmt = fmt.to_string();
    let sig = legacy_sig(track, &fmt, &ts, secret);
    api.get(
        name,
        "track/getFileUrl",
        &[
            ("request_ts", &ts),
            ("request_sig", &sig),
            ("track_id", track),
            ("format_id", &fmt),
            ("intent", "stream"),
        ],
        None,
    )
}

pub fn legacy(api: &mut Api, bundle: &Bundle, track: &str, formats: &[u32]) -> Result<Vec<Row>> {
    println!("\n== Legacy route: track/getFileUrl ==");
    // 1. Find the region secret that signs for this account (try each with MP3).
    let mut active = None;
    let mut statuses = Vec::new();
    for (tz, secret) in &bundle.secrets {
        let r = get_file_url(api, &format!("legacy-secret-{tz}"), track, 5, secret)?;
        println!("  secret {tz:<12} -> HTTP {}", r.status);
        statuses.push(r.status);
        if r.ok() && r.json().is_some_and(|v| v["url"].is_string()) {
            active = Some(secret.clone());
            break;
        }
    }
    let Some(secret) = active else {
        let s = statuses.first().copied().unwrap_or(0);
        let why = match s {
            410 => "HTTP 410 Gone: this endpoint looks retired for this app id",
            400 => "HTTP 400: signature rejected by every secret (secrets or regex outdated)",
            401 | 403 => "auth rejected: token or app id not accepted here",
            0 => "no region secrets were scraped from the bundle",
            _ => "no secret produced a URL",
        };
        return Ok(formats
            .iter()
            .map(|&f| Row {
                route: "legacy",
                format_id: f,
                status: s,
                works: false,
                detail: why.to_string(),
            })
            .collect());
    };

    // 2. Try every format with the active secret.
    let mut rows = Vec::new();
    for &fmt in formats {
        let r = get_file_url(api, &format!("legacy-fmt{fmt}"), track, fmt, &secret)?;
        let mut row = Row {
            route: "legacy",
            format_id: fmt,
            status: r.status,
            works: false,
            detail: short(&r.body),
        };
        if let Some(v) = r.json() {
            if let Some(url) = v["url"].as_str() {
                let sample = v["sample"].as_bool().unwrap_or(false);
                let magic = sniff(api, url).unwrap_or_else(|e| format!("fetch failed: {e}"));
                row.works = !sample && (magic == "FLAC" || magic == "MP3");
                row.detail = format!(
                    "got fmt {} {}bit/{}kHz{}, file starts as {magic}{}",
                    v["format_id"],
                    v["bit_depth"],
                    v["sampling_rate"],
                    if sample { " (30s SAMPLE ONLY)" } else { "" },
                    restrictions(&v),
                );
            } else {
                row.detail = format!("no url{}", restrictions(&v));
            }
        }
        println!("  fmt {fmt:<3} -> HTTP {} {}", row.status, row.detail);
        rows.push(row);
    }
    Ok(rows)
}

/// Fetch the first bytes of a direct file URL and identify the container.
fn sniff(api: &Api, url: &str) -> Result<String> {
    let bytes = api
        .http
        .get(url)
        .header(RANGE, "bytes=0-15")
        .send()?
        .error_for_status()?
        .bytes()?;
    Ok(match bytes.as_ref() {
        [b'f', b'L', b'a', b'C', ..] => "FLAC".into(),
        [b'I', b'D', b'3', ..] | [0xFF, 0xFB | 0xF3 | 0xF2, ..] => "MP3".into(),
        other => format!("unknown {:02x?}", &other[..other.len().min(8)]),
    })
}

fn restrictions(v: &Value) -> String {
    match v["restrictions"].as_array() {
        Some(a) if !a.is_empty() => {
            let codes: Vec<&str> = a.iter().filter_map(|r| r["code"].as_str()).collect();
            format!(" [restrictions: {}]", codes.join(", "))
        }
        _ => String::new(),
    }
}

// ---------------- session (qbz-1) ----------------

fn ikm_sig(method: &str, sorted_args: &[(&str, &str)], ts: &str) -> String {
    let mut s = method.to_string();
    for (k, v) in sorted_args {
        s.push_str(k);
        s.push_str(v);
    }
    s.push_str(ts);
    s.push_str(crypto::QBZ_IKM_HEX);
    md5_hex(&s)
}

pub struct Session {
    pub id: String,
    pub infos: Option<String>,
}

pub fn start_session(api: &mut Api) -> Result<Session> {
    let ts = now_ts();
    let sig = ikm_sig("sessionstart", &[("profile", "qbz-1")], &ts);
    let r = api.post_form(
        "session-start",
        "session/start",
        &[
            ("profile", "qbz-1"),
            ("request_ts", &ts),
            ("request_sig", &sig),
        ],
    )?;
    if !r.ok() {
        bail!("session/start failed: HTTP {} {}", r.status, short(&r.body));
    }
    let v = r.json().context("session/start: not JSON")?;
    Ok(Session {
        id: v["session_id"]
            .as_str()
            .context("session/start: no session_id")?
            .to_string(),
        infos: v["infos"].as_str().map(str::to_string),
    })
}

pub struct FileUrl {
    pub url_template: String,
    pub key: Option<String>,
    pub n_segments: u64,
}

pub fn session_route(
    api: &mut Api,
    track: &str,
    formats: &[u32],
    full_dir: Option<PathBuf>,
) -> Result<Vec<Row>> {
    println!("\n== Session route: session/start + file/url (qbz-1) ==");
    let session = match start_session(api) {
        Ok(s) => {
            println!(
                "  session/start -> OK (infos present: {})",
                s.infos.is_some()
            );
            s
        }
        Err(e) => {
            println!("  session/start -> FAILED: {e:#}");
            return Ok(formats
                .iter()
                .map(|&f| Row {
                    route: "session",
                    format_id: f,
                    status: 0,
                    works: false,
                    detail: format!("session/start failed: {e:#}"),
                })
                .collect());
        }
    };
    let session_key = session
        .infos
        .as_deref()
        .map(crypto::derive_session_key)
        .transpose()?;

    let mut rows = Vec::new();
    let mut best: Option<(u32, FileUrl)> = None;
    for &fmt in formats {
        let ts = now_ts();
        let f = fmt.to_string();
        let sig = ikm_sig(
            "fileurl",
            &[("format_id", &f), ("intent", "stream"), ("track_id", track)],
            &ts,
        );
        let r = api.get(
            &format!("session-fileurl-fmt{fmt}"),
            "file/url",
            &[
                ("request_ts", &ts),
                ("request_sig", &sig),
                ("track_id", track),
                ("format_id", &f),
                ("intent", "stream"),
            ],
            Some(&session.id),
        )?;
        let mut row = Row {
            route: "session",
            format_id: fmt,
            status: r.status,
            works: false,
            detail: short(&r.body),
        };
        if let Some(v) = r.json().filter(|_| r.ok()) {
            if let Some(tpl) = v["url_template"].as_str() {
                let fu = FileUrl {
                    url_template: tpl.to_string(),
                    key: v["key"].as_str().map(str::to_string),
                    n_segments: v["n_segments"].as_u64().unwrap_or(0),
                };
                let check = verify_segments(api, &fu, session_key.as_ref());
                row.works = check.is_ok();
                row.detail = format!(
                    "got fmt {} {} {}Hz, {} segments, key={}; {}{}",
                    v["format_id"],
                    v["mime_type"].as_str().unwrap_or("?"),
                    v["sampling_rate"],
                    fu.n_segments,
                    if fu.key.is_some() { "yes" } else { "no" },
                    match &check {
                        Ok(s) => s.clone(),
                        Err(e) => format!("DECRYPT CHECK FAILED: {e:#}"),
                    },
                    restrictions(&v),
                );
                if row.works && best.as_ref().is_none_or(|(b, _)| fmt > *b) {
                    best = Some((fmt, fu));
                }
            } else {
                row.detail = format!("no url_template{}", restrictions(&v));
            }
        }
        println!("  fmt {fmt:<3} -> HTTP {} {}", row.status, row.detail);
        rows.push(row);
    }

    if let (Some(dir), Some((fmt, fu))) = (full_dir, best) {
        let path = dir.join(format!("track-{track}-fmt{fmt}.flac"));
        println!(
            "\n  --full: downloading all segments of fmt {fmt} to {}",
            path.display()
        );
        match download_full(api, &fu, session_key.as_ref(), &path) {
            Ok(bytes) => println!(
                "  wrote {bytes} bytes. Open it in a player to confirm it plays end to end."
            ),
            Err(e) => println!("  full download FAILED: {e:#}"),
        }
    }
    Ok(rows)
}

fn content_key(fu: &FileUrl, session_key: Option<&[u8; 16]>) -> Result<[u8; 16]> {
    match (&fu.key, session_key) {
        (Some(k), Some(sk)) => crypto::unwrap_content_key(sk, k),
        (None, _) => Ok([0u8; 16]),
        (Some(_), None) => bail!("file/url sent a key but session/start sent no infos"),
    }
}

fn fetch_segment(api: &Api, fu: &FileUrl, n: u64) -> Result<Vec<u8>> {
    let url = fu.url_template.replace("$SEGMENT$", &n.to_string());
    Ok(api
        .http
        .get(url)
        .send()?
        .error_for_status()
        .with_context(|| format!("segment {n}"))?
        .bytes()?
        .to_vec())
}

/// Fetch segment 0 (init) and 1 (first audio), decrypt, and sanity-check the result.
fn verify_segments(api: &Api, fu: &FileUrl, session_key: Option<&[u8; 16]>) -> Result<String> {
    let key = content_key(fu, session_key)?;
    let init = cmaf::parse_init_segment(&fetch_segment(api, fu, 0)?)?;
    let seg1 = cmaf::decrypt_segment(&fetch_segment(api, fu, 1)?, &key)?;
    let expected = init.segment_lens.first().copied().unwrap_or(0) as usize;
    if !cmaf::starts_with_flac_frame_sync(&seg1) {
        bail!("segment 1 does not start with a FLAC frame sync after decryption");
    }
    if expected != 0 && seg1.len() != expected {
        bail!(
            "segment 1 decrypted to {} bytes, init table says {expected}",
            seg1.len()
        );
    }
    Ok(format!(
        "decrypt OK ({}bit/{}Hz/{}ch FLAC, seg1 {} bytes)",
        init.bits_per_sample,
        init.sample_rate,
        init.channels,
        seg1.len()
    ))
}

fn download_full(
    api: &Api,
    fu: &FileUrl,
    session_key: Option<&[u8; 16]>,
    path: &PathBuf,
) -> Result<usize> {
    let key = content_key(fu, session_key)?;
    let init = cmaf::parse_init_segment(&fetch_segment(api, fu, 0)?)?;
    let n = init.segment_lens.len() as u64;
    let mut out = init.flac_header.clone();
    for i in 1..=n {
        out.extend(cmaf::decrypt_segment(&fetch_segment(api, fu, i)?, &key)?);
        print!("\r  segment {i}/{n}");
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    println!();
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, &out)?;
    Ok(out.len())
}

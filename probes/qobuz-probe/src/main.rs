//! Audyne Phase 0: Qobuz stream probe.
//!
//! Answers one question with your own account: which Qobuz stream route works today,
//! the legacy `track/getFileUrl` or the web player's `session/start` + `file/url` (qbz-1)?
//! Every response is saved as a redacted JSON fixture for later parser tests.
//!
//! Credentials stay on this machine and are only ever sent to qobuz.com.

mod api;
mod bundle;
mod cmaf;
mod crypto;
mod record;
mod routes;

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use std::io::Write;
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum)]
enum LoginMethod {
    /// Sign in with qobuz.com in your browser (recommended).
    Oauth,
    /// Use QOBUZ_AUTH_TOKEN (and optionally QOBUZ_USER_ID) from the environment.
    Token,
    /// Email + password via the legacy user/login endpoint (QOBUZ_EMAIL / QOBUZ_PASSWORD, or prompted).
    Password,
}

#[derive(Parser)]
#[command(
    version,
    about = "Probe which Qobuz stream routes work for your account"
)]
struct Args {
    /// Track to test. Pick one you know is available in hi-res in your region.
    #[arg(long, env = "QOBUZ_TRACK_ID", default_value = "64868955")]
    track_id: String,

    /// format_ids to try: 5=MP3 320, 6=FLAC 16/44.1, 7=24-bit up to 96kHz, 27=24-bit up to 192kHz.
    #[arg(long, value_delimiter = ',', default_value = "5,6,7,27")]
    formats: Vec<u32>,

    #[arg(long, value_enum, default_value = "oauth")]
    login: LoginMethod,

    /// Override the app id instead of scraping it from play.qobuz.com.
    #[arg(long, env = "QOBUZ_APP_ID")]
    app_id: Option<String>,

    /// Where to write fixtures and the report. A timestamped folder is created inside.
    #[arg(long, default_value = "probe-output")]
    out: PathBuf,

    /// Also download the whole track via the session route and write a playable .flac.
    #[arg(long)]
    full: bool,

    #[arg(long)]
    skip_legacy: bool,

    #[arg(long)]
    skip_session: bool,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("\nerror: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse();
    let run_dir = args.out.join(api::now_ts());
    let http = reqwest::blocking::Client::builder()
        .cookie_store(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36")
        .timeout(std::time::Duration::from_secs(60))
        .build()?;

    println!("== Web player bundle ==");
    let bundle = match bundle::fetch(&http) {
        Ok(b) => {
            println!(
                "  {} -> app_id {}, {} region secrets",
                b.path,
                b.app_id,
                b.secrets.len()
            );
            Some(b)
        }
        Err(e) => {
            println!("  FAILED: {e:#}");
            None
        }
    };
    let app_id = args
        .app_id
        .clone()
        .or_else(|| bundle.as_ref().map(|b| b.app_id.clone()))
        .context("no app id: bundle scrape failed and --app-id was not given")?;

    let mut api = api::Api {
        http,
        app_id,
        token: None,
        rec: record::Recorder::new(&run_dir)?,
    };

    println!("\n== Login ==");
    let login = match args.login {
        LoginMethod::Oauth => api::login_oauth(&mut api)?,
        LoginMethod::Token => api::Login {
            token: std::env::var("QOBUZ_AUTH_TOKEN").context("QOBUZ_AUTH_TOKEN is not set")?,
            user_id: std::env::var("QOBUZ_USER_ID").ok(),
        },
        LoginMethod::Password => {
            let email = match std::env::var("QOBUZ_EMAIL") {
                Ok(e) => e,
                Err(_) => prompt("Qobuz email: ")?,
            };
            let pw = match std::env::var("QOBUZ_PASSWORD") {
                Ok(p) => p,
                Err(_) => rpassword::prompt_password("Qobuz password: ")?,
            };
            api::login_password(&mut api, &email, &pw)?
        }
    };
    api.token = Some(login.token.clone());
    println!("  signed in");
    let account = api::account_summary(&mut api, login.user_id.as_deref());
    if let Some(a) = &account {
        println!("  account: {a}");
    }

    // Track metadata, recorded only as a fixture for the plugin's tests (AUD-37).
    println!("\n== Track lookup ==");
    match api.get(
        "track-get",
        "track/get",
        &[("track_id", args.track_id.as_str())],
        None,
    ) {
        Ok(r) => println!("  track/get -> HTTP {}", r.status),
        Err(e) => println!("  track/get FAILED: {e:#}"),
    }

    let mut rows = Vec::new();
    if !args.skip_legacy {
        match &bundle {
            Some(b) => match routes::legacy(&mut api, b, &args.track_id, &args.formats) {
                Ok(r) => rows.extend(r),
                Err(e) => println!("  legacy route aborted: {e:#}"),
            },
            None => println!("\n(legacy route skipped: no bundle secrets)"),
        }
    }
    if !args.skip_session {
        let full_dir = args.full.then(|| run_dir.join("audio"));
        match routes::session_route(&mut api, &args.track_id, &args.formats, full_dir) {
            Ok(r) => rows.extend(r),
            Err(e) => println!("  session route aborted: {e:#}"),
        }
    }
    if rows.is_empty() {
        bail!("nothing was tested");
    }

    let report = render_report(
        &args,
        &api.app_id,
        account.as_deref(),
        bundle.as_ref(),
        &rows,
    );
    std::fs::write(run_dir.join("report.md"), &report)?;
    println!("\n{report}");
    println!(
        "Fixtures and report saved in {}\nTokens, keys, personal fields and signed URL values are redacted, but skim them before sharing.",
        run_dir.display()
    );
    Ok(())
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s.trim().to_string())
}

fn render_report(
    args: &Args,
    app_id: &str,
    account: Option<&str>,
    bundle: Option<&bundle::Bundle>,
    rows: &[routes::Row],
) -> String {
    let mut r = String::from("# Qobuz probe report\n\n");
    r += &format!("- probe version: {}\n", env!("CARGO_PKG_VERSION"));
    r += &format!("- run at (unix): {}\n", api::now_ts());
    r += &format!("- track: {}\n", args.track_id);
    r += &format!("- account: {}\n", account.unwrap_or("unknown"));
    r += &format!("- app_id used: {app_id}\n");
    if let Some(b) = bundle {
        r += &format!(
            "- bundle: {} (scraped app_id {}, {} secrets)\n",
            b.path,
            b.app_id,
            b.secrets.len()
        );
    }
    r += "\n| route | format | HTTP | works | detail |\n|---|---|---|---|---|\n";
    for row in rows {
        r += &format!(
            "| {} | {} | {} | {} | {} |\n",
            row.route,
            row.format_id,
            row.status,
            match (row.works, row.served_as) {
                (false, _) => "no".to_string(),
                (true, None) => "yes".to_string(),
                (true, Some(f)) => format!("yes, as fmt {f}"),
            },
            row.detail.replace('|', "/")
        );
    }
    let verdict = |route: &str| {
        let ok: Vec<String> = rows
            .iter()
            .filter(|x| x.route == route && x.works)
            .map(|x| match x.served_as {
                None => x.format_id.to_string(),
                Some(f) => format!("{} (served as {f})", x.format_id),
            })
            .collect();
        let tried = rows.iter().any(|x| x.route == route);
        match (tried, ok.is_empty()) {
            (false, _) => "not tested".to_string(),
            (true, true) => "does NOT work".to_string(),
            (true, false) => format!("works for format_id {}", ok.join(", ")),
        }
    };
    r += &format!(
        "\n**Legacy getFileUrl:** {}\n\n**Session qbz-1:** {}\n",
        verdict("legacy"),
        verdict("session")
    );
    r
}

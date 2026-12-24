//! `audyne`: the command line.
//!
//! ```text
//! audyne download <Qobuz track URL> [--out <folder>] [--login browser|password] [--email <email>]
//! ```

use audyne_cli::{BrowserSignIn, DownloadRequest, PasswordSignIn, SignIn, download};
use audyne_engine::{ClientConfig, ReqwestClient};
use audyne_plugin_api::{HttpClient, Quality};
use audyne_qobuz::QobuzPlugin;
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "audyne", version, about = "Download music you have access to.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download one track from its Qobuz link, in the best quality your account allows.
    Download {
        /// The track's link, for example https://open.qobuz.com/track/123456789
        url: String,

        /// The folder to save into (created if missing).
        #[arg(short, long, default_value = ".")]
        out: PathBuf,

        /// How to sign in: in your browser, or with email and password.
        #[arg(long, value_enum, default_value_t = Login::Browser)]
        login: Login,

        /// The email for --login password. Without it, QOBUZ_EMAIL is used, or you are asked.
        /// The password comes from QOBUZ_PASSWORD, or you are asked for it.
        #[arg(long)]
        email: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Login {
    Browser,
    Password,
}

#[tokio::main]
async fn main() -> ExitCode {
    let Command::Download {
        url,
        out,
        login,
        email,
    } = Cli::parse().command;

    let client = match ReqwestClient::new(ClientConfig::default()) {
        Ok(client) => Arc::new(client),
        Err(error) => {
            eprintln!("error: could not start the HTTP client: {error}");
            return ExitCode::FAILURE;
        }
    };
    let sign_in: Box<dyn SignIn> = match login {
        Login::Browser => {
            if email.is_some() {
                eprintln!("note: --email is only used with --login password; ignoring it.");
            }
            Box::new(BrowserSignIn::default())
        }
        Login::Password => Box::new(PasswordSignIn::new(email, None)),
    };
    let http: Arc<dyn HttpClient> = client.clone();
    let request = DownloadRequest {
        url: &url,
        out_dir: &out,
        max_quality: Quality::HiRes192,
    };

    match download(
        &QobuzPlugin::new(),
        http,
        client.as_ref(),
        sign_in.as_ref(),
        request,
    )
    .await
    {
        Ok(saved) => {
            let format = &saved.downloaded.format;
            let detail = match (format.bit_depth, format.sample_rate_hz) {
                (Some(bits), Some(rate)) => format!(", {bits}-bit/{} kHz", rate as f64 / 1000.0),
                _ => String::new(),
            };
            println!(
                "Saved {} ({:?}{detail}, via {})",
                saved.path.display(),
                saved.downloaded.quality,
                saved.downloaded.route
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

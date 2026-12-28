//! Composition root: configuration, process state, and server wiring.
//!
//! Binds stable ports to adapters and owns process lifecycle. Domain modules
//! never locate dependencies through this module.

use crate::capabilities::live::LiveService;
use crate::interfaces::http::app;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use tracing_subscriber::EnvFilter;

/// Process-level shell state shared with HTTP handlers.
///
/// Static marks are stateless (ADR-0003): a pure function of their URL. The
/// only upstream state is the live capability (ADR-0005): a bounded cache in
/// front of GitHub/npm, used by live routes alone.
#[derive(Clone)]
pub struct AppState {
    pub default_credit: bool,
    pub public_base: String,
    pub live: Arc<LiveService>,
}

impl AppState {
    /// Like [`AppState::for_tests`], with `limit` upstream loads per client
    /// per minute (abuse-budget tests).
    pub fn for_tests_with_budget(limit: u32) -> Self {
        Self {
            live: Arc::new(LiveService::for_tests_with_budget(limit)),
            ..Self::for_tests()
        }
    }

    /// Process state for in-process contract tests: no credit, a local base
    /// URL. New process fields get their test default here, once, instead of
    /// in every test file.
    ///
    /// Live routes read offline fixtures: `cargo test` never touches the
    /// network.
    pub fn for_tests() -> Self {
        Self {
            default_credit: false,
            public_base: "http://test.local".into(),
            live: Arc::new(LiveService::for_tests()),
        }
    }
}

/// Runtime configuration loaded from the environment (imperative shell).
#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub default_credit: bool,
    pub public_base: String,
}

impl Config {
    pub fn from_env() -> Result<Self, &'static str> {
        let port = std::env::var_os("PORT").unwrap_or_else(|| "8787".into());
        let port = port
            .to_str()
            .and_then(|p| p.parse().ok())
            .ok_or("invalid PORT: expected 0..65535")?;
        let host = std::env::var_os("HOST").unwrap_or_else(|| "0.0.0.0".into());
        let host = host.into_string().map_err(|_| "invalid HOST")?;
        let default_credit = std::env::var("DEFAULT_CREDIT")
            .map(|v| matches!(v.as_str(), "1" | "true" | "yes" | "on"))
            .unwrap_or(false);
        let public_base =
            std::env::var("PUBLIC_BASE_URL").unwrap_or_else(|_| format!("http://{host}:{port}"));
        Ok(Self {
            host,
            port,
            default_credit,
            public_base,
        })
    }

    pub(crate) fn state(&self) -> Result<AppState, reqwest::Error> {
        Ok(AppState {
            default_credit: self.default_credit,
            public_base: self.public_base.clone(),
            live: Arc::new(LiveService::from_env()?),
        })
    }
}

/// Print CLI help/version and exit without binding (Docker prove step).
pub fn maybe_print_cli_and_exit() -> bool {
    let mut args = std::env::args_os().skip(1);
    let Some(arg) = args.next() else { return false };
    if args.next().is_some() || !matches!(arg.to_str(), Some("--help" | "-h" | "-V" | "--version"))
    {
        eprintln!("Usage: mark [-h | --help | -V | --version]. Set HOST and PORT via env.");
        std::process::exit(2);
    }
    println!(
        "Sylphx Mark {} (rev {})\n\
         Usage: mark [-h | --help | -V | --version]\n\
         Serves README images: marks, badges, and live GitHub/npm cards.\n\
         Env: PORT HOST PUBLIC_BASE_URL DEFAULT_CREDIT RUST_LOG\n\
         LIVE_CLIENT_FETCHES_PER_MIN caps upstream loads per client (default 300).\n\
         Optional: GITHUB_TOKEN or GITHUB_TOKENS (comma-separated) raise live rate limits.",
        env!("CARGO_PKG_VERSION"),
        build_revision()
    );
    true
}

pub fn init_tracing() {
    // `RUST_LOG` wins when it is valid; otherwise fall back to the documented
    // default (`mark=info`) instead of failing or ignoring an invalid filter.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("mark=info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Bind and serve the HTTP composition root.
pub async fn serve(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    let addr: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .map_err(|_| "invalid HOST:PORT")?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let state = config.state()?;
    tracing::info!(
        "Sylphx Mark listening on {addr} (base={})",
        config.public_base
    );
    axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Drain in-flight requests on SIGTERM/SIGINT before exiting (rolling deploy).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        let mut sigint = signal(SignalKind::interrupt()).expect("install SIGINT handler");
        tokio::select! {
            _ = sigterm.recv() => {}
            _ = sigint.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutdown signal received; draining in-flight requests");
}

/// Process/build revision for liveness metadata (not product capability proof).
pub(crate) fn build_revision() -> &'static str {
    static REV: OnceLock<String> = OnceLock::new();
    REV.get_or_init(|| {
        // Runtime env wins (platform may inject after image build).
        for key in [
            "GIT_SHA",
            "SOURCE_COMMIT",
            "SYLPHX_GIT_COMMIT_SHA",
            "SYLPHX_GIT_SHA",
            "COMMIT_SHA",
        ] {
            if let Ok(v) = std::env::var(key) {
                let v = v.trim().to_string();
                if !v.is_empty() && v != "unknown" {
                    return v;
                }
            }
        }
        // Compile-time embed from build.rs (git HEAD or build-arg).
        option_env!("MARK_GIT_SHA").unwrap_or("unknown").to_string()
    })
    .as_str()
}

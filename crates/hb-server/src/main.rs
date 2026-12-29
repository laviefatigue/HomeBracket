//! The `homebracket` binary: config -> tracing -> store -> passcode bootstrap
//! -> bind -> serve, with a WAL checkpoint on graceful shutdown (spec 05:
//! startup sequence). Zero request logging: the server never records IP
//! addresses, User-Agent strings or any other identity.

use std::sync::Arc;

use hb_server::AppState;
use hb_server::config::{CliArgs, Config};
use hb_store::Store;

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("homebracket: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let cli: CliArgs = hb_server::config::parse_cli(std::env::args().skip(1))?;
    // B16: --help prints the usage text to STDOUT and exits 0 (never an error).
    if cli.show_help {
        println!("{}", CliArgs::usage_text());
        return Ok(());
    }
    let config = Config::load(cli)?;
    install_tracing();

    let db_label = if config.demo_mode {
        ":memory:".to_string()
    } else {
        config.db_path.display().to_string()
    };
    tracing::info!(
        "homebracket {} starting (bind {}, db {})",
        env!("CARGO_PKG_VERSION"),
        config.bind_addr,
        db_label
    );

    // Demo Mode ALWAYS uses an ephemeral in-memory DB and never opens, creates
    // or modifies any on-disk database, even when a path is configured.
    let store = hb_server::open_store_for_config(&config)?;
    if config.demo_mode {
        if !config.db_explicit {
            tracing::warn!("Demo Mode: ephemeral in-memory DB");
        }
        hb_server::demo::seed_demo_store(
            &store,
            config
                .admin_passcode
                .as_deref()
                .unwrap_or(hb_server::demo::DEMO_PASSCODE),
        )
        .map_err(|e| format!("failed to seed demo data: {e}"))?;
        tracing::warn!("================ HOME BRACKET DEMO MODE ================");
    } else {
        bootstrap_admin_passcode(&store, &config)?;
    }

    // Production retains its existing retention behavior; demo data is seeded cleanly.
    if !config.demo_mode {
        sweep_retentions(&store);
    }

    let state = AppState::new(Arc::new(store), config.clone());
    let router = hb_server::build_router(Arc::clone(&state));

    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .map_err(|err| format!("failed to bind {}: {err}", config.bind_addr))?;
    let base = config.qr_base_url();
    tracing::info!("join page: {base}/join");
    tracing::info!("tv page:   {base}/tv");
    tracing::info!("manager:   {base}/admin");
    if config.demo_mode {
        if config.admin_passcode.is_none() {
            tracing::warn!(
                "DEMO MODE URLs: {base}/join | {base}/tv | {base}/admin (passcode: {})",
                hb_server::demo::DEMO_PASSCODE
            );
        } else {
            tracing::warn!(
                "DEMO MODE URLs: {base}/join | {base}/tv | {base}/admin (passcode: from HB_ADMIN_PASSCODE)"
            );
        }
    }
    tracing::info!(
        "listening on http://{} (SSE caps: global {}, per event {}, per session {})",
        config.bind_addr,
        config.sse_global_max,
        config.sse_per_tournament_max,
        config.sse_per_session_max
    );

    // Hourly retention sweep alongside the server (B15).
    let sweeper = tokio::spawn({
        let store = Arc::clone(&state.store);
        async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await; // the first tick is immediate: startup sweep already ran
            loop {
                interval.tick().await;
                let store = Arc::clone(&store);
                if tokio::task::spawn_blocking(move || sweep_retentions(&store))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    });

    let served = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|err| format!("server error: {err}"));
    sweeper.abort();
    served?;

    if config.demo_mode {
        // Demo Mode has no on-disk WAL; the in-memory database is discarded.
    } else {
        // Truncate the WAL on the way out so deleted credentials never linger.
        let _ = state.store.wal_checkpoint_truncate();
    }
    tracing::info!("shutdown complete");
    Ok(())
}

/// One retention sweep; failures are logged by class only (never row contents).
fn sweep_retentions(store: &Store) {
    match store.run_retention_sweeps() {
        Ok(report) if report.anything_purged() => tracing::info!(
            "retention sweep: {} sessions, {} recovery tokens, {} regulars anonymized, {} events deleted",
            report.expired_participant_sessions + report.expired_admin_sessions,
            report.expired_recovery_tokens,
            report.regular_aliases_anonymized,
            report.tournaments_deleted
        ),
        Ok(_) => {}
        Err(err) => tracing::error!("retention sweep failed: {}", err),
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}

fn install_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .without_time()
        .try_init();
}

/// Passcode bootstrap: `HB_ADMIN_PASSCODE` wins (8..=128 printable, brief);
/// otherwise a strong random 16-character passcode is generated, hashed with
/// Argon2id into the store and printed to stdout EXACTLY ONCE.
fn bootstrap_admin_passcode(store: &Store, config: &Config) -> Result<(), String> {
    match &config.admin_passcode {
        // B9: an env passcode that differs from the stored hash (or no hash yet)
        // is rehashed and EVERY admin session is purged in the same transaction;
        // an identical one leaves the hash and the sessions untouched.
        Some(passcode) => store
            .set_admin_passcode(passcode)
            .map(|_changed| ())
            .map_err(|err| format!("could not set the organizer passcode: {err}")),
        None => {
            let stored = store
                .get_setting("admin_passcode_hash")
                .map_err(|err| err.to_string())?;
            if stored.is_some() {
                return Ok(());
            }
            let passcode = generate_passcode(16);
            store
                .set_admin_passcode(&passcode)
                .map(|_changed| ())
                .map_err(|err| format!("could not store the generated passcode: {err}"))?;
            println!("HomeBracket first run - organizer passcode: {passcode}");
            println!("(printed once; set HB_ADMIN_PASSCODE to choose your own)");
            Ok(())
        }
    }
}

/// Unbiased CSPRNG alphanumeric passcode (58 unambiguous characters).
fn generate_passcode(length: usize) -> String {
    use rand::RngCore;
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut rng = rand::rngs::OsRng;
    let mut out = String::with_capacity(length);
    while out.len() < length {
        let mut byte = [0u8; 1];
        rng.fill_bytes(&mut byte);
        let index = usize::from(byte[0] % 64);
        if let Some(&candidate) = CHARSET.get(index) {
            out.push(candidate as char);
        }
    }
    out
}

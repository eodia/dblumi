use std::{collections::HashMap, net::SocketAddr};

use dblumi_base::{ai, AppState, Config, Db};

fn log_ai_configuration(config: &Config) {
    let env: HashMap<String, String> = std::env::vars().collect();
    let legacy = ai::legacy_variables(&env);
    if !legacy.is_empty() {
        log::warn!(
            "Obsolete AI variables are ignored ({}) — configure the copilot with AI_PROVIDER, AI_API_KEY, AI_MODEL and AI_BASE_URL",
            legacy.join(", ")
        );
    }
    let s = ai::settings(config);
    if let Some(reason) = ai::disabled_reason(&s) {
        log::info!("AI copilot disabled: {reason}");
        return;
    }
    let quota = s.hourly_quota.map(|q| q.to_string()).unwrap_or_else(|| "unlimited".into());
    log::info!("AI copilot enabled: provider={} model={} baseURL={:?} hourlyQuota={quota}", s.provider.as_str(), s.model, s.base_url);
    if !s.ssl_verify {
        log::warn!("AI_PROVIDER_SSL_VERIFY=false: the AI provider TLS certificate is not verified (AI calls only)");
    }
}

/// `dblumi-server healthcheck`: the Docker HEALTHCHECK, without curl or wget
/// in the image. Exits 0 when `/api/health` answers 200 on `PORT`.
async fn healthcheck() -> i32 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let port = std::env::var("PORT").ok().and_then(|p| p.trim().parse::<u16>().ok()).unwrap_or(3000);
    let probe = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        stream
            .write_all(b"GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .ok()?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head).await.ok()?;
        Some(head.starts_with(b"HTTP/1.1 200"))
    };
    match tokio::time::timeout(std::time::Duration::from_secs(4), probe).await {
        Ok(Some(true)) => 0,
        _ => 1,
    }
}

/// `.env` in the working directory, as `node --env-file` did in development:
/// `KEY=value` lines, `#` comments, optional quotes; variables already set win.
fn load_env_file() {
    let Ok(text) = std::fs::read_to_string(".env") else { return };
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        let value = value.trim();
        let value = match value.chars().next() {
            Some(q @ ('"' | '\'' | '`')) => match value[1..].find(q) {
                Some(end) => {
                    let inner = &value[1..1 + end];
                    if q == '"' { inner.replace("\\n", "\n") } else { inner.to_string() }
                }
                None => value.to_string(),
            },
            _ => value.split(" #").next().unwrap_or("").trim_end().to_string(),
        };
        if !key.is_empty() && std::env::var_os(key).is_none() {
            std::env::set_var(key, value);
        }
    }
}

/// `dblumi-server import-sqlite [path]`: copies the SQLite catalog (`path`,
/// `DATABASE_PATH` by default) into the empty PostgreSQL one of `DATABASE_URL`.
fn import_sqlite(config: &Config, path: Option<String>) -> i32 {
    if config.database_url.is_none() {
        log::error!("import-sqlite: set DATABASE_URL to the PostgreSQL catalog to fill");
        return 1;
    }
    let path = path.unwrap_or_else(|| config.database_path.clone());
    if !std::path::Path::new(&path).is_file() {
        log::error!("import-sqlite: no SQLite catalog at {path}");
        return 1;
    }
    let result = Db::open(&path).and_then(|source| Db::connect(config)?.import_sqlite(&source));
    match result {
        Ok(copied) => {
            for (table, rows) in copied {
                log::info!("{table}: {rows} rows");
            }
            log::info!("SQLite catalog imported into PostgreSQL");
            0
        }
        Err(e) => {
            log::error!("import-sqlite: {e}");
            1
        }
    }
}

#[tokio::main]
async fn main() {
    // SSH_ASKPASS of the SSH tunnels (see dblumi_engine::tunnel): ssh runs this
    // binary to read a password or a key passphrase, handed over in this variable.
    if let Some(secret) = std::env::var_os("DBLUMI_ASKPASS_SECRET") {
        println!("{}", secret.to_string_lossy());
        std::process::exit(0);
    }
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        std::process::exit(healthcheck().await);
    }
    load_env_file();
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(errors) => {
            eprintln!("❌ Invalid environment configuration:");
            for e in errors {
                eprintln!("  {e}");
            }
            std::process::exit(1);
        }
    };

    let level = if config.log_level == "fatal" { "error" } else { config.log_level.as_str() };
    dblumi_server::logger::init(level);

    if std::env::args().nth(1).as_deref() == Some("import-sqlite") {
        std::process::exit(import_sqlite(&config, std::env::args().nth(2)));
    }

    let db = Db::connect(&config).unwrap_or_else(|e| {
        log::error!("Fatal startup error: {e}");
        std::process::exit(1);
    });
    log::info!("Running database migrations…");
    if let Err(e) = db.migrate() {
        log::error!("Fatal startup error: migrations: {e}");
        std::process::exit(1);
    }
    log::info!("Migrations complete");
    log_ai_configuration(&config);

    let port = config.port;
    let base_url = config.base_url.clone();


    let state = AppState::new(config, db);
    let tasks_worker = dblumi_tasks::start(state.clone());
    let app = dblumi_server::router(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap_or_else(|e| {
        log::error!("Fatal startup error: cannot listen on {addr}: {e}");
        std::process::exit(1);
    });
    log::info!("🚀 dblumi server listening on port {port} ({base_url})");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server");
    tasks_worker.stop().await;
    dblumi_engine::release_all().await;
}

/// Ctrl-C, or SIGTERM from `docker stop`.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    log::info!("Shutting down…");
}

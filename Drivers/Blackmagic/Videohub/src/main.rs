mod config;
mod device;
mod health;
mod log;
mod model;
mod net;
mod panel;
mod session;
mod wire;

use config::Config;
use device::Device;
use health::Health;
use log::{Level::*, Log};
use serde_json::json;
use std::{fs::OpenOptions, process::ExitCode, time::Duration};
use tokio::{
    net::TcpListener,
    time::{Instant, sleep},
};
use uuid::Uuid;

async fn supervise(config: &Config, health: &Health, log: Log) {
    let mut retry = net::Retry::default();
    loop {
        let (event, reason, log) = match Device::open(&config.host, config.port).await {
            Ok((device, reader)) => {
                let connected_at = Instant::now();
                let log = Log {
                    device: Some(Uuid::new_v4()),
                    ..log
                };
                log.event(Info,"videohub.synchronized",||{
                    let state = device.state.borrow();
                    json!({"inputs":state.inputs.len(),"outputs":state.outputs.len(),"parameters":state.catalog.len()})
                });
                health.device.set(Some(true));
                let reason = tokio::select! {
                    result = device.monitor(reader,log) => result.unwrap_err(),
                    result = device.heartbeat(log) => result.unwrap_err(),
                    _ = device.retired.cancelled() => "unconfirmed device command",
                    () = session::backend(config, &device, health, log) => unreachable!(),
                };
                health.backend.set(false);
                if connected_at.elapsed() >= Duration::from_secs(30) {
                    retry = Default::default();
                }
                ("videohub.session_lost", reason, log)
            }
            Err(reason) => ("videohub.connection_failed", reason, log),
        };
        health.device.set(Some(false));
        let (attempt, delay) = retry.next();
        log.retry(event, attempt, reason, delay);
        sleep(delay).await;
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

async fn run() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["healthcheck"] {
        return health::probe().await;
    }
    if args == ["--version"] {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if !args.is_empty() && args != ["--lock"] {
        return Err("unknown command");
    }
    let config = Config::load(|k| std::env::var(k).ok())?;
    let log = Log {
        level: config.level,
        node: Some(config.node),
        ..Log::default()
    };
    let _lock = if args == ["--lock"] {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(format!("/locks/{}.lock", config.node))
            .map_err(|_| "cannot open UUID lock")?;
        file.try_lock().map_err(|_| "UUID lock unavailable")?;
        Some(file)
    } else {
        None
    };
    let listener = TcpListener::bind(("0.0.0.0", 8080))
        .await
        .map_err(|_| "cannot bind health listener")?;
    let health = Health::default();
    log.event(
        Info,
        "driver.started",
        || json!({"device_port":config.port}),
    );
    tokio::select! {
        () = supervise(&config,&health,log) => unreachable!(),
        result = health.serve(listener) => result?,
        () = shutdown() => log.event(Info,"driver.stopping",||json!({})),
    }
    log.event(Info, "driver.stopped", || json!({}));
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let status = match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            Log::default().event(Error, "driver.startup_failed", || json!({"reason":reason}));
            ExitCode::FAILURE
        }
    };
    Log::flush().await;
    status
}

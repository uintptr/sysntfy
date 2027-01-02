//! Server for sysntfy. It understands the requests of ntfy that our apps and scripts need.

mod actions;
mod api;
mod apns;
mod config;
mod devices;
mod documentation;
mod error;
mod event;
mod http;
mod hub;
mod icons;
mod publish;
mod question;
mod request;
mod store;
mod times;
mod upstream;
mod web;
mod welcome;

use std::{
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, mpsc::sync_channel},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use build_info::VERSION;
use clap::{Parser, Subcommand};
use signal_hook::{consts::TERM_SIGNALS, iterator::Signals};
use tracing_subscriber::filter::LevelFilter;

use crate::{
    api::Api,
    config::Config,
    devices::Devices,
    documentation::Documentation,
    hub::{Hub, Outlets},
    icons::Icons,
    store::Store,
};

/// How many events can wait for a way to phones.
const OUTLET_LIMIT: usize = 10_000;
/// How long notifications that are waiting can take when the server stops.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Server for sysntfy that understands the requests of ntfy.
#[derive(Debug, Parser)]
#[command(version = VERSION)]
struct Arguments {
    /// File with the settings
    #[arg(short, long, default_value = "/etc/ntfy/server.yml", global = true)]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the server, which also happens without this. It is for those who come from ntfy
    Serve,
}

/// Start the threads that send notifications to phones.
fn start_outlets(
    config: &Config,
    devices: Option<&Arc<Devices>>,
) -> anyhow::Result<(Outlets, Vec<JoinHandle<()>>)> {
    let mut outlets = Outlets::default();
    let mut threads = Vec::new();
    if let (Some(settings), Some(devices)) = (&config.apns, devices) {
        let (queue, events) = sync_channel(OUTLET_LIMIT);
        let client = apns::Client::new(settings.clone())?;
        let base_url = config.base_url.clone();
        threads.push(apns::start(client, Arc::clone(devices), base_url, events)?);
        outlets.phones = Some(queue);
    }
    if let Some(upstream) = &config.upstream {
        let (queue, messages) = sync_channel(OUTLET_LIMIT);
        threads.push(upstream::start(
            upstream.clone(),
            config.base_url.clone(),
            messages,
        )?);
        outlets.upstream = Some(queue);
    }
    Ok((outlets, threads))
}

/// Do what has to be done from time to time, forever.
fn run_clock(hub: &Hub) {
    for second in 0..=u64::MAX {
        let mut results = vec![hub.send_due()];
        if second.is_multiple_of(60) {
            results.push(hub.delete_expired());
        }
        for error in results.into_iter().filter_map(Result::err) {
            tracing::error!(%error, "cannot look for messages that are due or too old");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn run(config: &Config) -> anyhow::Result<()> {
    for name in &config.unknown {
        tracing::warn!("the setting {name} does nothing in this server");
    }
    let store = Store::open(&config.messages)
        .with_context(|| format!("cannot open {}", config.messages.display()))?;
    let devices = config
        .devices
        .as_ref()
        .map(|file| Devices::open(file).with_context(|| format!("cannot open {}", file.display())))
        .transpose()?
        .map(Arc::new);
    if let Some(devices) = &devices {
        ensure!(
            !devices.has_logins()?,
            "auth-file has users or access rules, but this server has no logins: everyone could read \
             everything"
        );
    }
    let icons = config
        .icons
        .as_ref()
        .map(|folder| {
            Icons::open(folder, &config.base_url)
                .with_context(|| format!("cannot create {}", folder.display()))
        })
        .transpose()?;
    // Before anything else waits for it, since signals during the start would be lost.
    let mut signals = Signals::new(TERM_SIGNALS)?;
    let (outlets, threads) = start_outlets(config, devices.as_ref())?;
    let hub = Arc::new(Hub::new(store, config.keep, outlets)?);
    let listener = TcpListener::bind(config.listen.as_slice())
        .context("cannot listen on the address in listen-http")?;
    tracing::info!(
        "Listening on {}, sysntfy {VERSION}, iPhones {}, upstream {}",
        listener.local_addr()?,
        if config.apns.is_some() { "on" } else { "off" },
        if config.upstream.is_some() {
            "on"
        } else {
            "off"
        },
    );
    let phones = devices.filter(|_| config.apns.is_some());
    let documentation = Documentation::new(&config.base_url)?;
    let api = Arc::new(Api::new(
        Arc::clone(&hub),
        phones,
        icons,
        documentation,
        config.feed,
    ));
    thread::spawn(move || http::serve(&listener, &api));
    let clock = Arc::clone(&hub);
    thread::spawn(move || run_clock(&clock));

    signals.forever().next();
    tracing::info!("Stopping");
    hub.close_outlets();
    let start = Instant::now();
    while !threads.iter().all(JoinHandle::is_finished) {
        if start.elapsed() > STOP_TIMEOUT {
            tracing::warn!("some notifications were not sent");
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    // The other threads end together with this one.
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let arguments = Arguments::parse();
    let config = Config::load(&arguments.config)?;
    let level: LevelFilter = config
        .log_level
        .parse()
        .with_context(|| format!("log-level cannot be '{}'", config.log_level))?;
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .with_ansi(false)
        .init();
    run(&config)
}

//! Spoken incident statements: record, transcribe on the CPU, correct, sign and seal.

mod audio;
mod backup;
mod engine;
#[cfg(feature = "search")]
mod index;
mod ledger;
mod live;
mod models;
mod notify;
mod pages;
mod people;
mod process;
mod search;
mod server;
mod store;
mod text;
mod worker;

use anyhow::{Context, Result, bail};
use backup::Backup;
use clap::{Args, Parser, Subcommand};
use engine::Engine;
use live::Live;
use models::Model;
use people::People;
use search::Search;
use server::{Access, App};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::{Statement, Store, make_folder, random_hex, replace_safely};
use text::Flagger;
use vesdb_store::StoreError;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the server
    Serve(Serve),
    /// Download models: nano and accurate for speech, tiny for the preview, and search
    Download {
        #[arg(required = true, value_parser = ["nano", "accurate", "tiny", "search"])]
        names: Vec<String>,
        #[arg(long, default_value = "models", env = "VOICE_NOTE_MODELS")]
        models: PathBuf,
    },
    /// Transcribe a WAV file and measure the speed
    Benchmark {
        wav: PathBuf,
        #[command(flatten)]
        speech: SpeechArgs,
    },
    /// Check the log, its signatures and every file
    Verify {
        #[command(flatten)]
        data: DataArgs,
        /// Also compare the log with roots that were copied before, such as roots.txt
        #[arg(long)]
        roots: Option<PathBuf>,
    },
    /// Accuracy so far, from the corrections people made
    Metrics {
        #[command(flatten)]
        data: DataArgs,
        #[arg(long)]
        terms: Option<PathBuf>,
    },
    /// Delete the content of old statements. The log still verifies
    Purge {
        #[command(flatten)]
        data: DataArgs,
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        days: u64,
    },
    /// Copy the evidence to another place, now. An empty folder becomes the backup folder
    Backup {
        #[command(flatten)]
        data: DataArgs,
        #[arg(long, env = "VOICE_NOTE_BACKUP")]
        to: PathBuf,
    },
    /// Make the data folder again from a backup, and check it
    Restore {
        #[command(flatten)]
        data: DataArgs,
        #[arg(long, env = "VOICE_NOTE_BACKUP")]
        from: PathBuf,
    },
    /// Show the access code, to add the first manager and for programs
    Code(DataArgs),
    /// Give someone a new password for one login, such as a manager who forgot theirs
    Password {
        #[command(flatten)]
        data: DataArgs,
        login: String,
    },
    /// The search process, started by the server
    #[cfg(feature = "search")]
    #[command(hide = true)]
    Index {
        #[arg(long)]
        models: PathBuf,
        #[arg(long)]
        folder: PathBuf,
    },
    /// The process of the preview, started by the server
    #[command(hide = true)]
    Live {
        #[arg(long)]
        models: PathBuf,
        #[arg(long)]
        model: String,
        #[arg(long)]
        threads: u16,
    },
    /// The speech engine's own process, started by the server
    #[command(hide = true)]
    Worker {
        #[arg(long)]
        models: PathBuf,
        #[arg(long)]
        model: String,
        #[arg(long)]
        threads: u16,
    },
}

#[derive(Args)]
struct DataArgs {
    /// Where statements are kept
    #[arg(long, default_value = "statements", env = "VOICE_NOTE_DATA")]
    data: PathBuf,
}

#[derive(Args)]
struct SpeechArgs {
    #[arg(long, default_value = "models", env = "VOICE_NOTE_MODELS")]
    models: PathBuf,
    /// Model used unless the tablet chooses another: nano, accurate, demo
    #[arg(long, default_value = "nano", value_parser = known_model, env = "VOICE_NOTE_MODEL")]
    model: &'static Model,
    /// CPU cores for speech
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u16).range(1..=256), env = "VOICE_NOTE_THREADS")]
    threads: u16,
    /// Give up on a recording after this many seconds...
    #[arg(long, default_value_t = 60, env = "VOICE_NOTE_BASE_TIMEOUT")]
    base_timeout: u64,
    /// ...plus this many times its length
    #[arg(long, default_value_t = 10.0, value_parser = positive, env = "VOICE_NOTE_TIMEOUT_FACTOR")]
    timeout_factor: f64,
    /// Free the model's memory after this many minutes without work. 0 keeps it
    #[arg(long, default_value_t = 10, env = "VOICE_NOTE_IDLE_MINUTES")]
    idle_minutes: u64,
}

#[derive(Args)]
struct Serve {
    #[command(flatten)]
    speech: SpeechArgs,
    #[command(flatten)]
    data: DataArgs,
    /// Address and port. Other devices need --cert and --key
    #[arg(long, default_value = "127.0.0.1:8080", env = "VOICE_NOTE_LISTEN")]
    listen: SocketAddr,
    /// TLS certificate chain, in PEM form
    #[arg(long, requires = "key", env = "VOICE_NOTE_CERT")]
    cert: Option<PathBuf>,
    #[arg(long, requires = "cert", env = "VOICE_NOTE_KEY")]
    key: Option<PathBuf>,
    /// File with the site's own names, such as 'equipment: iron roughneck'
    #[arg(long, env = "VOICE_NOTE_TERMS")]
    terms: Option<PathBuf>,
    /// Every day, delete the content of statements older than this many days
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..), env = "VOICE_NOTE_RETENTION_DAYS")]
    retention_days: Option<u64>,
    /// Keep a copy of the evidence in this folder. Prepare it with: voice-note backup
    #[arg(long, env = "VOICE_NOTE_BACKUP")]
    backup: Option<PathBuf>,
    /// Ask for a login on this computer too. Other devices always need one
    #[arg(long)]
    login: bool,
}

fn known_model(id: &str) -> Result<&'static Model, String> {
    models::find(id).ok_or_else(|| "use nano, accurate, tiny or demo".into())
}

fn positive(s: &str) -> Result<f64, String> {
    s.parse()
        .ok()
        .filter(|v| (0.1..=1000.0).contains(v))
        .ok_or("use a number from 0.1 to 1000".into())
}

impl SpeechArgs {
    /// Stop with advice if the model is not there.
    fn check(&self) -> Result<()> {
        if !self.model.installed(&self.models) {
            bail!(
                "the model is not in {}. Run: voice-note download {} --models {}",
                self.models.display(),
                self.model.id,
                self.models.display()
            );
        }
        Ok(())
    }

    /// The preview, if its model is there.
    fn live(&self, idle: Option<Duration>) -> Option<Arc<Live>> {
        let model = if self.model.id == models::DEMO.id {
            self.model
        } else {
            models::find("tiny").filter(|m| cfg!(feature = "live") && m.installed(&self.models))?
        };
        Some(Live::new(self.models.clone(), model.id, self.threads, idle))
    }

    fn engine(&self) -> Arc<Engine> {
        Engine::new(engine::Config {
            models: self.models.clone(),
            threads: self.threads,
            base_timeout: Duration::from_secs(self.base_timeout),
            timeout_factor: self.timeout_factor,
            idle: (self.idle_minutes > 0).then(|| Duration::from_secs(self.idle_minutes * 60)),
            ..Default::default()
        })
    }
}

/// Accuracy for each model.
fn metrics(store: &Store, flagger: &Flagger) -> serde_json::Value {
    let mut groups: BTreeMap<String, Vec<Statement>> = BTreeMap::new();
    for entry in store.sealed() {
        if let Ok(s) = store.load(&entry.id)
            && s.record.model != models::DEMO.id
        {
            groups.entry(s.record.model.clone()).or_default().push(s);
        }
    }
    let measured: BTreeMap<String, text::Metrics> = groups
        .into_iter()
        .map(|(name, list)| {
            let pairs = list.iter().flat_map(|s| {
                let notes = s.notes.iter();
                std::iter::once((s.raw.as_str(), s.corrected.as_str()))
                    .chain(notes.map(|n| (n.raw.as_str(), n.corrected.as_str())))
            });
            (name, flagger.measure(pairs))
        })
        .collect();
    serde_json::to_value(measured).expect("plain data")
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Serve(args) => serve(args),
        Command::Download { names, models } => {
            for name in &names {
                if let Some(model) = models::find(name) {
                    model.download(&models)?;
                } else {
                    for file in &models::SEARCH {
                        file.download(&models)?;
                    }
                }
            }
            println!("Ready in {}", models.display());
            Ok(())
        }
        Command::Benchmark { wav, speech } => benchmark(&wav, &speech),
        Command::Verify { data, roots } => {
            let store = Store::read(&data.data)?;
            let mut problems = store.verify();
            if let Some(path) = roots {
                let roots = std::fs::read_to_string(&path)
                    .with_context(|| format!("can't read {}", path.display()))?;
                problems.extend(store.check_roots(&roots));
            }
            if !problems.is_empty() {
                bail!("evidence check failed\n{}", problems.join("\n"));
            }
            let (size, root) = store.head();
            println!("OK, {size} events. Root: {root}");
            Ok(())
        }
        Command::Metrics { data, terms } => {
            let m = metrics(&Store::read(&data.data)?, &Flagger::new(terms.as_deref())?);
            println!("{}", serde_json::to_string_pretty(&m)?);
            Ok(())
        }
        Command::Purge { data, days } => {
            let store = match Store::open(&data.data) {
                Err(e) if matches!(e.downcast_ref(), Some(StoreError::Locked)) => {
                    bail!("the server is running. Stop it first, or set VOICE_NOTE_RETENTION_DAYS")
                }
                other => other?,
            };
            let n = store.purge(Some(days))?;
            println!("Deleted the content of {n} statements");
            Ok(())
        }
        Command::Backup { data, to } => {
            let store = Store::read(&data.data)?;
            backup::start(&store, &data.data, &to)?;
            let size = backup::run(&store, &to)?;
            println!("Copied {size} events and their files to {}", to.display());
            Ok(())
        }
        Command::Restore { data, from } => {
            let (size, root) = backup::restore(&from, &data.data)?;
            println!("OK, {size} events. Root: {root}");
            Ok(())
        }
        Command::Code(a) => {
            println!("{}", access_code(&a.data)?);
            Ok(())
        }
        Command::Password { data, login } => {
            println!("{}", People::new(&data.data).reset(&login)?);
            println!("Works for one login, which asks for a new password");
            Ok(())
        }
        #[cfg(feature = "search")]
        Command::Index { models, folder } => index::run(&models, &folder),
        Command::Worker {
            models,
            model,
            threads,
        } => worker::run(&models, &model, threads),
        Command::Live {
            models,
            model,
            threads,
        } => live::run(&models, &model, threads),
    }
}

fn benchmark(wav: &Path, speech: &SpeechArgs) -> Result<()> {
    let seconds = audio::check_wav(&std::fs::read(wav).context("can't read the recording")?)?;
    speech.check()?;
    let engine = speech.engine();
    engine.transcribe(speech.model, wav, seconds)?;
    let start = Instant::now();
    let t = engine.transcribe(speech.model, wav, seconds)?;
    let took = start.elapsed().as_secs_f64();
    println!("{}", t.text);
    for notice in t.notices {
        println!("Note: {notice}");
    }
    println!(
        "{seconds:.1} s of audio in {took:.1} s ({:.1} times real time)",
        seconds / took
    );
    drop(engine);
    #[cfg(unix)]
    {
        // SAFETY: getrusage only fills the zeroed struct it is given.
        let peak = unsafe {
            let mut u: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_CHILDREN, &mut u);
            u.ru_maxrss as f64
        };
        let unit = if cfg!(target_os = "macos") { 1e9 } else { 1e6 };
        println!("Peak memory of the speech engine: {:.2} GB", peak / unit);
    }
    Ok(())
}

/// The access code is kept in a file, so that it stays the same.
fn access_code(data: &Path) -> Result<String> {
    let path = data.join("access");
    // Before there were logins, everyone had the code, and a second line held a session.
    // Now it can make a manager, so that one must not work any more
    if let Ok(t) = std::fs::read_to_string(&path)
        && let [code] = t.lines().collect::<Vec<_>>()[..]
        && code.len() >= 10
    {
        return Ok(code.into());
    }
    make_folder(data)?;
    let code = random_hex(5);
    replace_safely(&path, format!("{code}\n").as_bytes())
        .with_context(|| format!("can't write {}", path.display()))?;
    Ok(code)
}

fn serve(args: Serve) -> Result<()> {
    let local = args.listen.ip().is_loopback();
    if !local && args.cert.is_none() {
        bail!(
            "to open this to other devices, pass --cert and --key. Browsers block the \
             microphone without HTTPS, and statements must not cross the network in clear"
        );
    }
    if !args.speech.model.statements {
        bail!("the model tiny makes too many mistakes for statements. Use nano or accurate");
    }
    args.speech.check()?;
    let idle = args.speech.idle_minutes;
    let idle = (idle > 0).then(|| Duration::from_secs(idle * 60));
    let app = Arc::new(App::new(
        Search::new(args.speech.models.clone(), &args.data.data, idle),
        args.speech.engine(),
        args.speech.live(idle),
        Store::open(&args.data.data)?,
        Flagger::new(args.terms.as_deref())?,
        args.speech.models.clone(),
        args.speech.model,
        if local && !args.login {
            None
        } else {
            Some(Access {
                people: People::new(&args.data.data),
                code: access_code(&args.data.data)?,
            })
        },
        args.backup.map(Backup::new),
    ));
    let copies = app.clone();
    std::thread::spawn(move || {
        while let Some(backup) = &copies.backup {
            backup.keep_up(&copies.store);
            std::thread::sleep(backup::LOOK);
        }
    });
    let listener = std::net::TcpListener::bind(args.listen)
        .with_context(|| format!("can't use {}", args.listen))?;
    listener.set_nonblocking(true)?;
    let index = app.clone();
    std::thread::spawn(move || index.search.keep_up(&index.store));
    let days = args.retention_days;
    let checks = app.clone();
    std::thread::spawn(move || {
        loop {
            match checks.store.purge(days) {
                Ok(0) => {}
                Ok(n) => {
                    println!("Deleted the content of {n} statements after {days:?} days");
                    checks.search.wake();
                }
                Err(e) => eprintln!("Can't delete old statements: {e:#}"),
            }
            checks.check_all();
            std::thread::sleep(Duration::from_secs(24 * 3600));
        }
    });
    tokio::runtime::Runtime::new()?.block_on(run(app, listener, args.cert.zip(args.key)))
}

async fn run(
    app: Arc<App>,
    listener: std::net::TcpListener,
    tls: Option<(PathBuf, PathBuf)>,
) -> Result<()> {
    let scheme = if tls.is_some() { "https" } else { "http" };
    let first = match &app.access {
        Some(access) if access.people.needs_manager()? => {
            "\nAdd the first manager in the browser. For the code, run: voice-note code"
        }
        _ => "",
    };
    println!(
        "Open {scheme}://{} (model: {}){first}",
        listener.local_addr()?,
        app.model.id
    );
    let handle = axum_server::Handle::new();
    tokio::spawn(stop_on_signal(handle.clone()));
    tokio::spawn(sign_of_life(app.clone()));
    let service = server::router(app).into_make_service();
    match tls {
        Some((cert, key)) => {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
            let config = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
                .await
                .context("can't use the certificate or its key")?;
            notify::send("READY=1");
            axum_server::from_tcp_rustls(listener, config)
                .handle(handle)
                .serve(service)
                .await?;
        }
        None => {
            notify::send("READY=1");
            axum_server::from_tcp(listener)
                .handle(handle)
                .serve(service)
                .await?;
        }
    }
    // Work that still runs, such as a transcription, would hold up the exit
    std::process::exit(0);
}

async fn stop_on_signal(handle: axum_server::Handle) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("signals work");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    notify::send("STOPPING=1");
    handle.graceful_shutdown(Some(Duration::from_secs(5)));
}

/// Tell systemd that the server works, but only after checking that it can still run
/// tasks and reach its data. If this stops, systemd restarts the server.
async fn sign_of_life(app: Arc<App>) {
    let Some(interval) = notify::interval() else {
        return;
    };
    loop {
        let app = app.clone();
        let check = tokio::task::spawn_blocking(move || app.store.head());
        if let Ok(Ok(_)) = tokio::time::timeout(interval, check).await {
            notify::send("WATCHDOG=1");
        }
        tokio::time::sleep(interval / 2).await;
    }
}

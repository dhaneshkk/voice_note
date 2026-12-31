//! Words on the page while someone still speaks, from the small model `tiny`.
//!
//! This is only a preview. It has its own process and its own lock, so it can't delay or
//! harm the recording or the model that writes the statement, and nothing here is stored.

use crate::audio::{MAX_SECONDS, RATE, user};
use crate::process::{Lost, Process, answer, requests};
use crate::worker::DEMO_TEXT;
use anyhow::{Result, bail};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// Recordings that can have a preview at the same time.
const MOST: usize = 3;
/// A preview that gets no sound for this long is over: the page was closed.
const SILENT: Duration = Duration::from_secs(30);
/// Longest piece of sound in one request, in bytes.
const PIECE: usize = 30 * RATE * 2;
const LOAD: Duration = Duration::from_secs(60);
const HEAR: Duration = Duration::from_secs(20);

#[derive(Serialize, Deserialize)]
struct Piece {
    key: String,
    /// Samples of this recording that came before.
    at: usize,
    last: bool,
    /// 16-bit samples, in base64.
    pcm: String,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Ready,
    /// Everything heard so far.
    Text(String),
    Refused(String),
    Failed(String),
}

pub struct Live {
    models: PathBuf,
    model: &'static str,
    threads: u16,
    slot: Mutex<Option<Process<Answer>>>,
    failures: AtomicU64,
}

impl Live {
    pub fn new(
        models: PathBuf,
        model: &'static str,
        threads: u16,
        idle: Option<Duration>,
    ) -> Arc<Self> {
        let live = Arc::new(Self {
            models,
            model,
            threads,
            slot: Mutex::new(None),
            failures: AtomicU64::new(0),
        });
        if let Some(idle) = idle {
            let weak = Arc::downgrade(&live);
            std::thread::spawn(move || stop_when_idle(&weak, idle));
        }
        live
    }

    /// Previews that crashed or hung since the start.
    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::Relaxed)
    }

    fn slot(&self) -> MutexGuard<'_, Option<Process<Answer>>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next piece of the recording `key`, after `at` samples. Returns all the words so
    /// far. There is no second try: the page goes on without a preview.
    pub fn hear(&self, key: String, at: usize, last: bool, pcm: &[u8]) -> Result<String> {
        if pcm.len() > PIECE || !pcm.len().is_multiple_of(2) {
            user("This is not a piece of sound.")?;
        }
        let piece = Piece {
            key,
            at,
            last,
            pcm: BASE64_STANDARD.encode(pcm),
        };
        let mut slot = self.slot();
        let mut process = match slot.take() {
            Some(p) => p,
            None => self.start().inspect_err(|_| self.failed())?,
        };
        match process.ask(&piece, HEAR) {
            Ok(answer) => {
                *slot = Some(process);
                match answer {
                    Answer::Text(text) => Ok(text),
                    Answer::Refused(message) => Ok(user(message)?),
                    Answer::Failed(message) => bail!(message),
                    Answer::Ready => bail!("the preview is confused"),
                }
            }
            Err(lost) => {
                self.failed();
                bail!("the preview {}", how(&lost))
            }
        }
    }

    fn failed(&self) {
        self.failures.fetch_add(1, Ordering::Relaxed);
    }

    fn start(&self) -> Result<Process<Answer>> {
        let threads = self.threads.to_string();
        let mut process = Process::start(&[
            "live".as_ref(),
            "--models".as_ref(),
            self.models.as_ref(),
            "--model".as_ref(),
            self.model.as_ref(),
            "--threads".as_ref(),
            threads.as_ref(),
        ])?;
        match process.wait(LOAD) {
            Ok(Answer::Ready) => Ok(process),
            Ok(Answer::Failed(message)) => bail!(message),
            Ok(_) => bail!("the preview is confused"),
            Err(lost) => bail!("the preview, while loading, {}", how(&lost)),
        }
    }
}

fn how(lost: &Lost) -> String {
    match lost {
        Lost::TooSlow(t) => format!("did not answer in {} s", t.as_secs()),
        Lost::Crashed(how) => format!("stopped ({how})"),
    }
}

fn stop_when_idle(live: &Weak<Live>, idle: Duration) {
    loop {
        std::thread::sleep((idle / 4).clamp(Duration::from_millis(50), Duration::from_secs(30)));
        let Some(live) = live.upgrade() else {
            return;
        };
        if let Ok(mut slot) = live.slot.try_lock()
            && slot.as_ref().is_some_and(|p| p.used.elapsed() > idle)
        {
            *slot = None;
        }
    }
}

/// What turns the sound of one recording into words.
trait Listener {
    /// Returns everything heard so far.
    fn hear(&mut self, pcm: &[f32], last: bool) -> String;
}

struct Heard<'m> {
    listener: Box<dyn Listener + 'm>,
    samples: usize,
    used: Instant,
}

/// The recordings that have a preview now.
struct Listeners<'m> {
    new: Box<dyn Fn() -> Result<Box<dyn Listener + 'm>> + 'm>,
    all: HashMap<String, Heard<'m>>,
}

impl Listeners<'_> {
    /// A piece only counts if it starts exactly where the one before ended, so the words
    /// never come from sound with a hole or a repeated part. See `proofs/preview.lean`.
    fn hear(&mut self, piece: &Piece) -> Result<String> {
        self.all.retain(|_, h| h.used.elapsed() < SILENT);
        if piece.at == 0 {
            self.all.remove(&piece.key);
            if self.all.len() >= MOST {
                user("Too many tablets use the preview now.")?;
            }
            let heard = Heard {
                listener: (self.new)()?,
                samples: 0,
                used: Instant::now(),
            };
            self.all.insert(piece.key.clone(), heard);
        }
        let Some(mut heard) = self.all.remove(&piece.key) else {
            return Ok(user("The preview of this recording is over.")?);
        };
        let pcm: Vec<f32> = BASE64_STANDARD
            .decode(&piece.pcm)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();
        if piece.at != heard.samples || piece.at + pcm.len() > (MAX_SECONDS + 5) * RATE {
            user("A part of the sound is missing.")?;
        }
        heard.samples += pcm.len();
        let text = heard.listener.hear(&pcm, piece.last);
        if !piece.last {
            heard.used = Instant::now();
            self.all.insert(piece.key.clone(), heard);
        }
        Ok(text)
    }
}

/// The preview's own process.
pub fn run(models: &Path, model: &str, threads: u16) -> Result<()> {
    let requests = requests();
    let work = |new| -> Result<()> {
        answer(&Answer::Ready);
        let mut listeners = Listeners {
            new,
            all: HashMap::new(),
        };
        for line in &requests {
            answer(&match listeners.hear(&serde_json::from_str(&line)?) {
                Ok(text) => Answer::Text(text),
                Err(e) => match e.downcast::<crate::audio::UserError>() {
                    Ok(e) => Answer::Refused(e.0),
                    Err(e) => Answer::Failed(format!("{e:#}")),
                },
            });
        }
        Ok(())
    };
    if model == crate::models::DEMO.id {
        return work(Box::new(|| Ok(Box::new(Demo(0)) as Box<dyn Listener>)));
    }
    #[cfg(feature = "live")]
    {
        let models = match crate::worker::tiny::load(models, threads) {
            Ok(models) => models,
            Err(e) => {
                answer(&Answer::Failed(format!("can't load the preview: {e:#}")));
                return Err(e);
            }
        };
        work(Box::new(|| {
            Ok(Box::new(tiny::Words::new(&models)?) as Box<dyn Listener>)
        }))
    }
    #[cfg(not(feature = "live"))]
    {
        let _ = (models, threads);
        bail!("this build has no preview")
    }
}

/// Three words of the fixed text for every second.
struct Demo(usize);

impl Listener for Demo {
    fn hear(&mut self, pcm: &[f32], _: bool) -> String {
        if std::env::var("VOICE_NOTE_DEMO_FAULT").as_deref() == Ok("preview") {
            std::process::abort();
        }
        self.0 += pcm.len();
        let words = DEMO_TEXT.split_whitespace().take(self.0 * 3 / RATE);
        words.collect::<Vec<_>>().join(" ")
    }
}

#[cfg(feature = "live")]
mod tiny {
    use super::Listener;
    use crate::worker::tiny::join;
    use anyhow::{Result, anyhow};
    use tinyasr::{Event, Models, Options, Session};

    pub struct Words<'m> {
        session: Session<'m>,
        /// Will not change any more.
        done: String,
        open: String,
    }

    impl<'m> Words<'m> {
        pub fn new(models: &'m Models) -> Result<Self> {
            let options = Options {
                low_cpu: true,
                ..Default::default()
            };
            Ok(Self {
                session: Session::new(models, crate::models::LANGUAGE, options)
                    .map_err(|e| anyhow!(e))?,
                done: String::new(),
                open: String::new(),
            })
        }
    }

    impl Listener for Words<'_> {
        fn hear(&mut self, pcm: &[f32], last: bool) -> String {
            let mut events = self.session.push(pcm);
            if last {
                events.extend(self.session.finish());
            }
            for event in events {
                match event {
                    Event::Commit(words) => join(&mut self.done, &words),
                    Event::Replace(words) => {
                        self.done.clear();
                        join(&mut self.done, &words);
                    }
                    Event::Partial { open, tail } => {
                        self.open.clear();
                        join(&mut self.open, &open);
                        join(&mut self.open, &tail);
                    }
                    Event::Eou { .. } => {}
                }
            }
            if last {
                self.open.clear();
            }
            format!("{} {}", self.done, self.open).trim().to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(key: &str, at: usize, samples: usize, last: bool) -> Piece {
        Piece {
            key: key.into(),
            at,
            last,
            pcm: BASE64_STANDARD.encode(vec![0; samples * 2]),
        }
    }

    fn listeners() -> Listeners<'static> {
        Listeners {
            new: Box::new(|| Ok(Box::new(Demo(0)))),
            all: HashMap::new(),
        }
    }

    #[test]
    fn sound_must_be_complete_and_in_order() {
        let mut l = listeners();
        assert_eq!(
            l.hear(&piece("a", 0, RATE, false)).unwrap(),
            "At about 14:20"
        );
        let two = l.hear(&piece("a", RATE, RATE, false)).unwrap();
        assert_eq!(two, "At about 14:20 I was on");
        for at in [RATE, 3 * RATE] {
            let mut l = listeners();
            l.hear(&piece("a", 0, 2 * RATE, false)).unwrap();
            assert!(l.hear(&piece("a", at, RATE, false)).is_err(), "{at}");
            assert!(l.hear(&piece("a", 2 * RATE, RATE, false)).is_err());
        }
        l.hear(&piece("a", 2 * RATE, 0, true)).unwrap();
        assert!(l.all.is_empty());
        let long = (MAX_SECONDS + 6) * RATE;
        assert!(l.hear(&piece("a", 0, long, false)).is_err());
    }

    #[test]
    fn only_a_few_at_once() {
        let mut l = listeners();
        for key in ["a", "b", "c", "a"] {
            l.hear(&piece(key, 0, 1, false)).unwrap();
        }
        assert!(l.hear(&piece("d", 0, 1, false)).is_err());
        l.hear(&piece("b", 1, 1, true)).unwrap();
        l.hear(&piece("d", 0, 1, false)).unwrap();
    }
}

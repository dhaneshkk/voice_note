//! The search page, made with Topcoat. It needs no JavaScript.

use crate::audio::{UserError, user};
use crate::search::Found;
use crate::server::{App, MAX_PHOTO, marks_svg};
use crate::text::{Flag, passages};
use anyhow::Context as _;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use chrono::NaiveDate;
use std::sync::Arc;
use topcoat::context::{Cx, context};
use topcoat::router::content::multipart::Multipart;
use topcoat::router::tower::TowerService;
use topcoat::router::{BodyLimit, Router, page, query_params, route};
use topcoat::view::{BoxView, Unescaped, View, ViewExt, component, view};

pub fn service(app: Arc<App>) -> TowerService {
    let router = Router::builder()
        .with(app)
        .with(BodyLimit::max(MAX_PHOTO + 10_000))
        .page(search)
        .route(search_with_photo)
        .build();
    TowerService::new(router)
}

/// One statement on the page.
pub struct Card {
    pub id: String,
    pub speaker: String,
    pub day: String,
    pub passage: String,
    /// The recording, and where the passage starts in it.
    audio: String,
    /// The photo that was found, or that the passage is about.
    pub found: Option<usize>,
    /// The rectangles on that photo.
    marks: String,
    photos: Vec<usize>,
}

#[derive(Default)]
struct Results {
    /// What was asked, or empty before the first question.
    title: String,
    texts: Vec<Card>,
    photos: Vec<Card>,
    problem: Option<String>,
}

#[query_params(error = bad_request)]
struct Question {
    q: Option<String>,
    since: Option<String>,
    /// A photo in a sealed statement, such as `20261229-0123abcd/1`.
    like: Option<String>,
}

#[page("/search")]
async fn search(cx: &Cx) -> topcoat::Result<impl View> {
    let app: Arc<App> = context::<Arc<App>>(cx).clone();
    let asked = query_params::<Question>(cx)?;
    let q = asked.q.clone().unwrap_or_default().trim().to_string();
    let since = asked.since.clone().unwrap_or_default();
    let like = asked.like.clone();
    let results = {
        let (app, q, since) = (app.clone(), q.clone(), since.clone());
        run(move || match like {
            Some(like) => {
                let photo = sealed_photo(&app, &like)?;
                answer(&app, "Photos like this one", "", Some(&photo), None)
            }
            None if q.is_empty() => Ok(Results::default()),
            None => {
                let title = format!("Results for “{q}”");
                answer(&app, &title, &q, None, first_day(&since)?)
            }
        })
        .await
    };
    Ok(view! { whole_page(q: q, since: since, results: results) })
}

#[route(POST "/search/photo")]
async fn search_with_photo(cx: &Cx, mut form: Multipart) -> topcoat::Result<BoxView<'static>> {
    let app: Arc<App> = context::<Arc<App>>(cx).clone();
    let mut photo = Vec::new();
    while let Some(field) = form.next_field().await? {
        if field.name() == Some("photo") {
            photo = field.bytes().await?.to_vec();
        }
    }
    let results = run(move || {
        if photo.is_empty() {
            user("Choose a photo first.")?;
        }
        answer(&app, "Photos like yours", "", Some(&photo), None)
    })
    .await;
    let cx = cx.clone();
    Ok(view! { whole_page(q: String::new(), since: String::new(), results: results) }.boxed())
}

/// Search blocks, and its problems are shown on the page.
async fn run(f: impl FnOnce() -> anyhow::Result<Results> + Send + 'static) -> Results {
    let done = tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!("a task failed: {e}")));
    done.unwrap_or_else(|e| Results {
        problem: Some(match e.downcast::<UserError>() {
            Ok(e) => e.0,
            Err(e) => {
                eprintln!("Error: {e:#}");
                "Search failed on the server. Try again.".into()
            }
        }),
        ..Default::default()
    })
}

fn first_day(since: &str) -> Result<Option<i64>, UserError> {
    if since.is_empty() {
        return Ok(None);
    }
    match NaiveDate::parse_from_str(since, "%Y-%m-%d") {
        Ok(d) => Ok(d.format("%Y%m%d").to_string().parse().ok()),
        Err(_) => user("Write the date as year-month-day, such as 2026-12-29."),
    }
}

fn sealed_photo(app: &App, like: &str) -> anyhow::Result<Vec<u8>> {
    let place = like.split_once('/').and_then(|(id, n)| {
        let entry = app.store.sealed().into_iter().find(|e| e.id == id)?;
        Some(app.store.photo(&entry, n.parse().ok()?)?.0)
    });
    match place {
        Some(path) => std::fs::read(path).context("can't read a photo"),
        None => user("Unknown photo.")?,
    }
}

fn answer(
    app: &App,
    title: &str,
    text: &str,
    photo: Option<&[u8]>,
    since: Option<i64>,
) -> anyhow::Result<Results> {
    // Not installed is said once, above the form. Running the question only to
    // be told so where the answers would be puts the same sentence on the page
    // twice, and the second one reads like a failure.
    if !app.search.installed() {
        return Ok(Results::default());
    }
    let photo = photo.map(|p| BASE64_STANDARD.encode(p));
    let found = app.search.find(text, photo, since)?;
    let (texts, photos) = cards(app, &found);
    Ok(Results {
        title: title.into(),
        texts,
        photos,
        problem: None,
    })
}

/// The statements for what was found. What they show comes from the sealed files, not
/// from the index.
pub fn cards(app: &App, found: &Found) -> (Vec<Card>, Vec<Card>) {
    let texts = found
        .texts
        .iter()
        .filter_map(|t| card(app, &t.id, Some((t.start, t.end)), None));
    let mut seen = std::collections::HashSet::new();
    let photos = found
        .photos
        .iter()
        .filter(|p| seen.insert(&p.id))
        .filter_map(|p| card(app, &p.id, None, Some(p.n)))
        .take(6);
    (texts.collect(), photos.collect())
}

/// None if the statement was deleted or damaged since it was indexed.
fn card(app: &App, id: &str, at: Option<(usize, usize)>, found: Option<usize>) -> Option<Card> {
    let entry = app.store.sealed().into_iter().find(|e| e.id == id)?;
    let s = app.store.load(id).ok()?;
    let texts = s.texts();
    // Which text it is in: 0 is the statement, and then the notes
    let (part, span) = match at {
        Some((a, b)) => {
            let part = texts.iter().rposition(|(start, _)| *start <= a)?;
            let start = texts[part].0;
            (part, Some((a - start, b - start)))
        }
        // For a photo, what was said about it
        None => {
            let note = s.notes.iter().position(|n| Some(n.photo) == found);
            (note.map_or(0, |k| k + 1), None)
        }
    };
    let text = texts[part].1;
    let (start, end) = span.or_else(|| passages(text).first().copied())?;
    let passage = text.get(start..end)?;
    let (audio, found) = if part > 0 {
        let photo = s.notes[part - 1].photo;
        (format!("/note/{id}/{part}"), Some(photo))
    } else {
        // The first words may be new, so take the first one that the machine also heard
        let flag = Flag {
            start,
            end,
            kind: "",
        };
        let from = app.flagger.times(text, &[flag], &s.words);
        let from = from[0].map_or(0.0, |(ms, _)| (ms as f64 / 1000.0 - 0.7).max(0.0));
        (format!("/audio/{id}#t={from:.1}"), found)
    };
    let marks: Vec<_> = (1..)
        .zip(&s.notes)
        .filter(|(_, n)| Some(n.photo) == found)
        .map(|(k, n)| (k, n.area))
        .collect();
    Some(Card {
        id: id.into(),
        day: s.record.sealed_at.get(..10)?.into(),
        passage: passage.into(),
        audio,
        found,
        marks: marks_svg(&marks),
        photos: entry.photos(),
        speaker: s.record.speaker,
    })
}

#[component]
async fn whole_page(
    cx: &Cx,
    q: String,
    since: String,
    results: Results,
) -> topcoat::Result<impl View> {
    let app: Arc<App> = context::<Arc<App>>(cx).clone();
    let installed = app.search.installed();
    let waiting = if installed {
        tokio::task::spawn_blocking(move || app.search.waiting(&app.store)).await?
    } else {
        0
    };
    let nothing =
        !results.title.is_empty() && results.texts.is_empty() && results.photos.is_empty();
    Ok(view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8">
                <meta name="viewport" content="width=device-width">
                <title>"Search statements"</title>
                <link rel="icon" href="/icon.svg">
                <link rel="stylesheet" href="/style.css">
            </head>
            <body>
                    <div class="shell">
                        <nav class="sidebar" aria-label="Pages">
                            <div class="brand">
                                <span class="logo"><img src="/icon.svg" alt=""></span>
                                <span>"Voice Note"</span>
                            </div>
                            <a class="nav" href="/">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                                <circle cx="12" cy="12" r="9"/>
                                <path d="M12 8v8M8 12h8"/>
                                </svg>
                                "New statement"
                            </a>
                            <a class="nav" href="/#sealed">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                                <rect x="5" y="11" width="14" height="9" rx="2"/>
                                <path d="M8 11V8a4 4 0 0 1 8 0v3"/>
                                </svg>
                                "Sealed"
                            </a>
                            <a class="nav" aria-current="page" href="/search">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                                <circle cx="11" cy="11" r="7"/>
                                <path d="M16.5 16.5 21 21"/>
                                </svg>
                                "Search"
                            </a>
                        </nav>
                        <div class="content">
                            <main>
                            <h1>"Search statements"</h1>
                            if !installed {
                                <p class="note">
                                    "Search is not installed on this box. The person who runs it can add it with: voice-note download search"
                                </p>
                            }
                            <section>
                                <form action="/search" method="get">
                                    <label for="q">"What happened?"</label>
                                    <input type="text" id="q" name="q" value=(q) autocomplete="off">
                                    <p class="soft">
                                        "Describe it in your own words, or enter a tag such as GD-207. It looks in the statements and in the photos."
                                    </p>
                                    <label for="since">"Sealed on or after (optional)"</label>
                                    <input type="date" id="since" name="since" value=(since)>
                                    <p></p>
                                    <button>"Search"</button>
                                </form>
                            </section>
                            <section>
                                <form action="/search/photo" method="post" enctype="multipart/form-data">
                                    <label for="photo">"Or find photos that look like yours"</label>
                                    <input type="file" id="photo" name="photo" accept="image/jpeg,image/png" required="">
                                    <p></p>
                                    <button class="plain">"Search with this photo"</button>
                                </form>
                            </section>
                            if waiting > 0 {
                                <p class="note">
                                    (waiting) " statements are still being added to the search. Try again in a while."
                                </p>
                            }
                            if let Some(problem) = &results.problem {
                                <p class="bad" role="alert">(problem)</p>
                            }
                            if !results.title.is_empty() {
                                <h2>(results.title)</h2>
                                if nothing {
                                    <p>"Nothing was found."</p>
                                } else {
                                    <p class="soft">
                                        "Closest first. Some may not fit: listen and look before you use them."
                                    </p>
                                }
                            }
                            if !results.texts.is_empty() {
                                <h3>"Statements"</h3>
                                for c in results.texts {
                                    result(card: c)
                                }
                            }
                            if !results.photos.is_empty() {
                                <h3>"Photos"</h3>
                                for c in results.photos {
                                    result(card: c)
                                }
                            }
                            </main>
                        </div>
                    </div>
            </body>
        </html>
    })
}

#[component]
async fn result(cx: &Cx, card: Card) -> topcoat::Result<impl View> {
    let marks = Unescaped::new_unchecked(card.marks); // only numbers
    let report = format!("/report/{}", card.id);
    let link = |n: usize| format!("/photo/{}/{n}", card.id);
    let main = card
        .found
        .map(|n| (link(n), format!("/search?like={}/{n}", card.id)));
    let others: Vec<String> = card
        .photos
        .into_iter()
        .filter(|n| Some(*n) != card.found)
        .map(link)
        .collect();
    Ok(view! {
        <section class="result">
            <p class="soft">(card.day) ", " (card.speaker)</p>
            if let Some((photo, like)) = main {
                <a class="marked" href=(photo.clone())><img class="found" src=(photo) alt="Photo that was found">(marks)</a>
                <p><a href=(like)>"Find photos like this one"</a></p>
            }
            <p class="q" dir="auto">(card.passage)</p>
            <audio controls="" preload="none" src=(card.audio)></audio>
            if !others.is_empty() {
                <div class="photos">
                    for photo in others {
                        <a href=(photo.clone())><img src=(photo) alt="Photo"></a>
                    }
                </div>
            }
            <a href=(report)>"Open the whole statement"</a>
        </section>
    })
}

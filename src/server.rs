//! The web server: the tablet page, its API, and an OpenAI-compatible endpoint.

use crate::audio::{MAX_SECONDS, RATE, UserError, check_wav, user};
use crate::backup::Backup;
use crate::engine::Engine;
use crate::live::Live;
use crate::models::{self, Model};
use crate::people::{LoggedIn, People, Role, SHIFT_HOURS, Who, same};
use crate::search::Search;
use crate::store::{
    Area, DRAFT_DAYS, Entry, Reviewer, Statement, Store, Work, file_hash, random_hex,
};
use crate::text::{Flagger, icam_draft};
use anyhow::Context as _;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

const MAX_BODY: usize = (MAX_SECONDS + 5) * RATE * 2 * 3 / 2;

/// The page checks the same limit first, to give a better message.
pub const MAX_PHOTO: usize = 25_000_000;

/// Who can log in.
pub struct Access {
    pub people: People,
    /// To add the first manager, and for programs that use `/v1`.
    pub code: String,
}

/// Result of the last check that read every file.
#[derive(Default)]
struct LastCheck {
    at: Option<String>,
    problems: Vec<String>,
}

pub struct App {
    pub search: Search,
    pub engine: Arc<Engine>,
    /// None if its model is not installed.
    pub live: Option<Arc<Live>>,
    pub store: Store,
    pub flagger: Flagger,
    pub models: PathBuf,
    pub model: &'static Model,
    /// None if only this computer can connect.
    pub access: Option<Access>,
    pub backup: Option<Backup>,
    last_check: Mutex<LastCheck>,
}

type Shared = State<Arc<App>>;

enum Fail {
    User(String),
    Status(StatusCode, &'static str),
    Server(anyhow::Error),
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast::<UserError>() {
            Ok(e) => Self::User(e.0),
            Err(e) => Self::Server(e),
        }
    }
}

impl From<UserError> for Fail {
    fn from(e: UserError) -> Self {
        Self::User(e.0)
    }
}

impl Fail {
    fn parts(self) -> (StatusCode, String) {
        match self {
            Self::User(message) => (StatusCode::BAD_REQUEST, message),
            Self::Status(status, message) => (status, message.into()),
            Self::Server(e) => {
                eprintln!("Error: {e:#}");
                let message = "Something failed on the server. Nothing you recorded on this tablet \
                               is lost: try again.";
                (StatusCode::INTERNAL_SERVER_ERROR, message.into())
            }
        }
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let (status, message) = self.parts();
        (status, Json(json!({ "error": message }))).into_response()
    }
}

/// Run work that blocks: files, hashes and the speech engine.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Fail> + Send + 'static,
) -> Result<T, Fail> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(Fail::Server(anyhow::anyhow!("a task failed: {e}"))))
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        search: Search,
        engine: Arc<Engine>,
        live: Option<Arc<Live>>,
        store: Store,
        flagger: Flagger,
        models: PathBuf,
        model: &'static Model,
        access: Option<Access>,
        backup: Option<Backup>,
    ) -> Self {
        let last_check = Mutex::default();
        Self {
            search,
            engine,
            live,
            store,
            flagger,
            models,
            model,
            access,
            backup,
            last_check,
        }
    }

    /// Read and check every file. Slow with many statements.
    pub fn check_all(&self) {
        let problems = self.store.verify();
        for p in &problems {
            eprintln!("Evidence check: {p}");
        }
        *self
            .last_check
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = LastCheck {
            at: Some(Utc::now().to_rfc3339()),
            problems,
        };
    }

    /// The model with this name among `choices`, or else the usual one.
    fn choice(
        &self,
        id: Option<&str>,
        mut choices: impl Iterator<Item = &'static Model>,
    ) -> Result<&'static Model, UserError> {
        match id {
            None => Ok(self.model),
            Some(id) => match choices.find(|m| m.id == id) {
                Some(m) => Ok(m),
                None => user("That model is not installed. Reload the page."),
            },
        }
    }

    /// Models that may write statements.
    fn choices(&self) -> impl Iterator<Item = &'static Model> + '_ {
        self.installed().filter(|m| m.statements)
    }

    fn installed(&self) -> impl Iterator<Item = &'static Model> + '_ {
        let all = models::MODELS.iter().filter_map(|m| models::find(m.id));
        let demo = (self.model.id == models::DEMO.id).then_some(self.model);
        let real = all.filter(move |m| demo.is_none() && m.installed(&self.models));
        demo.into_iter().chain(real)
    }
}

pub fn router(app: Arc<App>) -> Router {
    let search = crate::pages::service(app.clone());
    let photo_limit = || DefaultBodyLimit::max(MAX_PHOTO);
    let anyone = Router::new()
        .route("/", get(page))
        .route(
            "/app.js",
            get(|| async { script(include_str!("../web/app.js")) }),
        )
        .route(
            "/live.js",
            get(|| async { script(include_str!("../web/live.js")) }),
        )
        .route("/api/live/{key}", post(live))
        .route("/logout", post(logout))
        .route("/api/setup", get(setup))
        .route("/api/drafts", get(drafts).post(new_draft))
        .route("/api/drafts/{id}", delete(discard).post(save))
        .route("/api/drafts/{id}/open", post(open_draft))
        .route("/api/drafts/{id}/seal", post(seal))
        .route(
            "/api/drafts/{id}/recordings/{n}",
            get(draft_recording).post(add_recording),
        )
        .route("/api/drafts/{id}/recordings/{n}/text", post(transcribe))
        .route(
            "/api/drafts/{id}/photos/{n}",
            get(draft_photo).post(add_photo).layer(photo_limit()),
        )
        .route("/api/statements", get(statements))
        .route("/api/check", post(check))
        .route("/report/{id}", get(report))
        .route("/audio/{id}", get(audio))
        .route("/note/{id}/{n}", get(note))
        .route("/photo/{id}/{n}", get(photo));
    let investigators = Router::new()
        .route_service("/search", search.clone())
        .route_service("/search/photo", search)
        .route("/api/verify", post(verify))
        .route("/api/metrics", get(metrics))
        .route("/v1/models", get(v1_models))
        .route("/v1/chat/completions", post(chat))
        .layer(middleware::from_fn(|r: Request, next: Next| {
            at_least(Role::Investigator, r, next)
        }));
    let managers = Router::new()
        .route(
            "/people",
            get(|| async { html(include_str!("../web/people.html").into()) }),
        )
        .route(
            "/people.js",
            get(|| async { script(include_str!("../web/people.js")) }),
        )
        .route("/api/people", get(people).post(add_person))
        .route("/api/people/{login}", post(change_person))
        .layer(middleware::from_fn(|r: Request, next: Next| {
            at_least(Role::Manager, r, next)
        }));
    anyone
        .merge(investigators)
        .merge(managers)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        // Open to anyone who can connect
        .route("/login", post(login))
        .route("/first", post(first_manager))
        .route(
            "/login.js",
            get(|| async { script(include_str!("../web/login.js")) }),
        )
        .route("/style.css", get(style))
        .route("/icon.svg", get(icon))
        .route("/healthz", get(health))
        .fallback(|| async { Fail::Status(StatusCode::NOT_FOUND, "Not found.") })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::map_response(headers))
        .with_state(app)
}

async fn headers(mut r: Response) -> Response {
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; media-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        r.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    r
}

fn header(headers: &HeaderMap, name: HeaderName) -> &str {
    let value = headers.get(name).and_then(|v| v.to_str().ok());
    value.unwrap_or("")
}

fn session(headers: &HeaderMap) -> &str {
    header(headers, header::COOKIE)
        .split(';')
        .find_map(|c| c.trim().strip_prefix("session="))
        .unwrap_or("")
}

/// Finds out who asks, and refuses requests forged by other sites.
async fn guard(State(app): Shared, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let api = request.uri().path().starts_with("/v1/");
    let who = match &app.access {
        None => Some(Who {
            login: String::new(),
            name: String::new(),
            role: Role::Manager,
        }),
        Some(access) => {
            let bearer = header(headers, header::AUTHORIZATION).strip_prefix("Bearer ");
            if api && bearer.is_some_and(|b| same(b, &access.code)) {
                Some(Who {
                    login: String::new(),
                    name: "A program".into(),
                    role: Role::Investigator,
                })
            } else {
                match access.people.who(session(headers)) {
                    Ok(who) => who,
                    Err(e) => return Fail::Server(e).into_response(),
                }
            }
        }
    };
    let Some(who) = who else {
        let page = header(headers, header::ACCEPT).contains("text/html");
        if request.method() == "GET" && (page || request.uri().path() == "/") {
            return login_page(&app);
        }
        return Fail::Status(
            StatusCode::UNAUTHORIZED,
            "You are not logged in any more. Log in again in a new tab, then press the button \
             again here.",
        )
        .into_response();
    };
    // Another site can't send either of these without asking first, which fails
    let own = headers.contains_key("x-statement")
        || header(headers, HeaderName::from_static("sec-fetch-site")) == "same-origin"
        || (api && header(headers, header::CONTENT_TYPE).starts_with("application/json"));
    if request.method() != "GET" && !own {
        return Fail::Status(StatusCode::FORBIDDEN, "Not allowed.").into_response();
    }
    request.extensions_mut().insert(who);
    next.run(request).await
}

async fn at_least(role: Role, request: Request, next: Next) -> Response {
    let who = request.extensions().get::<Who>();
    if who.is_some_and(|w| w.role >= role) {
        next.run(request).await
    } else {
        Fail::Status(StatusCode::FORBIDDEN, "Your role can't do this.").into_response()
    }
}

/// To log in, or to add the first manager.
fn login_page(app: &App) -> Response {
    match app.access.as_ref().map(|a| a.people.needs_manager()) {
        Some(Err(e)) => Fail::Server(e).into_response(),
        Some(Ok(true)) => html(include_str!("../web/first.html").into()),
        _ => html(include_str!("../web/login.html").into()),
    }
}

fn html(body: String) -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

fn script(body: &'static str) -> Response {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn style() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../web/style.css"),
    )
        .into_response()
}

async fn icon() -> Response {
    (
        [(header::CONTENT_TYPE, "image/svg+xml")],
        include_str!("../web/icon.svg"),
    )
        .into_response()
}

async fn page() -> Response {
    html(include_str!("../web/index.html").into())
}

/// Turn a login into the cookie of a session.
fn enter(token: &str) -> Response {
    let cookie = format!(
        "session={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={}",
        SHIFT_HOURS * 3600
    );
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

fn no_login<T>() -> Result<T, UserError> {
    user("This server asks for no login.")
}

async fn login(State(app): Shared, body: Bytes) -> Result<Response, Fail> {
    #[derive(Deserialize)]
    struct Login {
        login: String,
        password: String,
        new_password: Option<String>,
    }
    let l: Login = parse(&body)?;
    if l.login.len() > 100 || l.password.len() > 1000 {
        user("The login or the password is not right.")?;
    }
    blocking(move || {
        let Some(access) = &app.access else {
            return Ok(no_login()?);
        };
        let done = access
            .people
            .log_in(&l.login, &l.password, l.new_password.as_deref())?;
        Ok(match done {
            LoggedIn::Yes(token) => enter(&token),
            LoggedIn::ChangePassword => Json(json!({ "change": true })).into_response(),
        })
    })
    .await
}

async fn first_manager(State(app): Shared, body: Bytes) -> Result<Response, Fail> {
    #[derive(Deserialize)]
    struct First {
        code: String,
        login: String,
        name: String,
        password: String,
    }
    let f: First = parse(&body)?;
    blocking(move || {
        let Some(access) = &app.access else {
            return Ok(no_login()?);
        };
        let right = same(f.code.trim(), &access.code);
        // A login can't have a space, so this counts apart
        let checked = access
            .people
            .guarded("access code", || Ok(right.then_some(())));
        if checked.is_err() && !right {
            user("That access code is not right. After 5 wrong tries, wait a minute.")?;
        }
        checked?;
        access
            .people
            .add_first_manager(&f.login, &f.name, &f.password)?;
        match access.people.log_in(&f.login, &f.password, None)? {
            LoggedIn::Yes(token) => Ok(enter(&token)),
            LoggedIn::ChangePassword => Err(anyhow::anyhow!("a password was not kept").into()),
        }
    })
    .await
}

async fn logout(State(app): Shared, headers: HeaderMap) -> Result<Response, Fail> {
    blocking(move || {
        if let Some(access) = &app.access {
            access.people.log_out(session(&headers))?;
        }
        Ok(Json(json!({ "ok": true })).into_response())
    })
    .await
}

async fn people(State(app): Shared) -> Result<Json<Value>, Fail> {
    blocking(move || {
        let Some(access) = &app.access else {
            return Ok(no_login()?);
        };
        let list: Vec<Value> = access
            .people
            .list()?
            .iter()
            .map(|p| {
                json!({ "login": p.login, "name": p.name, "role": p.role, "active": p.active,
                    "temporary": p.temporary })
            })
            .collect();
        Ok(Json(json!({ "people": list })))
    })
    .await
}

async fn add_person(State(app): Shared, body: Bytes) -> Result<Json<Value>, Fail> {
    #[derive(Deserialize)]
    struct New {
        login: String,
        name: String,
        role: Role,
    }
    let n: New = parse(&body)?;
    blocking(move || {
        let Some(access) = &app.access else {
            return Ok(no_login()?);
        };
        let password = access.people.add(&n.login, &n.name, n.role, None)?;
        Ok(Json(json!({ "password": password })))
    })
    .await
}

async fn change_person(
    State(app): Shared,
    Path(login): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, Fail> {
    #[derive(Deserialize)]
    struct Change {
        role: Option<Role>,
        active: Option<bool>,
        #[serde(default)]
        reset: bool,
    }
    let c: Change = parse(&body)?;
    blocking(move || {
        let Some(access) = &app.access else {
            return Ok(no_login()?);
        };
        if c.reset {
            let password = access.people.reset(&login)?;
            return Ok(Json(json!({ "password": password })));
        }
        access.people.update(&login, c.role, c.active)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

/// For monitoring. Says nothing about the statements.
async fn health(State(app): Shared) -> Json<Value> {
    let backup = app.backup.as_ref().map_or("off", |b| match b.status() {
        (_, Some(_)) => "failed",
        (None, None) => "waiting",
        (Some(_), None) => "ok",
    });
    Json(
        json!({ "ok": true, "speech_engine_failures": app.engine.failures(),
        "preview_failures": app.live.as_ref().map_or(0, |l| l.failures()),
        "search_failures": app.search.failures(), "backup": backup }),
    )
}

async fn setup(State(app): Shared, Extension(who): Extension<Who>) -> Json<Value> {
    let choices: Vec<Value> = app
        .choices()
        .map(|m| json!({ "model": m.id, "label": m.label }))
        .collect();
    let backup = app.backup.as_ref().filter(|_| who.role == Role::Manager);
    let backup = backup.map(|b| {
        let (at, problem) = b.status();
        json!({ "at": at, "problem": problem })
    });
    Json(json!({
        "live": app.live.is_some(),
        "choices": choices, "chosen": app.model.id, "login": app.access.is_some(),
        "name": who.name, "role": who.role, "backup": backup,
    }))
}

async fn statements(
    State(app): Shared,
    Extension(who): Extension<Who>,
) -> Result<Json<Value>, Fail> {
    blocking(move || {
        let list: Vec<Value> = app
            .store
            .sealed()
            .iter()
            .filter(|e| may_read(&who, e))
            .take(200)
            .map(|e| match app.store.load(&e.id) {
                Ok(Statement { record: r, .. }) => json!({
                    "id": r.id, "speaker": r.speaker, "sealed_at": r.sealed_at, "seconds": r.seconds,
                    "photos": e.photos().len(),
                }),
                Err(_) => json!({
                    "id": e.id, "speaker": "Content damaged", "sealed_at": e.time, "seconds": 0,
                    "photos": e.photos().len(),
                }),
            })
            .collect();
        let mut problems: Vec<String> = app.store.problem().into_iter().collect();
        let last = app.last_check.lock().unwrap_or_else(PoisonError::into_inner);
        for p in &last.problems {
            if !problems.contains(p) {
                problems.push(p.clone());
            }
        }
        Ok(Json(json!({
            "statements": list, "problems": problems, "checked_at": last.at,
            "head": app.store.head().1,
        })))
    })
    .await
}

#[derive(Deserialize)]
struct Choice {
    choice: Option<String>,
}

fn parse<T: for<'a> Deserialize<'a>>(body: &[u8]) -> Result<T, UserError> {
    serde_json::from_slice(body).map_err(|_| UserError("The request is not complete.".into()))
}

#[derive(Deserialize)]
struct Writer {
    writer: String,
}

async fn drafts(State(app): Shared, Extension(who): Extension<Who>) -> Result<Json<Value>, Fail> {
    blocking(move || {
        let list: Vec<Value> = app
            .store
            .drafts(&who.login)?
            .into_iter()
            .map(|d| {
                json!({ "id": d.id, "changed": d.changed, "speaker": d.speaker,
                    "photos": d.photos })
            })
            .collect();
        Ok(Json(json!({ "drafts": list, "days": DRAFT_DAYS })))
    })
    .await
}

async fn new_draft(
    State(app): Shared,
    Extension(who): Extension<Who>,
    body: Bytes,
) -> Result<Json<Value>, Fail> {
    let w: Writer = parse(&body)?;
    blocking(move || {
        let id = app.store.create(&who.login, &w.writer)?;
        Ok(Json(json!({ "id": id })))
    })
    .await
}

/// Everything that is needed to go on with a draft.
async fn open_draft(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, Fail> {
    let w: Writer = parse(&body)?;
    blocking(move || {
        let page = app.store.open_draft(&id, &who.login, &w.writer)?;
        let text = |n| -> anyhow::Result<Value> {
            let spoken = app.store.spoken(&id, &who.login, n)?;
            Ok(spoken.map_or(
                Value::Null,
                |s| json!({ "text": s.raw, "notices": s.notices }),
            ))
        };
        let recorded = app.store.recording(&id, &who.login, 0).is_ok();
        Ok(Json(json!({
            "work": page.work, "recorded": recorded, "spoken": text(0)?,
        })))
    })
    .await
}

async fn save(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, Fail> {
    #[derive(Deserialize)]
    struct Save {
        writer: String,
        work: Work,
    }
    let s: Save = parse(&body)?;
    blocking(move || {
        app.store.save(&id, &who.login, &s.writer, s.work)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn discard(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Fail> {
    blocking(move || {
        app.store.discard(&id, &who.login)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn add_recording(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
    wav: Bytes,
) -> Result<Json<Value>, Fail> {
    blocking(move || {
        check_wav(&wav)?;
        app.store.add_recording(&id, &who.login, n, &wav)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn draft_recording(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
    headers: HeaderMap,
) -> Result<Response, Fail> {
    let data = blocking(move || {
        let path = app.store.recording(&id, &who.login, n)?;
        Ok(std::fs::read(path).context("can't read a recording")?)
    })
    .await?;
    Ok(play(data, &headers))
}

/// Write down what was said in a recording. It stays if this fails.
async fn transcribe(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
    Query(q): Query<Choice>,
) -> Result<Json<Value>, Fail> {
    blocking(move || {
        let model = app.choice(q.choice.as_deref(), app.choices())?;
        let path = app.store.recording(&id, &who.login, n)?;
        let hash = file_hash(&path).context("can't read a recording")?;
        let seconds = check_wav(&std::fs::read(&path).context("can't read a recording")?)?;
        let t = app.engine.transcribe(model, &path, seconds)?;
        let name = model.file.name.trim_end_matches(".gguf");
        app.store
            .transcribed(&id, &who.login, n, &t, seconds, (name, &hash))?;
        Ok(Json(json!({ "text": t.text, "notices": t.notices })))
    })
    .await
}

/// The words so far of a recording that still goes on. Nothing is kept.
async fn live(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(key): Path<String>,
    Query(q): Query<Piece>,
    pcm: Bytes,
) -> Result<Json<Value>, Fail> {
    if key.len() > 40 || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
        user("This is not a recording.")?;
    }
    let Some(live) = app.live.clone() else {
        return Err(UserError("The preview is not installed.".into()).into());
    };
    blocking(move || {
        // Nobody can add to the sound of someone else
        let key = format!("{key} {}", who.login);
        Ok(Json(json!({ "text": live.hear(key, q.at, q.last, &pcm)? })))
    })
    .await
}

#[derive(Deserialize)]
struct Piece {
    at: usize,
    last: bool,
}

async fn seal(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, Fail> {
    #[derive(Deserialize)]
    struct Seal {
        writer: String,
        work: Work,
        checked: bool,
        /// Only used if there are no logins.
        reviewer: Option<String>,
    }
    let s: Seal = parse(&body)?;
    if !s.checked {
        user("Confirm the checks before sealing.")?;
    }
    blocking(move || {
        let typed = s.reviewer.unwrap_or_default();
        if typed.len() > 500 {
            user("The text is too long.")?;
        }
        let reviewer = if app.access.is_some() {
            Reviewer {
                name: &who.name,
                login: Some(&who.login),
            }
        } else {
            Reviewer {
                name: typed.trim(),
                login: None,
            }
        };
        let hash = app
            .store
            .seal(&id, (&who.login, &s.writer), &s.work, &reviewer)?;
        app.search.wake();
        Ok(Json(json!({ "id": id, "hash": hash })))
    })
    .await
}

async fn add_photo(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
    data: Bytes,
) -> Result<Json<Value>, Fail> {
    blocking(move || {
        app.store.add_photo(&id, &who.login, n, &data)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn draft_photo(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
) -> Result<Response, Fail> {
    blocking(move || {
        let Some((path, kind)) = app.store.draft_photo(&id, &who.login, n)? else {
            return Err(Fail::Status(StatusCode::NOT_FOUND, "Unknown photo."));
        };
        let data = std::fs::read(path).context("can't read a photo")?;
        Ok(([(header::CONTENT_TYPE, kind)], data).into_response())
    })
    .await
}

async fn check(
    State(app): Shared,
    Extension(who): Extension<Who>,
    body: Bytes,
) -> Result<Json<Value>, Fail> {
    #[derive(Deserialize)]
    struct Check {
        text: String,
        id: Option<String>,
        /// Which recording the text is from.
        #[serde(default)]
        recording: usize,
    }
    let c: Check = parse(&body)?;
    if c.text.len() > 200_000 {
        user("The text is too long.")?;
    }
    blocking(move || {
        let words =
            c.id.and_then(|id| app.store.spoken(&id, &who.login, c.recording).ok()?)
                .map_or(vec![], |s| s.words);
        let flags = app.flagger.find(&c.text);
        let times = app.flagger.times(&c.text, &flags, &words);
        // Bytes to characters, in one pass: the flags are in order
        let (mut at, mut count) = (0, 0);
        let mut chars = |byte: usize| {
            count += c.text[at..byte].chars().count();
            at = byte;
            count
        };
        let flags: Vec<Value> = flags
            .iter()
            .zip(times)
            .map(|(f, t)| json!([chars(f.start), chars(f.end), f.kind, t]))
            .collect();
        Ok(Json(
            json!({ "flags": flags, "draft": icam_draft(&c.text) }),
        ))
    })
    .await
}

async fn verify(State(app): Shared) -> Result<Json<Value>, Fail> {
    blocking(move || {
        app.check_all();
        let last = app
            .last_check
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Ok(Json(
            json!({ "problems": last.problems, "checked_at": last.at }),
        ))
    })
    .await
}

async fn metrics(State(app): Shared) -> Result<Json<Value>, Fail> {
    blocking(move || Ok(Json(crate::metrics(&app.store, &app.flagger)))).await
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Fill `{name}` places once, so that text in a statement can't fill another one.
fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        match values.iter().find(|(k, _)| {
            rest[1..]
                .strip_prefix(k)
                .is_some_and(|r| r.starts_with('}'))
        }) {
            Some((k, v)) => {
                out.push_str(v);
                rest = &rest[k.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// Recorders see only what they sealed themselves.
fn may_read(who: &Who, entry: &Entry) -> bool {
    who.role >= Role::Investigator || entry.by.as_ref() == Some(&who.login)
}

fn find_sealed(app: &App, who: &Who, id: &str) -> Result<Entry, Fail> {
    let found = app.store.sealed().into_iter().find(|e| e.id == id);
    found
        .filter(|e| may_read(who, e))
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "Unknown statement."))
}

async fn report(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(id): Path<String>,
) -> Result<Response, Fail> {
    blocking(move || {
        let entry = find_sealed(&app, &who, &id)?;
        let problems = app.store.verify_one(&id);
        let Statement {
            record: r,
            raw,
            corrected,
            notes,
            ..
        } = match app.store.load(&id) {
            Err(_) if !problems.is_empty() => {
                user(format!("Evidence check failed: {}", problems.join(" ")))?
            }
            other => other?,
        };
        let p = |class: &str, text: &str| format!("<p class={class}>{}</p>", escape(text));
        let state = if problems.is_empty() {
            p(
                "good",
                "Evidence check passed. Nothing has changed since sealing.",
            )
        } else {
            p(
                "bad",
                &format!("Evidence check failed: {}", problems.join(" ")),
            )
        };
        let demo = if r.model == models::DEMO.id {
            p("bad", "Demo: this text did not come from the recording.")
        } else {
            String::new()
        };
        let groups: String = r
            .icam_draft
            .iter()
            .map(|g| {
                let body = if g.sentences.is_empty() {
                    p("none", "Nothing suggested")
                } else {
                    g.sentences.iter().map(|s| p("q", s)).collect()
                };
                format!("<h3>{}</h3>{body}", escape(&g.name))
            })
            .collect();
        let photos: String = entry
            .photos()
            .into_iter()
            .map(|n| {
                let url = format!("/photo/{}/{n}", escape(&r.id));
                let here: Vec<_> = (1..).zip(&notes).filter(|(_, m)| m.photo == n).collect();
                let marks: Vec<(usize, Area)> = here.iter().map(|(k, m)| (*k, m.area)).collect();
                let items: String = here
                    .iter()
                    .map(|(k, m)| {
                        format!(
                            "<li value={k}><p class=text>{}</p>\
                             <audio controls preload=none src=\"/note/{}/{k}\"></audio>\
                             <p class=soft>Corrections: {}</p></li>",
                            escape(&m.corrected),
                            escape(&r.id),
                            if m.raw == m.corrected {
                                "none".into()
                            } else {
                                corrections(&m.raw, &m.corrected)
                            }
                        )
                    })
                    .collect();
                let list = if items.is_empty() {
                    items
                } else {
                    format!("<ol>{items}</ol>")
                };
                format!(
                    "<figure><a class=marked href=\"{url}\"><img src=\"{url}\" \
                     alt=\"Photo {n}\" />{}</a>{list}</figure>",
                    marks_svg(&marks)
                )
            })
            .collect();
        let photos = if photos.is_empty() {
            photos
        } else {
            format!("<section class=shown><h2>Photos</h2>{photos}</section>")
        };
        Ok(html(fill(
            include_str!("../web/report.html"),
            &[
                ("id", escape(&r.id)),
                ("speaker", escape(&r.speaker)),
                ("reviewer", escape(&r.reviewer)),
                (
                    "login",
                    r.sealed_by
                        .as_ref()
                        .map_or_else(String::new, |l| format!(" (logged in as {})", escape(l))),
                ),
                ("time", escape(&r.sealed_at)),
                ("model", escape(&r.model)),
                ("seconds", r.seconds.to_string()),
                ("text", escape(&corrected)),
                ("notices", r.notices.iter().map(|n| p("note", n)).collect()),
                ("diff", corrections(&raw, &corrected)),
                ("photos", photos),
                ("groups", groups),
                ("state", state),
                ("demo", demo),
                ("hash", escape(&entry.hash)),
            ],
        )))
    })
    .await
}

/// Numbered rectangles to lay over a photo. The photo itself is never changed.
pub fn marks_svg(marks: &[(usize, Area)]) -> String {
    if marks.is_empty() {
        return String::new();
    }
    let shapes: String = marks
        .iter()
        .map(|(n, a)| {
            let part = |v: f64| format!("{:.2}%", v * 100.0);
            let (x, y) = (part(a.x), part(a.y));
            let place = format!(
                "x=\"{x}\" y=\"{y}\" width=\"{}\" height=\"{}\"",
                part(a.width),
                part(a.height)
            );
            format!(
                "<rect class=\"edge\" {place}></rect><rect {place}></rect>\
                 <text x=\"{x}\" y=\"{y}\" dx=\"7\" dy=\"21\">{n}</text>"
            )
        })
        .collect();
    format!("<svg aria-hidden=\"true\">{shapes}</svg>")
}

fn corrections(raw: &str, corrected: &str) -> String {
    crate::text::diff(raw, corrected)
        .into_iter()
        .flat_map(|(old, new)| {
            if old == new {
                return vec![escape(old.unwrap_or(""))];
            }
            let tag = |t: &str, w: Option<&str>| w.map(|w| format!("<{t}>{}</{t}>", escape(w)));
            [tag("del", old), tag("ins", new)]
                .into_iter()
                .flatten()
                .collect()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn photo(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
) -> Result<Response, Fail> {
    blocking(move || {
        let entry = find_sealed(&app, &who, &id)?;
        let Some((path, kind)) = app.store.photo(&entry, n) else {
            return Err(Fail::Status(StatusCode::NOT_FOUND, "Unknown photo."));
        };
        let data = std::fs::read(path).context("can't read a photo")?;
        Ok(([(header::CONTENT_TYPE, kind)], data).into_response())
    })
    .await
}

/// The voice of a statement.
async fn audio(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Fail> {
    let data = blocking(move || {
        find_sealed(&app, &who, &id)?;
        Ok(std::fs::read(app.store.audio(&id)?).context("can't read a recording")?)
    })
    .await?;
    Ok(play(data, &headers))
}

/// The voice of a photo note.
async fn note(
    State(app): Shared,
    Extension(who): Extension<Who>,
    Path((id, n)): Path<(String, usize)>,
    headers: HeaderMap,
) -> Result<Response, Fail> {
    let data = blocking(move || {
        let entry = find_sealed(&app, &who, &id)?;
        let Some(path) = app.store.note(&entry, n) else {
            return Err(Fail::Status(StatusCode::NOT_FOUND, "Unknown note."));
        };
        Ok(std::fs::read(path).context("can't read a recording")?)
    })
    .await?;
    Ok(play(data, &headers))
}

/// Part of the recording if the browser asks for one: it needs that to jump to a word.
fn play(data: Vec<u8>, headers: &HeaderMap) -> Response {
    let kind = (header::CONTENT_TYPE, "audio/wav".to_string());
    let ranges = (header::ACCEPT_RANGES, "bytes".to_string());
    let len = data.len();
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| {
            let (start, end) = r.strip_prefix("bytes=")?.split_once('-')?;
            let start: usize = start.parse().ok()?;
            let end = end
                .parse()
                .map_or(len, |e: usize| e.saturating_add(1).min(len));
            (start < end).then_some((start, end))
        });
    match range {
        Some((start, end)) => {
            let part = format!("bytes {start}-{}/{len}", end - 1);
            let head = [kind, ranges, (header::CONTENT_RANGE, part)];
            (StatusCode::PARTIAL_CONTENT, head, data[start..end].to_vec()).into_response()
        }
        None => ([kind, ranges], data).into_response(),
    }
}

async fn v1_models(State(app): Shared) -> Json<Value> {
    let mut ids: Vec<&str> = app.installed().map(|m| m.id).collect();
    if app.search.installed() {
        ids.push("search");
    }
    let data: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "id": id, "object": "model" }))
        .collect();
    Json(json!({ "object": "list", "data": data }))
}

/// Errors in the form that OpenAI clients expect.
struct ApiFail(Fail);

impl<E: Into<Fail>> From<E> for ApiFail {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

impl IntoResponse for ApiFail {
    fn into_response(self) -> Response {
        let (status, message) = self.0.parts();
        let kind = if status.is_server_error() {
            "server_error"
        } else {
            "invalid_request_error"
        };
        (
            status,
            Json(json!({ "error": { "message": message, "type": kind } })),
        )
            .into_response()
    }
}

/// `/v1/chat/completions` with one `input_audio` part holding a WAV file. Nothing is
/// kept. `model` may be the name of a model, or else the usual one is used.
async fn chat(State(app): Shared, body: Bytes) -> Result<Json<Value>, ApiFail> {
    let request: Value = parse(&body)?;
    if request["stream"] == true {
        user("Streaming is not supported.")?;
    }
    if request["model"] == "search" {
        return search_chat(app, &request).await;
    }
    let parts: Vec<&Value> = request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter(|p| p["type"] == "input_audio")
        .map(|p| &p["input_audio"])
        .collect();
    let wav = match parts[..] {
        [p] if p["format"] == "wav" => p["data"]
            .as_str()
            .and_then(|d| BASE64_STANDARD.decode(d).ok()),
        _ => None,
    };
    let Some(wav) = wav else {
        return Err(UserError(
            "Send exactly one input_audio part with base64 data and the format 'wav'.".into(),
        )
        .into());
    };
    let name = request["model"].as_str().unwrap_or("").to_string();
    let answer = blocking(move || {
        let known = models::find(&name).map(|m| m.id);
        let model = app.choice(known, app.installed())?;
        let seconds = check_wav(&wav)?;
        let path = std::env::temp_dir().join(format!("voice-note-{}.wav", random_hex(8)));
        let done = std::fs::write(&path, &wav)
            .context("can't write a temporary file")
            .and_then(|()| app.engine.transcribe(model, &path, seconds));
        let _ = std::fs::remove_file(&path);
        Ok((model.id, done?.text))
    })
    .await?;
    Ok(completion(answer.0, &answer.1))
}

fn completion(model: &str, content: &str) -> Json<Value> {
    Json(json!({
        "id": format!("chatcmpl-{}", random_hex(12)),
        "object": "chat.completion",
        "created": Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": content },
        }],
    }))
}

/// With the model `search`, the last user message is a question and the answer quotes
/// statements word for word. No language model writes anything.
async fn search_chat(app: Arc<App>, request: &Value) -> Result<Json<Value>, ApiFail> {
    let question = request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rfind(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if question.is_empty() {
        user("The last user message must be text.")?;
    }
    let content = blocking(move || {
        let found = app.search.find(&question, None, None)?;
        let (texts, photos) = crate::pages::cards(&app, &found);
        let mut lines: Vec<String> = texts
            .iter()
            .map(|c| format!("[{}] {}, {}: {}", c.id, c.day, c.speaker, c.passage))
            .collect();
        lines.extend(photos.iter().filter_map(|c| {
            let n = c.found?;
            Some(format!(
                "Photo: /photo/{}/{n} ({}, {})",
                c.id, c.day, c.speaker
            ))
        }));
        if lines.is_empty() {
            lines.push("Nothing was found.".into());
        }
        Ok(lines.join("\n"))
    })
    .await?;
    Ok(completion("search", &content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_text_can_not_inject() {
        let values = [("a", "{b}<".to_string()), ("b", "x".to_string())];
        assert_eq!(fill("{a} {b} {c} {", &values), "{b}< x {c} {");
        assert_eq!(
            escape("<b a='1' c=\"2\">&"),
            "&lt;b a=&#39;1&#39; c=&quot;2&quot;&gt;&amp;"
        );
        assert_eq!(
            corrections("It was now <i>", "It was not"),
            "It was <del>now</del> <del>&lt;i&gt;</del> <ins>not</ins>"
        );
    }
}

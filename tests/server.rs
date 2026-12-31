//! Runs the real program with the demo engine, over HTTP.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    url: String,
    data: tempfile::TempDir,
    /// Kept open: the program may print more.
    _out: BufReader<std::process::ChildStdout>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn program() -> Command {
    Command::new(env!("CARGO_BIN_EXE_voice-note"))
}

fn start(options: &[&str], fault: &str) -> Server {
    let data = tempfile::tempdir().unwrap();
    let mut child = program()
        .args([
            "serve",
            "--model",
            "demo",
            "--listen",
            "127.0.0.1:0",
            "--data",
        ])
        .arg(data.path())
        .args(options)
        .env("VOICE_NOTE_DEMO_FAULT", fault)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    let url = line
        .split_whitespace()
        .nth(1)
        .expect("an address")
        .to_string();
    Server {
        child,
        url,
        data,
        _out: out,
    }
}

fn wav(seconds: u32) -> Vec<u8> {
    let n = 16_000 * seconds;
    let mut out =
        b"RIFF....WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data".to_vec();
    out.extend((n * 2).to_le_bytes());
    out.extend((0..n).flat_map(|i| (((f64::from(i) * 0.1).sin() * 6000.0) as i16).to_le_bytes()));
    out
}

impl Server {
    fn call(&self, path: &str, body: Option<&[u8]>, headers: &[(&str, &str)]) -> (u16, Vec<u8>) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let url = format!("{}{path}", self.url);
        let mut response = match body {
            None => {
                let mut r = agent.get(&url);
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.call().unwrap()
            }
            Some(b) => {
                let mut r = agent.post(&url);
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.send(b).unwrap()
            }
        };
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_vec().unwrap())
    }

    fn get(&self, path: &str) -> (u16, Vec<u8>) {
        self.call(path, None, &[])
    }

    fn post(&self, path: &str, body: &[u8]) -> (u16, Value) {
        let (status, body) = self.call(path, Some(body), &[("X-Statement", "1")]);
        (status, serde_json::from_slice(&body).unwrap())
    }

    /// Begin a statement and send its recording. Returns its number.
    fn record(&self) -> String {
        let (status, r) = self.post("/api/drafts", br#"{"writer":"w"}"#);
        assert_eq!(status, 200, "{r}");
        let id = r["id"].as_str().unwrap().to_string();
        let path = format!("/api/drafts/{id}/recordings/0");
        assert_eq!(self.post(&path, &wav(2)).0, 200);
        id
    }

    fn transcribe(&self, id: &str, n: usize) -> (u16, Value) {
        self.post(&format!("/api/drafts/{id}/recordings/{n}/text"), b"")
    }

    fn failures(&self) -> u64 {
        let (status, body) = self.get("/healthz");
        assert_eq!(status, 200);
        serde_json::from_slice::<Value>(&body).unwrap()["speech_engine_failures"]
            .as_u64()
            .unwrap()
    }

    /// Statement folders on disk.
    fn folders(&self) -> usize {
        std::fs::read_dir(self.data.path())
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("20")
            })
            .count()
    }
}

fn seal(text: &str) -> Vec<u8> {
    json!({ "writer": "w", "reviewer": "R", "checked": true,
        "work": { "text": text, "speaker": "<b>A</b>", "consent": true } })
    .to_string()
    .into_bytes()
}

#[test]
fn records_corrects_and_seals() {
    let s = start(&[], "noise");
    let id = s.record();
    let sealing = format!("/api/drafts/{id}/seal");
    assert_eq!(s.post(&sealing, &seal("x")).0, 400, "no text yet");
    let (status, new) = s.transcribe(&id, 0);
    assert_eq!(status, 200, "{new}");
    assert!(new["text"].as_str().unwrap().starts_with("At about 14:20"));

    for (part, missing) in [
        ("work", "text"),
        ("work", "speaker"),
        ("work", "consent"),
        ("", "reviewer"),
        ("", "checked"),
    ] {
        let mut body: Value = serde_json::from_slice(&seal("x")).unwrap();
        let from = if part.is_empty() {
            &mut body
        } else {
            &mut body[part]
        };
        from.as_object_mut().unwrap().remove(missing);
        assert_eq!(s.post(&sealing, body.to_string().as_bytes()).0, 400);
    }
    let photo = b"\xff\xd8\xff a photo";
    let photos = format!("/api/drafts/{id}/photos");
    assert_eq!(s.post(&format!("{photos}/1"), b"<svg>").0, 400);
    assert_eq!(s.post(&format!("{photos}/1"), photo).0, 200);
    let mut large = photo.to_vec();
    large.resize(24_000_000, 0); // larger than any recording
    assert_eq!(s.post(&format!("{photos}/2"), &large).0, 200);
    let mut body: Value = serde_json::from_slice(&seal("It was not safe.")).unwrap();
    body["work"]["photos"] = json!([1]);
    let (status, done) = s.post(&sealing, body.to_string().as_bytes());
    assert_eq!(status, 200, "{done}");
    assert_eq!(s.post(&sealing, &seal("Changed.")).0, 400);

    let (_, report) = s.get(&format!("/report/{id}"));
    let report = String::from_utf8(report).unwrap();
    assert!(report.contains("Evidence check passed") && report.contains("&lt;b&gt;A"));
    assert!(!report.contains("<b>A</b>") && report.contains(done["hash"].as_str().unwrap()));
    assert_eq!(s.get(&format!("/audio/{id}")).1, wav(2));
    assert!(report.contains(&format!("/photo/{id}/1")));
    assert!(
        !report.contains(&format!("/photo/{id}/2")),
        "taken off again"
    );
    assert_eq!(s.get(&format!("/photo/{id}/1")), (200, photo.to_vec()));
    assert_eq!(s.get(&format!("/photo/{id}/2")).0, 404);
    assert_eq!(s.post(&format!("{photos}/1"), photo).0, 400, "sealed");

    // Someone edits the text on disk
    let log = s.data.path().join("vesdb/payloads.log");
    let mut data = std::fs::read(&log).unwrap();
    let at = data.windows(8).position(|w| w == b"not safe").unwrap();
    data[at..at + 3].copy_from_slice(b"now");
    std::fs::write(&log, data).unwrap();
    let (_, report) = s.get(&format!("/report/{id}"));
    assert!(
        String::from_utf8(report)
            .unwrap()
            .contains("Evidence check failed")
    );
    let problems = |v: &Value| v["problems"].as_array().unwrap().len();
    assert!(problems(&s.post("/api/verify", b"").1) > 0);
    let list: Value = serde_json::from_slice(&s.get("/api/statements").1).unwrap();
    assert!(problems(&list) > 0);
    let verify = program()
        .args(["verify", "--data"])
        .arg(s.data.path())
        .output()
        .unwrap();
    assert!(!verify.status.success());
}

#[test]
fn photo_notes_are_sealed_and_shown() {
    let s = start(&[], "");
    let id = s.record();
    assert_eq!(s.transcribe(&id, 0).0, 200);
    let voice = format!("/api/drafts/{id}/recordings/3");
    assert_eq!(s.post(&voice, &wav(1)).0, 200);
    assert_eq!(s.transcribe(&id, 3).0, 200);
    let photo = format!("/api/drafts/{id}/photos/1");
    assert_eq!(s.post(&photo, b"\xff\xd8\xff a photo").0, 200);
    let send = |note: Value| {
        let mut body: Value = serde_json::from_slice(&seal("It fell.")).unwrap();
        body["work"]["photos"] = json!([1]);
        body["work"]["notes"] = json!([note]);
        s.post(
            &format!("/api/drafts/{id}/seal"),
            body.to_string().as_bytes(),
        )
    };
    let good = json!({ "recording": 3, "photo": 1, "text": "The <rail> is bent.",
        "x": 0.25, "y": 0.5, "width": 0.125, "height": 0.25 });
    for (key, bad) in [
        ("x", json!(0.9)),
        ("width", json!("\"><script>")),
        ("photo", json!(2)),
        ("text", json!(" ")),
        ("recording", json!(4)),
    ] {
        let mut note = good.clone();
        note[key] = bad;
        assert_eq!(send(note).0, 400, "{key}");
    }
    let (status, r) = send(good);
    assert_eq!(status, 200, "{r}");
    let (_, report) = s.get(&format!("/report/{id}"));
    let report = String::from_utf8(report).unwrap();
    assert!(report.contains("Evidence check passed"));
    assert!(report.contains("The &lt;rail&gt; is bent."));
    assert!(report.contains(r#"<rect x="25.00%" y="50.00%" width="12.50%" height="25.00%">"#));
    assert_eq!(s.get(&format!("/note/{id}/1")), (200, wav(1)));
    assert_eq!(s.get(&format!("/note/{id}/2")).0, 404);
}

#[test]
fn flags_are_counted_in_characters() {
    let s = start(&[], "");
    let (_, r) = s.post(
        "/api/check",
        json!({ "text": "👷 été not at 9" }).to_string().as_bytes(),
    );
    assert_eq!(
        r["flags"],
        json!([[6, 9, "negation", null], [13, 14, "number", null]])
    );
}

#[test]
fn a_crash_is_retried_once() {
    let s = start(&[], "crash-once");
    let (status, r) = s.transcribe(&s.record(), 0);
    assert_eq!(status, 200, "{r}");
    assert_eq!(s.failures(), 1);
}

#[test]
fn the_server_survives_an_engine_that_always_crashes() {
    let s = start(&[], "crash");
    let id = s.record();
    for n in 1..=2 {
        assert_eq!(s.transcribe(&id, 0).0, 500);
        assert_eq!(s.failures(), n * 2);
    }
    let kept = s.get(&format!("/api/drafts/{id}/recordings/0"));
    assert_eq!(kept, (200, wav(2)), "the recording was lost");
}

#[test]
fn the_server_survives_an_engine_that_hangs() {
    let s = start(&["--base-timeout", "1", "--timeout-factor", "0.5"], "hang");
    let id = s.record();
    let begin = Instant::now();
    std::thread::scope(|scope| {
        let hung = scope.spawn(|| s.transcribe(&id, 0).0);
        std::thread::sleep(Duration::from_millis(500));
        let asked = Instant::now();
        assert_eq!(s.get("/api/statements").0, 200);
        assert!(
            asked.elapsed() < Duration::from_millis(400),
            "the rest of the server waited"
        );
        assert_eq!(hung.join().unwrap(), 500);
    });
    assert!(begin.elapsed() < Duration::from_secs(5));
    assert_eq!(s.failures(), 1);
}

#[test]
fn shows_a_preview_and_keeps_nothing() {
    let s = start(&[], "");
    let (_, setup) = s.get("/api/setup");
    assert!(String::from_utf8_lossy(&setup).contains(r#""live":true"#));
    let second = vec![0; 32_000];
    let hear = |at: usize, last: bool, pcm: &[u8]| {
        s.post(&format!("/api/live/ab12?at={at}&last={last}"), pcm)
    };
    assert_eq!(
        hear(0, false, &second),
        (200, json!({ "text": "At about 14:20" }))
    );
    let (status, r) = hear(16_000, true, &second);
    assert_eq!(
        (status, &r["text"]),
        (200, &json!("At about 14:20 I was on"))
    );
    assert_eq!(hear(32_000, false, &second).0, 400, "it was over");
    assert_eq!(hear(0, false, &second[1..]).0, 400, "half a sample");
    let bad = "/api/live/..%2Fx?at=0&last=false";
    assert_eq!(s.post(bad, &second).0, 400);
    let forged = s.call("/api/live/ab12?at=0&last=false", Some(&second), &[]);
    assert_eq!(forged.0, 403);
    assert_eq!(s.folders(), 0);
}

#[test]
fn a_preview_that_crashes_harms_nothing() {
    let s = start(&[], "preview");
    let (status, _) = s.post("/api/live/ab12?at=0&last=false", &[0; 32_000]);
    assert_eq!(status, 500);
    let (_, health) = s.get("/healthz");
    assert!(String::from_utf8_lossy(&health).contains(r#""preview_failures":1"#));
    let (status, r) = s.transcribe(&s.record(), 0);
    assert_eq!(status, 200, "{r}");
    assert_eq!(s.failures(), 0);
}

#[test]
fn the_small_model_never_writes_statements() {
    let out = program()
        .args(["serve", "--model", "tiny"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Use nano or accurate"));
}

#[test]
fn refuses_bad_requests() {
    let s = start(&[], "");
    assert_eq!(
        s.call("/api/drafts", Some(br#"{"writer":"w"}"#), &[]).0,
        403,
        "forged by another site"
    );
    let unknown = "/api/drafts/20260101-00000000";
    assert_eq!(s.post(&format!("{unknown}/seal"), &seal("x")).0, 400);
    assert_eq!(s.post(&format!("{unknown}/recordings/0"), &wav(2)).0, 400);
    assert_eq!(s.folders(), 0);
    let id = s.record();
    let voice = format!("/api/drafts/{id}/recordings");
    assert_eq!(s.post(&format!("{voice}/0"), b"RIFF").0, 400);
    assert_eq!(s.post(&format!("{voice}/21"), &wav(2)).0, 400);
    assert_eq!(
        s.post(&format!("{voice}/0/text?choice=accurate"), b"").0,
        400
    );
    for path in [
        "/report/20260101-00000000",
        "/audio/..%2F..%2Fetc",
        "/nothing",
    ] {
        assert_eq!(s.get(path).0, 404, "{path}");
    }
}

#[test]
fn speaks_openai() {
    let s = start(&[], "");
    let ask = |v: Value| {
        let head = [("Content-Type", "application/json")];
        let (status, body) = s.call(
            "/v1/chat/completions",
            Some(v.to_string().as_bytes()),
            &head,
        );
        (status, serde_json::from_slice::<Value>(&body).unwrap())
    };
    use base64::prelude::*;
    let part = json!({ "type": "input_audio",
        "input_audio": { "data": BASE64_STANDARD.encode(wav(2)), "format": "wav" } });
    let good = json!({ "model": "demo", "messages": [{ "role": "user", "content": [part] }] });
    let (status, r) = ask(good.clone());
    assert_eq!(status, 200, "{r}");
    assert!(
        r["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains("V-203")
    );
    let mut streaming = good;
    streaming["stream"] = json!(true);
    for bad in [
        streaming,
        json!({}),
        json!({ "messages": 3 }),
        json!({ "messages": [{ "content": "hi" }] }),
    ] {
        let (status, r) = ask(bad);
        assert_eq!(status, 400);
        assert!(r["error"]["message"].is_string());
    }
    assert_eq!(s.folders(), 0);
}

#[test]
fn never_opens_to_the_network_without_tls() {
    let data = tempfile::tempdir().unwrap();
    let out = program()
        .args([
            "serve",
            "--model",
            "demo",
            "--listen",
            "0.0.0.0:0",
            "--data",
        ])
        .arg(data.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--cert"));
}

/// Someone with a session.
struct Tablet<'a> {
    server: &'a Server,
    cookie: String,
}

impl Tablet<'_> {
    fn ask(&self, path: &str, body: Option<Value>) -> (u16, String) {
        let body = body.map(|b| b.to_string().into_bytes());
        let head = [("Cookie", self.cookie.as_str()), ("X-Statement", "1")];
        let (status, answer) = self.server.call(path, body.as_deref(), &head);
        (status, String::from_utf8_lossy(&answer).into_owned())
    }

    fn get(&self, path: &str) -> u16 {
        self.ask(path, None).0
    }
}

impl Server {
    fn enter(&self, path: &str, body: Value) -> Result<Tablet<'_>, Value> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut r = agent
            .post(format!("{}{path}", self.url))
            .send(body.to_string())
            .unwrap();
        let Some(cookie) = r.headers().get("set-cookie") else {
            return Err(serde_json::from_reader(r.body_mut().as_reader()).unwrap());
        };
        let cookie = cookie.to_str().unwrap();
        for word in ["HttpOnly", "Secure", "SameSite=Strict"] {
            assert!(cookie.contains(word));
        }
        Ok(Tablet {
            server: self,
            cookie: cookie.split(';').next().unwrap().into(),
        })
    }
}

#[test]
fn people_see_and_do_what_their_role_allows() {
    let s = start(&["--login"], "");
    let command = |args: &[&str]| {
        let out = program()
            .args(args)
            .arg("--data")
            .arg(s.data.path())
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let code = command(&["code"]).trim().to_string();

    // Before anyone is there
    assert_eq!(s.get("/api/statements").0, 401);
    assert_eq!(s.post("/api/drafts", b"{}").0, 401);
    assert!(String::from_utf8_lossy(&s.get("/").1).contains("first manager"));
    let first = json!({ "code": "wrong", "login": "sara", "name": "S. Rahman",
        "password": "a long password" });
    assert!(s.enter("/first", first.clone()).is_err());
    let mut right = first;
    right["code"] = json!(code);
    let sara = s.enter("/first", right.clone()).ok().unwrap();
    right["login"] = json!("eve");
    right["name"] = json!("Eve");
    assert!(s.enter("/first", right).is_err(), "a second first manager");

    let add = |login: &str, name: &str, role: &str| {
        let body = json!({ "login": login, "name": name, "role": role });
        let (status, r) = sara.ask("/api/people", Some(body));
        assert_eq!(status, 200, "{r}");
        let r: Value = serde_json::from_str(&r).unwrap();
        let given = r["password"].as_str().unwrap().to_string();
        let mut l = json!({ "login": login, "password": given });
        let answer = s.enter("/login", l.clone()).err().unwrap();
        assert_eq!(answer["change"], true);
        l["new_password"] = json!("my own password");
        s.enter("/login", l).ok().unwrap()
    };
    let anil = add("anil", "A. Kumar", "recorder");
    let john = add("john", "J. Mathew", "recorder");
    let ina = add("ina", "I. Vestig", "investigator");

    // Anil takes a statement. His name is on it, whatever the page sends
    let (_, r) = anil.ask("/api/drafts", Some(json!({ "writer": "w" })));
    let id = serde_json::from_str::<Value>(&r).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let voice = format!("/api/drafts/{id}/recordings/0");
    let head = [("Cookie", anil.cookie.as_str()), ("X-Statement", "1")];
    assert_eq!(s.call(&voice, Some(&wav(2)), &head).0, 200);
    assert_eq!(anil.ask(&format!("{voice}/text"), Some(json!(null))).0, 200);
    assert!(anil.ask("/api/drafts", None).1.contains(&id));
    let mut body: Value = serde_json::from_slice(&seal("It fell.")).unwrap();
    body["reviewer"] = json!("Someone Else");
    for other in [&john, &ina, &sara] {
        assert_eq!(other.get(&voice), 400, "a draft of someone else");
        assert!(!other.ask("/api/drafts", None).1.contains(&id));
        let path = format!("/api/drafts/{id}/seal");
        assert_eq!(other.ask(&path, Some(body.clone())).0, 400);
    }
    let (status, r) = anil.ask(&format!("/api/drafts/{id}/seal"), Some(body));
    assert_eq!(status, 200, "{r}");

    let report = format!("/report/{id}");
    let (_, page) = anil.ask(&report, None);
    assert!(page.contains("A. Kumar</b> (logged in as anil)"));
    assert!(!page.contains("Someone Else"));
    let own = [report.clone(), format!("/audio/{id}")];
    for path in &own {
        assert_eq!((anil.get(path), john.get(path)), (200, 404), "{path}");
        assert_eq!((ina.get(path), sara.get(path)), (200, 200), "{path}");
    }
    assert!(!john.ask("/api/statements", None).1.contains(&id));
    assert!(ina.ask("/api/statements", None).1.contains(&id));
    for path in ["/search", "/api/metrics", "/v1/models"] {
        assert_eq!((anil.get(path), ina.get(path)), (403, 200), "{path}");
    }
    for path in ["/people", "/api/people"] {
        assert_eq!((ina.get(path), sara.get(path)), (403, 200), "{path}");
    }
    let raise = json!({ "role": "manager" });
    assert_eq!(anil.ask("/api/people/anil", Some(raise)).0, 403);

    // The access code opens the API for programs, and nothing else
    let bearer = format!("Bearer {code}");
    let head = [("Authorization", bearer.as_str())];
    assert_eq!(s.call("/v1/models", None, &head).0, 200);
    assert_eq!(s.call(&report, None, &head).0, 401);

    // A login that is turned off, or given a new password, ends at once
    let off = json!({ "active": false });
    assert_eq!(sara.ask("/api/people/anil", Some(off)).0, 200);
    assert_eq!(anil.get(&report), 401);
    assert_eq!(
        sara.ask("/api/people/sara", Some(json!({ "active": false })))
            .0,
        400
    );
    command(&["password", "john"]);
    assert_eq!(john.get("/api/drafts"), 401);
    assert_eq!(ina.ask("/logout", Some(json!({}))).0, 200);
    assert_eq!(ina.get(&report), 401);
}

#[test]
fn the_code_that_everyone_had_before_logins_is_replaced() {
    let data = tempfile::tempdir().unwrap();
    let old = "a1b2c3d4e5";
    std::fs::write(
        data.path().join("access"),
        format!("{old}\n{}\n", "0".repeat(64)),
    )
    .unwrap();
    let code = || {
        let mut c = program();
        let out = c
            .args(["code", "--data"])
            .arg(data.path())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let new = code();
    assert!(new != old && new.len() == 10 && new == code());
}

#[test]
fn the_server_makes_backups_and_says_if_it_can_not() {
    let to = tempfile::tempdir().unwrap();
    let folder = to.path().to_str().unwrap();
    let wait = |s: &Server, state: &str| {
        for _ in 0..50 {
            let health: Value = serde_json::from_slice(&s.get("/healthz").1).unwrap();
            if health["backup"] == state {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the backup is not {state}");
    };
    // Not prepared, or not connected
    let s = start(&["--backup", folder], "");
    wait(&s, "failed");
    assert!(String::from_utf8_lossy(&s.get("/api/setup").1).contains("Is it connected?"));
    let id = s.record();
    s.transcribe(&id, 0);
    let (status, _) = s.post(&format!("/api/drafts/{id}/seal"), &seal("It fell."));
    assert_eq!(status, 200, "sealing goes on without a backup");

    // While the server runs
    let run = |args: &[&str]| program().args(args).output().unwrap();
    let data = s.data.path().to_str().unwrap();
    let out = run(&["backup", "--data", data, "--to", folder]);
    assert!(out.status.success(), "{out:?}");
    assert!(to.path().join(&id).join("audio.wav").exists());
    let roots = format!("{folder}/roots.txt");
    let out = run(&["verify", "--data", data, "--roots", &roots]);
    assert!(out.status.success(), "{out:?}");
    std::fs::write(&roots, "2 0000 x\n").unwrap();
    let out = run(&["verify", "--data", data, "--roots", &roots]);
    assert!(!out.status.success());

    // The backup itself can be checked, and is not changed by that
    let out = run(&["verify", "--data", folder]);
    assert!(out.status.success(), "{out:?}");
}

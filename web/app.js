const $ = (i) => document.getElementById(i),
  H = { "X-Statement": "1", "Content-Type": "application/json" },
  post = (body) => ({ method: "POST", headers: H, body: JSON.stringify(body) }),
  send = (body, type) => ({
    method: "POST",
    headers: { "X-Statement": "1", "Content-Type": type },
    body,
  });
// This page, so that an older one can't overwrite what is done here
const writer = Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) =>
  b.toString(16).padStart(2, "0"),
).join("");
let wav, wavSent, url, id, recorder, timer, checking;
// Which way of adding a photo is open, if any: "cam", "picking" or null.
let path = null;
// Set just before a reload we asked for, to tell it apart from a mis-tap.
let leaving = false;
const fail = (m) => {
  // An open photo covers the page
  const e = $($("editor").open ? "err2" : "err");
  e.textContent = m;
  if (/^You are not logged in/.test(m)) {
    const a = el("a", "", " Log in");
    a.href = "/";
    a.target = "_blank";
    e.append(a);
  }
  e.hidden = !m;
  if (m) e.scrollIntoView({ block: "nearest" });
};
async function api(path, opt) {
  let r;
  try {
    r = await fetch(path, opt);
  } catch (e) {
    throw Error("The server did not answer. Check the network and try again.");
  }
  const j = await r.json();
  if (!r.ok) throw Object.assign(Error(j.error), { status: r.status });
  return j;
}
function el(t, c, s) {
  const e = document.createElement(t);
  if (c) e.className = c;
  if (s !== undefined) e.textContent = s;
  return e;
}
const ICONS = {
  cam: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 8.5A2.5 2.5 0 0 1 5.5 6h1.1a2 2 0 0 0 1.7-.9l.5-.8A1.5 1.5 0 0 1 10.1 3h3.8a1.5 1.5 0 0 1 1.3.7l.5.8a2 2 0 0 0 1.7.9h1.1A2.5 2.5 0 0 1 21 8.5v9A2.5 2.5 0 0 1 18.5 20h-13A2.5 2.5 0 0 1 3 17.5z"/><circle cx="12" cy="13" r="3.6"/></svg>',
  album: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><circle cx="8.5" cy="10" r="1.8"/><path d="M4 17l4.5-4.2a1.5 1.5 0 0 1 2 0L15 17"/><path d="M14 14.5l1.6-1.4a1.5 1.5 0 0 1 2 0L21 16"/></svg>',
};

function question(title, text, answers, { stack = false } = {}) {
  const box = $("ask");
  const row = $("ask_actions");
  $("ask_title").textContent = title;
  $("ask_text").textContent = text;
  row.classList.toggle("stack", stack);
  row.replaceChildren();
  let buttons;
  const picked = new Promise((resolve) => {
    let answered = false;
    const finish = (key) => {
      if (answered) return;
      answered = true;
      for (const b of buttons) b.onclick = null;
      box.oncancel = box.onclose = null;
      if (box.open) box.close();
      resolve(key);
    };
    // Esc closes a dialog on its own: catch it and count it as "nothing".
    box.oncancel = (event) => {
      event.preventDefault();
      finish(null);
    };
    box.onclose = () => finish(null);
    buttons = answers.map((answer) => {
      const b = document.createElement("button");
      b.type = "button";
      if (stack && (answer.icon || answer.hint)) {
        b.className = "choice" + (answer.kind ? " " + answer.kind : "");
        const icon = document.createElement("span");
        icon.className = "choice-icon";
        icon.innerHTML = ICONS[answer.icon] || "";
        const words = document.createElement("span");
        words.className = "choice-text";
        const name = document.createElement("b");
        name.textContent = answer.label;
        words.append(name);
        if (answer.hint) {
          const hint = document.createElement("small");
          hint.textContent = answer.hint;
          words.append(hint);
        }
        b.append(icon, words);
      } else {
        b.textContent = answer.label;
        b.className = answer.kind || "plain";
      }
      b.onclick = () => finish(answer.key);
      return b;
    });
    row.append(...buttons);
  });
  box.showModal();
  // The answer marked `focus` takes the focus, or else the first one: the safe
  // one, unless the question says otherwise.
  const wanted = answers.findIndex((a) => a.focus);
  (buttons[wanted < 0 ? 0 : wanted] || buttons[0])?.focus();
  return picked;
}

async function ask(
  text,
  { title = "Are you sure?", ok = "OK", cancel = "Cancel", danger = false } = {},
) {
  const answer = await question(title, text, [
    { key: "no", label: cancel, kind: "plain", focus: true },
    { key: "yes", label: ok, kind: danger ? "rec" : "" },
  ]);
  return answer === "yes";
}

// 1 = photos, 2 = record, 3 = correct, 4 = seal, 5 = done. Earlier steps get ticked.
const STEP_NAMES = ["Photos", "Record", "Correct", "Seal"];
function setStep(n) {
  for (const i of [1, 2, 3, 4]) {
    const box = $("step" + i);
    box.classList.toggle("done", i < n);
    if (i === n) box.setAttribute("aria-current", "step");
    else box.removeAttribute("aria-current");
    // The tick replaces the number, and the number was all a screen reader had
    // to say where you are in the four steps.
    box.setAttribute(
      "aria-label",
      `Step ${i} of 4, ${STEP_NAMES[i - 1]}${i < n ? ", done" : ""}`,
    );
    $("step" + i + "n").textContent = i < n ? "\u2713" : String(i);
  }
}

const canRecord = !!(navigator.mediaDevices && window.MediaRecorder);
$("nomic").hidden = canRecord;
function consented(from) {
  const yes = $(from).checked;
  $("consent").checked = $("consent2").checked = yes;
  if (id) changed();
  $("rec").disabled = $("nrec").disabled = !yes || !canRecord;
  $("pick").disabled = !yes;
  $("needconsent").hidden = yes;
}
for (const i of ["consent", "consent2"]) $(i).onchange = () => consented(i);
async function toWav(blob) {
  const ctx = new AudioContext();
  let b;
  try {
    b = await ctx.decodeAudioData(await blob.arrayBuffer());
  } catch (e) {
    throw Error("This file can't be read as audio.");
  } finally {
    ctx.close();
  }
  if (b.duration > 301)
    throw Error("The recording is longer than 5 minutes. Record it in parts.");
  const o = new OfflineAudioContext(
      1,
      Math.max(1, Math.ceil(b.duration * 16000)),
      16000,
    ),
    s = o.createBufferSource();
  s.buffer = b;
  s.connect(o.destination);
  s.start();
  const x = (await o.startRendering()).getChannelData(0),
    v = new DataView(new ArrayBuffer(44 + x.length * 2));
  const str = (p, t) => {
    for (let i = 0; i < t.length; i++) v.setUint8(p + i, t.charCodeAt(i));
  };
  str(0, "RIFF");
  v.setUint32(4, 36 + x.length * 2, true);
  str(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, 16000, true);
  v.setUint32(28, 32000, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  str(36, "data");
  v.setUint32(40, x.length * 2, true);
  for (let i = 0; i < x.length; i++)
    v.setInt16(44 + i * 2, Math.max(-1, Math.min(1, x[i])) * 32767, true);
  return new Blob([v], { type: "audio/wav" });
}
async function use(blob) {
  fail("");
  try {
    wav = await toWav(blob);
    wavSent = false;
    if (url) URL.revokeObjectURL(url);
    url = URL.createObjectURL(wav);
    $("play1").src = $("play2").src = url;
    $("ready").hidden = false;
    changed();
  } catch (e) {
    fail(e.message);
  }
}
// Record until the button is pressed again, or for `limit` seconds
async function record(button, time, limit, done) {
  if (recorder) {
    recorder.stop();
    return;
  }
  fail("");
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  } catch (e) {
    fail(
      "The browser blocked the microphone. Allow it in the address bar, then try again.",
    );
    return;
  }
  const parts = [],
    name = button.textContent,
    t0 = Date.now();
  recorder = new MediaRecorder(stream);
  recorder.ondataavailable = (e) => parts.push(e.data);
  recorder.onstop = () => {
    clearInterval(timer);
    stream.getTracks().forEach((t) => t.stop());
    button.textContent = name;
    time.hidden = true;
    const type = recorder.mimeType;
    recorder = null;
    done(new Blob(parts, { type }));
  };
  recorder.start();
  button.textContent = "Stop recording";
  time.textContent = "0:00";
  time.hidden = false;
  timer = setInterval(() => {
    const s = Math.floor((Date.now() - t0) / 1000);
    time.textContent =
      Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
    if (s >= limit && recorder) recorder.stop();
  }, 250);
}
$("rec").onclick = async () => {
  await record($("rec"), $("time"), 300, (blob) => {
    $("pick").disabled = false;
    use(blob);
  });
  if (recorder && recorder.state === "recording") {
    $("ready").hidden = true;
    $("pick").disabled = true;
  }
};
// What the server wrote down for a recording: 0 is the statement, the others are notes
const transcribe = (n) =>
  api(
    `/api/drafts/${id}/recordings/${n}/text?choice=` +
      encodeURIComponent($("model").value),
    { method: "POST", headers: H },
  );

// Everything is sent to the box as soon as it changes, and tried again if that fails.
// Then a reload, an empty battery or a lost network does not lose it
let dirty = false,
  stopped = false,
  tries,
  queue = Promise.resolve();
const work = () => ({
  text: $("text").value,
  speaker: $("speaker").value,
  consent: $("consent").checked,
  photos: photos.filter((p) => p.sent).map((p) => p.n),
  notes: photos
    .filter((p) => p.sent)
    .flatMap((p) =>
      p.marks
        .filter((m) => m.done)
        .map((m) => ({ recording: m.k, photo: p.n, ...m.box, text: m.text })),
    ),
});
async function begin() {
  if (id) return;
  id = (await api("/api/drafts", post({ writer }))).id;
  history.replaceState(null, "", "#" + id); // a reload opens it again
  $("unfinished").hidden = true;
}
async function push() {
  if (stopped) return;
  try {
    await begin();
    for (const p of [...photos])
      if (!p.sent && photos.includes(p)) {
        await api(`/api/drafts/${id}/photos/${p.n}`, send(p.blob, p.blob.type));
        p.sent = true;
      }
    while (wav && !wavSent) {
      const sound = wav;
      await api(`/api/drafts/${id}/recordings/0`, send(sound, "audio/wav"));
      wavSent = sound === wav;
    }
    if (!dirty) return;
    dirty = false;
    await api(`/api/drafts/${id}`, post({ writer, work: work() }));
    state("Saved on the box. You can reload the page or finish later.");
  } catch (e) {
    dirty = true;
    state("Not saved yet: " + e.message, true);
    // Some things only the person can change, such as a page that is open twice
    if (e.status !== 400) tries = setTimeout(() => flush().catch(() => {}), 5000);
    throw e;
  }
}
function state(text, bad) {
  $("saved").textContent = text;
  $("saved").className = bad ? "bad" : "soft";
  $("saved").hidden = false;
}
// One after the other, and never two at once
function flush() {
  clearTimeout(tries);
  const now = queue.then(push);
  queue = now.catch(() => {});
  return now;
}
function save() {
  dirty = true;
  syncClear();
  clearTimeout(tries);
  tries = setTimeout(() => flush().catch(() => {}), 700);
}
addEventListener("beforeunload", (e) => {
  if (dirty || recorder || busyNote) e.preventDefault();
});
$("pick").onclick = () => $("file").click();
$("file").onchange = () => {
  if ($("file").files[0]) use($("file").files[0]);
  $("file").value = "";
};
$("again").onclick = () => {
  $("ready").hidden = true;
  wav = null;
};
function showText(r) {
  $("notices").replaceChildren(...r.notices.map((n) => el("p", "note", n)));
  $("s1").hidden = true;
  $("s2").hidden = false;
  $("s3").hidden = true; // the seal waits for the Next button
  setStep(3);
  $("s2").scrollIntoView();
  check();
}
$("send").onclick = async () => {
  fail("");
  $("ready").hidden = true;
  $("wait").hidden = false;
  $("rec").disabled = $("pick").disabled = true;
  try {
    dirty = true;
    await flush();
    const r = await transcribe(0);
    $("text").value = r.text;
    showText(r);
    changed();
  } catch (e) {
    fail(e.message);
    $("ready").hidden = false;
    consented("consent");
  } finally {
    $("wait").hidden = true;
  }
};
// What is left of the statement being written, for the Clear button and for the
// question before leaving the page.
const inProgress = () => !stopped && !!(id || wav || recorder || photos.length);
const syncClear = () => ($("clear").hidden = !inProgress());
const clock = (seconds) =>
  Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");

// The photo comes first: until there is one, the record step is not offered.
// A recording that already exists counts too, so that a reload never hides
// work that was already done.
function showRecord() {
  if (id || stopped) return;
  const ready = photos.length > 0 || !!wav || !!recorder;
  $("s1").hidden = !ready;
  syncAdd();
  setStep(ready ? 2 : 1);
}

// Giving a statement and reading old ones are different jobs, so they are
// separate tabs. Switching never reloads, so a recording in progress is safe.
function showTab(which) {
  const reading = which === "sealed";
  $("pane-new").hidden = reading;
  $("pane-sealed").hidden = !reading;
  $("progress").hidden = reading;
  for (const [side, on] of [
    ["tabnew", !reading],
    ["tabsealed", reading],
  ])
    if (on) $(side).setAttribute("aria-current", "page");
    else $(side).removeAttribute("aria-current");
  if (reading) {
    list();
    window.scrollTo(0, 0);
  }
}
$("tabnew").onclick = () => showTab("new");
$("tabsealed").onclick = () => showTab("sealed");
$("allsealed").onclick = () => showTab("sealed");

// The summary of what is about to be sealed: the words, the photos with their
// notes, and the recording. Built when the seal step is opened, so it is what
// stands there at that moment and not what stood there before the corrections.
function showSummary() {
  const target = $("summary");
  target.replaceChildren();
  const block = (title, ...rest) => {
    const d = el("div", "sum-block");
    d.append(el("h3", "", title), ...rest);
    return d;
  };

  const statement = el("p", "text", $("text").value.trim() || "(no text yet)");
  statement.dir = "auto";
  target.append(block("Statement", statement));

  const list = el("ul", "sum-list");
  photos.forEach((p, i) => {
    const li = el("li");
    li.append(el("b", "", "Photo " + (i + 1)));
    // The picture itself, with its rectangles on it: a list of the notes does
    // not say what is being signed.
    const thumb = el("canvas", "sum-thumb");
    thumb.width = p.small.width;
    thumb.height = p.small.height;
    thumb.getContext("2d").drawImage(p.small, 0, 0);
    p.marks.forEach((m) => frame(thumb, m.box, m.n));
    thumb.setAttribute("role", "img");
    thumb.setAttribute("aria-label", "Photo " + (i + 1));
    li.append(thumb);
    if (p.marks.length)
      for (const m of p.marks) li.append(el("p", "q", m.n + ". " + m.text));
    else li.append(el("span", "soft", " no notes"));
    list.append(li);
  });
  const notes = photos.reduce((n, p) => n + p.marks.length, 0);
  target.append(
    block(
      `Photos (${photos.length}) and their notes (${notes})`,
      list,
      notes ? "" : el("p", "soft", "No photo has a note yet."),
    ),
  );

  const audio = el("audio");
  audio.controls = true;
  audio.setAttribute("aria-label", "The recording that will be sealed");
  if (url) audio.src = url;
  const length = el("span", "soft", "");
  audio.onloadedmetadata = () => {
    if (isFinite(audio.duration))
      length.textContent = " " + clock(Math.round(audio.duration));
  };
  target.append(block("Recording", audio, length));
}

// Next: the seal is the step after this one, and it comes on its own: the
// photos and the text are in its summary, not stacked above it.
$("toSeal").onclick = () => {
  showSummary();
  $("s0").hidden = true;
  $("s2").hidden = true;
  $("s3").hidden = false;
  setStep(4);
  window.scrollTo(0, 0);
  $("speaker").focus({ preventScroll: true });
};

// Back to the words, to change something in the summary before signing it.
$("backText").onclick = () => {
  $("s3").hidden = true;
  $("s0").hidden = false;
  $("s2").hidden = false;
  setStep(3);
  $("s2").scrollIntoView({ block: "nearest" });
};

// Clicking out of the page — the Search link — asks here, in this page's own
// words. The draft is on the box, so say that rather than threatening.
for (const link of document.querySelectorAll("a[href]:not([target])"))
  link.addEventListener("click", async (event) => {
    // A click that opens another tab or window leaves nothing behind.
    if (
      event.button ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    )
      return;
    if (leaving || !inProgress()) return;
    event.preventDefault();
    const go = await ask(
      "It is kept on the box as a draft: come back and you pick up where you left off. It only leaves the box when you seal it.",
      { title: "Leave this statement?", ok: "Leave", cancel: "Stay", danger: true },
    );
    if (!go) return;
    leaving = true;
    location.href = link.href;
  });

// The box gets the files as the camera made it. Each photo has a number `n` that stays,
// and `marks`: a rectangle, the number `k` of its recording, and what was said about it
const photos = [];
let sealing = false;
const numbered = () => {
  let n = 0;
  for (const p of photos) for (const m of p.marks) m.n = ++n;
};
function showPhotos() {
  numbered();
  $("photos").replaceChildren(
    ...photos.map((p, i) => {
      const f = el("figure"),
        c = el("canvas"),
        a = el("button", "", "Mark and describe"),
        b = el("button", "plain", "Remove");
      c.width = p.small.width;
      c.height = p.small.height;
      c.getContext("2d").drawImage(p.small, 0, 0);
      p.marks.forEach((m) => frame(c, m.box, m.n));
      c.setAttribute("role", "img");
      c.setAttribute("aria-label", "Photo " + (i + 1));
      b.setAttribute("aria-label", "Remove photo " + (i + 1));
      a.disabled = b.disabled = sealing;
      a.onclick = () => edit(p);
      b.onclick = async () => {
        const notes = p.marks.length;
        if (
          notes &&
          !(await ask(
            `Its ${notes === 1 ? "note" : `${notes} notes`} go with it, and a sealed statement can't be changed.`,
            { title: "Remove this photo?", ok: "Remove", danger: true },
          ))
        )
          return;
        photos.splice(i, 1);
        changed();
        showPhotos();
      };
      f.append(c, a, b);
      p.marks.forEach((m) => f.append(el("p", "q", m.n + ". " + m.text)));
      return f;
    }),
  );
  $("photos").hidden = !photos.length;
  $("addphoto").disabled = sealing || photos.length >= 10;
  $("needphoto").hidden = photos.length > 0;
  showRecord();
  syncAdd();
  syncClear();
}
// A rectangle on a canvas, wide enough to see on any picture
function frame(c, b, n) {
  const g = c.getContext("2d"),
    u = Math.max(c.width, c.height) / 300,
    r = [b.x * c.width, b.y * c.height, b.width * c.width, b.height * c.height];
  g.lineWidth = u * 3;
  g.strokeStyle = "#fff";
  g.strokeRect(...r);
  g.lineWidth = u * 1.5;
  g.strokeStyle = "#c4161c";
  g.strokeRect(...r);
  if (!n) return;
  g.font = "bold " + u * 14 + "px sans-serif";
  const w = g.measureText(n).width + u * 8;
  g.fillStyle = "#c4161c";
  g.fillRect(r[0], r[1], w, u * 18);
  g.fillStyle = "#fff";
  g.fillText(n, r[0] + u * 4, r[1] + u * 14);
}
let photo, picture, mark, start;
async function edit(p) {
  photo = p;
  mark = null;
  picture = await createImageBitmap(p.blob);
  const k = Math.min(1, 1600 / Math.max(picture.width, picture.height));
  $("board").width = Math.max(1, picture.width * k);
  $("board").height = Math.max(1, picture.height * k);
  $("editor").showModal();
  fail("");
  draw();
}
function draw(box) {
  if (!photo) return;
  const c = $("board");
  numbered();
  c.getContext("2d").drawImage(picture, 0, 0, c.width, c.height);
  photo.marks.forEach((m) => frame(c, m.box, m.n));
  if (box) frame(c, box);
  $("chips").replaceChildren(
    ...photo.marks.map((m) => {
      const b = el("button", m === mark ? "" : "plain", "Note " + m.n);
      b.disabled = !!recorder || busyNote;
      b.onclick = () => choose(m);
      return b;
    }),
  );
}
// The smallest number that is not used
function free(used) {
  let n = 1;
  while (used.includes(n)) n++;
  return n;
}
let busyNote = false;
function choose(m) {
  if (!photo) return;
  mark = m;
  $("notebox").hidden = !m;
  $("nready").hidden = !m || !m.done;
  $("nrec").textContent = m && m.done ? "Record again" : "Record note";
  if (m && m.done) {
    $("nplay").src = m.url;
    $("ntext").value = m.text;
    checkNote();
  }
  draw();
}
// Rectangles without words are not kept
function tidy() {
  photo.marks = photo.marks.filter((m) => m.done && m.text.trim());
}
function add(box) {
  tidy();
  const total = photos.reduce((n, p) => n + p.marks.length, 0);
  if (total >= 20) {
    fail("A statement can have 20 photo notes.");
    draw();
    return;
  }
  const used = photos.flatMap((p) => p.marks.map((m) => m.k)),
    m = { box, text: "", done: false, k: free(used) };
  photo.marks.push(m);
  choose(m);
  $("notebox").scrollIntoView({ block: "nearest" });
}
const at = (e) => {
    const r = $("board").getBoundingClientRect(),
      part = (v) => Math.min(1, Math.max(0, v));
    return [
      part((e.clientX - r.left) / r.width),
      part((e.clientY - r.top) / r.height),
    ];
  },
  between = ([a, b], [c, d]) => ({
    x: Math.min(a, c),
    y: Math.min(b, d),
    width: Math.abs(a - c),
    height: Math.abs(b - d),
  });
$("board").onpointerdown = (e) => {
  if (recorder || busyNote || !e.isPrimary) return;
  start = at(e);
  $("board").setPointerCapture(e.pointerId);
};
$("board").onpointermove = (e) => {
  if (start) draw(between(start, at(e)));
};
$("board").onpointerup = (e) => {
  if (!start) return;
  const box = between(start, at(e));
  start = null;
  // A tap is not a rectangle
  if (box.width > 0.02 && box.height > 0.02) add(box);
  else draw();
};
$("board").onpointercancel = () => {
  start = null;
  draw();
};
$("whole").onclick = () => add({ x: 0, y: 0, width: 1, height: 1 });
$("nremove").onclick = () => {
  photo.marks = photo.marks.filter((m) => m !== mark);
  changed();
  choose(null);
};
// While a note is recorded or transcribed, nothing else can be done with the photo
function lock(on) {
  busyNote = on;
  for (const i of ["whole", "close", "nremove"]) $(i).disabled = on;
  draw();
}
$("nrec").onclick = async () => {
  const m = mark;
  await record($("nrec"), $("ntime"), 60, async (blob) => {
    $("nrec").disabled = true;
    $("nwait").hidden = false;
    try {
      const sound = await toWav(blob);
      dirty = true;
      await flush();
      m.done = false; // the old text does not fit the new recording
      await api(`/api/drafts/${id}/recordings/${m.k}`, send(sound, "audio/wav"));
      const r = await transcribe(m.k);
      if (m.url) URL.revokeObjectURL(m.url);
      Object.assign(m, { done: true, text: r.text });
      m.url = URL.createObjectURL(sound);
      changed();
      if (r.notices.length) fail(r.notices.join(" "));
    } catch (e) {
      fail(e.message);
    } finally {
      $("nwait").hidden = true;
      consented("consent");
      lock(false);
      choose(m);
    }
  });
  if (recorder && recorder.state === "recording") lock(true);
};
$("ntext").oninput = () => {
  mark.text = $("ntext").value;
  changed();
  clearTimeout(checking);
  checking = setTimeout(checkNote, 400);
};
async function checkNote() {
  const m = mark;
  if (m && m.done) await highlight(m.text, m.k, $("nmarked"), $("nplay"));
}
$("close").onclick = () => $("editor").close();
$("editor").oncancel = (e) => {
  if (recorder || busyNote) e.preventDefault();
};
$("editor").onclose = () => {
  $("nplay").pause();
  tidy();
  save();
  picture.close();
  photo = mark = null;
  $("notebox").hidden = true;
  showPhotos();
};
// Whoever changes something must compare it again
function changed() {
  $("checked").checked = false;
  ok();
  save();
}
async function small(blob) {
  const image = await createImageBitmap(blob),
    c = el("canvas"),
    k = Math.min(1, 320 / Math.max(image.width, image.height));
  c.width = Math.max(1, image.width * k);
  c.height = Math.max(1, image.height * k);
  c.getContext("2d").drawImage(image, 0, 0, c.width, c.height);
  image.close();
  return c;
}
async function addPhotos(input) {
  const files = [...input.files];
  fail("");
  for (const f of files) {
    if (photos.length >= 10) {
      fail("A statement can have 10 photos. The others were not added.");
      break;
    }
    if (f.size > 25e6) {
      fail("A photo is larger than 25 MB. Use a smaller one.");
      continue;
    }
    try {
      // Read it now: a phone may take the file away later
      const blob = new Blob([await f.arrayBuffer()], { type: f.type });
      if (!/^image\/(jpeg|png)$/.test(f.type)) throw Error();
      const n = free(photos.map((p) => p.n));
      photos.push({ n, blob, small: await small(blob), marks: [], sent: false });
      photos.sort((a, b) => a.n - b.n);
      changed();
    } catch (e) {
      fail("A photo can't be read. Use a JPEG or PNG file.");
    }
  }
  input.value = "";
  showPhotos();
}
// "Add a photo" asks which way first, then only that way is on screen: the
// camera, or the photos already on the tablet. The other button is not shown
// while one of them is open.
let camstream;
async function openCamera() {
  fail("");
  // Stop a stream that is already running, without closing the camera section:
  // this is called to start one, and the panel is already on screen.
  if (camstream) camstream.getTracks().forEach((t) => t.stop());
  camstream = await navigator.mediaDevices.getUserMedia({
    video: {
      facingMode: { ideal: "environment" },
      width: { ideal: 1920 },
      height: { ideal: 1080 },
    },
    audio: false,
  });
  $("camview").srcObject = camstream;
  $("cam").hidden = false;
  try {
    await $("camview").play();
  } catch (e) {
    // Autoplay can be refused; the preview still shows the first frame.
  }
}
function closeCamera() {
  if (camstream) camstream.getTracks().forEach((t) => t.stop());
  camstream = null;
  $("camview").srcObject = null;
  if (path === "cam") showPath(null);
  $("cam").hidden = true;
}

function showPath(which) {
  path = which;
  $("cam").hidden = which !== "cam";
  $("picking").hidden = which !== "picking";
  syncAdd();
}

function syncAdd() {
  $("photohint").hidden = !!path || photos.length > 0;
  $("addrow").hidden = !!path || photos.length === 0;
}

async function askAddPhoto() {
  const way = await question(
    "Add a photo",
    "Take a new one with the tablet, or pick one that is already on it.",
    [
      {
        key: "cam",
        label: "Take a photo",
        hint: "Use this tablet's camera",
        icon: "cam",
        focus: true,
      },
      {
        key: "album",
        label: "Choose photos",
        hint: "From the photos already on it",
        icon: "album",
        kind: "plain",
      },
      { key: null, label: "Cancel", kind: "link" },
    ],
    { stack: true },
  );
  if (way === "cam") await startCamera();
  else if (way === "album") startAlbum();
}

async function startCamera() {
  showPath("cam");
  // No camera API, or it was refused: the file input still opens the camera app
  // on most tablets, so fall back to it rather than doing nothing.
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
    showPath(null);
    $("camera").click();
    return;
  }
  try {
    await openCamera();
  } catch (e) {
    closeCamera();
    $("camera").click();
  }
}

function startAlbum() {
  showPath("picking");
  $("album").click();
}

// A photo the camera just took, in the same shape as one chosen from the files.
async function addBlobPhoto(blob) {
  if (photos.length >= 10) {
    fail("A statement can have 10 photos. The others were not added.");
    return;
  }
  const n = free(photos.map((p) => p.n));
  photos.push({ n, blob, small: await small(blob), marks: [], sent: false });
  photos.sort((a, b) => a.n - b.n);
  changed();
  showPhotos();
}

$("addphoto").onclick = askAddPhoto;
// While there is no photo the empty card is that same button, whole: tapped
// anywhere, or reached with the keyboard.
$("photohint").onclick = () => {
  if (!$("addphoto").disabled) askAddPhoto();
};
$("photohint").onkeydown = (event) => {
  if (event.key !== "Enter" && event.key !== " ") return;
  event.preventDefault();
  $("photohint").click();
};
$("pickfiles").onclick = () => $("album").click();
$("pickoff").onclick = () => showPath(null);
$("shoot").onclick = async () => {
  const view = $("camview");
  if (!view.videoWidth) {
    fail("The camera is not ready yet. Try again in a moment.");
    return;
  }
  const frame2 = document.createElement("canvas");
  frame2.width = view.videoWidth;
  frame2.height = view.videoHeight;
  frame2.getContext("2d").drawImage(view, 0, 0, frame2.width, frame2.height);
  const blob = await new Promise((resolve) =>
    frame2.toBlob(resolve, "image/jpeg", 0.92),
  );
  closeCamera();
  if (blob) await addBlobPhoto(blob);
};
$("camoff").onclick = closeCamera;
for (const i of ["camera", "album"])
  $(i).onchange = async () => {
    const input = $(i);
    await addPhotos(input);
    showPath(null); // back to the button that asks, with the new photos on show
  };
// The picker closed without a photo (Esc, or Cancel in the system dialog).
for (const i of ["camera", "album"]) $(i).oncancel = () => showPath(null);
let until = 0;
function hear(a, t) {
  a.currentTime = Math.max(0, t[0] / 1000 - 0.7);
  until = t[1] / 1000 + 0.7;
  a.play();
}
for (const i of ["play2", "nplay"])
  $(i).ontimeupdate = () => {
    if (until && $(i).currentTime >= until) {
      until = 0;
      $(i).pause();
    }
  };
// Show the text with the words to check. Tapping one plays it. Returns the answer of
// the server, or nothing if the text has changed since
async function highlight(text, recording, m, player) {
  const now = (m.asked = {});
  let r;
  try {
    r = await api("/api/check", post({ text, id, recording }));
  } catch (e) {
    fail(e.message);
    return;
  }
  if (now !== m.asked) return;
  // The server counts characters, JavaScript counts UTF-16 units
  const c = Array.from(text);
  m.replaceChildren();
  let p = 0;
  for (const [a, b, k, t] of r.flags) {
    const w = el("mark", k, c.slice(a, b).join(""));
    p < a && m.append(c.slice(p, a).join(""));
    m.append(w);
    p = b;
    if (t) {
      w.tabIndex = 0;
      w.setAttribute("role", "button");
      w.onclick = () => hear(player, t);
      w.onkeydown = (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          hear(player, t);
        }
      };
    }
  }
  m.append(c.slice(p).join(""));
  return r;
}
async function check() {
  const r = await highlight($("text").value, 0, $("marked"), $("play2"));
  if (!r) return;
  $("tap").hidden = !r.flags.some((f) => f[3]);
  $("draft").replaceChildren();
  for (const { name: k, sentences: v } of r.draft) {
    $("draft").append(el("h3", "", k));
    if (v.length) v.forEach((s) => $("draft").append(el("p", "q", s)));
    else $("draft").append(el("p", "none", "Nothing suggested"));
  }
}
$("text").oninput = () => {
  changed();
  clearTimeout(checking);
  checking = setTimeout(check, 400);
};
const ok = () =>
  ($("seal").disabled = !(
    !sealing &&
    $("checked").checked &&
    $("text").value.trim() &&
    $("speaker").value.trim() &&
    $("reviewer").value.trim()
  ));
for (const i of ["reviewer", "checked"]) $(i).oninput = ok;
$("speaker").oninput = () => {
  ok();
  save();
};
$("seal").onclick = async () => {
  fail("");
  busy(true);
  try {
    await flush();
    const r = await api(
      `/api/drafts/${id}/seal`,
      post({
        writer,
        work: work(),
        checked: $("checked").checked,
        reviewer: $("reviewer").value,
      }),
    );
    stopped = true;
    dirty = false;
    id = null;
    history.replaceState(null, "", "/");
    $("saved").hidden = true;
    $("s0").hidden = true;
    $("s2").hidden = $("s3").hidden = true;
    $("s4").hidden = false;
    $("done").textContent = "Saved as " + r.id;
    $("hash").textContent = "Seal: " + r.hash;
    $("open").href = "/report/" + r.id;
    $("s4").scrollIntoView();
    list();
  } catch (e) {
    fail(e.message);
  } finally {
    busy(false);
  }
};
function busy(on) {
  sealing = on;
  $("seal").textContent = on ? "Sealing" : "Seal statement";
  for (const i of ["text", "speaker", "reviewer", "checked", "drop", "later"])
    $(i).disabled = on;
  showPhotos();
  ok();
}
$("next").onclick = () => location.reload();
$("later").onclick = async () => {
  try {
    await flush();
    history.replaceState(null, "", "/");
    location.reload();
  } catch (e) {
    fail(e.message);
  }
};
// Deleting a statement that was not sealed: asked in the page, then gone from
// the box. A statement that was already sealed is never touched.
async function remove(which, title = "Delete this statement?", ok = "Delete") {
  if (!which) return true; // nothing on the box yet
  const yes = await ask(
    "The photos, their notes, the recording and the text will be gone. A statement that is already sealed stays where it is.",
    { title, ok, cancel: "Keep it", danger: true },
  );
  if (!yes) return false;
  try {
    await api("/api/drafts/" + which, { method: "DELETE", headers: H });
    return true;
  } catch (e) {
    fail(e.message);
    return false;
  }
}
// The top bar's Clear and the seal step's Delete do the same thing.
async function discard(title, ok) {
  if (!(await remove(id, title, ok))) return;
  stopped = true;
  dirty = false;
  history.replaceState(null, "", "/");
  location.reload();
}
$("drop").onclick = () => discard();
$("clear").onclick = () => discard("Clear this statement?", "Clear");
$("logout").onclick = async () => {
  try {
    if (id && !stopped) await flush();
    await api("/logout", { method: "POST", headers: H });
    dirty = false;
    history.replaceState(null, "", "/");
    location.reload();
  } catch (e) {
    fail(e.message);
  }
};
// Go on with a statement that was not finished
async function resume(which) {
  const base = "/api/drafts/" + which,
    r = await api(base + "/open", post({ writer })),
    w = r.work;
  // Nothing may be saved before all of it is here
  const files = [];
  for (const n of w.photos) {
    const file = await fetch(`${base}/photos/${n}`);
    if (!file.ok) throw Error("A photo did not arrive. Reload the page.");
    files.push([n, await file.blob()]);
  }
  const shown = [];
  for (const [n, blob] of files)
    shown.push({
      n,
      blob,
      small: await small(blob),
      sent: true,
      marks: w.notes
        .filter((m) => m.photo === n)
        .map(({ recording: k, text, x, y, width, height }) => ({
          box: { x, y, width, height },
          k,
          text,
          done: true,
          url: `${base}/recordings/${k}`,
        })),
    });
  photos.push(...shown);
  id = which;
  history.replaceState(null, "", "#" + id);
  $("unfinished").hidden = true;
  $("text").value = w.text || (r.spoken ? r.spoken.text : "");
  $("speaker").value = w.speaker;
  $("consent").checked = w.consent;
  consented("consent");
  showPhotos();
  if (r.recorded) {
    $("play1").src = $("play2").src = base + "/recordings/0";
    if (r.spoken) showText(r.spoken);
    else $("ready").hidden = false;
  }
  state("This statement was not finished. Go on where you stopped.");
}
async function unfinished() {
  const r = await api("/api/drafts");
  $("days").textContent = r.days;
  $("drafts").replaceChildren(
    ...r.drafts.map((d) => {
      const li = el("li"),
        row = el("div", "row"),
        go = el("button", "", "Continue"),
        no = el("button", "plain", "Delete");
      li.append(
        el("b", "", d.speaker || "No speaker yet"),
        el(
          "div",
          "soft",
          "Last changed " +
            new Date(d.changed).toLocaleString() +
            (d.photos ? `, ${d.photos} photo${d.photos > 1 ? "s" : ""}` : ""),
        ),
      );
      go.onclick = async () => {
        go.disabled = true;
        try {
          await resume(d.id);
        } catch (e) {
          fail(e.message);
        }
      };
      no.onclick = async () => {
        if (await remove(d.id)) unfinished();
      };
      row.append(go, no);
      li.append(row);
      return li;
    }),
  );
  $("unfinished").hidden = !r.drafts.length || !!id;
}
async function setup() {
  try {
    const r = await api("/api/setup");
    $("me").hidden = !r.login;
    $("who").textContent = r.name;
    $("people").hidden = r.role !== "manager";
    $("find").hidden = r.role === "recorder";
    if (r.login) {
      $("reviewer").value = r.name;
      $("reviewer").readOnly = true;
      $("mine").hidden = false;
    }
    if (r.backup) {
      const b = $("backup"),
        at = r.backup.at && new Date(r.backup.at * 1000).toLocaleString();
      b.className = r.backup.problem ? "bad" : "soft";
      b.textContent = r.backup.problem
        ? "The backup does not work. " + r.backup.problem
        : at
          ? "Last backup: " + at + "."
          : "The first backup has not finished yet.";
      b.hidden = false;
    }
    $("demo").hidden = !r.choices.some((c) => c.model === "demo");
    $("model").replaceChildren(
      ...r.choices.map((c) => {
        const o = el("option", "", c.label);
        o.value = c.model;
        return o;
      }),
    );
    let last;
    try {
      last = localStorage.getItem("model");
    } catch (e) {}
    $("model").value =
      [last, r.chosen].find((v) =>
        [...$("model").options].some((o) => o.value === v),
      ) || $("model").options[0].value;
    $("spoken").hidden = r.choices.length < 2;
  } catch (e) {
    fail(e.message);
  }
}
$("model").onchange = () => {
  try {
    localStorage.setItem("model", $("model").value);
  } catch (e) {}
};
async function list() {
  try {
    const r = await api("/api/statements"),
      s = $("state");
    $("count").textContent = r.statements.length
      ? String(r.statements.length)
      : "";
    $("count").hidden = !r.statements.length;
    s.className = r.problems.length
      ? "bad"
      : r.statements.length
        ? "good"
        : "soft";
    s.textContent = r.problems.length
      ? "Evidence check failed. " + r.problems.join(" ")
      : r.statements.length
        ? "Evidence check passed."
        : "Sealed statements will appear here.";
    $("checked_at").textContent =
      r.checked_at && r.statements.length
        ? "Every file was last checked " +
          new Date(r.checked_at).toLocaleString() +
          "."
        : "";
    $("list").replaceChildren(
      ...r.statements.map((x) => {
        const li = el("li"),
          a = el("a", "", x.speaker);
        a.href = "/report/" + x.id;
        a.target = "_blank";
        a.rel = "noopener";
        li.append(
          a,
          el(
            "div",
            "soft",
            new Date(x.sealed_at).toLocaleString() +
              ", " +
              Math.round(x.seconds) +
              " s, " +
              (x.photos
                ? x.photos + (x.photos > 1 ? " photos, " : " photo, ")
                : "") +
              x.id,
          ),
        );
        return li;
      }),
    );
  } catch (e) {
    fail(e.message);
  }
}
async function open() {
  const which = location.hash.slice(1);
  try {
    if (which) await resume(which);
  } catch (e) {
    // Sealed or deleted since, or someone else has logged in
    if (e.status !== 400) fail(e.message);
    else history.replaceState(null, "", "/");
  }
  try {
    await unfinished();
  } catch (e) {
    fail(e.message);
  }
}
setStep(1);
showTab("new");
syncAdd();
syncClear();
setup();
list();
open();

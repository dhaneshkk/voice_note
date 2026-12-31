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
const canRecord = !!(navigator.mediaDevices && window.MediaRecorder);
$("nomic").hidden = canRecord;
function consented(from) {
  const yes = $(from).checked;
  $("consent").checked = $("consent2").checked = yes;
  if (id) changed();
  $("rec").disabled = $("nrec").disabled = !yes || !canRecord;
  $("pick").disabled = !yes;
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
// Words while someone speaks, to see that the box hears them. They are never saved, and if
// anything fails here the recording goes on. Returns what to do when the recording ends
let previews = 0;
function preview(stream) {
  const key = writer + (++previews).toString(36),
    say = (t) => ($("livenote").textContent = t);
  let parts = [],
    waiting = 0,
    at = 0,
    busy = false,
    ended = false,
    off = false,
    ctx;
  $("livetext").textContent = "";
  $("live").hidden = false;
  say("Listening.");
  const stop = () => {
    off = true;
    parts = [];
    say("The preview stopped. The recording is not affected.");
    if (ctx && ctx.state !== "closed") ctx.close();
  };
  // One piece after the other. If the box is slow, the next one is longer
  const give = async () => {
    if (busy || off || (waiting < 9600 && !ended)) return;
    if (waiting > 16000 * 25) return stop();
    const pcm = new Int16Array(waiting),
      last = ended;
    let p = 0;
    for (const x of parts) {
      pcm.set(x, p);
      p += x.length;
    }
    parts = [];
    waiting = 0;
    busy = true;
    try {
      const r = await api(
        `/api/live/${key}?at=${at}&last=${last}`,
        send(pcm, "application/octet-stream"),
      );
      // Another recording may have begun
      if (key !== writer + previews.toString(36)) return;
      at += pcm.length;
      if (last) off = true;
      $("livetext").textContent = r.text;
      say(
        "It has mistakes and is not saved." +
          (last ? " Press Transcribe to make the statement." : ""),
      );
    } catch (e) {
      return stop();
    } finally {
      busy = false;
    }
    give();
  };
  (async () => {
    try {
      ctx = new AudioContext();
      await ctx.audioWorklet.addModule("/live.js");
      if (ended) return;
      const node = new AudioWorkletNode(ctx, "listen", {
        channelCount: 1,
        channelCountMode: "explicit",
      });
      let from = ctx.createMediaStreamSource(stream);
      // Tones above 8 kHz would turn into others at the rate of the model
      if (ctx.sampleRate > 16000)
        for (let i = 0; i < 2; i++) {
          const low = ctx.createBiquadFilter();
          low.type = "lowpass";
          low.frequency.value = 7000;
          from.connect(low);
          from = low;
        }
      node.port.onmessage = (e) => {
        if (ended || off) return;
        parts.push(e.data);
        waiting += e.data.length;
        give();
      };
      from.connect(node);
      node.connect(ctx.destination); // silent, but some browsers need it
    } catch (e) {
      stop();
    }
  })();
  return () => {
    if (off) return;
    ended = true;
    if (ctx && ctx.state !== "closed") ctx.close();
    if (at || waiting || busy) give();
    else stop();
  };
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
  const ended =
    button === $("rec") && !$("offer").hidden && $("wantlive").checked
      ? preview(stream)
      : () => {};
  recorder.ondataavailable = (e) => parts.push(e.data);
  recorder.onstop = () => {
    clearInterval(timer);
    ended();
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
  clearTimeout(tries);
  tries = setTimeout(() => flush().catch(() => {}), 700);
}
addEventListener("beforeunload", (e) => {
  if (dirty || recorder || busyNote) e.preventDefault();
});
$("pick").onclick = () => $("file").click();
$("file").onchange = () => {
  $("live").hidden = true;
  if ($("file").files[0]) use($("file").files[0]);
  $("file").value = "";
};
$("again").onclick = () => {
  $("ready").hidden = $("live").hidden = true;
  wav = null;
};
function showText(r) {
  $("notices").replaceChildren(...r.notices.map((n) => el("p", "note", n)));
  $("s1").hidden = true;
  $("s2").hidden = $("s3").hidden = false;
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
// The box gets the files as the camera made them. Each photo has a number `n` that stays,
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
      b.onclick = () => {
        if (p.marks.length && !confirm("Remove this photo and its notes?"))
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
  $("snap").disabled = $("choose").disabled = sealing || photos.length >= 10;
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
$("snap").onclick = () => $("camera").click();
$("choose").onclick = () => $("album").click();
for (const i of ["camera", "album"]) $(i).onchange = () => addPhotos($(i));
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
async function remove(which) {
  if (!confirm("Delete the photos, the recordings and the text?")) return false;
  try {
    await api("/api/drafts/" + which, { method: "DELETE", headers: H });
    return true;
  } catch (e) {
    fail(e.message);
  }
}
$("drop").onclick = async () => {
  if (!(await remove(id))) return;
  stopped = true;
  dirty = false;
  history.replaceState(null, "", "/");
  location.reload();
};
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
    $("offer").hidden = !r.live || !canRecord || !window.AudioWorkletNode;
    let no;
    try {
      no = localStorage.getItem("preview") === "no";
    } catch (e) {}
    $("wantlive").checked = !no;
  } catch (e) {
    fail(e.message);
  }
}
$("wantlive").onchange = () => {
  try {
    localStorage.setItem("preview", $("wantlive").checked ? "yes" : "no");
  } catch (e) {}
};
$("model").onchange = () => {
  try {
    localStorage.setItem("model", $("model").value);
  } catch (e) {}
};
async function list() {
  try {
    const r = await api("/api/statements"),
      s = $("state");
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
setup();
list();
open();

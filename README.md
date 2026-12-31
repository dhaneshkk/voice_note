# Voice Note

Spoken incident statements for industrial sites. Someone records what happened on a
tablet, and can draw rectangles on photos and say what each one shows. The machine writes
the words down, a person corrects them against the recording and signs, and the result is
sealed so that any later change shows. Past statements, recordings and photos can be
searched by what happened or with a photo.

It is one Rust program that runs on a CPU, next to other work. No GPU and no cloud:
nothing leaves the machine once a model is downloaded.

**[User guide](docs/user-guide.md)**: how to take a statement, search, and look after the
box.

| 1. Mark photos, and record | 2. Correct the words that matter most |
| --- | --- |
| <img src="docs/images/mark.png" width="400" alt="A rectangle on a photo with a spoken note"><br><img src="docs/images/recording.png" width="400" alt="Recording a statement"> | <img src="docs/images/correct.png" width="400" alt="The text with negations, numbers, equipment and places highlighted"> |
| **3. Sign and seal** | **4. Find it again** |
| <img src="docs/images/seal.png" width="400" alt="The speaker, and the person who is logged in"><br><img src="docs/images/sealed.png" width="400" alt="A sealed statement and the list of statements"> | <img src="docs/images/search.png" width="400" alt="Search results with the passage, the recording and the photo"> |

The people, incidents and pictures in the screenshots are invented.

## Try it

You need Rust 1.99 or newer, a C++ compiler and CMake. The first build takes about 10
minutes on 2 cores.

```sh
git clone https://github.com/dhaneshkk/voice_note
cd voice_note
cargo build --release
target/release/voice-note download nano    # 530 MB, once
target/release/voice-note download tiny    # 35 MB, once, words while someone speaks (optional)
target/release/voice-note download search  # 480 MB, once, to search (optional)
target/release/voice-note serve
```

Then open http://127.0.0.1:8080 in a browser. To look at the pages without the
download, skip that step and run `target/release/voice-note serve --model demo`. It
shows a fixed example text, not what you say.

## Install on an edge box

| Needs | |
| --- | --- |
| Processor | Intel or AMD with AVX2 (since about 2015), 2 cores for speech. No GPU |
| Free memory | 1 GB with `nano`, 2.5 GB with search as well. `accurate` instead of `nano` adds about 2 GB |
| Disk | 1 GB for `nano` and search, plus the recordings (2 MB a minute) and photos |
| Tablets | Any current browser with a microphone. A camera for photos |

On Linux with systemd, from the repository, after the build above:

```sh
sudo packaging/install.sh nano tiny search    # or only nano, or nano accurate tiny search
```

It starts at boot and tablets can open `https://<address>:8443`. The installer prints an
access code, to add the first manager on that page. It also makes a self-signed certificate, so browsers warn
once; put your own in `/etc/voice-note` to avoid that. Settings are in
`/etc/voice-note/config`. To update, see the
[user guide](docs/user-guide.md#update-to-a-new-version).

A build runs on any CPU with AVX2, not only on the machine that made it. On ARM, build on
the box itself and set `TRANSCRIBE_CMAKE_ARGS=-DGGML_NATIVE=ON`, or it will be slow. ARM
has not been tested.

**Measure it on the box**, while its other work runs. The file must be a 16 kHz mono
WAV:

```sh
voice-note benchmark clip.wav --models /var/lib/voice-note/models --threads 2
```

## Models

| Name | Model | Download | Engine memory |
| --- | --- | --- | --- |
| `nano` | Cohere Transcribe 2 Nano | 0.5 GB | 0.9 GB |
| `accurate` | Cohere Transcribe 2 | 2.4 GB | about 2.7 GB |
| `tiny` | Telegram TinyASR, for the preview | 35 MB | 0.15 GB |

The app is for English only. All models are Apache 2.0. Downloads are pinned to a
revision and checked with SHA-256. With `nano` and
`accurate` installed, the tablet offers the choice. Only one of these is in memory at a time.

### Preview

With `tiny` installed, the page shows the words while someone speaks. It can be turned off on
each tablet. **The preview is never saved and never becomes the statement**: that is always
written by `nano` or `accurate`, from the whole recording. `tiny` can't be chosen for it.

The reason is accuracy. Words wrong on 73 short clips of read English (LibriSpeech, 8 minutes),
also with artificial noise added, and speed on 2 threads:

| | Clean | Noise 10 dB below the voice | Noise as loud as the voice | Speed |
| --- | --- | --- | --- | --- |
| `nano` | 3.0% | 4.3% | 12.6% | 5 times real time |
| `tiny` | 7.1% | 8.1% | 27.9% | 23 times real time |

That is a small test and not the sound of an industrial site. Compare them on your own
recordings with `voice-note benchmark clip.wav --model tiny`.

Up to 3 tablets can have a preview at once. A piece of sound only counts if it starts where the
one before ended: `proofs/preview.lean` proves, for a model of that rule, that the words never
come from sound with a hole or a repeated part. TinyASR's source is in `vendor/tinyasr`.

## People

Everyone has their own login. The name of the person who checked a statement comes from it,
is sealed with the statement, and can't be typed.

| Role | Can do |
| --- | --- |
| Recorder | Take statements, and open the ones they sealed |
| Investigator | Also open and search all of them |
| Manager | Also manage people, on the page `/people` |

Passwords are kept as PBKDF2 hashes (SHA-256, 600,000 rounds). A login ends after 12 hours, or
one hour without use, and waits a minute after 5 wrong passwords. On `127.0.0.1` the server
asks for no login, unless it is started with `--login`.

## Unfinished statements

Photos, recordings and text are kept on the box as they are made, so a reload, a lost network
or a restart doesn't lose them. Only the person who began a statement can continue it, on any
tablet, for 7 days. The text of a recording is only sealed with exactly that recording.

## Photos and photo notes

A statement can have 10 photos and 20 photo notes. A note is a rectangle on a photo and up
to a minute of speech about it. It is transcribed, corrected and sealed like the
statement, and can be found by what was said.

The photo file is never changed. The rectangle is stored in the log, as parts of the
photo's width and height, and is drawn over the photo when it is shown.

## Search

`/search` looks in the sealed statements and photos. Each result shows the passage, the
photos and the recording, which starts at that passage.

| Question | How it is answered |
| --- | --- |
| "man dropped off some steps" | Statements and photo notes by meaning: [FastTextEmbed](https://github.com/dhaneshkk/fasttextembed) (bge-small-en) and [zvec](https://github.com/alibaba/zvec) |
| GD-207, also as GD207 | Statements with that tag |
| "worker on a yellow ladder" | Photos by what they show: SigLIP 2 |
| A photo | Photos that look like it |

Measured on small sets, so test it with your own: the right statement was among the
first 3 for 16 of 16 questions (first for 11), and the right photo for 13 of 13 (first
for 10, out of 26 real site photos). It can't tell "gas leak" from "no gas leak", so a
person must read the results.

A question takes about 0.2 s, or 3 s when the models were not in memory. Each photo
takes about 0.6 s to add, in the background. Search runs in its own process with up to
1.3 GB of memory, freed after 10 idle minutes. Its index, `search-1` in the data folder,
is made from the statements: it is not evidence, needs no backup, and is made again if
it is damaged. The page is made with [Topcoat](https://github.com/tokio-rs/topcoat),
inside the same server.

## When things go wrong

| What happens | What the program does |
| --- | --- |
| The speech engine crashes | It runs in its own process. The server starts a new one and tries the recording again, once |
| The engine hangs | It is stopped after 60 s plus 10 times the length of the recording. The rest of the server keeps working |
| Memory runs out | The system ends the speech engine before anything else |
| The preview crashes or hangs | It has its own process too. The page says that the preview stopped, and the recording goes on |
| Search crashes or hangs | It also has its own process. Recording and sealing go on |
| The server crashes or hangs | systemd starts it again, for ever. People stay logged in, and unfinished statements are still there |
| Power is lost while sealing | A statement is sealed completely or not at all. The unfinished part is erased at the next start |
| The log is damaged or changed | The server still runs and says so. Nothing can be sealed until someone has looked into it |
| The tablet reloads or loses the network | The work is on the box. The page tries to save again every 5 s |
| The disk fails | `voice-note restore` makes the data folder again from the backup |
| Nobody speaks | Speech models invent text in silence. Only parts with speech reach the model, and the tablet says which parts were left out |

The engine runs at low priority on 2 cores and frees its memory after 10 idle minutes.
`/healthz` is for monitoring: `ok`, whether the backup works, and how often speech, the preview and search
failed since the start.

## Evidence

The words are events in [Vesdb](https://github.com/dhaneshkk/test1_vesdb), an append-only
log with a signed Merkle tree. It runs inside this program, in the folder `vesdb` of the
data. The recordings, photo notes and photos are files next to it, and the log holds
their SHA-256.
Everything is checked at the start and once a day, and on demand, also while the server
runs:

```sh
voice-note verify --data /var/lib/voice-note/statements
```

The event that seals a statement is written last. `proofs/sealing.lean` proves that a
statement which counts as sealed is complete, and that one whose last event is erased is
erased completely. Vesdb also takes back a write that was cut off, with its own proofs.
The proofs are about models of the code. Crashes were tested by stopping the program, not
by cutting the power of a real box.

What this does **not** cover:

- The key that signs the log, `vesdb.key`, is on the same machine. Someone who controls the
  machine could remove the newest entries or write a whole new log. The
  [backup](#backup) notices that, as long as `roots.txt` is safe from that person.
- The speaker's name is typed, not proven. The reviewer's is as safe as their password, and a
  manager can set a new one.
- The machine's clock is trusted.

Old content can be deleted while the log still verifies: the words are overwritten in the
log, and the files are removed. That is off until you set `VOICE_NOTE_RETENTION_DAYS`.
Recordings that were never sealed are always deleted after 7 days. Deleted statements
leave the search index within about a minute while the server runs, or else after its
next start. On flash storage, and in backups, old copies can remain.

**Updating from a version before Vesdb:** make a backup first. Statements are moved at
the first start, after their old hash chain was checked. `ledger.jsonl` stays, and each
statement keeps its old hash. An older version can't read new statements.

Voice recordings are personal data. The page asks for the speaker's agreement, but
check the rules that apply to your site.

## Backup

Set `VOICE_NOTE_BACKUP` to a folder of another machine. The
[user guide](docs/user-guide.md#back-up) shows how. Within about 10 minutes the server copies
what is new, and adds the root of the log to `roots.txt`.

- It only takes what passes the evidence check, and only if the log still continues every
  earlier root. A damaged, shortened or rewritten log never replaces a good copy.
- It can be cut off at any moment: files come first, then the log that names them.
  `proofs/backup.lean` proves that for a model of the steps.
- A folder that isn't connected is not mistaken for an empty one.
- The copy is not encrypted, and it holds the signing key.

`voice-note restore` makes a data folder from it, and `voice-note verify --roots roots.txt`
compares a log with roots from anywhere.

## Accuracy

`voice-note metrics` compares the machine's text with what people corrected, for each
model: word error rate, mistakes in critical words, and whether the highlighted words
were the wrong ones (Matthews correlation coefficient).

Negations, numbers, equipment and places are highlighted. Add the site's own names with
`VOICE_NOTE_TERMS`. The ICAM draft only sorts the speaker's sentences by keyword: it
is not a finding.

## API

`POST /v1/chat/completions` takes one `input_audio` part with a base64 WAV file and
answers in the OpenAI format. `model` is a name from the table under [Models](#models).
With the model `search`, send a question as text: the answer quotes the statements that
were found, word for word.

From another machine, send the access code (`voice-note code`) as the API key. It opens only
`/v1`, but there it can search all statements. Nothing is stored.

## Development

```sh
cargo test --no-default-features    # fast: demo engine, crashes and hangs included
tests/speech.sh                     # the real engine, needs the nano and tiny models
tests/search.py                     # the real search, needs the search models
```

Native code only runs in child processes: `src/worker.rs` for speech, looked after by
`src/engine.rs`, `src/live.rs` for the preview, and `src/index.rs` for search, looked after by `src/search.rs`. The
search page is in `src/pages.rs`. `src/store.rs` holds the evidence and the unfinished
statements, `src/people.rs` the logins, and `src/backup.rs` the copies. `src/ledger.rs`
only reads the format from before Vesdb. It runs on Linux and macOS, not on Windows.

`tests/jfk.wav` is from John F. Kennedy's 1961 inaugural address, in the public domain.

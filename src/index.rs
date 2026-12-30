//! The search process: the only place where the search engine's native code runs.
//!
//! It keeps two zvec collections: the passages of the statements as FastTextEmbed
//! vectors and words, and the photos as SigLIP 2 vectors. All of it comes from the
//! sealed statements and can be made again, so a damaged index is simply deleted.

use crate::audio::UserError;
use crate::process::{answer, requests};
use crate::search::{Answer, Found, PHOTOS_DONE, PhotoHit, Request, TEXTS_DONE, TextHit};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use fasttextembed::TextEmbedding;
use image::{DynamicImage, ImageDecoder, ImageReader};
use regex::Regex;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokenizers::Tokenizer;
use tract_onnx::prelude::*;
use zvec_rust::{
    Collection, CollectionSchema, ConfigBuilder, DataType, Doc, FieldSchema, Fts, IndexParams,
    MetricType, SearchQuery,
};

/// The text model was trained to find passages with questions that start like this.
const ASK: &str = "Represent this sentence for searching relevant passages: ";
/// Passages less similar than this seldom have anything to do with the question. Of 16
/// questions about 15 statements it kept every right answer, and it rejected 8 of 12
/// unrelated questions.
const LEAST_SIMILAR: f32 = 0.57;
/// A photo that the words fit scores about 0.12, and words about something else
/// score about 0. With no floor at all, every search returned every photo there
/// was in the box, because a nearest-first list always has a first.
const LEAST_ALIKE_TEXT: f32 = 0.05;
/// Two photos both say "a photo", so ones with nothing in common still score
/// about 0.65 (measured: a solid block 0.69, random noise 0.65 against floor
/// plans) while the same picture scores 1.0. Only near-duplicates pass.
const LEAST_ALIKE_PHOTO: f32 = 0.8;
const PHOTO_SIDE: usize = 224;
const PHOTO_WORDS: usize = 64;

pub fn run(models: &Path, folder: &Path) -> Result<()> {
    let requests = requests();
    let mut index = match Index::open(models, folder) {
        Ok(index) => index,
        Err(e) => {
            answer(&Answer::Failed(format!("can't open the index: {e:#}")));
            return Err(e);
        }
    };
    answer(&Answer::Ready);
    for line in requests {
        answer(&match index.handle(serde_json::from_str(&line)?) {
            Ok(a) => a,
            Err(e) => match e.downcast::<UserError>() {
                Ok(e) => Answer::Refused(e.0),
                Err(e) => Answer::Failed(format!("{e:#}")),
            },
        });
    }
    Ok(())
}

struct Index {
    folder: PathBuf,
    models: PathBuf,
    texts: Collection,
    photos: Collection,
    embed: TextEmbedding,
    /// Loaded when first needed: together they take most of the memory.
    see: Option<Network>,
    read: Option<(Tokenizer, Network)>,
    _lock: File,
}

fn z<T>(r: zvec_rust::Result<T>) -> Result<T> {
    r.map_err(|e| anyhow!("zvec: {e}"))
}

fn collection(folder: &Path, name: &str, size: u32, words: bool) -> Result<Collection> {
    let path = folder.join(name);
    let place = path.to_str().context("the folder's name is not UTF-8")?;
    if path.exists() {
        match Collection::open(place, None) {
            Ok(c) => return Ok(c),
            Err(e) => {
                eprintln!("The search index is damaged ({e}), making it again");
                forget(folder, name)?;
            }
        }
    }
    z((|| {
        let field = |name: &str, kind, index: &IndexParams| {
            let mut f = FieldSchema::new(name, kind, false, 0)?;
            f.set_index_params(index)?;
            zvec_rust::Result::Ok(f)
        };
        // The vectors have length 1, so the inner product is the cosine similarity
        let vector = IndexParams::hnsw(MetricType::Ip, 16, 200)?;
        let mut schema = CollectionSchema::builder(name)
            .add_field(field(
                "statement",
                DataType::String,
                &IndexParams::invert(false, false)?,
            )?)
            .add_field(field(
                "day",
                DataType::Int64,
                &IndexParams::invert(true, false)?,
            )?)
            .add_field(FieldSchema::new("start", DataType::Int64, false, 0)?)
            .add_field(FieldSchema::new("end", DataType::Int64, false, 0)?)
            .add_vector_field("vector", DataType::VectorFp32, size, vector);
        if words {
            let fts = IndexParams::fts(None, Some(&["lowercase"]), None)?;
            schema = schema
                .add_field(field("text", DataType::String, &fts)?)
                .add_field(field(
                    "english",
                    DataType::Int64,
                    &IndexParams::invert(false, false)?,
                )?);
        }
        Collection::create_and_open(place, &schema.build()?, None)
    })())
}

fn done_file(name: &str) -> &'static str {
    if name == "texts" {
        TEXTS_DONE
    } else {
        PHOTOS_DONE
    }
}

/// Delete a collection, and the list of what is in it first.
fn forget(folder: &Path, name: &str) -> Result<()> {
    for path in [folder.join(done_file(name)), folder.join(name)] {
        let gone = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        match gone {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("can't delete {}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

impl Index {
    fn open(models: &Path, folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let lock = File::create(folder.join("lock"))?;
        // Before anything is deleted as damaged: another process may use the folder. The
        // one of a server that just stopped needs a moment to end.
        let begin = Instant::now();
        while lock.try_lock().is_err() {
            ensure!(
                begin.elapsed() < Duration::from_secs(20),
                "another server uses this folder"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        z(zvec_rust::initialize(Some(
            &ConfigBuilder::new().memory_limit(256 << 20),
        )))?;
        let embed = TextEmbedding::from_files(models.join("model.fte"), models.join("vocab.tsv"))
            .map_err(|e| anyhow!(e))?;
        Ok(Self {
            texts: collection(folder, "texts", fasttextembed::DIM as u32, true)?,
            photos: collection(folder, "photos", 768, false)?,
            embed,
            see: None,
            read: None,
            folder: folder.into(),
            models: models.into(),
            _lock: lock,
        })
    }

    fn handle(&mut self, request: Request) -> Result<Answer> {
        match request {
            Request::Text {
                id,
                day,
                english,
                passages,
            } => {
                let mut docs = Vec::new();
                for (n, (start, end, text)) in passages.iter().enumerate() {
                    let vector = self.embed.try_embed_one(text).map_err(|e| anyhow!(e))?;
                    let mut doc = document(&id, n, day, (*start, *end), &vector)?;
                    z(doc.add_string("text", text))?;
                    z(doc.add_i64("english", i64::from(english)))?;
                    docs.push(doc);
                }
                keep(&self.texts, &docs)?;
                self.done(TEXTS_DONE, &id)?;
            }
            Request::Photos { id, day, files } => {
                let mut docs = Vec::new();
                for (n, path) in files {
                    match fs::read(&path)
                        .map_err(Into::into)
                        .and_then(|d| self.look(&d))
                    {
                        Ok(vector) => docs.push(document(&id, n, day, (n, n), &vector)?),
                        // It stays in the statement, but can't be found by its content
                        Err(e) => eprintln!("Search can't use photo {n} of {id}: {e:#}"),
                    }
                }
                keep(&self.photos, &docs)?;
                self.done(PHOTOS_DONE, &id)?;
            }
            Request::Remove { ids } => self.remove(&ids)?,
            Request::Find { text, photo, since } => {
                return self.find(&text, photo.as_deref(), since).map(Answer::Found);
            }
        }
        Ok(Answer::Done)
    }

    /// Remember, safe from a power cut, that a statement is in the index.
    fn done(&self, list: &str, id: &str) -> Result<()> {
        let mut f = File::options()
            .create(true)
            .append(true)
            .open(self.folder.join(list))?;
        f.write_all(format!("{id}\n").as_bytes())?;
        f.sync_all()?;
        Ok(())
    }

    /// Take deleted statements out. A database may keep deleted words on disk for a
    /// while, so the words are deleted with their whole collection, and the server
    /// then adds the statements that remain. That takes milliseconds for each. Photos
    /// take longer, but their entries hold no words and no picture.
    fn remove(&mut self, ids: &[String]) -> Result<()> {
        let gone: HashSet<&str> = ids.iter().map(String::as_str).collect();
        for id in ids {
            z(self.photos.delete_by_filter(&format!("statement = '{id}'")))?;
        }
        z(self.photos.flush())?;
        z(self.photos.optimize())?;
        z(self.photos.flush())?;
        let list = self.folder.join(PHOTOS_DONE);
        let kept: String = fs::read_to_string(&list)
            .unwrap_or_default()
            .lines()
            .filter(|id| !gone.contains(id))
            .map(|id| format!("{id}\n"))
            .collect();
        fs::write(&list, kept)?;

        // An empty one takes its place, because an open collection can't be deleted
        let spare = collection(&self.folder, "spare", 1, false)?;
        z(std::mem::replace(&mut self.texts, spare).try_close())?;
        forget(&self.folder, "texts")?;
        self.texts = collection(&self.folder, "texts", fasttextembed::DIM as u32, true)?;
        fs::remove_dir_all(self.folder.join("spare"))?;
        Ok(())
    }

    fn find(&mut self, text: &str, photo: Option<&str>, since: Option<i64>) -> Result<Found> {
        let text = text.trim();
        let day = since.map(|d| format!("day >= {d}"));
        let mut found = Found::default();
        if !text.is_empty() {
            found.texts = self.find_text(text, day.as_deref())?;
        }
        // The score means something different for a photo found by words than
        // for a photo found by another photo: they are two scales, so they are
        // two floors.
        let (vector, least) = match photo {
            Some(data) => {
                let data = BASE64_STANDARD.decode(data)?;
                let vector = self.look(&data).map_err(|e| {
                    eprintln!("Can't search with a photo: {e:#}");
                    UserError("This photo can't be read. Use a JPEG or PNG file.".into())
                })?;
                (Some(vector), LEAST_ALIKE_PHOTO)
            }
            None if text.is_empty() => (None, 0.0),
            None => (Some(self.imagine(text)?), LEAST_ALIKE_TEXT),
        };
        if let Some(vector) = vector {
            for doc in search(&self.photos, &vector, day.as_deref(), 12)? {
                if doc.get_score() < least {
                    continue;
                }
                let (Some(id), Some(n)) =
                    (z(doc.get_string("statement"))?, z(doc.get_i64("start"))?)
                else {
                    continue;
                };
                let n = usize::try_from(n)?;
                found.photos.push(PhotoHit { id, n });
            }
        }
        Ok(found)
    }

    fn find_text(&self, text: &str, day: Option<&str>) -> Result<Vec<TextHit>> {
        let mut docs = Vec::new();
        // Names of equipment such as GD-207 have no meaning: the words must be there
        let tags: Vec<Tag> = text
            .split_whitespace()
            .filter(|w| w.chars().any(char::is_numeric))
            .filter_map(Tag::new)
            .collect();
        if !tags.is_empty() {
            let words: Vec<&str> = tags.iter().map(|t| t.words.as_str()).collect();
            let mut fts = z(Fts::new())?;
            z(fts.set_match_string(&words.join(" ")))?;
            let mut query = z(SearchQuery::fts("text", &fts, 100))?;
            z(query.set_output_fields(&["statement", "start", "end", "text"]))?;
            if let Some(day) = day {
                z(query.set_filter(day))?;
            }
            for doc in z(self.texts.query(&query))? {
                let body = z(doc.get_string("text"))?.unwrap_or_default();
                if tags.iter().all(|t| t.pattern.is_match(&body)) {
                    docs.push(doc);
                }
            }
        }
        if tags.len() < text.split_whitespace().count() {
            let vector = self
                .embed
                .try_embed_one(&format!("{ASK}{text}"))
                .map_err(|e| anyhow!(e))?;
            let filter = match day {
                Some(day) => format!("english = 1 and {day}"),
                None => "english = 1".into(),
            };
            let near = search(&self.texts, &vector, Some(&filter), 40)?;
            docs.extend(near.into_iter().filter(|d| d.get_score() >= LEAST_SIMILAR));
        }
        // The best passage of each statement
        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        for doc in docs {
            let number = |name| -> Result<usize> {
                Ok(usize::try_from(
                    z(doc.get_i64(name))?.context("no position")?,
                )?)
            };
            let id = z(doc.get_string("statement"))?.context("no statement")?;
            if seen.insert(id.clone()) {
                hits.push(TextHit {
                    id,
                    start: number("start")?,
                    end: number("end")?,
                });
            }
        }
        hits.truncate(10);
        Ok(hits)
    }

    /// The vector of a photo.
    fn look(&mut self, data: &[u8]) -> Result<Vec<f32>> {
        let pixels = pixels(data)?;
        if self.see.is_none() {
            let path = self.models.join("siglip2-photo.onnx");
            let shape = f32::fact([1, 3, PHOTO_SIDE, PHOTO_SIDE]);
            self.see = Some(Network::load(&path, shape)?);
        }
        self.see.as_ref().expect("just loaded").run(pixels)
    }

    /// The vector of a photo that would fit these words.
    fn imagine(&mut self, text: &str) -> Result<Vec<f32>> {
        if self.read.is_none() {
            let words = Tokenizer::from_file(self.models.join("siglip2-tokenizer.json"))
                .map_err(|e| anyhow!("can't read the photo words: {e}"))?;
            let path = self.models.join("siglip2-text.onnx");
            let network = Network::load(&path, i64::fact([1, PHOTO_WORDS]))?;
            self.read = Some((words, network));
        }
        let (words, network) = self.read.as_ref().expect("just loaded");
        // The model was trained on lower case
        let encoded = words
            .encode(text.to_lowercase(), true)
            .map_err(|e| anyhow!("{e}"))?;
        let mut ids = vec![0i64; PHOTO_WORDS];
        for (to, from) in ids.iter_mut().zip(encoded.get_ids()) {
            *to = i64::from(*from);
        }
        network.run(Tensor::from_shape(&[1, PHOTO_WORDS], &ids)?)
    }
}

/// A word with a number, such as GD-207. People and machines also write GD 207 and
/// GD207.
struct Tag {
    /// To look up in the index.
    words: String,
    /// To check what was found.
    pattern: Regex,
}

impl Tag {
    fn new(word: &str) -> Option<Self> {
        static RUNS: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new(r"\p{L}+|\p{Nd}+").expect("fixed pattern"));
        let runs: Vec<&str> = RUNS.find_iter(word).map(|m| m.as_str()).collect();
        let pattern = Regex::new(&format!(r"(?i)\b{}\b", runs.join(r"[\W_]*"))).ok()?;
        (!runs.is_empty()).then(|| Self {
            words: format!("{} {}", runs.join(" "), runs.concat()),
            pattern,
        })
    }
}

fn document(id: &str, n: usize, day: i64, at: (usize, usize), vector: &[f32]) -> Result<Doc> {
    let mut doc = z(Doc::new())?;
    z(doc.try_set_pk(&format!("{id}-{n}")))?;
    z(doc.add_string("statement", id))?;
    z(doc.add_i64("day", day))?;
    z(doc.add_i64("start", i64::try_from(at.0)?))?;
    z(doc.add_i64("end", i64::try_from(at.1)?))?;
    z(doc.add_vector_f32("vector", vector))?;
    Ok(doc)
}

fn keep(to: &Collection, docs: &[Doc]) -> Result<()> {
    if !docs.is_empty() {
        let all: Vec<&Doc> = docs.iter().collect();
        let written = z(to.upsert(&all))?;
        if let Some(bad) = written.results.iter().find(|r| !r.success) {
            bail!("zvec did not keep an entry: {}", bad.message);
        }
        z(to.flush())?;
    }
    Ok(())
}

fn search(from: &Collection, vector: &[f32], filter: Option<&str>, n: i32) -> Result<Vec<Doc>> {
    let mut query = z(SearchQuery::new("vector", vector, n))?;
    z(query.set_output_fields(&["statement", "start", "end"]))?;
    if let Some(filter) = filter {
        z(query.set_filter(filter))?;
    }
    z(from.query(&query))
}

/// A photo as the model wants it: upright, 224 x 224, from -1 to 1.
fn pixels(data: &[u8]) -> Result<Tensor> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(512 << 20); // a small file can hold a huge picture
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut photo = DynamicImage::from_decoder(decoder)?;
    photo.apply_orientation(orientation);
    let side = PHOTO_SIDE as u32;
    let small = photo
        .resize_exact(side, side, image::imageops::FilterType::Triangle)
        .into_rgb8();
    let mut out = vec![0f32; 3 * PHOTO_SIDE * PHOTO_SIDE];
    for (i, pixel) in small.pixels().enumerate() {
        for (c, v) in pixel.0.iter().enumerate() {
            out[c * PHOTO_SIDE * PHOTO_SIDE + i] = f32::from(*v) / 127.5 - 1.0;
        }
    }
    Tensor::from_shape(&[1, 3, PHOTO_SIDE, PHOTO_SIDE], &out)
}

struct Network(std::sync::Arc<TypedRunnableModel>);

impl Network {
    fn load(path: &Path, input: impl Into<InferenceFact>) -> Result<Self> {
        let mut model = tract_onnx::onnx()
            .with_ignore_value_info(true)
            .with_ignore_output_shapes(true)
            .model_for_path(path)?
            .with_input_fact(0, input.into())?;
        // The last output is the vector of the whole picture or text
        let last = *model.output_outlets()?.last().context("no output")?;
        model = model.with_output_outlets(&[last])?;
        Ok(Self(model.into_optimized()?.into_runnable()?))
    }

    /// The vector, with length 1.
    fn run(&self, input: Tensor) -> Result<Vec<f32>> {
        let out = self.0.run(tvec!(input.into()))?;
        let mut v: Vec<f32> = out[0]
            .to_plain_array_view::<f32>()?
            .iter()
            .copied()
            .collect();
        let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        ensure!(length.is_normal(), "the photo model gave no result");
        v.iter_mut().for_each(|x| *x /= length);
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_found_however_it_is_written() {
        for asked in ["GD-207", "gd207", "GD-207?"] {
            let tag = Tag::new(asked).unwrap();
            for text in ["Detector GD-207 failed.", "at GD 207", "gd207"] {
                assert!(tag.pattern.is_match(text), "{asked} in {text}");
            }
            for text in ["GD-2071", "AGD-207", "GD-20 7x", "207"] {
                assert!(!tag.pattern.is_match(text), "{asked} in {text}");
            }
        }
        assert!(!Tag::new("20").unwrap().pattern.is_match("at 207"));
    }

    #[test]
    fn photos_are_turned_upright() {
        // Red on the left, blue on the right, with an EXIF note "turn right by 90 degrees"
        let mut photo = image::RgbImage::from_pixel(64, 64, image::Rgb([255, 0, 0]));
        for (x, _, p) in photo.enumerate_pixels_mut() {
            if x >= 32 {
                *p = image::Rgb([0, 0, 255]);
            }
        }
        let mut jpeg = Vec::new();
        photo
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        jpeg.splice(2..2, exif.iter().copied());
        let t = pixels(&jpeg).unwrap();
        let red = |y: usize, x: usize| {
            t.to_plain_array_view::<f32>().unwrap()[[0, 0, y, x].as_ref()] > 0.5
        };
        assert!(
            red(10, 10) && red(10, 210),
            "the left side is now at the top"
        );
        assert!(!red(210, 10) && !red(210, 210));
        assert!(pixels(b"not a photo").is_err());
    }
}

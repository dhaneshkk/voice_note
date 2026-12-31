//! The models this app offers, and their verified download.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One file, pinned to a version and a hash.
pub struct ModelFile {
    pub name: &'static str,
    url: &'static str,
    sha256: &'static str,
    size: u64,
}

pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    pub file: ModelFile,
    /// Finds the parts of a recording that hold speech.
    detector: ModelFile,
    /// Good enough to write statements. If not, it only gives previews and answers
    /// programs.
    pub statements: bool,
}

/// The only language of this app.
pub const LANGUAGE: &str = "en";

pub const MODELS: [Model; 3] = [
    Model {
        id: "nano",
        label: "Fast",
        file: ModelFile {
            name: "cohere-transcribe-2.0-nano-Q8_0.gguf",
            url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q8_0.gguf",
            sha256: "2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89",
            size: 527_797_280,
        },
        detector: SPEECH_DETECTOR,
        statements: true,
    },
    Model {
        id: "accurate",
        label: "More accurate, slower",
        file: ModelFile {
            name: "cohere-transcribe-2.0-Q8_0.gguf",
            url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-gguf/resolve/c5ee570b152bafdede71a08da15a10526d889209/cohere-transcribe-2.0-Q8_0.gguf",
            sha256: "5541edf296d1c2eac72aa299d653ad750dc1161c8986e1a3df560c3f1507d9ca",
            size: 2_352_361_856,
        },
        detector: SPEECH_DETECTOR,
        statements: true,
    },
    // Telegram's TinyASR. This file is for English, Russian and Ukrainian
    Model {
        id: "tiny",
        label: "Preview",
        file: ModelFile {
            name: "tinyasr-en-ru-uk.tzf.gz",
            url: "https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models/en-ru-uk.tzf.gz",
            sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
            size: 33_400_935,
        },
        detector: ModelFile {
            name: "tinyasr-silero-vad.onnx.gz",
            url: "https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models/silero_vad.onnx.gz",
            sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
            size: 1_936_861,
        },
        statements: false,
    },
];

/// Fixed text and no speech recognition, to try the app without a model.
pub const DEMO: Model = Model {
    id: "demo",
    label: "Demo",
    file: ModelFile {
        name: "demo",
        url: "",
        sha256: "",
        size: 0,
    },
    detector: SPEECH_DETECTOR,
    statements: true,
};

/// For the models of the speech engine. `tiny` has its own.
pub const SPEECH_DETECTOR: ModelFile = ModelFile {
    name: "silero-vad-v6.2-F32.gguf",
    url: "https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/resolve/97bbd75179f535e4708bccdf61e9278b8b60dfc7/silero-vad-v6.2-F32.gguf",
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    size: 1_241_056,
};

/// What search needs: FastTextEmbed's model and words for the statements, and SigLIP 2
/// for the photos.
pub const SEARCH: [ModelFile; 5] = [
    ModelFile {
        name: "model.fte",
        url: "https://github.com/cemsina/fasttextembed/releases/download/v1.0.0/model.fte",
        sha256: "a527daa2fe5cf8424f02d8d32e50836b0f1b8e9fcf29f24ae087182c2cbe3411",
        size: 66_561_280,
    },
    ModelFile {
        name: "vocab.tsv",
        url: "https://github.com/cemsina/fasttextembed/releases/download/v1.0.0/vocab.tsv",
        sha256: "9eb3a1e8659e4192a5b17e66fd8d108b07ca932a8951a14ec9b9150f98b676b7",
        size: 403_530,
    },
    ModelFile {
        name: "siglip2-photo.onnx",
        url: "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad/onnx/vision_model_quantized.onnx",
        sha256: "5f2b401c1a4fc095702a5d45348e17ad46c4f87064085365b43c6e8eaa5c0070",
        size: 94_553_333,
    },
    ModelFile {
        name: "siglip2-text.onnx",
        url: "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad/onnx/text_model_quantized.onnx",
        sha256: "3a0603d3a00c05a80a6ded4743c16aaac7b1e62cdcc7e362e7ce418659b96400",
        size: 283_438_275,
    },
    ModelFile {
        name: "siglip2-tokenizer.json",
        url: "https://huggingface.co/google/siglip2-base-patch16-224/resolve/75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2/tokenizer.json",
        sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
        size: 34_363_039,
    },
];

pub fn search_installed(folder: &Path) -> bool {
    cfg!(feature = "search") && SEARCH.iter().all(|f| f.ready(folder))
}

pub fn find(id: &str) -> Option<&'static Model> {
    static ALL: [Model; 3] = MODELS;
    static ONLY_DEMO: Model = DEMO;
    if id == DEMO.id {
        return Some(&ONLY_DEMO);
    }
    ALL.iter().find(|m| m.id == id)
}

impl Model {
    pub fn installed(&self, folder: &Path) -> bool {
        self.id == DEMO.id || (self.file.ready(folder) && self.detector.ready(folder))
    }

    pub fn download(&self, folder: &Path) -> Result<()> {
        self.detector.download(folder)?;
        self.file.download(folder)
    }

    /// The model file and its detector, to load them.
    #[cfg(feature = "live")]
    pub fn paths(&self, folder: &Path) -> [PathBuf; 2] {
        [self.file.path(folder), self.detector.path(folder)]
    }
}

impl ModelFile {
    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(self.name)
    }

    /// Downloads are only renamed into place after the hash matched, so the size is
    /// enough to see that the file is whole.
    fn ready(&self, folder: &Path) -> bool {
        fs::metadata(self.path(folder)).is_ok_and(|m| m.len() == self.size)
    }

    /// Download into `folder`, unless it is already there. An interrupted download
    /// continues where it stopped.
    pub fn download(&self, folder: &Path) -> Result<()> {
        if self.ready(folder) {
            println!("{} is already there", self.name);
            return Ok(());
        }
        fs::create_dir_all(folder).with_context(|| format!("can't create {}", folder.display()))?;
        let part = folder.join(format!("{}.part", self.name));
        let mut hash = Sha256::new();
        let mut have = 0;
        if let Ok(mut old) = File::open(&part) {
            have = std::io::copy(&mut old, &mut hash)?;
            if have >= self.size {
                fs::remove_file(&part)?;
                hash = Sha256::new();
                have = 0;
            }
        }
        println!("Downloading {} ({} MB)", self.name, self.size / 1_000_000);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build()
            .into();
        let mut request = agent.get(self.url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let response = request.call().context("the download did not start")?;
        if have > 0 && response.status() != 206 {
            // The server sends the whole file again
            hash = Sha256::new();
            have = 0;
        }
        let mut file = File::options()
            .create(true)
            .write(true)
            .append(have > 0)
            .truncate(have == 0)
            .open(&part)?;
        let mut body = response
            .into_body()
            .into_reader()
            .take(self.size - have + 1);
        let mut block = vec![0; 1 << 20];
        let mut shown = have * 10 / self.size;
        loop {
            let n = body
                .read(&mut block)
                .context("the download stopped, run it again to continue")?;
            if n == 0 {
                break;
            }
            file.write_all(&block[..n])?;
            hash.update(&block[..n]);
            have += n as u64;
            if have * 10 / self.size > shown {
                shown = have * 10 / self.size;
                println!("  {}%", (shown * 10).min(100));
            }
        }
        file.sync_all()?;
        if have < self.size {
            bail!("the download stopped, run it again to continue");
        }
        if hex(&hash.finalize()) != self.sha256 {
            fs::remove_file(&part)?;
            bail!("{} is not the expected file, so it was deleted", self.name);
        }
        fs::rename(&part, self.path(folder))?;
        Ok(())
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

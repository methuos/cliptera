//! The models Speaker View looks and listens with: where each comes from,
//! under which licence, and setting them up. Nothing of them is part of
//! Cliptera or handed on by it: each is downloaded from those who publish it
//! when the user asks for it, always the same version, and checked.

use std::path::{Path, PathBuf};

use ort::session::Session;

use super::voices::{self, Listener};
use super::watcher::Models;
use super::{checkpoint, lrasd};
use crate::domain::director::voices::VoiceSpace;
use crate::infrastructure::managed_tools::{self, tools_root, BigFile};
use crate::infrastructure::onnx_runtime;
use crate::infrastructure::speech::Setup;

const FACES: &str = "face_detection_yunet_2023mar.onnx";
const SPEAKER: &str = "lr_asd_ava.model";
const SPEAKS: &str = "segmentation-3.0.onnx";
const PITCHES: &str = "wespeaker-fbank.onnx";
const DESCRIBES: &str = "wespeaker-multimask-tail.onnx";

macro_rules! speakrs {
    ($file:literal) => {
        concat!(
            "https://huggingface.co/avencera/speakrs-models/resolve/",
            "38591841aca2fc658a56acc850b19cc95ef7af7e/",
            $file
        )
    };
}

/// Where a file comes from and who may use it how.
struct Source {
    file: &'static str,
    download: BigFile<'static>,
    what: &'static str,
    licence: &'static str,
    by: &'static str,
}

const PYANNOTE: &str = "pyannote (Hervé Bredin and others), community-1";
const CC_BY: &str = "CC BY 4.0";

const SOURCES: [Source; 11] = [
    Source {
        file: FACES,
        download: BigFile {
            url: "https://huggingface.co/opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310/face_detection_yunet_2023mar.onnx",
            sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
            size: 232_589,
        },
        what: "YuNet, finds faces",
        licence: "MIT",
        by: "Shiqi Yu and others, OpenCV",
    },
    Source {
        file: SPEAKER,
        download: BigFile {
            url: "https://raw.githubusercontent.com/Junhua-Liao/LR-ASD/1b6dcd2d8fc2895683de6508ec6294ec47d388ca/weight/pretrain_AVA.model",
            sha256: "85e6c77fc981595234790d1e128ebb60352d37726b2445e0ef8891e2512fe9e3",
            size: 3_426_337,
        },
        what: "LR-ASD, tells whose mouth goes with the voice. Trained on AVA-ActiveSpeaker (Google, CC BY 4.0)",
        licence: "MIT",
        by: "Junhua Liao and others",
    },
    Source {
        file: SPEAKS,
        download: BigFile {
            url: speakrs!("segmentation-3.0.onnx"),
            sha256: "038b971741ed623af9773ecafdefa4b7bc523520099c2a68f8568b24189e8ad9",
            size: 5_916_308,
        },
        what: "pyannote segmentation 3.0, hears when up to three people speak",
        licence: "MIT",
        by: "pyannote (Hervé Bredin and others), CNRS",
    },
    Source {
        file: PITCHES,
        download: BigFile {
            url: speakrs!("wespeaker-fbank.onnx"),
            sha256: "67e4e9772eb344eafdbae0ca14b82129e67ade4bb980eb99e49f3d2a3c01a4a9",
            size: 110_476,
        },
        what: "The sound as WeSpeaker takes it",
        licence: CC_BY,
        by: "WeSpeaker, speakrs",
    },
    Source {
        file: DESCRIBES,
        download: BigFile {
            url: speakrs!("wespeaker-multimask-tail.onnx"),
            sha256: "3695eeb26e875c606d5b5d82314f08dbcbb685d691837c035d7ea690863c64ea",
            size: 26_777_461,
        },
        what: "WeSpeaker ResNet34-LM, tells voices apart. Trained on VoxCeleb",
        licence: CC_BY,
        by: "WeSpeaker, pyannote",
    },
    Source {
        file: "plda_lda.npy",
        download: BigFile {
            url: speakrs!("plda_lda.npy"),
            sha256: "e20c9b012bebd1aabda5a38a127e63a43cf35debdc502715fc143e2fb6bc3c4b",
            size: 131_200,
        },
        what: "How voices differ",
        licence: CC_BY,
        by: PYANNOTE,
    },
    Source {
        file: "plda_mean1.npy",
        download: BigFile {
            url: speakrs!("plda_mean1.npy"),
            sha256: "e424c0c352182aa8e0f555dec1f3b30e29a20b9ed6b25d339f112af92e51e36f",
            size: 2_176,
        },
        what: "How voices differ",
        licence: CC_BY,
        by: PYANNOTE,
    },
    Source {
        file: "plda_mean2.npy",
        download: BigFile {
            url: speakrs!("plda_mean2.npy"),
            sha256: "6f6fb708a2037197b5b84ffeaa8f140cb878088fbecd6ab042ad26a7691bd2cf",
            size: 640,
        },
        what: "How voices differ",
        licence: CC_BY,
        by: PYANNOTE,
    },
    Source {
        file: "plda_mu.npy",
        download: BigFile {
            url: speakrs!("plda_mu.npy"),
            sha256: "d286d48acf99bbc1ed1502fed0a3e361ae5626ce1870c8be9f7397c5e47886c6",
            size: 1_152,
        },
        what: "How voices differ",
        licence: CC_BY,
        by: PYANNOTE,
    },
    Source {
        file: "plda_psi.npy",
        download: BigFile {
            url: speakrs!("plda_psi.npy"),
            sha256: "d7128c9ed2f28a9781971805131129f077c04f948e2df12e52dcdb99f2b4e5f5",
            size: 1_152,
        },
        what: "How voices differ",
        licence: CC_BY,
        by: PYANNOTE,
    },
    Source {
        file: "plda_tr.npy",
        download: BigFile {
            url: speakrs!("plda_tr.npy"),
            sha256: "e700b68cb319de3fafb5fa093eb9222c23c447084741f8d3a533640d425510ee",
            size: 131_200,
        },
        what: "How voices differ",
        licence: CC_BY,
        by: PYANNOTE,
    },
];

const BUSY: &str = "Speaker View is already being set up in another Cliptera window";
const NAMES: &str = "MODELS.txt";

/// Set up, and with these files.
#[derive(Debug, Clone)]
pub struct Files {
    library: PathBuf,
    home: PathBuf,
}

/// The folder the models are kept in.
pub fn home() -> Option<PathBuf> {
    tools_root().ok().map(|root| root.join("director"))
}

pub fn files_in(home: &Path) -> Option<Files> {
    let whole = |source: &Source| {
        let file = std::fs::metadata(home.join(source.file));
        file.is_ok_and(|file| file.len() == source.download.size)
    };
    SOURCES.iter().all(whole).then_some(Files {
        library: onnx_runtime::library()?,
        home: home.to_owned(),
    })
}

/// Megabytes still to download, as far as is known.
pub fn size(home: &Path) -> u32 {
    let there = |source: &&Source| !home.join(source.file).is_file();
    let models = SOURCES.iter().filter(there).map(|s| s.download.size as f64);
    let runtime = match onnx_runtime::library() {
        Some(_) => 0.0,
        None => onnx_runtime::DOWNLOAD,
    };
    ((models.sum::<f64>() + runtime) / 1e6).ceil() as u32
}

/// Blocking. What was downloaded stays when it is stopped, and a download
/// goes on where it was.
pub fn install(home: &Path, setup: &Setup) -> Result<(), String> {
    let _lock = onnx_runtime::lock(home, setup, BUSY)?;
    let runtime = match onnx_runtime::library() {
        Some(_) => 0.0,
        None => onnx_runtime::DOWNLOAD,
    };
    let models: f64 = SOURCES.iter().map(|s| s.download.size as f64).sum();
    let whole = runtime + models;
    let text = format!("Downloading Speaker View ({} MB)", size(home).max(1));
    let step = setup.step(&text);
    if runtime > 0.0 {
        let shared = onnx_runtime::home().ok_or("Cannot locate the per-user data folder")?;
        let _lock = onnx_runtime::lock(&shared, setup, BUSY)?;
        onnx_runtime::install(&shared, &|bytes| step.show(bytes / whole))?;
    }
    let mut done = runtime;
    for source in &SOURCES {
        let file = &source.download;
        managed_tools::download_big(file, &home.join(source.file), &|share| {
            step.show(((done + share * file.size as f64) / whole).min(0.99))
        })
        .map_err(|e| format!("{}: {e}", source.file))?;
        done += file.size as f64;
    }
    std::fs::write(home.join(NAMES), about()).map_err(|e| e.to_string())?;
    let files = files_in(home).ok_or("Speaker View is missing after the installation")?;
    if !setup.goes_on() {
        return Err(managed_tools::STOPPED.into());
    }
    // That all of it runs here.
    files.eyes(1)?;
    files.ears(1).map(|_| ())
}

/// What is in the folder, for whoever looks there.
fn about() -> String {
    let mut text = String::from(
        "Cliptera downloaded these files for Speaker View from those who publish them.\n",
    );
    for source in &SOURCES {
        text.push_str(&format!(
            "\n{}\n  {}\n  By: {}\n  Licence: {}\n  From: {}\n  SHA-256: {}\n",
            source.file,
            source.what,
            source.by,
            source.licence,
            source.download.url,
            source.download.sha256
        ));
    }
    text
}

impl Files {
    fn session(&self, model: Model, threads: usize) -> Result<Session, String> {
        let runtime = onnx_runtime::load(&self.library)?;
        let (name, made) = match model {
            Model::File(name) => (name, None),
            Model::Made(name, bytes) => (name, Some(bytes)),
        };
        (|| {
            let mut builder = Session::builder(runtime)?
                .with_intra_threads(threads)?
                // Waiting for the next picture must not keep a core busy.
                .with_intra_op_spinning(false)?;
            match made {
                Some(bytes) => builder.commit_from_memory(&bytes),
                None => builder.commit_from_file(self.home.join(name)),
            }
        })()
        .map_err(|e: ort::Error| format!("{name}: {e}"))
    }

    /// What finds faces and tells who speaks.
    pub fn eyes(&self, threads: usize) -> Result<Models, String> {
        let broken = |e: String| format!("{SPEAKER}: {e}");
        let weights = std::fs::read(self.home.join(SPEAKER)).map_err(|e| broken(e.to_string()))?;
        let parts = checkpoint::read(&weights).and_then(|w| lrasd::build(&w));
        let parts = parts.map_err(broken)?;
        Ok(Models {
            faces: self.session(Model::File(FACES), threads)?,
            face: self.session(Model::Made(SPEAKER, parts.face), threads)?,
            sound: self.session(Model::Made(SPEAKER, parts.sound), 1)?,
            together: self.session(Model::Made(SPEAKER, parts.together), 1)?,
        })
    }

    /// What tells voices apart.
    pub fn ears(&self, threads: usize) -> Result<(Listener, VoiceSpace), String> {
        let listener = Listener {
            speaks: self.session(Model::File(SPEAKS), threads)?,
            pitches: self.session(Model::File(PITCHES), threads)?,
            describes: self.session(Model::File(DESCRIBES), threads)?,
        };
        Ok((listener, voices::space(&self.home)?))
    }
}

enum Model {
    File(&'static str),
    /// Put together from the weights of this file.
    Made(&'static str, Vec<u8>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_names_one_version_and_its_licence() {
        for source in &SOURCES {
            let url = source.download.url;
            assert!(url.starts_with("https://"), "{url}");
            // A commit, never a branch, which may change.
            let commit =
                |part: &str| part.len() == 40 && part.chars().all(|c| c.is_ascii_hexdigit());
            assert!(url.split('/').any(commit), "{url}");
            assert_eq!(source.download.sha256.len(), 64);
            assert!(["MIT", CC_BY].contains(&source.licence));
            assert!(about().contains(source.download.sha256));
        }
    }

    #[test]
    fn a_model_that_is_missing_or_cut_short_is_no_model() {
        let home = tempfile::tempdir().unwrap();
        assert!(files_in(home.path()).is_none());
        for source in &SOURCES {
            std::fs::write(home.path().join(source.file), b"not a model").unwrap();
        }
        assert!(files_in(home.path()).is_none());
    }

    #[test]
    fn broken_weights_are_told_about_and_never_run() {
        for bytes in [&b""[..], b"PK\x03\x04 nothing", &[0xFF; 4096]] {
            let made = checkpoint::read(bytes).and_then(|w| lrasd::build(&w).map(|_| ()));
            assert!(made.is_err());
        }
    }
}

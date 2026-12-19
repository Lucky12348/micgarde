//! Local noise reduction models, on 480-sample 48 kHz frames: RNNoise (built-in model, the
//! default, or a `.rnnn` model file) and DeepFilterNet (`.tar.gz` model file).
//!
//! Model files come from MODELS_DIR, which only administrators can write. Loading is still
//! guarded: a file the inference library cannot handle must not take down the audio
//! service, it is refused and the caller keeps the current model.

use std::path::Path;

use df::tract::{DfParams, DfTract, RuntimeParams};
use micgarde_shared::{is_valid_model_file, FRAME, MODELS_DIR, MODEL_DEFAULT, MODEL_RNNOISE};
use ndarray::Array2;
use nnnoiseless::{DenoiseState, RnnModel};

pub enum Model {
    DeepFilter { model: Box<DfTract>, atten_db: f32 },
    RnNoise(Box<DenoiseState<'static>>),
}

/// A model built on a loader thread and handed whole to the audio thread.
pub struct Handover(pub Model);

// SAFETY: DfTract is !Send only because of the `Rc`s inside its graph. Every one of them
// belongs to this model: the loader thread creates it, keeps no clone, and moves the whole
// value out; afterwards only one thread at a time (the audio engine's) touches it.
unsafe impl Send for Handover {}

/// RNNoise works on samples in the 16-bit range.
const RNN_SCALE: f32 = 32768.0;

impl Model {
    /// Loads a model by name (MODEL_* or a file of MODELS_DIR).
    pub fn load(name: &str, atten_db: f32) -> Result<Model, String> {
        if name == MODEL_DEFAULT || name == MODEL_RNNOISE {
            return Ok(Model::RnNoise(DenoiseState::new()));
        }
        if !is_valid_model_file(name) {
            return Err(format!("invalid model name: {name}"));
        }
        Self::load_path(&Path::new(MODELS_DIR).join(name), atten_db)
    }

    /// Loads a model file (`.rnnn` RNNoise, otherwise DeepFilterNet `.tar.gz`).
    pub fn load_path(path: &Path, atten_db: f32) -> Result<Model, String> {
        let path = path.to_path_buf();
        guarded(move || {
            if path.extension().is_some_and(|e| e == "rnnn") {
                let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let model = rnnn_model(&text).ok_or("not an RNNoise model")?;
                Ok(Model::RnNoise(DenoiseState::from_model(model)))
            } else {
                let dfp = DfParams::new(path.clone()).map_err(|e| format!("{}: {e}", path.display()))?;
                deepfilter(dfp, atten_db)
            }
        })
    }

    /// Processes one frame; false if the model failed (the caller then passes the sound through).
    pub fn process(&mut self, noisy: &Array2<f32>, enhanced: &mut Array2<f32>, atten_db: f32) -> bool {
        match self {
            Model::DeepFilter { model, atten_db: current } => {
                if atten_db != *current {
                    model.set_atten_lim(atten_db);
                    *current = atten_db;
                }
                model.process(noisy.view(), enhanced.view_mut()).is_ok()
            }
            Model::RnNoise(state) => {
                let (Some(input), Some(output)) = (noisy.as_slice(), enhanced.as_slice_mut()) else { return false };
                let mut scaled = [0f32; FRAME];
                for (s, &x) in scaled.iter_mut().zip(input) {
                    *s = x * RNN_SCALE;
                }
                state.process_frame(output, &scaled);
                // Same strength scale as DeepFilterNet: at most `atten_db` of reduction.
                let floor = if atten_db >= 100.0 { 0.0 } else { 10f32.powf(-atten_db / 20.0) };
                for (o, &x) in output.iter_mut().zip(input) {
                    let clean = *o / RNN_SCALE;
                    *o = clean + floor * (x - clean);
                }
                true
            }
        }
    }

    /// Resets the model's state (after a pause in its use).
    pub fn reset(&mut self) {
        if let Model::DeepFilter { model, .. } = self {
            let _ = model.init();
        }
    }
}

/// Runs a loader, turning a panic of the inference library into an error.
fn guarded(load: impl FnOnce() -> Result<Model, String> + std::panic::UnwindSafe) -> Result<Model, String> {
    std::panic::catch_unwind(load).unwrap_or_else(|_| Err("the model could not be read".into()))
}

fn deepfilter(dfp: DfParams, atten_db: f32) -> Result<Model, String> {
    let params = RuntimeParams::default_with_ch(1).with_atten_lim(atten_db);
    let model = DfTract::new(dfp, &params).map_err(|e| format!("DeepFilterNet model: {e}"))?;
    if model.sr != 48_000 || model.hop_size != FRAME {
        return Err(format!("unsupported model ({} Hz, {}-sample frames)", model.sr, model.hop_size));
    }
    Ok(Model::DeepFilter { model: Box::new(model), atten_db })
}

/// RNNoise text model (`rnnoise-nu model file version 1`) → nnnoiseless model: the same
/// integers, as signed bytes.
fn rnnn_model(text: &str) -> Option<RnnModel> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "rnnoise-nu model file version 1" {
        return None;
    }
    let bytes: Option<Vec<u8>> = lines.flat_map(str::split_whitespace).map(|n| n.parse::<i32>().ok().map(|v| v as i8 as u8)).collect();
    RnnModel::from_bytes(&bytes?)
}

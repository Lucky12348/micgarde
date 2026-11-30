//! Réduction de bruit DeepFilterNet3 sur un signal mono 48 kHz, par blocs de taille quelconque.
//!
//! Le modèle travaille par trames fixes (hop = 480 échantillons = 10 ms) : des files circulaires
//! préallouées découplent la taille des blocs du moteur audio de celle du modèle. La sortie est
//! retardée d'une trame (10 ms), latence constante que la réduction soit active ou non.

use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};
use std::time::Instant;

use micgarde_shared::{Control, ENGINE_DEEPFILTER, ENGINE_EXTERNAL, EXTERNAL_LAG, FRAME, RING};

use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;

use crate::log;

pub const SAMPLE_RATE: u32 = 48_000;
const FIFO_CAPACITY: usize = 8192;

/// File circulaire de f32 sans allocation après création.
struct Fifo {
    buf: Vec<f32>,
    read: usize,
    len: usize,
}

impl Fifo {
    fn new(capacity: usize) -> Self {
        Fifo { buf: vec![0.0; capacity], read: 0, len: 0 }
    }

    fn len(&self) -> usize {
        self.len
    }

    /// Ajoute ce qui tient ; le surplus est perdu (ne se produit pas en régime normal).
    fn push(&mut self, data: &[f32]) {
        let cap = self.buf.len();
        for &s in data.iter().take(cap - self.len) {
            let write = (self.read + self.len) % cap;
            self.buf[write] = s;
            self.len += 1;
        }
    }

    /// Remplit `out` ; complète par du silence s'il manque des échantillons.
    fn pop(&mut self, out: &mut [f32]) {
        let cap = self.buf.len();
        for slot in out.iter_mut() {
            if self.len == 0 {
                *slot = 0.0;
                continue;
            }
            *slot = self.buf[self.read];
            self.read = (self.read + 1) % cap;
            self.len -= 1;
        }
    }
}

pub struct Dsp {
    model: DfTract,
    hop: usize,
    input: Fifo,
    output: Fifo,
    noisy: Array2<f32>,
    enhanced: Array2<f32>,
    atten_db: f32,
    load: f32,
    failed: bool,
    /// Blocs bruts déjà envoyés au moteur externe (repli si un bloc revient en retard).
    sent: Vec<[f32; FRAME]>,
    /// Dernière valeur vue du battement du moteur externe, et blocs écoulés depuis.
    external_beat: u32,
    beat_age: u32,
    /// Identifiant de cette instance pour la propriété du canal externe, et suivi du
    /// battement du propriétaire actuel (pour reprendre un canal abandonné).
    id: u32,
    owner_beat: u32,
    owner_age: u32,
    /// Le bloc précédent est-il passé par le moteur externe ? (réinitialisation au retour)
    was_external: bool,
}

static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Le moteur externe est considéré vivant s'il a battu dans les 30 derniers blocs (300 ms).
const EXTERNAL_TIMEOUT_BLOCKS: u32 = 30;

impl Dsp {
    pub fn new(atten_db: f32) -> Result<Self, String> {
        let params = RuntimeParams::default_with_ch(1).with_atten_lim(atten_db);
        let model = DfTract::new(DfParams::default(), &params).map_err(|e| format!("modèle DeepFilterNet : {e}"))?;
        if model.sr != SAMPLE_RATE as usize {
            return Err(format!("fréquence du modèle inattendue : {}", model.sr));
        }
        let hop = model.hop_size;
        let mut output = Fifo::new(FIFO_CAPACITY);
        output.push(&vec![0.0; hop]); // une trame de marge : latence fixe de 10 ms
        Ok(Dsp {
            model,
            hop,
            input: Fifo::new(FIFO_CAPACITY),
            output,
            noisy: Array2::zeros((1, hop)),
            enhanced: Array2::zeros((1, hop)),
            atten_db,
            load: 0.0,
            failed: false,
            sent: vec![[0.0; FRAME]; RING],
            external_beat: 0,
            beat_age: EXTERNAL_TIMEOUT_BLOCKS,
            // unique par processus et entre processus (audiodg redémarre avec un autre pid)
            id: (std::process::id() << 12) ^ NEXT_ID.fetch_add(1, Relaxed) | 1,
            owner_beat: 0,
            owner_age: 0,
            was_external: false,
        })
    }

    /// Réserve le canal externe pour ce flux : libre, déjà à nous, ou abandonné (son
    /// propriétaire ne bat plus depuis 30 blocs).
    fn claim_channel(&mut self, c: &Control) -> bool {
        let owner = c.owner.load(Acquire);
        if owner == self.id {
            c.owner_beat.fetch_add(1, Relaxed);
            return true;
        }
        let beat = c.owner_beat.load(Relaxed);
        if beat != self.owner_beat {
            self.owner_beat = beat;
            self.owner_age = 0;
        } else {
            self.owner_age = self.owner_age.saturating_add(1);
        }
        let free = owner == 0 || self.owner_age >= EXTERNAL_TIMEOUT_BLOCKS;
        free && c.owner.compare_exchange(owner, self.id, AcqRel, Relaxed).is_ok()
    }

    /// Moteur externe demandé et vivant (son battement avance).
    fn external_alive(&mut self, c: &Control) -> bool {
        let beat = c.external_beat.load(Relaxed);
        if beat != self.external_beat {
            self.external_beat = beat;
            self.beat_age = 0;
        } else {
            self.beat_age = self.beat_age.saturating_add(1);
        }
        c.engine.load(Relaxed) == ENGINE_EXTERNAL && self.beat_age < EXTERNAL_TIMEOUT_BLOCKS
    }

    /// Envoie le bloc courant au moteur externe et récupère celui envoyé EXTERNAL_LAG blocs
    /// plus tôt ; s'il n'est pas prêt, on restitue ce bloc brut (pas de trou dans le son).
    fn process_external(&mut self, c: &Control) {
        let seq = c.in_seq.load(Relaxed);
        let slot = seq as usize % RING;
        let noisy = self.noisy.as_slice().expect("contigu");
        Control::write_frame(&c.input[slot], noisy);
        self.sent[slot].copy_from_slice(noisy);
        c.in_seq.store(seq.wrapping_add(1), Release);
        crate::control::signal_audio();

        let want = seq.wrapping_sub(EXTERNAL_LAG);
        let ready = c.out_seq.load(Acquire).wrapping_sub(want) as i32 > 0;
        let out = self.enhanced.as_slice_mut().expect("contigu");
        if ready {
            Control::read_frame(&c.output[want as usize % RING], out);
            // Données venant d'un autre processus : on borne (pas de NaN/infini ni de saturation).
            for s in out.iter_mut() {
                *s = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            }
        } else {
            out.copy_from_slice(&self.sent[want as usize % RING]);
            c.misses.fetch_add(1, Relaxed);
        }
    }

    /// Charge moyenne : temps de calcul / durée audio (0.02 = 2 % d'un cœur).
    pub fn load(&self) -> f32 {
        self.load
    }

    /// Traite `io` (mono) sur place, avec DeepFilterNet ou le moteur externe (appli) s'il est
    /// demandé et vivant.
    pub fn process(&mut self, io: &mut [f32], enabled: bool, atten_db: f32, control: Option<&Control>) {
        self.input.push(io);
        while self.input.len() >= self.hop {
            let noisy = self.noisy.as_slice_mut().expect("contigu");
            self.input.pop(noisy);
            let external = match control {
                Some(c) if self.hop == FRAME && enabled => self.external_alive(c) && self.claim_channel(c),
                _ => false,
            };
            if let Some(c) = control {
                if external {
                    c.active_engine.store(ENGINE_EXTERNAL, Relaxed);
                } else {
                    // on rend le canal si on le tenait, et seul un flux sans concurrent externe
                    // annonce DeepFilterNet (sinon il écraserait l'info du propriétaire)
                    let _ = c.owner.compare_exchange(self.id, 0, AcqRel, Relaxed);
                    if c.owner.load(Relaxed) == 0 {
                        c.active_engine.store(ENGINE_DEEPFILTER, Relaxed);
                    }
                }
            }
            // Retour sur DeepFilterNet après le moteur externe : l'état interne du modèle date de
            // la dernière fois qu'il a servi, on le remet à zéro pour éviter un passage dégradé.
            if self.was_external && !external {
                let _ = self.model.init();
            }
            self.was_external = external;
            if enabled && external {
                self.process_external(control.expect("vérifié ci-dessus"));
            } else if enabled && !self.failed {
                if atten_db != self.atten_db {
                    self.model.set_atten_lim(atten_db);
                    self.atten_db = atten_db;
                }
                let started = Instant::now();
                if let Err(e) = self.model.process(self.noisy.view(), self.enhanced.view_mut()) {
                    log(&format!("Erreur DeepFilterNet, réduction désactivée : {e}"));
                    self.failed = true;
                    self.enhanced.assign(&self.noisy);
                }
                let ratio = started.elapsed().as_secs_f32() * SAMPLE_RATE as f32 / self.hop as f32;
                self.load = self.load * 0.98 + ratio * 0.02;
            } else {
                self.enhanced.assign(&self.noisy);
            }
            self.output.push(self.enhanced.as_slice().expect("contigu"));
        }
        self.output.pop(io);
    }
}

impl Drop for Dsp {
    /// Flux arrêté : libère le canal externe pour qu'un autre flux le reprenne sans attendre.
    fn drop(&mut self) {
        if let Some(c) = crate::control::get() {
            let _ = c.owner.compare_exchange(self.id, 0, AcqRel, Relaxed);
        }
    }
}

//! ASIO natif DSD (Windows uniquement) — backend DSD uniquement.
//!
//! Les fichiers DSD sont envoyés au DAC **sans conversion PCM** via les sample
//! types `ASIOSTDSD*` du pilote ASIO du constructeur. Les fichiers PCM ne
//! passent PAS ici (voir `create_symphonia_output` qui mappe `AsioDsd` vers
//! `WasapiExclusive`).
//!
//! Architecture (décision ticket 04) :
//! - bindings `ndsd-asio-sys` (pas de CPAL — son backend ASIO est PCM-only),
//! - décodeur `DsdContainerReader` du repo (DSF/DFF), bit-reverse via
//!   `u8::reverse_bits()` (nos décodeurs livrent du LSB-first),
//! - ouverture/fermeture **par piste** (pas de moteur persistant),
//! - repli sur DoP/PCM en cas d'échec (géré par l'appelant `audio_player.rs`).

#![cfg(target_os = "windows")]

use std::ffi::{c_char, c_long, c_void, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter};

use crate::core::audio_decoder::dsd::dsd_container::DsdContainerReader;
use crate::core::audio_player::pipeline_info::{dsd_label, PlaybackPipelineInfo, Repli};

use ndsd_asio_sys::bindings::asio_import as ai;

const ASE_OK: i32 = 0;
const ASE_SUCCESS: i32 = 0x3f4847a0;
const MAX_CHANNELS: usize = 32;

// `asioMessage` selectors (asio.h — absents de la liste allowlist bindgen).
const K_ASIO_SELECTOR_SUPPORTED: c_long = 1;
const K_ASIO_ENGINE_VERSION: c_long = 2;
const K_ASIO_RESET_REQUEST: c_long = 3;
const K_ASIO_RESYNC_REQUEST: c_long = 5;
const K_ASIO_LATENCIES_CHANGED: c_long = 6;
const K_ASIO_SUPPORTS_TIME_INFO: c_long = 7;
const K_ASIO_SUPPORTS_TIME_CODE: c_long = 8;
const K_ASIO_SUPPORTS_INPUT_MONITOR: c_long = 10;

fn asio_ok(code: i32) -> bool {
    code == ASE_OK || code == ASE_SUCCESS
}

#[link(name = "user32")]
extern "system" {
    fn GetDesktopWindow() -> *mut c_void;
}

/// Sample type DSD annoncé par le pilote (après passage en mode DSD).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DsdFormat {
    Lsb1, // 32
    Msb1, // 33
    Ner8, // 40
}

fn detect_dsd_format(sample_type: i64) -> Option<DsdFormat> {
    match sample_type {
        32 => Some(DsdFormat::Lsb1),
        33 => Some(DsdFormat::Msb1),
        40 => Some(DsdFormat::Ner8),
        _ => None,
    }
}

/// Contrôle partagé avec la boucle d'attente (atomiques, pas de verrou).
struct PlayCtl {
    is_paused: Arc<AtomicBool>,
    is_stopped: Arc<AtomicBool>,
    frames_played: Arc<AtomicUsize>,
    decoder_done: Arc<AtomicBool>,
    audio_started: Arc<AtomicBool>,
    started_ok: Arc<AtomicBool>,
    seek_request: Arc<AtomicU64>, // bits f64, 0 = aucun seek
    last_seek: AtomicU64,         // bits f64 du dernier seek appliqué
}

/// État du render, détenu par le callback global ASIO (thread du pilote).
struct RenderState {
    buffer_infos: [ai::ASIOBufferInfo; MAX_CHANNELS],
    channels: usize,
    bytes_per_channel: usize,
    decoder: Box<dyn DsdContainerReader + Send>,
    leftover: Vec<Vec<u8>>,
    need_reverse: bool,
    ctl: Arc<PlayCtl>,
    // ── Diagnostic (thread du pilote uniquement, pas d'atomic nécessaire) ──
    /// Nombre de callbacks servis depuis le démarrage.
    diag_callbacks: usize,
    /// Sous-exécutions : `leftover` insuffisant pour une ou plusieurs voies.
    diag_underruns: usize,
    /// Blocs envoyés en silence parce que paused/stopped était levé.
    diag_silence: usize,
}
unsafe impl Send for RenderState {}

static RENDER: Mutex<Option<Box<RenderState>>> = Mutex::new(None);

/// `true` si le pilote accepte `ASIOOutputReady()` (sonde avant `ASIOStart`).
/// Le callback doit alors le rappeler après avoir rempli les buffers, sinon
/// certains pilotes ne présentent jamais les données au DAC.
static POST_OUTPUT: AtomicBool = AtomicBool::new(false);

/// Callback `bufferSwitch` global (ASIO exige des pointeurs de fonction nus).
extern "C" fn on_buffer_switch(index: c_long, _direct: c_long) {
    let Ok(mut guard) = RENDER.lock() else {
        return;
    };
    let Some(state) = guard.as_mut() else {
        return;
    };
    state.fill(index as usize);
    // Certains pilotes (dont des Thesycon/XMOS) n'exposent le buffer au DAC
    // qu'après ce accusé de réception. `ndsd-playback` le fait aussi.
    if POST_OUTPUT.load(Ordering::Relaxed) {
        unsafe {
            let _ = ai::ASIOOutputReady();
        }
    }
    state.ctl.audio_started.store(true, Ordering::Relaxed);
}

/// Certains pilotes appellent `bufferSwitchTimeInfo` MÊME quand l'hôte a
/// répondu 0 à `kAsioSupportsTimeInfo`. La laisser à `None` (pointeur nul)
/// fait alors taire le stream entier — ou crasher. On la fournit toujours,
/// en la redirigeant vers `bufferSwitch` (ndsd-playback et RtAudio font pareil).
extern "C" fn on_buffer_switch_time_info(
    time: *mut ai::ASIOTime,
    index: c_long,
    direct: c_long,
) -> *mut ai::ASIOTime {
    on_buffer_switch(index, direct);
    time
}

extern "C" fn on_sample_rate_changed(_rate: f64) {}

extern "C" fn on_asio_message(
    selector: c_long,
    value: c_long,
    _message: *mut c_void,
    _opt: *mut f64,
) -> c_long {
    // Réponses standard attendues par les pilotes Thesycon / Steinberg.
    // Les laisser toutes à 0 peut faire croire au pilote qu'on est un hôte
    // ASIO 1.0 et inhiber le moteur de callbacks.
    match selector {
        K_ASIO_SELECTOR_SUPPORTED => match value {
            K_ASIO_ENGINE_VERSION
            | K_ASIO_RESET_REQUEST
            | K_ASIO_RESYNC_REQUEST
            | K_ASIO_LATENCIES_CHANGED
            | K_ASIO_SUPPORTS_TIME_INFO
            | K_ASIO_SUPPORTS_TIME_CODE
            | K_ASIO_SUPPORTS_INPUT_MONITOR => 1,
            _ => 0,
        },
        K_ASIO_ENGINE_VERSION => 2,
        K_ASIO_RESET_REQUEST | K_ASIO_RESYNC_REQUEST | K_ASIO_LATENCIES_CHANGED => 1,
        // On fournit bien `bufferSwitchTimeInfo` : accepter le mode time-info
        // est sans risque et évite que le pilote attende un callback qu'on
        // n'aurait pas déclaré.
        K_ASIO_SUPPORTS_TIME_INFO => 1,
        K_ASIO_SUPPORTS_TIME_CODE => 0,
        _ => 0,
    }
}

impl RenderState {
    /// Remplit le buffer `index` de `0x69` (motif de silence DSD).
    fn silence(&mut self, index: usize) {
        self.diag_silence += 1;
        if self.diag_silence <= 3 || self.diag_silence % 500 == 0 {
            log::info!(
                "🔇 [ASIO DSD] silence #{} (index={}, paused={}, stopped={})",
                self.diag_silence,
                index,
                self.ctl.is_paused.load(Ordering::Relaxed),
                self.ctl.is_stopped.load(Ordering::Relaxed)
            );
        }
        for ch in 0..self.channels {
            let ptr = self.buffer_infos[ch].buffers[index] as *mut u8;
            if ptr.is_null() {
                continue;
            }
            unsafe {
                std::slice::from_raw_parts_mut(ptr, self.bytes_per_channel).fill(0x69);
            }
        }
    }

    fn fill(&mut self, index: usize) {
        if index > 1 {
            return;
        }
        // Arc possédé (et non emprunté) : `fill` peut appeler `self.silence()`.
        let ctl = Arc::clone(&self.ctl);
        let first = self.diag_callbacks < 8;
        self.diag_callbacks += 1;
        if first {
            log::info!(
                "🎚️ [ASIO DSD] callback #{} index={} ch={} {}B/voie reverse={} paused={} stopped={} done={} leftover={:?}",
                self.diag_callbacks,
                index,
                self.channels,
                self.bytes_per_channel,
                self.need_reverse,
                ctl.is_paused.load(Ordering::Relaxed),
                ctl.is_stopped.load(Ordering::Relaxed),
                ctl.decoder_done.load(Ordering::Relaxed),
                self.leftover.iter().map(|v| v.len()).collect::<Vec<_>>()
            );
        }

        if ctl.is_paused.load(Ordering::Relaxed) || ctl.is_stopped.load(Ordering::Relaxed) {
            self.silence(index);
            return;
        }

        // Seek demandé par la boucle principale (sans course de données).
        let seek_bits = ctl.seek_request.swap(0, Ordering::Relaxed);
        if seek_bits != 0 {
            let secs = f64::from_bits(seek_bits);
            let last = f64::from_bits(ctl.last_seek.load(Ordering::Relaxed));
            if (secs - last).abs() > 0.25 {
                if self.decoder.seek_to_seconds(secs).is_ok() {
                    for ch in 0..self.channels {
                        self.leftover[ch].clear();
                    }
                    ctl.last_seek.store(seek_bits, Ordering::Relaxed);
                }
            }
        }

        let need = self.bytes_per_channel;
        if (0..self.channels).any(|ch| self.leftover[ch].len() < need)
            && !ctl.decoder_done.load(Ordering::Relaxed)
        {
            match self.decoder.read_next_blocks() {
                Ok(Some(blocks)) => {
                    for (ch, block) in blocks.into_iter().enumerate() {
                        if ch < self.channels {
                            self.leftover[ch].extend_from_slice(&block);
                        }
                    }
                }
                Ok(None) => {
                    log::info!(
                        "🎚️ [ASIO DSD] fin du flux décodé (EOF), leftover={:?}",
                        self.leftover.iter().map(|v| v.len()).collect::<Vec<_>>()
                    );
                    ctl.decoder_done.store(true, Ordering::Relaxed);
                }
                Err(e) => {
                    log::warn!("🎚️ [ASIO DSD] erreur de décodage : {:?}", e);
                    ctl.decoder_done.store(true, Ordering::Relaxed);
                }
            }
        }

        let mut complete = true;
        for ch in 0..self.channels {
            let ptr = self.buffer_infos[ch].buffers[index] as *mut u8;
            if ptr.is_null() {
                continue;
            }
            let dst = unsafe { std::slice::from_raw_parts_mut(ptr, need) };
            // Sous-exécution transitoire : on complète CE bloc en silence, mais
            // on NE tue PAS le décodeur. Le prochain callback reviendra chercher
            // des données. Le vrai EOF est déjà signalé par `read_next_blocks`.
            if self.leftover[ch].len() < need {
                complete = false;
                dst.fill(0x69);
                continue;
            }
            let src: Vec<u8> = self.leftover[ch].drain(..need).collect();
            if self.need_reverse {
                for (d, b) in dst.iter_mut().zip(src.iter()) {
                    *d = b.reverse_bits();
                }
            } else {
                dst.copy_from_slice(&src);
            }
        }
        if !complete {
            self.diag_underruns += 1;
            if self.diag_underruns <= 5 || self.diag_underruns % 500 == 0 {
                log::warn!(
                    "⚠️ [ASIO DSD] sous-exécution #{} (callback #{}, index={}, leftover={:?}, done={}) — silence partiel, décodeur conservé",
                    self.diag_underruns,
                    self.diag_callbacks,
                    index,
                    self.leftover.iter().map(|v| v.len()).collect::<Vec<_>>(),
                    ctl.decoder_done.load(Ordering::Relaxed)
                );
            }
        }
        ctl.frames_played.fetch_add(need * 8, Ordering::Relaxed);
    }
}

/// Session ASIO ouverte et configurée pour le DSD natif (driver chargé, mode
/// DSD actif, buffers créés). Le décodage n'a PAS encore commencé : on peut
/// donc revenir au chemin DoP/PCM si l'appelant échoue ensuite.
struct AsioDsdSession {
    /// ⚠️ Le pilote CONSERVE les pointeurs passés à `ASIOCreateBuffers`
    /// (`bufferInfos` et `ASIOCallbacks`) au lieu de les copier (cf. SDK).
    /// Ces deux tables doivent donc rester à la MÊME adresse mémoire jusqu'au
    /// `ASIODisposeBuffers` — d'où le `Box` (un champ de struct déplacé changerait
    /// d'adresse). C'était la cause du silence total : `cb` était une variable
    /// locale de `try_new()`, donc devenue un pointeur pendant dans `play()`.
    buffer_infos: Box<[ai::ASIOBufferInfo; MAX_CHANNELS]>,
    callbacks: Box<ai::ASIOCallbacks>,
    channels: usize,
    buffer_size: usize,
    dsd_format: DsdFormat,
}

impl AsioDsdSession {
    /// Ouvre le pilote, passe en mode DSD, négocie le rate source et crée les
    /// buffers. Retire le pilote en cas d'échec (pour ne pas retenir le DAC).
    fn try_new(preferred_device: Option<&str>, dsd_rate: u32, channels: u16) -> Result<Self, String> {
        unsafe {
            let asio = ndsd_asio_sys::bindings::Asio::new();
            let mut names = asio.driver_names();
            // On écarte le proxy foobar (pas un vrai pilote de périphérique).
            names.retain(|n| !n.to_ascii_lowercase().contains("foo_dsd_asio"));
            if names.is_empty() {
                return Err("aucun pilote ASIO installé".into());
            }
            // Choix : le pilote dont le nom correspond au device sélectionné,
            // sinon le premier (sur KA3 c'est « FiiO KA3 USB Audio Device »).
            let chosen = preferred_device
                .and_then(|wanted| {
                    names
                        .iter()
                        .find(|n| n.to_ascii_lowercase().contains(&wanted.to_ascii_lowercase()))
                        .cloned()
                })
                .or_else(|| names.first().cloned())
                .ok_or_else(|| "aucun pilote ASIO éligible".to_string())?;
            let cname = CString::new(chosen.clone()).map_err(|e| e.to_string())?;
            // ATTENTION : ne JAMAIS appeler remove_current_driver() avant le
            // premier load_asio_driver : le helper C++ fait
            // `asioDrivers->removeCurrentDriver()` alors que le pointeur global
            // `asioDrivers` est encore null → crash natif (aucun panic Rust).
            // Le nettoyage des erreurs se fait sur les chemins d'erreur ci-après
            // (une fois le pilote chargé), pas ici.
            if !ai::load_asio_driver(cname.as_ptr() as *mut c_char) {
                return Err(format!("chargement du pilote ASIO '{}' échoué", chosen));
            }

            let mut info: ai::ASIODriverInfo = std::mem::zeroed();
            info.asioVersion = 2;
            info.sysRef = GetDesktopWindow();
            let init = ai::ASIOInit(&mut info as *mut _);
            if !asio_ok(init as i32) {
                ai::remove_current_driver();
                return Err(format!("ASIOInit échoué ({init})"));
            }

            // Le pilote sait-il faire du DSD natif ?
            let mut fmt = ai::ASIOIoFormat {
                FormatType: ai::ASIOIoFormatType_e_kASIODSDFormat,
                future: [0; 508],
            };
            let can = ai::ASIOFuture(ai::kAsioCanDoIoFormat as c_long, &mut fmt as *mut _ as *mut c_void);
            if can != ASE_SUCCESS {
                ai::ASIOExit();
                ai::remove_current_driver();
                return Err("le pilote ASIO ne prend pas en charge le DSD natif".into());
            }

            // Passage en mode DSD AVANT toute négociation de rate : le pilote
            // KA3 ne répond à ASIOCanSampleRate(rate DSD) qu'UNE FOIS en mode
            // DSD (en mode PCM il renvoie ASE_NoClock — vu dans le probe).
            // Exigence SDK aussi : changer de format avant l'état prepared.
            let mut fmt = ai::ASIOIoFormat {
                FormatType: ai::ASIOIoFormatType_e_kASIODSDFormat,
                future: [0; 508],
            };
            let set = ai::ASIOFuture(ai::kAsioSetIoFormat as c_long, &mut fmt as *mut _ as *mut c_void);
            if set != ASE_SUCCESS {
                ai::ASIOExit();
                ai::remove_current_driver();
                return Err("kAsioSetIoFormat(DSD) refusé".into());
            }

            // Rate source (décision Q7), maintenant que le pilote est en mode
            // DSD : on demande exactement le rate du fichier ; si le pilote le
            // refuse, on choisit le plus proche des rates DSD standard.
            // Attention : ne PAS utiliser `?` ici — une erreur doit liberer le
            // pilote (sinon le singleton ASIO reste occupé et le prochain
            // load_asio_driver échoue — bug observé en端侧).
            let rate = match negotiate_rate(dsd_rate) {
                Ok(r) => r,
                Err(e) => {
                    // Retour en PCM avant de libérer, pour ne pas laisser le DAC
                    // en mode DSD pour la suite (DoP/PCM).
                    let mut pcm = ai::ASIOIoFormat {
                        FormatType: ai::ASIOIoFormatType_e_kASIOPCMFormat,
                        future: [0; 508],
                    };
                    let _ = ai::ASIOFuture(ai::kAsioSetIoFormat as c_long, &mut pcm as *mut _ as *mut c_void);
                    ai::ASIOExit();
                    ai::remove_current_driver();
                    return Err(e);
                }
            };
            if !asio_ok(ai::ASIOSetSampleRate(rate) as i32) {
                let mut pcm = ai::ASIOIoFormat {
                    FormatType: ai::ASIOIoFormatType_e_kASIOPCMFormat,
                    future: [0; 508],
                };
                let _ = ai::ASIOFuture(ai::kAsioSetIoFormat as c_long, &mut pcm as *mut _ as *mut c_void);
                ai::ASIOExit();
                ai::remove_current_driver();
                return Err(format!("ASIOSetSampleRate({rate}) refusé"));
            }

            // Certains pilotes USB (Thesycon) ne démarrent leur moteur DMA que
            // si une source d'horloge est explicitement marquée courante.
            // ndsd-playback fait ce contrôle ; sans lui le stream peut rester
            // muet malgré un ASIOStart() réussi.
            let mut clocks: [ai::ASIOClockSource; 16] = std::mem::zeroed();
            let mut num_clocks = clocks.len() as c_long;
            if asio_ok(ai::ASIOGetClockSources(clocks.as_mut_ptr(), &mut num_clocks) as i32) {
                let has_current = (0..num_clocks.max(0) as usize)
                    .any(|i| clocks[i].isCurrentSource != 0);
                log::info!(
                    "🎚️ [ASIO DSD] sources d'horloge : {} (courante={})",
                    num_clocks, has_current
                );
                if !has_current && num_clocks > 0 {
                    let idx = clocks[0].index;
                    let set_clk = ai::ASIOSetClockSource(idx);
                    log::info!("🎚️ [ASIO DSD] ASIOSetClockSource({idx}) -> {set_clk}");
                }
            }

            let mut min = 0i64 as c_long;
            let mut max = 0i64 as c_long;
            let mut pref = 0i64 as c_long;
            let mut gran = 0i64 as c_long;
            if !asio_ok(
                ai::ASIOGetBufferSize(&mut min, &mut max, &mut pref, &mut gran) as i32,
            ) {
                ai::ASIOExit();
                ai::remove_current_driver();
                return Err("ASIOGetBufferSize échoué".into());
            }
            let mut buffer_size = if pref > 0 { pref } else { min };
            if gran > 0 && buffer_size > 0 {
                buffer_size = ((buffer_size + gran - 1) / gran) * gran;
            }
            buffer_size = buffer_size.clamp(min, max.max(min));
            if buffer_size <= 0 {
                ai::ASIOExit();
                ai::remove_current_driver();
                return Err("buffer size ASIO invalide".into());
            }

            let ch = channels as usize;
            let mut buffer_infos: Box<[ai::ASIOBufferInfo; MAX_CHANNELS]> =
                Box::new(std::mem::zeroed());
            for i in 0..ch {
                buffer_infos[i].isInput = 0;
                buffer_infos[i].channelNum = i as c_long;
                buffer_infos[i].buffers = [std::ptr::null_mut(); 2];
            }
            // Table de callbacks sur le tas : le pilote en garde le pointeur.
            let mut cb = Box::new(ai::ASIOCallbacks {
                bufferSwitch: Some(on_buffer_switch),
                sampleRateDidChange: Some(on_sample_rate_changed),
                asioMessage: Some(on_asio_message),
                bufferSwitchTimeInfo: Some(on_buffer_switch_time_info),
            });
            let created = ai::ASIOCreateBuffers(
                buffer_infos.as_mut_ptr(),
                ch as i32,
                buffer_size,
                &mut *cb as *mut _,
            );
            if !asio_ok(created as i32) {
                let retry = ai::ASIOCreateBuffers(
                    buffer_infos.as_mut_ptr(),
                    ch as i32,
                    pref,
                    &mut *cb as *mut _,
                );
                if !asio_ok(retry as i32) {
                    ai::ASIOExit();
                    ai::remove_current_driver();
                    return Err("ASIOCreateBuffers échoué".into());
                }
                buffer_size = pref;
            }

            // Vérifie le sample type réel du pilote en mode DSD.
            let mut chinfo: ai::ASIOChannelInfo = std::mem::zeroed();
            chinfo.channel = 0;
            chinfo.isInput = 0;
            if !asio_ok(ai::ASIOGetChannelInfo(&mut chinfo) as i32) {
                ai::ASIODisposeBuffers();
                ai::ASIOExit();
                ai::remove_current_driver();
                return Err("ASIOGetChannelInfo échoué".into());
            }
            let dsd_format = detect_dsd_format(chinfo.type_ as i64).ok_or_else(|| {
                ai::ASIODisposeBuffers();
                ai::ASIOExit();
                ai::remove_current_driver();
                format!("sample type ASIO inattendu en mode DSD : {}", chinfo.type_)
            })?;

            log::info!(
                "🎚️ [ASIO DSD] session prête : pilote='{}' rate={} Hz buffer={} samples ({} B/voie) ch={} format={:?}",
                chosen,
                rate,
                buffer_size,
                buffer_size / 8,
                ch,
                dsd_format
            );

            Ok(AsioDsdSession {
                buffer_infos,
                callbacks: cb,
                channels: ch,
                buffer_size: buffer_size as usize,
                dsd_format,
            })
        }
    }

    /// Installe le callback global, démarre, attend la fin, puis démonte tout.
    fn play(
        self,
        app_handle: AppHandle,
        decoder: Box<dyn DsdContainerReader + Send>,
        dsd_rate: u32,
        duration: f64,
        device_name: String,
        file_path: std::path::PathBuf,
        is_paused: Arc<AtomicBool>,
        is_playing: Arc<AtomicBool>,
        is_stopped: Arc<AtomicBool>,
        is_stream_alive: Arc<AtomicBool>,
        current_position: Arc<AtomicU64>,
        seek_position: Arc<AtomicU64>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Nos décodeurs livrent du LSB-first ; le pilote MSB1 veut du MSB-first.
        let need_reverse = matches!(self.dsd_format, DsdFormat::Msb1);
        let ctl = Arc::new(PlayCtl {
            is_paused,
            is_stopped: is_stopped.clone(),
            frames_played: Arc::new(AtomicUsize::new(0)),
            decoder_done: Arc::new(AtomicBool::new(false)),
            audio_started: Arc::new(AtomicBool::new(false)),
            started_ok: Arc::new(AtomicBool::new(true)),
            seek_request: Arc::new(AtomicU64::new(0)),
            last_seek: AtomicU64::new(0.0_f64.to_bits()),
        });
        let state = Box::new(RenderState {
            // Copie des pointeurs : la table originale reste dans la session
            // (adresse stable pour le pilote) jusqu'au `teardown()`.
            buffer_infos: *self.buffer_infos,
            channels: self.channels,
            bytes_per_channel: self.buffer_size / 8,
            decoder,
            leftover: vec![Vec::new(); self.channels],
            need_reverse,
            ctl: ctl.clone(),
            diag_callbacks: 0,
            diag_underruns: 0,
            diag_silence: 0,
        });
        // Mutex tolérant au poisoning : un callback précédent a pu paniquer,
        // on ne veut pas qu'un simple nettoyage fasse crasher le process.
        if let Ok(mut guard) = RENDER.lock() {
            *guard = Some(state);
        }

        // Pipeline info (avant le démarrage, comme le chemin DoP).
        let profile = crate::core::audio_quality::current_profile();
        PlaybackPipelineInfo {
            source_format: dsd_label(dsd_rate),
            source_sample_rate: dsd_rate,
            source_bits: 1,
            source_channels: self.channels as u8,
            intermediate_pcm_rate: None,
            dsd_filter_taps: None,
            dsd_decimation: None,
            output_sample_rate: dsd_rate,
            output_channels: self.channels as u8,
            device_name: device_name.clone(),
            resampler_active: false,
            quality_profile: format!("{:?}", profile).to_lowercase(),
            backend: "ASIO native DSD".to_string(),
            bit_perfect: true,
            repli: None,
        }
        .emit(&app_handle);

        // Sonde `ASIOOutputReady()` une fois (avant Start, comme ndsd-playback)
        // et mémorise la réponse pour le callback. Sans ça, certains pilotes
        // ne soumettent jamais le buffer au DAC → silence alors que le lock
        // DSD est bien là.
        POST_OUTPUT.store(unsafe { asio_ok(ai::ASIOOutputReady() as i32) }, Ordering::Relaxed);
        log::info!("🎚️ [ASIO DSD] ASIOOutputReady supporté : {}", POST_OUTPUT.load(Ordering::Relaxed));

        // Le SDK ASIO exige que le buffer de sortie index=1 soit déjà rempli
        // avant `ASIOStart()`. Sans ça, la première trame entendue est du
        // bruit (mémoire non initialisée) — et sur certains pilotes un silence.
        if let Ok(mut guard) = RENDER.lock() {
            if let Some(state) = guard.as_mut() {
                state.fill(1);
            }
        }

        let _ = app_handle.emit("playback-preparing", true);
        unsafe {
            let started = ai::ASIOStart();
            if !asio_ok(started as i32) {
                let _ = app_handle.emit("playback-preparing", false);
                self.teardown();
                return Err(format!("ASIOStart échoué ({started})").into());
            }
        }
        // Coup de pied initial : avec `ASIOOutputReady`, le pilote attend parfois
        // ce signal avant de lancer son moteur — or on ne le reçoit que depuis
        // le callback, qui précisément ne démarre pas. On le pousse une fois.
        if POST_OUTPUT.load(Ordering::Relaxed) {
            let kick = unsafe { ai::ASIOOutputReady() };
            log::info!("🎚️ [ASIO DSD] ASIOOutputReady kick après Start -> {kick}");
        }
        let _ = app_handle.emit("playback-preparing", false);
        is_playing.store(true, Ordering::SeqCst);
        is_stream_alive.store(true, Ordering::SeqCst);

        let total_frames = (duration * dsd_rate as f64) as usize;
        let end_threshold = total_frames.saturating_sub((dsd_rate / 8) as usize);
        let mut user_stopped = false;
        let mut heartbeat = std::time::Instant::now();
        let start_wait = std::time::Instant::now();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(50));
            // Certains pilotes (KA3) acceptent ASIOStart() mais ne lancent
            // jamais leur moteur : ni callback, ni position d'échantillon.
            // Sans ça, le morceau resterait figé à 0 s sans le moindre son.
            // On rend la main à l'appelant, qui bascule alors sur DoP (bit-perfect).
            if !ctl.audio_started.load(Ordering::Relaxed)
                && start_wait.elapsed() >= std::time::Duration::from_secs(3)
            {
                log::warn!(
                    "⚠️ [ASIO DSD] moteur ASIO démarré mais aucun callback après 3 s — repli DoP"
                );
                self.teardown();
                is_playing.store(false, Ordering::SeqCst);
                is_stream_alive.store(false, Ordering::SeqCst);
                is_stopped.store(false, Ordering::SeqCst);
                return Err("moteur ASIO inactif (aucun bufferSwitch)".into());
            }
            // Garde-fou diagnostic : si le pilote ne rappelle jamais le callback,
            // `frames` reste bloqué à la valeur du pré-remplissage. Le log le dit.
            if heartbeat.elapsed() >= std::time::Duration::from_secs(2) {
                heartbeat = std::time::Instant::now();
                let mut sp = ai::ASIOSamples { hi: 0, lo: 0 };
                let mut ts = ai::ASIOTimeStamp { hi: 0, lo: 0 };
                let spp = unsafe { ai::ASIOGetSamplePosition(&mut sp, &mut ts) };
                let sample_pos = ((sp.hi as u64) << 32) | sp.lo as u64;
                log::info!(
                    "💓 [ASIO DSD] heartbeat frames={} audio_started={} done={} stopped={} sample_pos={} (getpos={})",
                    ctl.frames_played.load(Ordering::Relaxed),
                    ctl.audio_started.load(Ordering::Relaxed),
                    ctl.decoder_done.load(Ordering::Relaxed),
                    ctl.is_stopped.load(Ordering::Relaxed),
                    sample_pos,
                    spp
                );
            }
            // Transmet les seeks demandés au thread de rendu.
            let requested = seek_position.load(Ordering::Relaxed);
            if requested != 0 {
                ctl.seek_request.store(requested, Ordering::Relaxed);
                seek_position.store(0, Ordering::Relaxed);
            }
            let frames = ctl.frames_played.load(Ordering::Relaxed);
            current_position.store((frames as f64 / dsd_rate as f64).to_bits(), Ordering::Relaxed);
            if ctl.is_stopped.load(Ordering::Relaxed) {
                user_stopped = true;
                break;
            }
            if ctl.decoder_done.load(Ordering::Relaxed) && frames >= end_threshold {
                break;
            }
        }

        self.teardown();
        is_playing.store(false, Ordering::SeqCst);
        is_stream_alive.store(false, Ordering::SeqCst);
        is_stopped.store(false, Ordering::SeqCst);
        current_position.store(0.0_f64.to_bits(), Ordering::Relaxed);
        if !user_stopped {
            let _ = app_handle.emit("playback-ended", file_path.to_string_lossy().to_string());
        }
        log::debug!("✅ [ASIO DSD] Fin de piste (user_stopped={user_stopped})");
        Ok(())
    }

    /// Stop → dispose → retour en PCM → exit → unload. Ne jamais oublier le
    /// retour en PCM : le DAC doit reprendre sa configuration normale.
    fn teardown(&self) {
        if let Ok(mut guard) = RENDER.lock() {
            *guard = None;
        }
        POST_OUTPUT.store(false, Ordering::Relaxed);
        unsafe {
            let _ = ai::ASIOStop();
            let _ = ai::ASIODisposeBuffers();
            let mut fmt = ai::ASIOIoFormat {
                FormatType: ai::ASIOIoFormatType_e_kASIOPCMFormat,
                future: [0; 508],
            };
            let _ = ai::ASIOFuture(
                ai::kAsioSetIoFormat as c_long,
                &mut fmt as *mut _ as *mut c_void,
            );
            let _ = ai::ASIOExit();
            ai::remove_current_driver();
        }
    }
}

/// Meilleur rate DSD pris en charge par le pilote pour le rate source (décision Q7).
fn negotiate_rate(source: u32) -> Result<f64, String> {
    const RATES: [u32; 4] = [2_822_400, 5_644_800, 11_289_600, 22_579_200];
    if asio_ok(unsafe { ai::ASIOCanSampleRate(source as f64) } as i32) {
        return Ok(source as f64);
    }
    let closest = RATES
        .iter()
        .min_by_key(|r| (**r as i64 - source as i64).abs())
        .copied()
        .ok_or_else(|| "aucun rate DSD de repli".to_string())?;
    if asio_ok(unsafe { ai::ASIOCanSampleRate(closest as f64) } as i32) {
        log::warn!(
            "🎚️  Rate DSD source {} non supporté, repli sur {} Hz",
            source,
            closest
        );
        Ok(closest as f64)
    } else {
        Err(format!("aucun rate DSD accepté (source {source})"))
    }
}

/// Joue un fichier DSD en natif via ASIO. Retourne `Err` si le pilote n'est pas
/// disponible ou si la négociation échoue : l'appelant enchaîne alors sur DoP/PCM
/// (décision Q6). L'ASIO DSD est **par piste** : tout est démonté au retour.
#[allow(clippy::too_many_arguments)]
pub fn play_dsd_native_asio(
    app_handle: AppHandle,
    decoder: Box<dyn DsdContainerReader + Send>,
    dsd_rate: u32,
    channels: u16,
    duration: f64,
    device_name: String,
    file_path: std::path::PathBuf,
    is_paused: Arc<AtomicBool>,
    is_playing: Arc<AtomicBool>,
    is_stopped: Arc<AtomicBool>,
    is_stream_alive: Arc<AtomicBool>,
    current_position: Arc<AtomicU64>,
    seek_position: Arc<AtomicU64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = AsioDsdSession::try_new(Some(&device_name), dsd_rate, channels)
        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    session.play(
        app_handle,
        decoder,
        dsd_rate,
        duration,
        device_name,
        file_path,
        is_paused,
        is_playing,
        is_stopped,
        is_stream_alive,
        current_position,
        seek_position,
    )
}

/// `true` si au moins un pilote ASIO hors-proxy est installé (pour l'UI / diagnostic).
pub fn asio_driver_available() -> bool {
    let asio = ndsd_asio_sys::bindings::Asio::new();
    asio.driver_names()
        .iter()
        .any(|n| !n.to_ascii_lowercase().contains("foo_dsd_asio"))
}

/// Repli : motif `Indisponible` à utiliser quand ASIO natif échoue (ticket 04 Q6).
pub fn fallback_repli() -> Repli {
    Repli::Indisponible
}

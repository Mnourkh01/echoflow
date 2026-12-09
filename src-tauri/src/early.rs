//! Decoding a long take while it is still being recorded.
//!
//! Whisper needs about 0.1 s per second of his Arabic on the GPU, so a 3-minute
//! take waited 16 s after the stop key and an 8-minute one 37 s. Here a worker
//! cuts the growing recording at pauses into 22-40 s stretches (the cut
//! `whisper::first_cut` makes on a finished take) and decodes each while the
//! user keeps talking; at the stop only the rest of the take is left. A take
//! shorter than one stretch is never touched here and goes through the
//! whole-take path exactly as before.
//!
//! Tauri-independent: the decode is a closure, so tests drive the worker with a
//! fake recording and either a fake or the real engine.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::audio::{self, AudioTap, CapturedAudio, TARGET_RATE};
use crate::whisper::{self, Transcript};

/// Words of the stretch before carried into the next one's prompt.
const CARRY_WORDS: usize = 25;
/// How often the worker looks at the growing recording.
const POLL: Duration = Duration::from_millis(250);

/// Decodes one stretch: (audio, language, carried words, cancel flag). The
/// language is "auto" until the first stretch settles it.
pub type Decode = Box<dyn FnMut(&[f32], &str, &str, &Arc<AtomicBool>) -> Result<Transcript> + Send>;

/// One decoded stretch: the audio exactly as Whisper heard it (trimmed and
/// normalized) and its text.
pub struct Stretch {
    pub audio: Vec<f32>,
    pub transcript: Transcript,
}

pub struct EarlyOutput {
    pub stretches: Vec<Stretch>,
    /// Capture frames already covered; the rest of the take starts here.
    pub consumed: usize,
    /// The language every stretch was decoded in.
    pub language: String,
    pub confidence: f32,
}

/// The worker for one take. Dropping it cancels the worker and aborts the
/// decode in flight, so every path that ends a take without using it (Esc, the
/// silence guard, a shortcut change) stops it by letting go.
pub struct EarlyHandle {
    cancel: Arc<AtomicBool>,
    join: Option<JoinHandle<Option<EarlyOutput>>>,
    /// The settings the stretches were decoded with. A take that ends under
    /// other settings is decoded from scratch instead.
    pub key: String,
}

impl EarlyHandle {
    /// After the capture stopped: wait for the stretch in flight and take what
    /// was decoded. `abort` (the user's cancel) is polled while waiting and
    /// stops that decode.
    pub fn finish(mut self, abort: &dyn Fn() -> bool) -> Option<EarlyOutput> {
        let join = self.join.take()?;
        // Wake a worker that is between looks, so a short take does not wait
        // out its poll interval.
        join.thread().unpark();
        while !join.is_finished() {
            if abort() {
                self.cancel.store(true, Ordering::SeqCst);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        join.join().ok().flatten()
    }
}

impl Drop for EarlyHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// Start the worker for the take behind `tap`. `language` is the decode
/// language ("auto" to detect on the first stretch).
pub fn spawn(tap: AudioTap, language: String, denoise: bool, key: String, decode: Decode) -> EarlyHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let join = std::thread::Builder::new()
        .name("early-decode".into())
        .spawn(move || run(&tap, &flag, language, denoise, decode))
        .map_err(|e| log::warn!("early decode: could not start the worker: {e}"))
        .ok();
    EarlyHandle { cancel, join, key }
}

fn run(tap: &AudioTap, cancel: &Arc<AtomicBool>, language: String, denoise: bool, mut decode: Decode) -> Option<EarlyOutput> {
    let rate = tap.sample_rate;
    let max_frames = (whisper::CHUNK_MAX_SECS * rate as f32) as usize;
    let lead_max = (audio::SECTION_LEAD_SECS * rate as f32) as usize;
    let mut out = EarlyOutput { stretches: Vec::new(), consumed: 0, language, confidence: 1.0 };
    loop {
        if cancel.load(Ordering::SeqCst) {
            return None;
        }
        if tap.ended() {
            return Some(out);
        }
        // A little past the cap so the 16 kHz copy is surely longer than it.
        let want = max_frames + rate as usize / 5;
        if tap.frames().saturating_sub(out.consumed) <= want {
            std::thread::park_timeout(POLL);
            continue;
        }
        // Only the next stretch's audio: a worker that fell behind (a CPU-only
        // decode) must not copy and filter the whole backlog every time.
        let lead = lead_max.min(out.consumed);
        let raw = tap.read_range(out.consumed - lead, out.consumed + want);
        let clean = audio::section_16k(&raw, rate, tap.channels, lead, denoise);
        let Some(cut) = whisper::first_cut(&clean, TARGET_RATE as usize) else {
            std::thread::park_timeout(POLL);
            continue;
        };
        out.consumed += audio::frames_from_16k(cut, rate);
        let piece = &clean[..cut];
        if !has_voice(piece) {
            log::info!("early decode: skipped a {:.0} s stretch with no voice", cut as f32 / TARGET_RATE as f32);
            continue;
        }
        let prepared = audio::finish_for_whisper(piece.to_vec());
        let carry = carry_of(&out.stretches);
        let started = Instant::now();
        match decode(&prepared, &out.language, &carry, cancel) {
            Ok(t) => {
                if out.stretches.is_empty() && out.language == "auto" && t.language.len() == 2 {
                    out.language = t.language.clone();
                    out.confidence = t.language_confidence;
                }
                log::info!(
                    "early decode: stretch {} ({:.0} s) decoded in {} ms while recording",
                    out.stretches.len() + 1,
                    cut as f32 / TARGET_RATE as f32,
                    started.elapsed().as_millis()
                );
                out.stretches.push(Stretch { audio: prepared, transcript: t });
            }
            Err(e) => {
                if !cancel.load(Ordering::SeqCst) {
                    log::warn!("early decode: stretch failed, the take will be decoded whole: {e}");
                }
                return None;
            }
        }
    }
}

/// Voice gate for a stretch or the tail (clean 16 kHz audio). A piece full of
/// talk passes the whole-take gate (`audio::speech_present`). That gate looks
/// at the 95th-percentile frame, so it calls one short sentence after a long
/// pause silence; such a piece still passes with 10 frames (a third of a
/// second) clearly above its own room floor.
fn has_voice(clean_16k: &[f32]) -> bool {
    const FRAME: usize = 480;
    if audio::speech_present(&CapturedAudio { samples: clean_16k.to_vec(), sample_rate: TARGET_RATE, channels: 1 }) {
        return true;
    }
    let rms: Vec<f32> = clean_16k.chunks(FRAME).map(crate::vad::frame_rms).collect();
    let floor = crate::vad::percentile(&rms, 0.2);
    let loud = (floor * 2.5).max(1e-3);
    rms.iter().filter(|&&r| r >= loud).count() >= 10
}

/// The last words decoded so far, for the next stretch's prompt.
pub fn carry_of(stretches: &[Stretch]) -> String {
    let Some(last) = stretches.iter().rev().find(|s| !s.transcript.full_text.trim().is_empty()) else {
        return String::new();
    };
    let words: Vec<&str> = last.transcript.full_text.split_whitespace().collect();
    words[words.len().saturating_sub(CARRY_WORDS)..].join(" ")
}

/// The rest of the take after the decoded stretches, ready for Whisper; None
/// when it holds no speech.
pub fn tail(captured: &CapturedAudio, consumed: usize, denoise: bool) -> Option<Vec<f32>> {
    let ch = captured.channels.max(1) as usize;
    let lead = ((audio::SECTION_LEAD_SECS * captured.sample_rate as f32) as usize).min(consumed);
    let from = (consumed - lead) * ch;
    if from >= captured.samples.len() {
        return None;
    }
    let clean = audio::section_16k(&captured.samples[from..], captured.sample_rate, captured.channels, lead, denoise);
    if clean.is_empty() || !has_voice(&clean) {
        return None;
    }
    Some(audio::finish_for_whisper(clean))
}

/// All stretches' audio end to end: what the take's WAV holds, so the segment
/// times of `join` line up with it.
pub fn joined_audio(stretches: &[Stretch]) -> Vec<f32> {
    let mut out = Vec::with_capacity(stretches.iter().map(|s| s.audio.len()).sum());
    for s in stretches {
        out.extend_from_slice(&s.audio);
    }
    out
}

/// One transcript for the take: texts joined in order, each stretch's segment
/// times moved onto `joined_audio`, the log-prob averaged by text length.
pub fn join(stretches: &[Stretch], language: &str, confidence: f32) -> Transcript {
    let mut full = String::new();
    let mut segments = Vec::new();
    let mut offset_ms = 0i64;
    let (mut lp_sum, mut lp_weight) = (0f64, 0f64);
    for s in stretches {
        let t = &s.transcript;
        let text = t.full_text.trim();
        if !text.is_empty() {
            if !full.is_empty() {
                full.push(' ');
            }
            full.push_str(text);
            if let Some(lp) = t.avg_logprob {
                let w = text.chars().count() as f64;
                lp_sum += lp as f64 * w;
                lp_weight += w;
            }
        }
        for seg in &t.segments {
            let mut seg = seg.clone();
            seg.start_ms += offset_ms;
            seg.end_ms += offset_ms;
            segments.push(seg);
        }
        offset_ms += (s.audio.len() as i64 * 1000) / TARGET_RATE as i64;
    }
    Transcript {
        full_text: full,
        language: language.to_string(),
        language_confidence: confidence,
        segments,
        avg_logprob: (lp_weight > 0.0).then(|| (lp_sum / lp_weight) as f32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::whisper::Segment;
    use parking_lot::Mutex;
    use std::sync::mpsc;

    const SR: usize = 16_000;

    /// Speech-like tone bursts (`secs` long) with a half-second pause every
    /// 10 s, so stretches can be cut at quiet points.
    fn talk(secs: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(secs * SR);
        for s in 0..secs {
            let quiet = s % 10 == 9;
            for i in 0..SR {
                let pause = quiet && i >= SR / 2;
                v.push(if pause { 0.0 } else { 0.1 * (i as f32 * 0.2).sin() });
            }
        }
        v
    }

    fn tap_with(samples: Vec<f32>) -> AudioTap {
        AudioTap {
            buffer: Arc::new(Mutex::new(samples)),
            sample_rate: SR as u32,
            channels: 1,
            ended: Arc::new(AtomicBool::new(false)),
        }
    }

    fn transcript(text: &str, len_ms: i64) -> Transcript {
        Transcript {
            full_text: text.into(),
            language: "ar".into(),
            language_confidence: 0.9,
            segments: vec![Segment { start_ms: 0, end_ms: len_ms, text: text.into() }],
            avg_logprob: Some(-0.3),
        }
    }

    /// A decode that reports each call (stretch seconds, language, carry).
    fn recording_decode(tx: mpsc::Sender<(f32, String, String)>) -> Decode {
        let n = Arc::new(Mutex::new(0usize));
        Box::new(move |a: &[f32], lang: &str, carry: &str, _c: &Arc<AtomicBool>| {
            let mut k = n.lock();
            *k += 1;
            tx.send((a.len() as f32 / SR as f32, lang.into(), carry.into())).unwrap();
            Ok(transcript(&format!("stretch {} words here", *k), 1000))
        })
    }

    #[test]
    fn decodes_finished_stretches_and_leaves_the_rest() {
        let tap = tap_with(talk(100));
        let (tx, rx) = mpsc::channel();
        let h = spawn(tap.clone(), "auto".into(), false, "k".into(), recording_decode(tx));
        // Cut at a pause between 22 and 40 s while more than 40 s are left.
        let mut calls = Vec::new();
        while let Ok(c) = rx.recv_timeout(Duration::from_secs(3)) {
            calls.push(c);
        }
        tap.ended.store(true, Ordering::SeqCst);
        let out = h.finish(&|| false).expect("output");
        assert!(calls.len() >= 2, "{} stretches", calls.len());
        assert_eq!(out.stretches.len(), calls.len());
        for (secs, _, _) in &calls {
            assert!((21.0..=40.5).contains(secs), "stretch of {secs} s");
        }
        let left = 100 * SR - out.consumed;
        assert!(left > 0 && left <= 41 * SR, "{} s left for the stop", left / SR);
        // The first stretch settles "auto"; the next ones use it and carry words.
        assert_eq!(calls[0].1, "auto");
        assert_eq!(calls[1].1, "ar");
        assert_eq!(calls[0].2, "");
        assert_eq!(calls[1].2, "stretch 1 words here");
        assert_eq!(out.language, "ar");
    }

    #[test]
    fn a_short_take_decodes_nothing_early() {
        let tap = tap_with(talk(35));
        let (tx, rx) = mpsc::channel();
        let h = spawn(tap.clone(), "en".into(), false, "k".into(), recording_decode(tx));
        std::thread::sleep(Duration::from_millis(600));
        tap.ended.store(true, Ordering::SeqCst);
        let out = h.finish(&|| false).expect("output");
        assert!(out.stretches.is_empty());
        assert_eq!(out.consumed, 0);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_silent_stretch_is_skipped_but_covered() {
        let mut samples = vec![0.0f32; 45 * SR];
        samples.extend(talk(20));
        let tap = tap_with(samples);
        let (tx, rx) = mpsc::channel();
        let h = spawn(tap.clone(), "ar".into(), false, "k".into(), recording_decode(tx));
        std::thread::sleep(Duration::from_millis(1500));
        tap.ended.store(true, Ordering::SeqCst);
        let out = h.finish(&|| false).expect("output");
        assert!(rx.try_recv().is_err(), "decoded silence");
        assert!(out.stretches.is_empty());
        assert!(out.consumed >= 40 * SR, "the silence was covered: {}", out.consumed);
    }

    /// One second of voice.
    fn sentence() -> Vec<f32> {
        (0..SR).map(|i| 0.1 * (i as f32 * 0.2).sin()).collect()
    }

    #[test]
    fn one_short_sentence_after_a_long_pause_is_kept() {
        // The tail: a 25 s pause, then "and send it to Ahmad", then the stop.
        let mut samples = talk(50);
        samples.extend(vec![0.0; 25 * SR]);
        samples.extend(sentence());
        samples.extend(vec![0.0; 2 * SR]);
        let captured = CapturedAudio { samples, sample_rate: SR as u32, channels: 1 };
        assert!(tail(&captured, 50 * SR, false).is_some(), "the last sentence was dropped");

        // A stretch that is mostly pause around one sentence is decoded too.
        let mut samples = vec![0.0; 5 * SR];
        samples.extend(sentence());
        samples.extend(vec![0.0; 32 * SR]);
        samples.extend(talk(20));
        let tap = tap_with(samples);
        let (tx, rx) = mpsc::channel();
        let h = spawn(tap.clone(), "ar".into(), false, "k".into(), recording_decode(tx));
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok(), "the stretch with one sentence was skipped");
        tap.ended.store(true, Ordering::SeqCst);
        h.finish(&|| false);
    }

    #[test]
    fn a_short_take_ends_without_waiting_out_the_poll() {
        let tap = tap_with(talk(10));
        let (tx, _rx) = mpsc::channel();
        let h = spawn(tap.clone(), "ar".into(), false, "k".into(), recording_decode(tx));
        std::thread::sleep(Duration::from_millis(50)); // the worker is now parked
        tap.ended.store(true, Ordering::SeqCst);
        let t0 = Instant::now();
        h.finish(&|| false);
        assert!(t0.elapsed() < Duration::from_millis(150), "{:?}", t0.elapsed());
    }

    #[test]
    fn dropping_the_handle_cancels_the_decode_in_flight() {
        let tap = tap_with(talk(60));
        let (tx, rx) = mpsc::channel::<()>();
        let decode: Decode = Box::new(move |_a, _l, _c, cancel: &Arc<AtomicBool>| {
            tx.send(()).unwrap();
            while !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(anyhow::anyhow!("canceled"))
        });
        let h = spawn(tap, "ar".into(), false, "k".into(), decode);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let cancel = h.cancel.clone();
        drop(h);
        assert!(cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn finish_aborts_when_the_user_cancels() {
        let tap = tap_with(talk(60));
        let (tx, rx) = mpsc::channel::<()>();
        let decode: Decode = Box::new(move |_a, _l, _c, cancel: &Arc<AtomicBool>| {
            tx.send(()).unwrap();
            while !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(anyhow::anyhow!("canceled"))
        });
        let h = spawn(tap.clone(), "ar".into(), false, "k".into(), decode);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        tap.ended.store(true, Ordering::SeqCst);
        let t0 = Instant::now();
        assert!(h.finish(&|| true).is_none());
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn join_moves_segments_onto_the_joined_audio() {
        let s = |secs: usize, text: &str| Stretch { audio: vec![0.0; secs * SR], transcript: transcript(text, 900) };
        let parts = vec![s(30, "one two"), s(25, ""), s(10, "three")];
        let t = join(&parts, "ar", 0.8);
        assert_eq!(t.full_text, "one two three");
        assert_eq!(joined_audio(&parts).len(), 65 * SR);
        let starts: Vec<i64> = t.segments.iter().map(|s| s.start_ms).collect();
        assert_eq!(starts, vec![0, 30_000, 55_000]);
        assert_eq!(t.language, "ar");
        assert!((t.avg_logprob.unwrap() + 0.3).abs() < 1e-6);
        assert_eq!(carry_of(&parts), "three");
    }

    /// A recording replayed through the real engine (ignored; run by hand). Each
    /// WAV in ECHOFLOW_REPLAY_FILES is fed to a fake capture at
    /// ECHOFLOW_REPLAY_SPEED times real time (default 3) while the worker
    /// decodes stretches, then the take "stops" and the rest is decoded as
    /// `end_recording` does. Prints the wait after the stop next to the
    /// whole-take decode it replaces, and both texts (tab-separated on stdout).
    #[test]
    #[ignore]
    fn replay_live_take() {
        use crate::whisper::WhisperEngine;
        let model = std::env::var("ECHOFLOW_MODEL").expect("ECHOFLOW_MODEL");
        let files = std::env::var("ECHOFLOW_REPLAY_FILES").expect("ECHOFLOW_REPLAY_FILES");
        let lang = std::env::var("ECHOFLOW_REPLAY_LANG").unwrap_or_else(|_| "ar".into());
        let vocab = std::env::var("ECHOFLOW_REPLAY_VOCAB").unwrap_or_default();
        let speed: f32 = std::env::var("ECHOFLOW_REPLAY_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0);
        let engine = Arc::new(Mutex::new(WhisperEngine::load(std::path::Path::new(&model), "replay").unwrap()));
        let never = Arc::new(AtomicBool::new(false));
        for f in files.split(';').filter(|s| !s.trim().is_empty()) {
            let mut reader = hound::WavReader::open(f).unwrap();
            assert_eq!((reader.spec().sample_rate, reader.spec().channels), (SR as u32, 1), "a saved take");
            let samples: Vec<f32> = match reader.spec().sample_format {
                hound::SampleFormat::Int => reader.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect(),
                hound::SampleFormat::Float => reader.samples::<f32>().map(|s| s.unwrap()).collect(),
            };
            let name = std::path::Path::new(f).file_name().unwrap().to_string_lossy().to_string();

            // Today: the whole take decoded after the stop.
            let captured = CapturedAudio { samples: samples.clone(), sample_rate: SR as u32, channels: 1 };
            let whole_audio = audio::prepare_for_whisper(&captured, false);
            let t0 = Instant::now();
            let whole = engine.lock().transcribe(&whole_audio, &lang, false, "auto", &vocab, false, &never).unwrap();
            let whole_secs = t0.elapsed().as_secs_f64();

            // New: stretches decoded while the take is "recorded".
            let tap = tap_with(Vec::new());
            let (e, v) = (engine.clone(), vocab.clone());
            let decode: Decode = Box::new(move |a, l, carry, cancel| e.lock().transcribe_window(a, l, "auto", &v, false, carry, cancel));
            let handle = spawn(tap.clone(), lang.clone(), false, "k".into(), decode);
            let chunk = (SR as f32 * speed / 10.0) as usize; // 100 ms of wall time
            for part in samples.chunks(chunk) {
                tap.buffer.lock().extend_from_slice(part);
                std::thread::sleep(Duration::from_millis(100));
            }
            let stop = Instant::now();
            tap.ended.store(true, Ordering::SeqCst);
            let taken = std::mem::take(&mut *tap.buffer.lock());
            let captured = CapturedAudio { samples: taken, sample_rate: SR as u32, channels: 1 };
            let out = handle.finish(&|| false).expect("output");
            let n = out.stretches.len();
            let text = if n == 0 {
                let a = audio::prepare_for_whisper(&captured, false);
                engine.lock().transcribe(&a, &lang, false, "auto", &vocab, false, &never).unwrap().full_text
            } else {
                let mut out = out;
                if let Some(rest) = tail(&captured, out.consumed, false) {
                    let carry = carry_of(&out.stretches);
                    let t = engine.lock().transcribe_window(&rest, &out.language, "auto", &vocab, false, &carry, &never).unwrap();
                    out.stretches.push(Stretch { audio: rest, transcript: t });
                }
                join(&out.stretches, &out.language, out.confidence).full_text
            };
            let wait = stop.elapsed().as_secs_f64();
            eprintln!("{name}: {:.0} s take, {n} stretches early; wait after stop {wait:.1} s (whole decode {whole_secs:.1} s)", samples.len() as f32 / SR as f32);
            println!("{name}\twhole\t{whole_secs:.2}\t{}", whole.full_text);
            println!("{name}\tearly\t{wait:.2}\t{text}");
        }
    }

    #[test]
    fn the_tail_starts_where_the_stretches_stopped() {
        let samples = talk(70);
        let captured = CapturedAudio { samples: samples.clone(), sample_rate: SR as u32, channels: 1 };
        let rest = tail(&captured, 50 * SR, false).expect("speech left");
        // 20 s left; the VAD may trim a little silence at the edges.
        assert!(rest.len() > 18 * SR && rest.len() <= 20 * SR + SR / 2, "{}", rest.len());
        let silent = CapturedAudio { samples: vec![0.0; 70 * SR], sample_rate: SR as u32, channels: 1 };
        assert!(tail(&silent, 50 * SR, false).is_none());
        assert!(tail(&captured, 70 * SR, false).is_none(), "nothing left");
    }
}

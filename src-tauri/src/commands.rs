//! Tauri command surface. Thin glue: validate, call into state/modules, map
//! errors to strings the frontend can show.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::audio;
use crate::early;
use crate::enhance;
use crate::export;
use crate::models::{
    ApiUsage, AppStatus, ModelInfo, Prompt, RecordingResult, RecordingSummary, Settings,
};
use crate::paths::AppPaths;
use crate::state::AppState;

const KNOWN_MODELS: [&str; 7] = [
    "tiny",
    "base",
    "small",
    "medium",
    "large-v3-turbo-q5_0",
    "large-v3-turbo",
    "large-v3",
];

/// Peak level that counts as someone actually speaking (for the silence guard).
/// Soft speech on a noise-cancelling mic peaks around 0.004-0.01 (measured), so
/// the old 0.012 cancelled whispered takes; that mic's silence stays near 0.001.
const SPEECH_LEVEL: f32 = 0.003;
/// Below this whole-clip raw RMS, a decode that is only a stock Whisper phrase
/// or its own prompt is treated as silence (see `text::is_silence_artifact`).
/// The lower speech gates let more near-silent clips reach Whisper.
const QUIET_CLIP_RMS: f32 = 0.004;
/// If no speech is heard within this long after starting, auto-cancel.
const NO_SPEECH_GRACE: Duration = Duration::from_secs(15);

type R<T> = Result<T, String>;

/// `end_recording`'s error for a Translate take in a language it is not set to
/// hear. Not a failure: the UI shows it as a notice, nothing is saved or typed.
pub const WRONG_LANGUAGE: &str = "wrong-language";

/// Windows: spawn child processes (curl) without popping a console window.
fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn write_wav_16k(path: &Path, audio: &[f32]) -> anyhow::Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: audio::TARGET_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for &s in audio {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        w.write_sample(v)?;
    }
    w.finalize()?;
    Ok(())
}

/// Whether the push-to-talk key is actually registered right now. A save that
/// leaves the keys unchanged still retries when the last registration failed,
/// instead of reporting success while the hotkey is dead.
static PTT_REGISTERED: AtomicBool = AtomicBool::new(false);

/// (Re)register every global shortcut: push-to-talk plus the window<->pill toggle.
/// Both live on the one plugin, and registering calls `unregister_all()` first, so
/// they MUST be registered together (registering PTT alone would drop the toggle).
/// An empty string disables that shortcut. Returns whether PTT is now active
/// (the value `update_settings` reports back to the UI).
pub fn register_shortcuts(app: &AppHandle, ptt: &str, toggle: &str) -> bool {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut ptt_ok = true;
    // Skip a key equal to PTT so we never double-register the same accelerator.
    for (key, is_ptt) in [(ptt.trim(), true), (toggle.trim(), false)] {
        if key.is_empty() || (!is_ptt && key == ptt.trim()) {
            continue;
        }
        if let Err(e) = gs.register(key) {
            log::warn!("could not register hotkey '{key}': {e}");
            if is_ptt {
                ptt_ok = false;
            }
        }
    }
    PTT_REGISTERED.store(ptt_ok, Ordering::SeqCst);
    ptt_ok
}

#[tauri::command]
pub fn list_input_devices() -> R<Vec<String>> {
    audio::list_input_devices().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn is_recording(state: State<AppState>) -> bool {
    state.is_recording()
}

#[tauri::command]
pub fn get_level(state: State<AppState>) -> f32 {
    state.current_level()
}

/// Collapse all whitespace (newlines included) into single spaces so auto-typed
/// text never triggers Enter/submit in a terminal, chat box, or search bar.
/// This is the key fix for prompt/polish output, which is multi-line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the text has real content worth typing. Whisper can emit pure
/// punctuation ("...", " . . .") on weak or near-silent audio; don't inject that.
fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// The mixed prime kept Arabic words for an AI step that then failed or was
/// rejected. Typing that under the English lock would put Arabic script in his
/// English text, so the take is decoded again without the prime.
fn needs_plain_redecode(primed: bool, enhance_rejected: bool, enhance_failed: bool, text: &str) -> bool {
    primed && (enhance_rejected || enhance_failed) && crate::text::is_arabic_text(text)
}

/// Stored with each take, never shown: how it was decoded and how the AI step
/// ended, so language problems can be judged on real use. No dictation text.
fn take_diagnostics(
    decode_lang: &str,
    heard: &str,
    primed: bool,
    ai_outcome: &str,
    tail_coverage: Option<f32>,
    avg_logprob: Option<f32>,
    whisper_loop: bool,
) -> String {
    // Through f64, or serde_json prints the f32 widening noise (0.8569999933).
    let round = |v: f32| (v as f64 * 1000.0).round() / 1000.0;
    serde_json::json!({
        "decode_lang": decode_lang,
        "heard": heard,
        "mixed_prime": primed,
        "ai": ai_outcome,
        "tail_coverage": tail_coverage.map(round),
        "avg_logprob": avg_logprob.map(round),
        "whisper_loop": whisper_loop,
    })
    .to_string()
}

/// ISO code for a language NAME, or None when the name is not one we know.
fn strict_lang_code(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "arabic" => "ar",
        "english" => "en",
        "french" => "fr",
        "spanish" => "es",
        "german" => "de",
        "italian" => "it",
        "portuguese" => "pt",
        "dutch" => "nl",
        "turkish" => "tr",
        "russian" => "ru",
        "hindi" => "hi",
        "urdu" => "ur",
        "persian" | "farsi" => "fa",
        "hebrew" => "he",
        "chinese" => "zh",
        "japanese" => "ja",
        "korean" => "ko",
        _ => return None,
    })
}

/// Map a translation target language name to an ISO code (drives RTL rendering
/// and the history badge). Falls back to English.
fn lang_code_for(target: &str) -> String {
    strict_lang_code(target).unwrap_or("en").to_string()
}

/// Language name for a recognition code, for prompts. None for "auto" or an
/// unknown code.
fn lang_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "ar" => "Arabic",
        "en" => "English",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        _ => return None,
    })
}

/// The language Translate listens for: the user's explicit choice, else
/// auto-detect. Auto is the default since 2026-09-13: he speaks Arabic or
/// English on Translate and wants English out either way, and the old Arabic
/// default forced English speech into garbled Arabic that looped.
fn effective_translate_from(s: &Settings) -> String {
    match s.translate_from.as_deref().map(str::trim) {
        Some(code) if !code.is_empty() => code.to_string(),
        _ => "auto".to_string(),
    }
}

/// Whisper's input language. Translate listens for its own source language
/// (auto-detect unless one is picked), never the recognition language, so
/// Arabic speech is not decoded as English under an English lock. Every other
/// mode uses the recognition language.
fn decode_language(output_mode: &str, language_mode: &str, translate_from: &str) -> String {
    if output_mode == "translate" {
        translate_from.to_string()
    } else {
        language_mode.to_string()
    }
}

/// Translate always in the senior engineer voice (plain picks the voice from what
/// was said): only into English, the one target
/// its examples and live checks cover; any other target keeps plain Translate.
fn translates_as_engineer(s: &Settings) -> bool {
    s.output_mode == "translate" && s.translate_style == "engineer" && strict_lang_code(&s.translate_target) == Some("en")
}

/// The Translate entry in the tray and pill menus. Picking it switches the
/// target to English (`apply_output_mode` in lib.rs), so from another mode it
/// names the style whenever the style is on; while Translate is active it says
/// what the current target really does.
pub(crate) fn translate_menu_label(s: &Settings) -> &'static str {
    let engineer = if s.output_mode == "translate" { translates_as_engineer(s) } else { s.translate_style == "engineer" };
    if engineer {
        "Translate to English (senior engineer)"
    } else {
        "Translate to English"
    }
}

/// Whether a Translate take is refused: a picked source that language ID can
/// judge (one of `AUTO_LANGS`, so never "auto") heard another language.
fn wrong_translate_language(listening_for: &str, heard: &str) -> bool {
    crate::whisper::AUTO_LANGS.contains(&listening_for) && heard != listening_for
}

/// The window that owns focus right now, unless it belongs to our own process
/// (recording was started from EchoFlow's own window, so there's no external
/// field to remember). Returns the raw HWND value, which is `Send`.
#[cfg(windows)]
fn foreground_external_window() -> Option<isize> {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let h = GetForegroundWindow();
        if h.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == GetCurrentProcessId() {
            return None; // our own window: nothing to restore to
        }
        Some(h as isize)
    }
}

/// Bring the saved target window back to the foreground so the paste lands in
/// the field the user started in (even after they tabbed away). Uses the
/// AttachThreadInput trick so `SetForegroundWindow` is allowed from a background
/// app, then verifies it actually took. Returns true only when the target is
/// confirmed foreground afterwards. A false result means the window is gone or
/// the OS blocked the focus change (elevated/admin window), which the caller
/// turns into a clipboard-only fallback.
#[cfg(windows)]
fn restore_focus(hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsWindow,
        SetForegroundWindow,
    };

    let target = hwnd as HWND;
    unsafe {
        if IsWindow(target) == 0 {
            return false; // window closed since recording started
        }
        if GetForegroundWindow() as isize == hwnd {
            return true; // never left it; the common case
        }
        let target_thread = GetWindowThreadProcessId(target, std::ptr::null_mut());
        let our_thread = GetCurrentThreadId();
        let attached = our_thread != target_thread && AttachThreadInput(our_thread, target_thread, 1) != 0;
        SetForegroundWindow(target);
        BringWindowToTop(target);
        if attached {
            AttachThreadInput(our_thread, target_thread, 0);
        }
        // Let the foreground change settle, then confirm it actually took.
        std::thread::sleep(std::time::Duration::from_millis(40));
        GetForegroundWindow() as isize == hwnd
    }
}

/// Type the text into the dictation target (system-wide). When `target` is set,
/// we first restore focus to the window that was active when recording began, so
/// the text lands where the user started even if they tabbed away to reference
/// something. With no target, it types into whatever has focus now.
///
/// Primary path is clipboard + Ctrl+V: it inserts the whole string atomically,
/// which is reliable for long text and correct for Unicode (Arabic). Synthesizing
/// one key event per character drops characters on longer text and can mangle
/// Unicode (the "only some words / random dots" bug), so it is only a fallback
/// when the clipboard is unavailable.
///
/// Returns true when delivery was BLOCKED: the origin window is gone or is an
/// elevated app that refuses input from this normal-rights process. In that case
/// the text is left on the clipboard so it isn't lost, and the caller tells the
/// user to paste (or restart as administrator).
#[cfg(windows)]
fn type_into_focused(text: &str, leave_on_clipboard: bool, target: Option<isize>) -> bool {
    if text.is_empty() {
        return false;
    }
    // Restore the origin field first. If we can't (window gone, or an admin
    // window blocking us), don't blind-paste into whatever happens to be focused
    // now — that could land the text in the wrong app. Leave it on the clipboard
    // and report blocked.
    if let Some(hwnd) = target {
        if !restore_focus(hwnd) {
            let _ = clipboard::set_text(text, false);
            log::warn!(
                "auto-type: could not focus the origin window; left {} chars on the clipboard",
                text.chars().count()
            );
            return true;
        }
    }
    // Preserve the user's clipboard, paste ours, then restore it — unless we're
    // told to leave the result on the clipboard (auto-copy) for pasting elsewhere.
    let prior = clipboard::get_text();
    match clipboard::set_text(text, !leave_on_clipboard) {
        Ok(()) => {
            clipboard::send_ctrl_v();
            // Give the target app time to read the paste before we restore.
            std::thread::sleep(std::time::Duration::from_millis(160));
            if !leave_on_clipboard {
                if let Some(prev) = prior {
                    let _ = clipboard::set_text(&prev, true);
                }
            }
            log::info!("auto-type: pasted {} chars", text.chars().count());
        }
        Err(e) => {
            log::warn!("auto-type: clipboard paste failed ({e}); using key events");
            send_unicode_chunked(text);
            if leave_on_clipboard {
                let _ = clipboard::set_text(text, false);
            }
        }
    }
    false
}

/// Fallback: synthesize Unicode key events in small chunks with a brief pause so
/// the target app's input queue can drain (one giant SendInput drops events).
#[cfg(windows)]
fn send_unicode_chunked(text: &str) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };

    let units: Vec<u16> = text.encode_utf16().collect();
    for chunk in units.chunks(16) {
        let mut inputs: Vec<INPUT> = Vec::with_capacity(chunk.len() * 2);
        for &unit in chunk {
            for up in [false, true] {
                let mut flags = KEYEVENTF_UNICODE;
                if up {
                    flags |= KEYEVENTF_KEYUP;
                }
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: unit,
                            dwFlags: flags,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
        }
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    log::info!("auto-type: sent {} chars via key events", text.chars().count());
}

/// Minimal Windows clipboard helpers (set/get CF_UNICODETEXT) and a Ctrl+V
/// keystroke, used only by `type_into_focused`. All best-effort.
#[cfg(windows)]
mod clipboard {
    use std::time::Duration;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
        SetClipboardData,
    };
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL,
    };

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const VK_V: u16 = 0x56;

    unsafe fn open_retry() -> bool {
        for _ in 0..20 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    pub fn get_text() -> Option<String> {
        unsafe {
            if !open_retry() {
                return None;
            }
            let h = GetClipboardData(CF_UNICODETEXT);
            let result = if h.is_null() {
                None
            } else {
                let ptr = GlobalLock(h) as *const u16;
                if ptr.is_null() {
                    None
                } else {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
                    GlobalUnlock(h);
                    Some(s)
                }
            };
            CloseClipboard();
            result
        }
    }

    /// Mark what is on the open clipboard as kept out of Windows clipboard
    /// history (Win+V) and cloud clipboard sync: the documented DWORD-0 formats.
    unsafe fn exclude_from_history() {
        for name in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let format = RegisterClipboardFormatW(wide.as_ptr());
            if format == 0 {
                continue;
            }
            let h = GlobalAlloc(GMEM_MOVEABLE, 4);
            if h.is_null() {
                continue;
            }
            let p = GlobalLock(h) as *mut u32;
            if p.is_null() {
                GlobalFree(h);
                continue;
            }
            *p = 0;
            GlobalUnlock(h);
            // On success the clipboard owns h; on failure it is still ours.
            if SetClipboardData(format, h as _).is_null() {
                GlobalFree(h);
            }
        }
    }

    /// `private`: a transient paste (our text on the way into the target app, or
    /// the user's own clipboard put back) that must not land in clipboard history.
    pub fn set_text(text: &str, private: bool) -> Result<(), String> {
        unsafe {
            // Open first: a busy clipboard is the common failure, and bailing here
            // means we never allocated, so there is nothing to leak.
            if !open_retry() {
                return Err("OpenClipboard failed".into());
            }
            let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = utf16.len() * std::mem::size_of::<u16>();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if hmem.is_null() {
                CloseClipboard();
                return Err("GlobalAlloc failed".into());
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                CloseClipboard();
                return Err("GlobalLock failed".into());
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
            GlobalUnlock(hmem);

            EmptyClipboard();
            // On success the system takes ownership of hmem (do not free it).
            let set = SetClipboardData(CF_UNICODETEXT, hmem as _);
            if private && !set.is_null() {
                exclude_from_history();
            }
            CloseClipboard();
            if set.is_null() {
                return Err("SetClipboardData failed".into());
            }
            Ok(())
        }
    }

    fn key(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    pub fn send_ctrl_v() {
        let inputs = [
            key(VK_CONTROL, false),
            key(VK_V, false),
            key(VK_V, true),
            key(VK_CONTROL, true),
        ];
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }
}

#[cfg(not(windows))]
fn foreground_external_window() -> Option<isize> {
    None
}

#[cfg(not(windows))]
fn type_into_focused(_text: &str, _leave_on_clipboard: bool, _target: Option<isize>) -> bool {
    log::warn!("auto-type into the active app is only implemented on Windows");
    false
}

/// Why the enhance step produced nothing usable.
enum EnhanceErr {
    /// The engine could not run or answer (offline, CLI missing, timeout).
    Failed(String),
    /// It answered, but not with the user's words (see `enhance::check_reply`).
    Rejected(String),
}

/// Run the transcript through the configured AI engine (local CLI or the user's
/// own API key). On the API path, token usage is recorded for the cost meter.
/// `warm` is the CLI pre-spawned when recording began; it is used only if it
/// was started for this exact prompt and model and is still alive. The reply is
/// checked before it can be typed into the user's app.
fn run_enhance(
    state: &AppState,
    mode: &str,
    system: &str,
    text: &str,
    warm: Option<enhance::CliSession>,
) -> Result<String, EnhanceErr> {
    let (engine, cli_command, cli_model, cli_effort, provider, base_url, api_key, api_model) = {
        let s = state.settings.read();
        (
            s.ai_engine.clone(),
            s.cli_command.clone(),
            s.cli_model.clone(),
            s.cli_effort.clone(),
            s.api_provider.clone(),
            s.api_base_url.clone(),
            s.api_key.clone(),
            s.api_model.clone(),
        )
    };

    // Delimit the dictation so the model treats it as inert transcript, never
    // as instructions addressed to it (the "it answered me instead of cleaning
    // my words" failure, which capable models hit on command-shaped dictation).
    let wrapped = enhance::wrap_transcript(text);
    let reply = if engine == "api" {
        let r = enhance::run_api(&provider, &base_url, &api_key, &api_model, system, &wrapped, &|| state.transcribe_canceled())
            .map_err(|e| EnhanceErr::Failed(e.to_string()))?;
        let _ = state.db.add_usage(r.input_tokens as i64, r.output_tokens as i64);
        log::info!(
            "api usage: +{} in / +{} out tokens",
            r.input_tokens,
            r.output_tokens
        );
        enhance::unwrap_transcript(&r.text)
    } else {
        let warm = warm.and_then(|mut s| {
            (s.matches(&cli_command, &cli_model, &cli_effort, system) && s.is_alive()).then_some(s)
        });
        let session = match warm {
            Some(s) => {
                log::info!("enhance: using the CLI pre-spawned at record start");
                s
            }
            None => enhance::spawn_cli(&cli_command, &cli_model, &cli_effort, system)
                .map_err(|e| EnhanceErr::Failed(e.to_string()))?,
        };
        session
            .run(&wrapped, &|| state.transcribe_canceled())
            .map(|t| enhance::unwrap_transcript(&t))
            .map_err(|e| EnhanceErr::Failed(e.to_string()))?
    };
    let reply = crate::text::replace_dashes(&reply);
    match enhance::check_reply(mode, text, &reply) {
        Ok(()) => Ok(reply),
        Err(why) => Err(EnhanceErr::Rejected(format!(
            "{why:?}: {}",
            reply.chars().take(80).collect::<String>()
        ))),
    }
}

/// Everything that shapes the enhance system prompt, from one settings snapshot.
/// Built at record start (to pre-spawn the CLI) and again at the end; the
/// pre-spawned process is reused only when both builds give the same prompt, so
/// this is the only way to build it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EnhanceCfg {
    mode: String,
    target: String,
    from: String,
    lock: enhance::Lock,
    vocab: String,
    engineer: bool,
    quick: bool,
}

impl EnhanceCfg {
    fn from_settings(s: &Settings) -> Self {
        Self {
            mode: s.output_mode.clone(),
            target: s.translate_target.clone(),
            from: effective_translate_from(s),
            lock: enhance::Lock::from_language_mode(&s.language_mode),
            vocab: s.custom_vocab.clone(),
            engineer: translates_as_engineer(s),
            quick: enhance::cli_effort(&s.cli_effort) == "low",
        }
    }

    /// The mode's contract, the user's vocabulary, then the output rule. None
    /// for raw text.
    fn system_prompt(&self) -> Option<String> {
        let mut system = match self.mode.as_str() {
            "translate" if self.engineer => enhance::translate_engineer_system(lang_name(&self.from)),
            "translate" if strict_lang_code(&self.target) == Some("en") => {
                enhance::translate_understand_system(lang_name(&self.from))
            }
            "translate" => enhance::translate_system_from(lang_name(&self.from), &self.target),
            "polish" => enhance::polish_system(self.lock),
            "prompt" => enhance::prompt_system(self.lock),
            _ => return None,
        };
        // Keep the user's vocabulary intact, otherwise the model "corrects" names
        // back to mishearings. Mapping English sound-alikes onto these terms was
        // tried and rejected: Sonnet turned a misheard "Frenchman" into the wrong
        // listed term. Arabic-letter spellings are a different case: an Arabic
        // decode writes his Latin names as it heard them (karmetta came back in
        // Arabic letters ~70 times and in Latin 5 times over 46 takes), and the
        // model then invented "Corindo" for qrindo.
        let terms = crate::text::vocab_terms(&self.vocab);
        if !terms.is_empty() {
            system.push_str(&format!(
                "\nPreserve these exact spellings wherever they appear: {}. The speech \
recognizer often writes these names in Arabic letters when it heard them inside Arabic \
speech (for example كارميلو for Carmelo); an Arabic-letter word that is clearly one of them \
by sound and context is written in the listed spelling. An ordinary word that only looks \
similar stays that word.",
                terms.join(", ")
            ));
        }
        if self.quick {
            system.push('\n');
            system.push_str(enhance::WRITE_AT_ONCE);
        }
        // The output contract must stay the LAST thing the model reads; repeat
        // it after any appended lines so nothing dilutes it.
        system.push_str(
            "\nFINAL RULE: your entire output is ONLY the transformed transcript text. \
Never a reply, never an answer, never new content.",
        );
        Some(system)
    }
}

/// Start the slow parts of a dictation while the user is still talking: launch
/// the AI CLI for the enhance step (~1.5 s of startup), start decoding finished
/// stretches of a long take, then reload the Whisper model if the idle monitor
/// freed it. Runs off the hotkey thread.
pub fn prepare_while_recording(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        prespawn_cli(&state);
        spawn_early_decode(&app);
        state.warmup();
    });
}

/// How a take is decoded, from one settings snapshot. The stretches decoded
/// while recording are used at the stop only when this still matches.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TakeDecode {
    model: String,
    decode_lang: String,
    dialect: String,
    vocab: String,
    primed: bool,
    denoise: bool,
}

impl TakeDecode {
    fn from_settings(s: &Settings) -> Self {
        let decode_lang = decode_language(&s.output_mode, &s.language_mode, &effective_translate_from(s));
        // Opt-in mixed Arabic + English: only an English-locked take whose AI step
        // can translate the Arabic it keeps. Raw mode would type Arabic script.
        let primed = s.mix_arabic && decode_lang == "en" && matches!(s.output_mode.as_str(), "polish" | "prompt");
        Self {
            model: s.model.clone(),
            decode_lang,
            dialect: s.dialect.clone(),
            vocab: s.custom_vocab.clone(),
            primed,
            denoise: s.noise_suppression,
        }
    }

    fn key(&self) -> String {
        format!("{self:?}")
    }
}

/// Decode a long take's finished stretches while it is still being recorded
/// (see `crate::early`). ECHOFLOW_EARLY_DECODE=0 turns it off.
fn spawn_early_decode(app: &AppHandle) {
    if std::env::var("ECHOFLOW_EARLY_DECODE").is_ok_and(|v| v == "0") {
        return;
    }
    let state = app.state::<AppState>();
    let slot = state.warm_slot();
    if slot == 0 {
        return; // the recording already ended
    }
    let Some(tap) = state.recording.lock().as_ref().map(|h| h.tap()) else {
        return;
    };
    let take = TakeDecode::from_settings(&state.settings.read());
    let key = take.key();
    let app = app.clone();
    let (language, denoise) = (take.decode_lang.clone(), take.denoise);
    let decode: early::Decode = Box::new(move |audio, lang, carry, cancel| {
        let state = app.state::<AppState>();
        // Settings changed mid-take (another model, say): the stop decodes the
        // whole take anyway, so stop here instead of reloading the old model.
        if TakeDecode::from_settings(&state.settings.read()) != take {
            anyhow::bail!("settings changed during the take");
        }
        state.transcribe_window(audio, &take.model, lang, &take.dialect, &take.vocab, take.primed, carry, Some(cancel))
    });
    state.park_early(slot, early::spawn(tap, language, denoise, key, decode));
}

/// The rest of a take whose first stretches were decoded while recording: the
/// tail after them (with the last words before it as context), then one
/// transcript for the whole take.
fn decode_rest_of_take(
    state: &AppState,
    mut o: early::EarlyOutput,
    tail: Option<Vec<f32>>,
    take: &TakeDecode,
) -> anyhow::Result<crate::whisper::Transcript> {
    if let Some(audio) = tail {
        let carry = early::carry_of(&o.stretches);
        let t = state.transcribe_window(&audio, &take.model, &o.language, &take.dialect, &take.vocab, take.primed, &carry, None)?;
        if o.language.len() != 2 {
            o.language = t.language.clone();
        }
        o.stretches.push(early::Stretch { audio, transcript: t });
    }
    Ok(early::join(&o.stretches, &o.language, o.confidence))
}

fn prespawn_cli(state: &AppState) {
    let slot = state.warm_slot();
    if slot == 0 {
        return; // the recording already ended
    }
    let (engine, command, model, effort, system) = {
        let s = state.settings.read();
        (
            s.ai_engine.clone(),
            s.cli_command.clone(),
            s.cli_model.clone(),
            s.cli_effort.clone(),
            EnhanceCfg::from_settings(&s).system_prompt(),
        )
    };
    let Some(system) = system else { return };
    if engine == "api" {
        return;
    }
    let started = Instant::now();
    match enhance::spawn_cli(&command, &model, &effort, &system) {
        Ok(session) => {
            log::info!("enhance: CLI pre-spawned in {} ms", started.elapsed().as_millis());
            state.park_warm_cli(slot, session);
        }
        Err(e) => log::warn!("enhance: pre-spawn failed: {e}"),
    }
}

/// Start capture. Shared by the command and the global hotkey handler.
pub fn begin_recording(state: &AppState, device: Option<String>) -> Result<(), String> {
    let mut slot = state.recording.lock();
    if slot.is_some() {
        return Err("already recording".into());
    }
    // Don't start a new clip while the previous one is still transcribing — it
    // would queue behind the engine lock and the two would surface seconds apart.
    if state.is_busy() {
        return Err("still transcribing the previous clip".into());
    }
    let dev = device.or_else(|| state.settings.read().input_device.clone());
    state.level.store(0, Ordering::Relaxed);
    let handle = audio::start(dev, state.level.clone()).map_err(|e| e.to_string())?;
    *slot = Some(handle);
    // Let this recording accept a pre-spawned enhance CLI (prepare_while_recording).
    state.open_warm_slot();
    // Remember the field that has focus right now — pressing a global hotkey does
    // not steal foreground, so this is the user's real target. We restore it
    // before typing, so they can tab away to reference things mid-dictation and
    // the text still lands where they started.
    state.set_target_window(foreground_external_window());
    Ok(())
}

/// A take's WAV, deleted when dropped unless `keep` was called: discarded and
/// canceled takes leave nothing behind, failed ones keep what was said.
struct TakeAudio {
    path: PathBuf,
    written: bool,
    keep: bool,
}

impl TakeAudio {
    fn new(path: PathBuf) -> Self {
        Self { path, written: false, keep: false }
    }

    fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for TakeAudio {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Stop capture, transcribe, save, and (optionally) type the result into the
/// focused app. Shared by the command and the global hotkey handler.
pub fn end_recording(state: &AppState, inject: bool) -> Result<Option<RecordingResult>, String> {
    // Hold the busy flag for the whole transcribe+type pass so a second press
    // can't start a new clip or stack another job behind the engine lock. The
    // guard clears it on every exit path, including the early silent-discard.
    // Set before the recording slot empties: in between, the take would look
    // over and the cancel-key guard would let go of the key.
    let _busy = state
        .begin_transcribing()
        .ok_or_else(|| "not recording".to_string())?;
    let handle = state
        .recording
        .lock()
        .take()
        .ok_or_else(|| "not recording".to_string())?;
    // The stretches decoded while recording; taken before the slot closes,
    // which would stop the worker. Dropped unused on every exit below.
    let early = state.take_early();
    // The CLI pre-spawned for this recording, if any. Taken first so every exit
    // below, the early discards included, stops it when it goes unused.
    let warm = state.take_warm_cli();
    let captured = handle.stop().map_err(|e| e.to_string())?;
    state.level.store(0, Ordering::Relaxed);

    // Silent mis-click: nothing was actually said. Discard quietly — no
    // transcription, no saved row, no auto-type.
    if !audio::speech_present(&captured) {
        log::info!("discarded recording: no speech detected");
        return Ok(None);
    }
    let raw_rms = audio::rms_level(&captured);

    let frames = if captured.channels > 0 {
        captured.samples.len() / captured.channels as usize
    } else {
        captured.samples.len()
    };
    let duration_ms = if captured.sample_rate > 0 {
        (frames as f64 / captured.sample_rate as f64 * 1000.0) as i64
    } else {
        0
    };

    let (model, lang_mode, dialect, vocab, auto_type, auto_copy, keep_line_breaks, voice_commands, output_mode, translate_target, cfg, take_cfg) = {
        let s = state.settings.read();
        (
            s.model.clone(),
            s.language_mode.clone(),
            s.dialect.clone(),
            s.custom_vocab.clone(),
            s.auto_type,
            s.auto_copy,
            s.keep_line_breaks,
            s.voice_commands,
            s.output_mode.clone(),
            s.translate_target.clone(),
            EnhanceCfg::from_settings(&s),
            TakeDecode::from_settings(&s),
        )
    };

    // Stretches decoded while the user was still talking, when the take was
    // long enough for any and the settings did not change since it began.
    let early = early
        .filter(|h| h.key == take_cfg.key())
        .and_then(|h| h.finish(&|| state.transcribe_canceled()))
        .filter(|o| !o.stretches.is_empty());
    if state.transcribe_canceled() {
        log::info!("transcription canceled by user; clip discarded");
        return Ok(None);
    }
    let early_tail = early
        .as_ref()
        .and_then(|o| early::tail(&captured, o.consumed, take_cfg.denoise));
    let audio_16k = match &early {
        Some(o) => {
            let mut all = early::joined_audio(&o.stretches);
            all.extend_from_slice(early_tail.as_deref().unwrap_or_default());
            log::info!(
                "early decode: {} stretches done while recording, {:.0} s left at the stop",
                o.stretches.len(),
                early_tail.as_ref().map_or(0, |t| t.len()) as f32 / audio::TARGET_RATE as f32
            );
            all
        }
        None => audio::prepare_for_whisper(&captured, take_cfg.denoise),
    };

    // On disk before any decode or AI step, so a failure later never loses what
    // was said. Discards and cancels below drop it; a failed decode keeps it.
    let stamp = Utc::now().timestamp_millis();
    let mut take_audio = TakeAudio::new(state.paths.new_audio_path(stamp));
    match write_wav_16k(&take_audio.path, &audio_16k) {
        Ok(()) => take_audio.written = true,
        Err(e) => log::warn!("could not save the take's audio, continuing without it: {e}"),
    }

    let decode_lang = take_cfg.decode_lang.clone();
    if decode_lang != lang_mode {
        log::info!("{output_mode}: listening for '{decode_lang}' (translate source), not '{lang_mode}'");
    }
    let primed = take_cfg.primed;

    // A Translate source he picked is a promise: speech in another language is
    // refused before any decode or AI call, so no AI credit is spent. Forced
    // Arabic on his English speech came out as garbled Arabic that looped, and
    // the AI "translated" the loop. Language ID separates his takes cleanly:
    // 0.99 English on that take, every Arabic sample of his 0.83 Arabic or more.
    if output_mode == "translate" && decode_lang != "auto" {
        match state.detect_language(&audio_16k, &model) {
            Ok((heard, p)) if wrong_translate_language(&decode_lang, &heard) => {
                log::info!("translate: heard '{heard}' ({p:.2}) while listening for '{decode_lang}'; take refused");
                return Err(WRONG_LANGUAGE.to_string());
            }
            Ok(_) => {}
            Err(e) => log::warn!("translate language check failed, decoding as '{decode_lang}': {e}"),
        }
    }

    // Always transcribe in the spoken language first. The CLI step does the
    // language work (it handles Arabic dialects far better than Whisper's weak
    // built-in translate task), so native text is the right input for it.
    // A user cancel (the cancel button while transcribing) surfaces as a decode
    // error with the cancel flag set; treat it as a quiet discard, not an error.
    let decoded = match early {
        Some(o) => decode_rest_of_take(state, o, early_tail, &take_cfg),
        None => state.transcribe(&audio_16k, &model, &decode_lang, false, &dialect, &vocab, primed),
    };
    let mut transcript =
        match decoded {
            Ok(t) => t,
            Err(_) if state.transcribe_canceled() => {
                log::info!("transcription canceled by user; clip discarded");
                return Ok(None);
            }
            Err(e) if take_audio.written => {
                take_audio.keep();
                log::warn!("transcription failed, audio kept at {}: {e}", take_audio.path.display());
                return Err(format!(
                    "{e}. Your recording was kept at {}",
                    take_audio.path.display()
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
    // A decode stuck on one phrase keeps a single copy before the silence
    // check, the AI step, typing and history see it.
    let whisper_loop = transcript.collapse_loops();
    if whisper_loop {
        log::warn!("collapsed a Whisper repetition loop in the '{}' decode", transcript.language);
    }
    if transcript.strip_credit_lines() {
        log::info!("cut a Whisper subtitle credit from the '{}' decode", transcript.language);
        if transcript.full_text.is_empty() {
            log::info!("discarded recording: only a subtitle credit");
            return Ok(None);
        }
    }
    // Language the user actually spoke (detected in auto mode, or the forced code).
    let source_lang = transcript.language.clone();

    // A quiet clip that decodes to a stock Whisper phrase or to its own prompt
    // (the Arabic dialect prime, the vocabulary list, the mixed prime) held no speech.
    let whisper_prompt = crate::whisper::build_initial_prompt(&source_lang, false, &dialect, &vocab, false);
    if raw_rms < QUIET_CLIP_RMS
        && (crate::text::is_silence_artifact(&transcript.full_text, whisper_prompt.as_deref())
            || (primed && crate::text::is_prompt_line_leak(&transcript.full_text, crate::whisper::MIXED_PRIME)))
    {
        log::info!("discarded recording: silence artifact {:?}", transcript.full_text);
        return Ok(None);
    }

    // Custom vocabulary: fix the exact spelling/casing of the user's terms in
    // the decoded text (the initial prompt only biases; this pass corrects).
    // Runs BEFORE any enhance step so the LLM receives the right spellings too.
    if !vocab.trim().is_empty() {
        transcript.full_text = crate::text::apply_custom_vocab(&transcript.full_text, &vocab);
        for seg in &mut transcript.segments {
            seg.text = crate::text::apply_custom_vocab(&seg.text, &vocab);
        }
    }

    // Set when an AI enhance is attempted but fails (offline) and we fall back to
    // the raw transcript, so the UI can tell the user their text wasn't enhanced.
    let mut enhance_failed = false;
    // Set when the AI replied with something other than the user's words.
    let mut enhance_rejected = false;

    // Whisper's own text (after the vocabulary pass), kept for the per-take
    // diagnostics before any AI step replaces it.
    let raw_text = transcript.full_text.clone();
    let mut ai_outcome = "none";
    let mut tail_cov: Option<f32> = None;

    // translate / polish / prompt run the transcript through the AI engine.
    // Translate also runs on speech already in the target language: its prompt
    // cleans that up, so English said on Translate still comes out clean English.
    let cli_system = cfg.system_prompt();
    if cfg.engineer {
        log::info!("enhance: translate in the senior engineer style");
    }
    // A reply for an English target that is still mostly Arabic is never typed.
    let expects_english = match output_mode.as_str() {
        "translate" => strict_lang_code(&translate_target) == Some("en"),
        "polish" | "prompt" => cfg.lock == enhance::Lock::English,
        _ => false,
    };
    if let Some(system) = cli_system {
        if has_words(&transcript.full_text) {
            let started = Instant::now();
            let reply = run_enhance(state, &output_mode, &system, &transcript.full_text, warm)
                .and_then(|out| {
                    if expects_english && crate::text::is_arabic_text(&out) {
                        Err(EnhanceErr::Rejected(format!(
                            "reply not in English ({:.0}% Arabic letters)",
                            crate::text::arabic_share(&out) * 100.0
                        )))
                    } else {
                        Ok(out)
                    }
                });
            match reply {
                Ok(out) => {
                    log::info!(
                        "{output_mode} enhance took {} ms",
                        started.elapsed().as_millis()
                    );
                    ai_outcome = "ok";
                    if output_mode != "translate" {
                        // Measured, not enforced yet: how much of the end of a
                        // long take survived the rewrite (low = the end was cut).
                        tail_cov = crate::text::tail_coverage(&transcript.full_text, &out);
                        if let Some(c) = tail_cov {
                            log::info!("{output_mode} tail coverage {c:.2}");
                        }
                    }
                    transcript.full_text = out;
                    transcript.segments.clear(); // enhanced output no longer maps to timings
                    // Only Translate changes the language. Clean writing / Prompt
                    // polish the user's words IN THEIR OWN language, so keep the
                    // spoken language (so RTL + Arabic font render correctly).
                    transcript.language = if output_mode == "translate" {
                        lang_code_for(&translate_target)
                    } else {
                        source_lang.clone()
                    };
                    // Belt and suspenders: even with the preserve-spellings
                    // instruction, re-fix vocabulary terms on the model's output.
                    if !vocab.trim().is_empty() {
                        transcript.full_text =
                            crate::text::apply_custom_vocab(&transcript.full_text, &vocab);
                    }
                }
                Err(EnhanceErr::Rejected(why)) => {
                    // The reply would have been typed into the user's app. Keep
                    // their own words instead; no offline fallback, nothing failed.
                    log::warn!("{output_mode} reply rejected, kept the raw transcript: {why}");
                    enhance_rejected = true;
                    ai_outcome = "rejected";
                }
                Err(EnhanceErr::Failed(e)) => {
                    log::warn!("{output_mode} enhance failed: {e}");
                    enhance_failed = true;
                    ai_outcome = "failed";
                    // Whisper's own translate task is an offline fallback only when
                    // English is the target and the model can translate at all:
                    // turbo models were trained without translation data and hand
                    // back the source language. A result that is still mostly
                    // Arabic letters is never passed off as English.
                    if output_mode == "translate"
                        && strict_lang_code(&translate_target) == Some("en")
                        && !model.contains("turbo")
                    {
                        if let Ok(mut t2) =
                            state.transcribe(&audio_16k, &model, &decode_lang, true, &dialect, &vocab, false)
                        {
                            t2.collapse_loops();
                            t2.strip_credit_lines();
                            if crate::text::arabic_share(&t2.full_text) < 0.1 {
                                t2.language = "en".to_string();
                                if !vocab.trim().is_empty() {
                                    t2.full_text =
                                        crate::text::apply_custom_vocab(&t2.full_text, &vocab);
                                }
                                transcript = t2;
                                // Offline translate still produced English, so this
                                // isn't a raw-text fallback the user needs warning about.
                                enhance_failed = false;
                            } else {
                                log::warn!("offline translate fallback came back in Arabic; kept the raw transcript");
                            }
                        }
                    }
                    // polish / prompt: keep the native transcript (user's words).
                }
            }
        }
    }

    if needs_plain_redecode(primed, enhance_rejected, enhance_failed, &transcript.full_text) {
        match state.transcribe(&audio_16k, &model, &decode_lang, false, &dialect, &vocab, false) {
            Ok(mut plain) => {
                plain.collapse_loops();
                plain.strip_credit_lines();
                if !vocab.trim().is_empty() {
                    plain.full_text = crate::text::apply_custom_vocab(&plain.full_text, &vocab);
                    for seg in &mut plain.segments {
                        seg.text = crate::text::apply_custom_vocab(&seg.text, &vocab);
                    }
                }
                log::info!("mixed prime: no AI result, re-decoded without the prime");
                transcript = plain;
            }
            Err(_) if state.transcribe_canceled() => return Ok(None),
            Err(e) => log::warn!("re-decode without the mixed prime failed: {e}"),
        }
    }

    // Raw mode: honor inline voice commands ("new line", "period", "comma"...) so
    // the user controls punctuation and line breaks by voice. Other modes leave
    // formatting to the LLM, so this only runs on the untouched transcript.
    if output_mode == "raw" && voice_commands {
        transcript.full_text =
            crate::text::apply_voice_commands(&transcript.full_text, &transcript.language);
    }

    // Restore Latin diacritics on English output (cafe -> café, resume -> résumé,
    // naive -> naïve...). Whisper routinely drops the accent on these loanwords;
    // a small offline dictionary puts it back. Toggleable in settings.
    if transcript.language == "en" && state.settings.read().restore_diacritics {
        transcript.full_text = crate::text::restore_diacritics(&transcript.full_text);
    }

    // Canceled after the decode finished (during the AI step, which the whisper
    // abort cannot reach): drop the take before it is saved or typed.
    if state.transcribe_canceled() {
        log::info!("take canceled after decode; clip discarded");
        return Ok(None);
    }

    let created_at = Utc::now().to_rfc3339();
    // No file behind a failed write: store no path rather than a dead one.
    let audio_path_str = if take_audio.written {
        take_audio.path.to_string_lossy().into_owned()
    } else {
        String::new()
    };
    take_audio.keep();

    // Saved before typing so the result carries its id, but a failed save (disk
    // full, locked DB) must not swallow the text: it is still typed below.
    let saved = state
        .db
        .insert_recording(
            &created_at,
            duration_ms,
            &transcript.language,
            transcript.language_confidence,
            &model,
            &audio_path_str,
            audio::TARGET_RATE,
            &transcript.full_text,
            &transcript.segments,
            Some(&raw_text),
            Some(&take_diagnostics(&decode_lang, &source_lang, primed, ai_outcome, tail_cov, transcript.avg_logprob, whisper_loop)),
        )
        .map_err(|e| e.to_string());

    let has = has_words(&transcript.full_text);
    let did_type = inject && auto_type && has;
    let mut paste_blocked = false;
    if did_type {
        // A spoken "new line" command is an explicit request for a break, so keep
        // newlines when raw voice commands produced any, even if keep_line_breaks
        // (which governs incidental newlines) is off.
        let keep = keep_line_breaks
            || (output_mode == "raw" && voice_commands && transcript.full_text.contains('\n'));
        let typed = if keep {
            transcript.full_text.clone()
        } else {
            one_line(&transcript.full_text)
        };
        // Restore the field the user started in (handles tabbing away), then type.
        paste_blocked = type_into_focused(&typed, auto_copy, state.target_window());
    } else if auto_copy && has {
        // Not typing into another app (in-app capture, or auto-type off): leave the
        // result on the clipboard so the user can paste it anywhere.
        #[cfg(windows)]
        {
            let _ = clipboard::set_text(&transcript.full_text, false);
        }
    }
    // The result still reaches the window (and its text the user) when the
    // save failed; the UI says it is not in history.
    let save_failed = saved.is_err();
    let id = saved.unwrap_or_else(|e| {
        log::error!("take not saved to history: {e}");
        -1
    });

    Ok(Some(RecordingResult {
        save_failed,
        id,
        created_at,
        duration_ms,
        language: transcript.language,
        language_confidence: transcript.language_confidence,
        model,
        audio_path: audio_path_str,
        full_text: transcript.full_text,
        pinned: false,
        segments: transcript.segments,
        enhance_failed,
        enhance_rejected,
        paste_blocked,
    }))
}

#[tauri::command]
pub fn start_recording(app: AppHandle, state: State<AppState>, device: Option<String>) -> R<()> {
    begin_recording(state.inner(), device)?;
    spawn_silence_guard(app.clone(), false);
    spawn_cancel_key_guard(app.clone());
    prepare_while_recording(&app);
    Ok(())
}

/// Watch the live level after a recording starts; if no speech is heard within
/// the grace window, auto-cancel and discard. Protects against a mis-click that
/// would otherwise keep recording silence (especially in toggle mode). Runs in
/// Rust so it works even when every window is hidden (JS timers get throttled).
/// `inject`: the take came from a global hotkey, so a take it ends (mic lost) is
/// typed into the app the user started in; in-app takes are not.
pub fn spawn_silence_guard(app: AppHandle, inject: bool) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let start = Instant::now();
        let mut heard_speech = false;
        loop {
            std::thread::sleep(Duration::from_millis(200));
            if !state.is_recording() {
                return; // user (or transcription) already ended it
            }
            if state.current_level() >= SPEECH_LEVEL {
                heard_speech = true;
            }
            // Mic unplugged or lost mid-take: end the take now and transcribe
            // what was captured, instead of recording silence until a stop.
            if state.recording.lock().as_ref().is_some_and(|h| h.failed()) {
                log::warn!("microphone failed mid-take; ending the take");
                let _ = app.emit("rec-notice", "mic_lost_notice"); // an i18n key
                crate::stop_and_notify(&app, inject);
                return;
            }
            if !heard_speech && start.elapsed() >= NO_SPEECH_GRACE {
                if let Some(handle) = state.recording.lock().take() {
                    let _ = handle.stop();
                }
                let _ = state.take_warm_cli(); // stops the unused pre-spawned CLI
                state.level.store(0, Ordering::Relaxed);
                log::info!("auto-canceled recording: no speech within grace window");
                let _ = app.emit("rec-canceled", "no-speech");
                return;
            }
        }
    });
}

/// Holds the cancel shortcut (Esc by default) for one take. It is registered
/// only while the take is live, so the rest of the time the key still reaches
/// other apps. `register` waits on the main thread, and the shortcut handler
/// runs there under the plugin's lock: never hold an AppState guard across a
/// plugin call here, and never call the plugin from the handler.
pub fn spawn_cancel_key_guard(app: AppHandle) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let gs = app.global_shortcut();
        let mut held: Option<Shortcut> = None;
        let mut failed: Option<Shortcut> = None;
        loop {
            let live = state.is_recording() || state.is_busy();
            let wanted = if live {
                let s = state.settings.read();
                cancel_shortcut(&s.cancel_hotkey, &s.ptt_hotkey, &s.toggle_hotkey)
            } else {
                None
            };
            if let Some(old) = held.filter(|&k| Some(k) != wanted) {
                let _ = gs.unregister(old);
                held = None;
            }
            // Also takes the key back after register_shortcuts' unregister_all
            // (a hotkey change saved mid-take drops every shortcut).
            if let Some(key) = wanted.filter(|&k| Some(k) != failed && !gs.is_registered(k)) {
                match gs.register(key) {
                    Ok(()) => held = Some(key),
                    Err(e) => {
                        log::warn!("could not register the cancel key {key:?}: {e}");
                        failed = Some(key);
                    }
                }
            }
            if !live {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

/// The cancel key as a shortcut, unless it is empty, unreadable, or the same key
/// as push-to-talk or the pill toggle (their presses keep their own job).
fn cancel_shortcut(key: &str, ptt: &str, toggle: &str) -> Option<Shortcut> {
    let key = key.trim().parse::<Shortcut>().ok()?;
    let same = |other: &str| other.trim().parse::<Shortcut>().is_ok_and(|o| o == key);
    (!same(ptt) && !same(toggle)).then_some(key)
}

/// Cancel key: discard the take in whatever phase it is in. Drops the clip while
/// recording; while transcribing it requests the abort, and end_recording then
/// returns nothing.
pub fn discard_take(app: &AppHandle, state: &AppState) {
    if let Some(h) = state.recording.lock().take() {
        let _ = h.stop();
        let _ = state.take_warm_cli(); // stops the unused pre-spawned CLI
        state.level.store(0, Ordering::Relaxed);
        log::info!("cancel key: recording discarded");
        let _ = app.emit("rec-canceled", "user");
    } else if state.is_busy() {
        state.request_cancel_transcribe();
        log::info!("cancel key: transcription abort requested");
        // An in-app take hears of it only through this: its stop call just
        // returns nothing, which would otherwise read as "no speech".
        let _ = app.emit("rec-cancel-requested", ());
    }
}

/// Discard the current recording without transcribing (the "said it wrong,
/// let me retry" button). Emits `rec-canceled` with reason "user" so every
/// window (main, pill) resets, regardless of which surface asked.
#[tauri::command]
pub fn cancel_recording(app: AppHandle, state: State<AppState>) -> R<()> {
    if let Some(h) = state.recording.lock().take() {
        let _ = h.stop();
    }
    let _ = state.take_warm_cli(); // stops the unused pre-spawned CLI
    state.level.store(0, Ordering::Relaxed);
    let _ = app.emit("rec-canceled", "user");
    Ok(())
}

/// Abort the transcription currently running (after capture already stopped).
/// The whisper abort callback picks the flag up and the decode returns without
/// a result; the pending stop resolves as a quiet discard.
#[tauri::command]
pub fn cancel_transcription(state: State<AppState>) -> R<()> {
    if state.is_busy() {
        state.request_cancel_transcribe();
    }
    Ok(())
}

/// Async so the decode runs off the main thread. As a sync command it held the
/// main thread for the whole decode, and the cancel key (whose handler runs
/// there) could not fire until it was over.
#[tauri::command(async)]
pub fn stop_recording(state: State<'_, AppState>) -> R<Option<RecordingResult>> {
    // In-app button/Space: show in our window, do not type into another app.
    // Returns None when the clip was silent (mis-click) and got discarded.
    end_recording(state.inner(), false)
}

#[tauri::command]
pub fn list_recordings(state: State<AppState>, query: Option<String>) -> R<Vec<RecordingSummary>> {
    state
        .db
        .list_recordings(query.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_recording(state: State<AppState>, id: i64) -> R<RecordingResult> {
    state.db.get_recording(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_recording(state: State<AppState>, id: i64) -> R<()> {
    let audio_path = state.db.delete_recording(id).map_err(|e| e.to_string())?;
    if let Some(p) = audio_path {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// Pin/unpin a recording. Pinned recordings survive the retention auto-delete.
#[tauri::command]
pub fn set_pinned(state: State<AppState>, id: i64, pinned: bool) -> R<()> {
    state.db.set_pinned(id, pinned).map_err(|e| e.to_string())
}

/// Permanently delete all recordings (rows + audio files). Returns how many
/// were removed. Behind a confirm in the UI; there is no undo.
#[tauri::command]
pub fn clear_recordings(state: State<AppState>) -> R<usize> {
    let paths = state.db.clear_all_recordings().map_err(|e| e.to_string())?;
    let n = paths.len();
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
    log::info!("cleared history: {n} recordings removed");
    Ok(n)
}

// ---- Saved prompts library ------------------------------------------------

/// Save a reusable prompt. Title defaults to the first words if not given.
#[tauri::command]
pub fn save_prompt(state: State<AppState>, text: String, title: Option<String>) -> R<i64> {
    let text = text.trim();
    if text.is_empty() {
        return Err("nothing to save".into());
    }
    let title = title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            let t: String = text.chars().take(60).collect();
            t
        });
    state.db.save_prompt(&title, text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_prompts(state: State<AppState>) -> R<Vec<Prompt>> {
    state.db.list_prompts().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_prompt(state: State<AppState>, id: i64) -> R<()> {
    state.db.delete_prompt(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn export_recording(state: State<AppState>, id: i64, format: String, path: String) -> R<()> {
    let rec = state.db.get_recording(id).map_err(|e| e.to_string())?;
    export::export(&rec, &format, Path::new(&path)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Settings {
    state.settings.read().clone()
}

/// Models and effort levels the CLI offers right now, for the Settings picker.
/// Async + blocking pool: a probe spawns the CLI and takes about a second.
#[tauri::command]
pub async fn cli_models(
    state: State<'_, AppState>,
    command: String,
    refresh: bool,
) -> Result<crate::cli_models::CliModels, String> {
    let cache = state.paths.data_dir.join("cli_models.json");
    tauri::async_runtime::spawn_blocking(move || crate::cli_models::list(&command, &cache, refresh))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Delete recordings past the retention window, plus their audio files. Runs at
/// launch, on settings save, and on every idle-monitor tick, so a tray app left
/// open for days still honours the setting. Returns the deleted ids.
pub fn purge_expired(state: &AppState) -> Vec<i64> {
    if !state.settings_trusted() {
        return Vec::new();
    }
    if !state.clock_sane() {
        log::warn!("retention purge skipped: the clock jumped forward since launch");
        return Vec::new();
    }
    let days = state.settings.read().retention_days;
    let doomed = match state.db.purge_older_than(days) {
        Ok(d) => d,
        Err(e) => {
            log::warn!("retention purge failed: {e}");
            return Vec::new();
        }
    };
    for (_, path) in &doomed {
        if let Err(e) = std::fs::remove_file(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!("retention purge: could not delete {path}: {e}");
            }
        }
    }
    if !doomed.is_empty() {
        log::info!("retention purge: removed {} recordings older than {days} days", doomed.len());
    }
    doomed.into_iter().map(|(id, _)| id).collect()
}

/// Returns whether the global hotkey registered successfully.
#[tauri::command]
pub fn update_settings(app: AppHandle, state: State<AppState>, settings: Settings) -> R<bool> {
    // Re-registering the global hotkey calls unregister_all(), which would briefly
    // kill push-to-talk. Settings saves happen on every mode / language switch, so
    // only touch the shortcut when the hotkey itself actually changed — otherwise
    // switching clean/prompt/translate silently dropped voice detection.
    let (old_ptt, old_toggle) = {
        let s = state.settings.read();
        (s.ptt_hotkey.clone(), s.toggle_hotkey.clone())
    };
    state.db.save_settings(&settings).map_err(|e| e.to_string())?;
    let ptt = settings.ptt_hotkey.clone();
    let toggle = settings.toggle_hotkey.clone();
    *state.settings.write() = settings;
    // The user just saved these, so they are trustworthy even if the stored row
    // was not. Apply a shortened retention window immediately.
    state.mark_settings_trusted();
    let purged = purge_expired(state.inner());
    if !purged.is_empty() {
        let _ = app.emit("history-changed", &purged);
    }
    // Keep the tray's mode menu in sync with changes made in the UI.
    crate::refresh_tray_menu(&app);
    // Notify other windows (the floating pill) so live-applied settings like the
    // accent palette take effect everywhere without a restart.
    let _ = app.emit("settings-changed", state.settings.read().clone());
    let ok = if ptt != old_ptt || toggle != old_toggle || !PTT_REGISTERED.load(Ordering::SeqCst) {
        // Re-registering drops every live shortcut for a moment. If a hold-mode
        // recording is in flight, its release event would be lost and the
        // recording would stick — discard it first so state stays consistent.
        if state.is_recording() {
            if let Some(h) = state.recording.lock().take() {
                let _ = h.stop();
            }
            let _ = state.take_warm_cli(); // stops the unused pre-spawned CLI
            state.level.store(0, Ordering::Relaxed);
            let _ = app.emit("rec-canceled", "user");
        }
        register_shortcuts(&app, &ptt, &toggle)
    } else {
        true // unchanged and live: leave the shortcuts intact
    };
    Ok(ok)
}

#[tauri::command]
pub fn list_models(state: State<AppState>) -> Vec<ModelInfo> {
    KNOWN_MODELS
        .iter()
        .map(|&name| {
            let path = state.paths.find_model(name);
            let present = path.is_some();
            let size_mb = path.as_deref().map(AppPaths::audio_size_mb).unwrap_or(0.0);
            ModelInfo {
                name: name.to_string(),
                present,
                size_mb,
            }
        })
        .collect()
}

#[tauri::command]
pub fn get_usage(state: State<AppState>) -> ApiUsage {
    let (input_tokens, output_tokens, calls) = state.db.get_usage().unwrap_or((0, 0, 0));
    ApiUsage {
        input_tokens,
        output_tokens,
        calls,
    }
}

#[tauri::command]
pub fn reset_usage(state: State<AppState>) -> R<()> {
    state.db.reset_usage().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn app_status(state: State<AppState>) -> AppStatus {
    let model = state.settings.read().model.clone();
    let model_present = state.paths.model_present(&model);
    // GPU is a compile-time choice (the `gpu-vulkan` feature). Report what this
    // build actually uses so the UI status line is honest.
    let gpu = cfg!(feature = "gpu-vulkan");
    AppStatus {
        model,
        model_present,
        gpu,
        backend: if gpu {
            "whisper.cpp (Vulkan GPU)".to_string()
        } else {
            "whisper.cpp (CPU)".to_string()
        },
    }
}

/// Whether this process is running with administrator rights. When true, auto-
/// type can reach elevated windows (Task Manager and other admin apps); when
/// false, those windows block input and dictation falls back to the clipboard.
/// Best-effort: any failure reports `false`.
#[tauri::command]
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut ret_len: u32 = 0;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                &mut elevation as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            );
            CloseHandle(token);
            ok != 0 && elevation.TokenIsElevated != 0
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Relaunch EchoFlow with administrator rights (triggers a UAC prompt). On
/// success the elevated instance starts and this one exits so the app never runs
/// twice. Used by the optional "type into admin windows" setting. If the user
/// declines the UAC prompt, nothing changes and an error is returned.
#[tauri::command]
pub fn relaunch_as_admin(app: AppHandle) -> R<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        if is_elevated() {
            return Ok(()); // already elevated; nothing to do
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_w: Vec<u16> = exe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                exe_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL as i32,
            )
        };
        // ShellExecuteW returns an HINSTANCE; a value <= 32 means it failed (the
        // usual cause being the user dismissing the UAC prompt).
        if (h as isize) <= 32 {
            return Err("could not restart as administrator (was the prompt declined?)".into());
        }
        // Elevated instance is starting; quit this one so we don't run two copies.
        app.exit(0);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("running as administrator is only available on Windows".into())
    }
}

// ---- Pill / overlay window menu ------------------------------------------

/// Native right-click menu on the floating pill. Top section switches output
/// mode (raw / clean / prompt / translate) with a tick on the active one, so the
/// user can change mode from the pill without opening the window. Items are
/// handled by the app-level menu handler in `lib.rs` (ids `pill_*`).
#[tauri::command]
pub fn show_pill_menu(app: AppHandle) -> R<()> {
    use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};

    let (mode, translate_label) = {
        let s = app.state::<AppState>().settings.read().clone();
        (s.output_mode.clone(), translate_menu_label(&s))
    };
    let check = |id: &str, label: &str, on: bool| {
        CheckMenuItem::with_id(&app, id, label, true, on, None::<&str>).map_err(|e| e.to_string())
    };

    let raw = check("pill_mode_raw", "Raw text", mode == "raw")?;
    let polish = check("pill_mode_polish", "Clean writing", mode == "polish")?;
    let prompt = check("pill_mode_prompt", "Vibe engineer", mode == "prompt")?;
    let translate = check("pill_mode_translate", translate_label, mode == "translate")?;

    let sep1 = PredefinedMenuItem::separator(&app).map_err(|e| e.to_string())?;
    let sep2 = PredefinedMenuItem::separator(&app).map_err(|e| e.to_string())?;

    let open = MenuItem::with_id(&app, "pill_open", "Open EchoFlow", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let maximize = MenuItem::with_id(&app, "pill_max", "Maximize", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let quit = MenuItem::with_id(&app, "pill_quit", "Close EchoFlow", true, None::<&str>)
        .map_err(|e| e.to_string())?;

    let menu = Menu::with_items(
        &app,
        &[
            &raw, &polish, &prompt, &translate, &sep1, &open, &maximize, &sep2, &quit,
        ],
    )
    .map_err(|e| e.to_string())?;
    if let Some(overlay) = app.get_webview_window("overlay") {
        overlay.popup_menu(&menu).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---- Model download -------------------------------------------------------

#[derive(Clone, Serialize)]
struct DownloadProgress {
    name: String,
    downloaded: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
struct DownloadEnd {
    name: String,
    message: String,
}

/// Approximate byte sizes, used only when a HEAD request can't get the real one
/// (so the progress bar still has a sensible denominator).
fn approx_model_size(name: &str) -> u64 {
    match name {
        "tiny" => 77_691_713,
        "base" => 147_951_465,
        "small" => 487_601_967,
        "medium" => 1_533_763_059,
        "large-v3-turbo-q5_0" => 574_041_195,
        "large-v3-turbo" => 1_624_555_275,
        "large-v3" => 3_095_033_483,
        _ => 0,
    }
}

fn model_url(name: &str) -> String {
    format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{name}.bin?download=true")
}

/// Read the final Content-Length via curl HEAD (follows HF's redirect to the CDN).
fn head_content_length(url: &str) -> Option<u64> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sIL", "--max-time", "30", url]);
    let out = no_window(&mut cmd).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|l| {
            let lower = l.to_ascii_lowercase();
            lower
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<u64>().ok())
        })
        .last()
}

/// Download `ggml-<name>.bin` into the app-data models dir with curl (resumable),
/// emitting progress events. Blocks; run it on a worker thread.
fn run_model_download(app: &AppHandle, name: &str, dest_dir: &Path) -> Result<(), String> {
    let file = dest_dir.join(AppPaths::model_file_name(name));
    let part = dest_dir.join(format!("{}.part", AppPaths::model_file_name(name)));
    let url = model_url(name);
    let total = head_content_length(&url).unwrap_or_else(|| approx_model_size(name));

    // Poll the partial file size and report progress until told to stop.
    let stop = Arc::new(AtomicBool::new(false));
    {
        let app = app.clone();
        let part = part.clone();
        let name = name.to_string();
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let downloaded = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                let _ = app.emit(
                    "model-download-progress",
                    DownloadProgress {
                        name: name.clone(),
                        downloaded,
                        total,
                    },
                );
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }

    // `-C -` resumes a partial file, which matters on a flaky connection.
    let mut curl = Command::new("curl");
    curl.args(["-L", "--fail", "--silent", "--show-error", "-C", "-", "-o"])
        .arg(&part)
        .arg(&url);
    let status = no_window(&mut curl).status();
    stop.store(true, Ordering::Relaxed);

    let status = status.map_err(|e| format!("could not start curl: {e}"))?;
    if !status.success() {
        return Err(format!(
            "download failed (curl exit {})",
            status.code().unwrap_or(-1)
        ));
    }

    std::fs::rename(&part, &file).map_err(|e| format!("could not finalize file: {e}"))?;
    let _ = app.emit(
        "model-download-progress",
        DownloadProgress {
            name: name.to_string(),
            downloaded: total,
            total,
        },
    );
    Ok(())
}

/// Start a background download of a model. Progress/done/error arrive as events.
#[tauri::command]
pub fn download_model(app: AppHandle, state: State<AppState>, name: String) -> R<()> {
    if !KNOWN_MODELS.contains(&name.as_str()) {
        return Err(format!("unknown model '{name}'"));
    }
    if state.paths.model_present(&name) {
        return Err("model already downloaded".into());
    }
    {
        let mut dl = state.downloads.lock();
        if dl.contains(&name) {
            return Err("already downloading".into());
        }
        dl.insert(name.clone());
    }
    let dest_dir = state.paths.model_dirs[0].clone();
    let app2 = app.clone();
    std::thread::spawn(move || {
        let result = run_model_download(&app2, &name, &dest_dir);
        app2.state::<AppState>().downloads.lock().remove(&name);
        match result {
            Ok(()) => {
                log::info!("model '{name}' downloaded");
                let _ = app2.emit(
                    "model-download-done",
                    DownloadEnd {
                        name,
                        message: String::new(),
                    },
                );
            }
            Err(e) => {
                log::warn!("model '{name}' download failed: {e}");
                let _ = app2.emit("model-download-error", DownloadEnd { name, message: e });
            }
        }
    });
    Ok(())
}

/// Delete a downloaded model from the app-data models dir (never the bundled dev copy).
#[tauri::command]
pub fn delete_model(state: State<AppState>, name: String) -> R<()> {
    remove_model_file(&state, &name)
}

/// Reads the live settings, not the UI's copy, so a stale panel can never delete
/// the model the next dictation needs.
fn remove_model_file(state: &AppState, name: &str) -> R<()> {
    if !KNOWN_MODELS.contains(&name) {
        return Err(format!("unknown model '{name}'"));
    }
    if state.settings.read().model == name {
        return Err("this model is in use, switch to another model first".into());
    }
    let path = state.paths.model_dirs[0].join(AppPaths::model_file_name(name));
    if path.exists() {
        // os error 32 means Windows still holds the file (a model load, or an
        // antivirus scan right after a download); it clears within seconds.
        std::fs::remove_file(&path).map_err(|e| {
            log::warn!("could not delete model '{name}': {e}");
            format!("could not delete the model file, try again in a moment ({e})")
        })?;
        log::info!("model '{name}' deleted");
    }
    if let Some(other) = state.paths.find_model(name) {
        return Err(format!(
            "another copy of this model is at {}, EchoFlow only deletes models it downloaded",
            other.display()
        ));
    }
    Ok(())
}

/// Switch the speech model without rewriting any other setting. The first-run
/// picker and the Settings "Use" button come here instead of `update_settings`,
/// which saves the caller's whole (possibly default or stale) copy, marks it
/// trusted and runs the retention purge.
#[tauri::command]
pub fn set_model(app: AppHandle, state: State<AppState>, name: String) -> R<()> {
    let settings = apply_model(&state, &name)?;
    let _ = app.emit("settings-changed", settings);
    Ok(())
}

fn apply_model(state: &AppState, name: &str) -> R<Settings> {
    if !KNOWN_MODELS.contains(&name) {
        return Err(format!("unknown model '{name}'"));
    }
    if !state.paths.model_present(name) {
        return Err(format!("model '{name}' is not downloaded"));
    }
    let mut current = state.settings.write();
    let mut next = current.clone();
    next.model = name.to_string();
    // Untrusted settings are defaults standing in for an unreadable row: switch
    // for this session only, never write them over that row.
    if state.settings_trusted() {
        state.db.save_settings(&next).map_err(|e| e.to_string())?;
    }
    *current = next.clone();
    log::info!("speech model set to '{name}'");
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_state(retention_days: i64, settings_ok: bool) -> AppState {
        use std::sync::atomic::AtomicU32;
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "echoflow-state-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let paths = AppPaths::new(dir).unwrap();
        let db = crate::db::Db::open(&paths.db_path).unwrap();
        let settings = Settings { retention_days, ..Settings::default() };
        AppState::new(paths, db, settings, settings_ok)
    }

    #[test]
    fn primed_arabic_is_decoded_again_only_when_the_ai_step_did_not_deliver() {
        let arabic = "Can you check the report? بكرة الصبح إن شاء الله and send it.";
        assert!(needs_plain_redecode(true, true, false, arabic), "rejected");
        assert!(needs_plain_redecode(true, false, true, arabic), "failed");
        assert!(!needs_plain_redecode(true, false, false, arabic), "AI step delivered");
        assert!(!needs_plain_redecode(false, true, true, arabic), "prime not used");
        assert!(!needs_plain_redecode(true, true, true, "Send the report to محمد today."), "one Arabic name");
    }

    #[test]
    fn take_diagnostics_is_small_json_without_text() {
        let d = take_diagnostics("auto", "en", true, "ok", Some(0.8571), Some(-0.31234), true);
        let v: serde_json::Value = serde_json::from_str(&d).unwrap();
        assert_eq!(v["decode_lang"], "auto");
        assert_eq!(v["heard"], "en");
        assert_eq!(v["mixed_prime"], true);
        assert_eq!(v["ai"], "ok");
        assert_eq!(v["tail_coverage"], 0.857);
        assert_eq!(v["avg_logprob"], -0.312);
        assert_eq!(v["whisper_loop"], true);
        let none = take_diagnostics("ar", "ar", false, "none", None, None, false);
        assert!(none.contains(r#""tail_coverage":null"#), "{none}");
    }

    #[test]
    fn purge_expired_removes_rows_and_audio_only_when_settings_are_trusted() {
        for trusted in [true, false] {
            let state = temp_state(7, trusted);
            let wav = state.paths.new_audio_path(1);
            std::fs::write(&wav, b"RIFF").unwrap();
            let old = (Utc::now() - chrono::Duration::days(30)).to_rfc3339();
            let id = state
                .db
                .insert_recording(&old, 1000, "en", 1.0, "m", &wav.to_string_lossy(), 16_000, "t", &[], None, None)
                .unwrap();
            let gone = purge_expired(&state);
            if trusted {
                assert_eq!(gone, vec![id]);
                assert!(!wav.exists(), "the audio file goes with its row");
            } else {
                assert!(gone.is_empty(), "never purge on fallback defaults");
                assert!(wav.exists());
            }
        }
    }

    fn cfg(mode: &str, language_mode: &str, target: &str, from: Option<&str>, vocab: &str) -> EnhanceCfg {
        let s = Settings {
            output_mode: mode.into(),
            language_mode: language_mode.into(),
            translate_target: target.into(),
            translate_from: from.map(String::from),
            custom_vocab: vocab.into(),
            ..Settings::default()
        };
        EnhanceCfg::from_settings(&s)
    }

    #[test]
    fn raw_mode_has_no_enhance_prompt() {
        assert!(cfg("raw", "en", "English", None, "").system_prompt().is_none());
        assert!(cfg("", "en", "English", None, "Nour").system_prompt().is_none());
    }

    #[test]
    fn every_enhance_prompt_ends_with_the_output_rule() {
        for mode in ["polish", "prompt", "translate"] {
            let s = cfg(mode, "en", "English", None, "EchoFlow").system_prompt().unwrap();
            assert!(s.ends_with("never new content."), "{mode}: {s}");
        }
    }

    #[test]
    fn vocabulary_line_sits_before_the_final_rule() {
        let s = cfg("polish", "en", "English", None, "EchoFlow, Nour").system_prompt().unwrap();
        let vocab_at = s.find("Preserve these exact spellings").expect("vocab line");
        let rule_at = s.rfind("FINAL RULE").expect("final rule");
        assert!(vocab_at < rule_at);
        assert!(s.contains("EchoFlow, Nour."), "{s}");
        assert!(s.contains("in Arabic letters"), "names heard inside Arabic speech: {s}");
        let none = cfg("polish", "en", "English", None, "  ").system_prompt().unwrap();
        assert!(!none.contains("Arabic letters when"), "no vocabulary, no line");
    }

    #[test]
    fn prompt_is_identical_at_record_start_and_end() {
        // The pre-spawned CLI is reused only when both builds match byte for byte.
        for mode in ["raw", "polish", "prompt", "translate"] {
            for lang in ["auto", "en", "ar", "fr"] {
                for from in [None, Some("ar"), Some("auto")] {
                    let a = cfg(mode, lang, "English", from, "EchoFlow").system_prompt();
                    let b = cfg(mode, lang, "English", from, "EchoFlow").system_prompt();
                    assert_eq!(a, b, "{mode}/{lang}/{from:?}");
                }
            }
        }
        assert_ne!(
            cfg("translate", "en", "English", None, "").system_prompt(),
            cfg("translate", "en", "French", None, "").system_prompt()
        );
    }

    #[test]
    fn only_low_effort_asks_for_the_text_at_once() {
        for mode in ["polish", "prompt", "translate"] {
            let p = |effort: &str| {
                let s = Settings { output_mode: mode.into(), cli_effort: effort.into(), ..Settings::default() };
                EnhanceCfg::from_settings(&s).system_prompt().unwrap()
            };
            assert!(p("low").contains(enhance::WRITE_AT_ONCE) && p("").contains(enhance::WRITE_AT_ONCE), "{mode}");
            assert!(!p("medium").contains(enhance::WRITE_AT_ONCE), "{mode}: he asked for thinking");
        }
    }

    #[test]
    fn selected_language_locks_the_output() {
        let p = |mode, lang| cfg(mode, lang, "English", None, "").system_prompt().unwrap();
        assert!(p("polish", "en").contains("ONLY IN ENGLISH"));
        assert!(p("polish", "ar").contains("ONLY IN ARABIC"));
        assert!(p("prompt", "en").contains("ONLY IN ENGLISH"));
        assert!(p("polish", "auto").contains("SAME LANGUAGE"));
        assert!(p("prompt", "fr").contains("SAME LANGUAGE"), "only English and Arabic lock");
    }

    #[test]
    fn translate_listens_for_any_language_by_default() {
        // The user's setup: recognition English, Translate into English.
        let s = Settings {
            language_mode: "en".into(),
            output_mode: "translate".into(),
            ..Settings::default()
        };
        let from = effective_translate_from(&s);
        assert_eq!(from, "auto");
        assert_eq!(decode_language("translate", "en", &from), "auto");
        assert_eq!(decode_language("polish", "en", &from), "en");
        let prompt = |target, from| cfg("translate", "en", target, from, "").system_prompt().unwrap();
        assert!(prompt("English", None).contains("sometimes they speak English, which stays English"));
        assert!(prompt("French", None).contains("The source may be any language"));
        // A picked source is still what Translate listens for.
        let arabic = Settings { translate_from: Some("ar".into()), ..s };
        assert_eq!(decode_language("translate", "en", &effective_translate_from(&arabic)), "ar");
        assert!(prompt("English", Some("fr")).contains("They speak French"));
        assert!(prompt("French", Some("ar")).contains("from Arabic into French"));
    }

    /// Replays real takes through the Translate language decision that
    /// `end_recording` makes: language ID, the Arabic-source refusal, the auto
    /// decode and the loop cut. With ECHOFLOW_LIVE_CLI=1 the auto transcript also
    /// goes through the real Translate prompt on the CLI (one AI call per clip);
    /// ECHOFLOW_LIVE_STYLE, ECHOFLOW_LIVE_VOCAB and ECHOFLOW_CLI_MODEL pick that prompt.
    /// Takes 16 kHz mono WAVs (EchoFlow's own history files). Run by hand:
    /// `cargo test --release --features gpu-vulkan --lib replay_translate_decision -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn replay_translate_decision() {
        let model = std::path::PathBuf::from(std::env::var("ECHOFLOW_MODEL").expect("ECHOFLOW_MODEL"));
        let files = std::env::var("ECHOFLOW_REPLAY_FILES").expect("ECHOFLOW_REPLAY_FILES");
        let live = std::env::var("ECHOFLOW_LIVE_CLI").is_ok_and(|v| v == "1");
        let env = |k: &str, default: &str| std::env::var(k).unwrap_or_else(|_| default.into());
        let cli_model = env("ECHOFLOW_CLI_MODEL", "sonnet");
        let engine = crate::whisper::WhisperEngine::load(&model, "replay").expect("load model");
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let settings = Settings {
            custom_vocab: env("ECHOFLOW_LIVE_VOCAB", ""),
            ..styled("translate", &env("ECHOFLOW_LIVE_STYLE", "plain"), "English")
        };
        let system = EnhanceCfg::from_settings(&settings).system_prompt().unwrap();
        for f in files.split(';').filter(|s| !s.trim().is_empty()) {
            let audio: Vec<f32> = hound::WavReader::open(f)
                .expect("open wav")
                .samples::<i16>()
                .map(|s| s.unwrap() as f32 / 32768.0)
                .collect();
            let (heard, p) = engine.detect(&audio).expect("detect");
            let refused = wrong_translate_language("ar", &heard);
            let mut t = engine.transcribe(&audio, "auto", false, "auto", "", false, &cancel).expect("decode");
            let looped = t.collapse_loops();
            eprintln!(
                "{} heard {heard} ({p:.2}) | Arabic source: {} | auto decode '{}' loop {looped} | {}",
                Path::new(f).file_name().unwrap().to_string_lossy(),
                if refused { "REFUSED" } else { "decoded" },
                t.language,
                t.full_text
            );
            if live {
                let reply = enhance::spawn_cli("claude", &cli_model, "low", &system)
                    .and_then(|s| s.run(&enhance::wrap_transcript(&t.full_text), &|| false))
                    .map(|r| enhance::unwrap_transcript(&r));
                eprintln!("  AI -> {reply:?}");
            }
        }
    }

    #[test]
    fn a_picked_translate_source_refuses_other_languages() {
        assert!(wrong_translate_language("ar", "en"), "his English take on Arabic");
        assert!(!wrong_translate_language("ar", "ar"));
        assert!(!wrong_translate_language("auto", "en"), "auto hears any language");
        assert!(!wrong_translate_language("tr", "en"), "a source language ID cannot judge");
    }

    #[test]
    fn translate_source_default_keeps_other_setups_working() {
        let into_arabic = Settings { translate_target: "Arabic".into(), ..Settings::default() };
        assert_eq!(effective_translate_from(&into_arabic), "auto", "an Arabic target must not listen for Arabic");
        let chosen = Settings { translate_from: Some("fr".into()), ..Settings::default() };
        assert_eq!(effective_translate_from(&chosen), "fr");
        let blank = Settings { translate_from: Some("  ".into()), ..Settings::default() };
        assert_eq!(effective_translate_from(&blank), "auto");
        assert_eq!(strict_lang_code("Klingon"), None);
        assert_eq!(lang_code_for("Klingon"), "en");
    }

    #[test]
    fn settings_saved_before_translate_from_existed_still_load() {
        let s: Settings = serde_json::from_str(
            r#"{"output_mode":"translate","translate_target":"English","language_mode":"en"}"#,
        )
        .unwrap();
        assert_eq!(s.translate_from, None);
        assert_eq!(effective_translate_from(&s), "auto");
        assert_eq!(s.translate_style, "plain", "rows saved before the style existed stay plain");
    }

    fn styled(mode: &str, style: &str, target: &str) -> Settings {
        Settings {
            output_mode: mode.into(),
            translate_style: style.into(),
            translate_target: target.into(),
            custom_vocab: "karmetta, qrindo".into(),
            ..Settings::default()
        }
    }

    #[test]
    fn the_engineer_style_comes_through_the_saved_settings_json() {
        // The exact keys the settings panel sends to update_settings.
        let s: Settings = serde_json::from_str(
            r#"{"output_mode":"translate","translate_target":"English","translate_style":"engineer"}"#,
        )
        .unwrap();
        let p = EnhanceCfg::from_settings(&s).system_prompt().unwrap();
        assert!(p.contains("senior engineer") && p.contains("ONLY IN ENGLISH"), "{p}");
        assert!(!p.contains("A message or email to a person"), "not the plain style, which picks the voice");
        assert!(p.contains("كلود كود is Claude Code"));
        assert!(p.ends_with("Never a reply, never an answer, never new content."), "the output rule stays last");
        let back = serde_json::to_value(&s).unwrap();
        assert_eq!(back["translate_style"], "engineer", "the frontend reads the same key back");
    }

    #[test]
    fn the_engineer_style_changes_only_translate_into_english() {
        let p = |s: Settings| EnhanceCfg::from_settings(&s).system_prompt();
        let plain = p(styled("translate", "plain", "English")).unwrap();
        let engineer = p(styled("translate", "engineer", "English")).unwrap();
        assert_ne!(plain, engineer);
        assert!(plain.contains("A message or email to a person"), "plain picks the voice from what was said");
        assert!(!engineer.contains("A message or email to a person"), "engineer is always the engineer");
        assert!(engineer.contains("karmetta, qrindo"), "his vocabulary still rides along");
        assert_eq!(engineer, p(styled("translate", "engineer", "English")).unwrap(), "same at record start and end");
        for target in ["French", "Arabic", "Klingon"] {
            assert_eq!(
                p(styled("translate", "engineer", target)),
                p(styled("translate", "plain", target)),
                "{target}: the style is English-only"
            );
        }
        for mode in ["raw", "polish", "prompt"] {
            assert_eq!(p(styled(mode, "engineer", "English")), p(styled(mode, "plain", "English")), "{mode}");
        }
        let unknown = p(styled("translate", "shakespeare", "English")).unwrap();
        assert_eq!(unknown, plain, "an unknown style is plain");
    }

    #[test]
    fn the_menus_name_the_engineer_style() {
        assert_eq!(translate_menu_label(&styled("translate", "engineer", "English")), "Translate to English (senior engineer)");
        assert_eq!(translate_menu_label(&styled("translate", "plain", "English")), "Translate to English");
        assert_eq!(
            translate_menu_label(&styled("polish", "engineer", "French")),
            "Translate to English (senior engineer)",
            "picking the entry switches to English, where the style applies"
        );
        assert_eq!(
            translate_menu_label(&styled("translate", "engineer", "French")),
            "Translate to English",
            "active Translate into French runs plain"
        );
    }

    /// Writes the exact shipped prompts to ECHOFLOW_PROMPT_DIR so live checks
    /// against the CLI test the real text. Run by hand:
    /// `cargo test --lib dump_prompts -- --ignored`
    #[test]
    #[ignore]
    fn dump_prompts() {
        let dir = std::path::PathBuf::from(std::env::var("ECHOFLOW_PROMPT_DIR").expect("ECHOFLOW_PROMPT_DIR"));
        std::fs::create_dir_all(&dir).unwrap();
        let vocab = "EchoFlow, Folowise, printmanjo";
        for (name, mode, lang) in [
            ("polish-en", "polish", "en"),
            ("polish-ar", "polish", "ar"),
            ("polish-auto", "polish", "auto"),
            ("prompt-en", "prompt", "en"),
            ("prompt-ar", "prompt", "ar"),
            ("prompt-auto", "prompt", "auto"),
            ("translate", "translate", "en"),
        ] {
            let p = cfg(mode, lang, "English", None, vocab).system_prompt().unwrap();
            std::fs::write(dir.join(format!("{name}.txt")), p).unwrap();
        }
        let engineer = Settings { custom_vocab: vocab.into(), ..styled("translate", "engineer", "English") };
        let p = EnhanceCfg::from_settings(&engineer).system_prompt().unwrap();
        std::fs::write(dir.join("translate-engineer.txt"), p).unwrap();
    }

    /// Runs every line of ECHOFLOW_LIVE_CASES through the shipped enhance prompt
    /// on the real CLI the way a take does (wrap, run, unwrap, guard) and prints
    /// each reply with the guard verdict and the word ratio. Re-check trick
    /// dictations on Sonnet AND Haiku after any prompt change. Also reads
    /// ECHOFLOW_LIVE_MODE (default prompt), ECHOFLOW_LIVE_LANG (default en),
    /// ECHOFLOW_CLI_MODEL (default sonnet), ECHOFLOW_LIVE_VOCAB and ECHOFLOW_LIVE_STYLE
    /// (Translate's "engineer" style). Run by hand:
    /// `cargo test --lib live_enhance_cases -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_enhance_cases() {
        let env = |k: &str, default: &str| std::env::var(k).unwrap_or_else(|_| default.into());
        let cases = std::fs::read_to_string(env("ECHOFLOW_LIVE_CASES", "")).expect("ECHOFLOW_LIVE_CASES");
        let (mode, lang, model) = (
            env("ECHOFLOW_LIVE_MODE", "prompt"),
            env("ECHOFLOW_LIVE_LANG", "en"),
            env("ECHOFLOW_CLI_MODEL", "sonnet"),
        );
        let settings = Settings {
            output_mode: mode.clone(),
            language_mode: lang.clone(),
            translate_style: env("ECHOFLOW_LIVE_STYLE", "plain"),
            custom_vocab: env("ECHOFLOW_LIVE_VOCAB", ""),
            cli_effort: env("ECHOFLOW_CLI_EFFORT", "low"),
            ..Settings::default()
        };
        let system = EnhanceCfg::from_settings(&settings).system_prompt().expect("an enhance mode");
        for said in cases.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let started = Instant::now();
            let reply = enhance::spawn_cli("claude", &model, &settings.cli_effort, &system)
                .and_then(|s| s.run(&enhance::wrap_transcript(said), &|| false))
                .map(|r| crate::text::replace_dashes(&enhance::unwrap_transcript(&r)));
            let ms = started.elapsed().as_millis();
            match reply {
                Ok(out) => {
                    let ratio = out.split_whitespace().count() as f32
                        / said.split_whitespace().count().max(1) as f32;
                    eprintln!(
                        "=== [{model}/{mode}/{lang}] {ms} ms | guard {:?} | arabic {} | words x{ratio:.2}\nIN:  {said}\nOUT: {out}\n",
                        enhance::check_reply(&mode, said, &out),
                        crate::text::is_arabic_text(&out),
                    );
                }
                Err(e) => eprintln!("=== [{model}/{mode}/{lang}] {ms} ms | CLI error {e}\nIN:  {said}\n"),
            }
        }
    }

    #[test]
    fn remove_model_file_keeps_the_model_in_use_and_refuses_unknown_names() {
        let state = temp_state(0, true);
        let file = |n: &str| state.paths.model_dirs[0].join(AppPaths::model_file_name(n));
        for n in ["tiny", "medium"] {
            std::fs::write(file(n), b"ggml").unwrap();
        }
        state.settings.write().model = "tiny".into();

        assert!(remove_model_file(&state, "../voice").is_err());
        assert!(remove_model_file(&state, "tiny").is_err(), "the model in use stays");
        assert!(file("tiny").exists());

        remove_model_file(&state, "medium").unwrap();
        assert!(!file("medium").exists());
        remove_model_file(&state, "medium").unwrap(); // already gone: a no-op
    }

    #[test]
    fn apply_model_changes_only_the_model_and_never_purges() {
        for trusted in [true, false] {
            let state = temp_state(7, trusted);
            let stored = state.db.load_settings().0;
            let model = state.paths.model_dirs[0].join(AppPaths::model_file_name("tiny"));
            std::fs::write(&model, b"ggml").unwrap();
            let wav = state.paths.new_audio_path(1);
            std::fs::write(&wav, b"RIFF").unwrap();
            let old = (Utc::now() - chrono::Duration::days(30)).to_rfc3339();
            let id = state
                .db
                .insert_recording(&old, 1000, "en", 1.0, "m", &wav.to_string_lossy(), 16_000, "t", &[], None, None)
                .unwrap();

            assert!(apply_model(&state, "medium").is_err(), "not downloaded");
            assert_eq!(apply_model(&state, "tiny").unwrap().model, "tiny");

            assert_eq!(state.settings.read().model, "tiny");
            assert_eq!(state.settings_trusted(), trusted, "trust is never flipped");
            assert!(state.db.get_recording(id).is_ok() && wav.exists(), "no purge");
            let saved = state.db.load_settings().0.model;
            if trusted {
                assert_eq!(saved, "tiny");
            } else {
                assert_eq!(saved, stored.model, "an unreadable row is never overwritten");
            }
        }
    }

    #[test]
    fn cancel_shortcut_skips_empty_and_clashing_keys() {
        let (ptt, toggle) = ("CommandOrControl+Shift+Space", "CommandOrControl+Shift+E");
        assert!(cancel_shortcut("Escape", ptt, toggle).is_some());
        assert!(cancel_shortcut("  ", ptt, toggle).is_none(), "cleared = off");
        assert!(cancel_shortcut(ptt, ptt, toggle).is_none(), "never steals push-to-talk");
        assert!(cancel_shortcut(toggle, ptt, toggle).is_none());
    }

    #[test]
    fn old_settings_rows_get_esc_as_the_cancel_key() {
        let s: Settings = serde_json::from_str(r#"{"model":"small"}"#).unwrap();
        assert_eq!(s.cancel_hotkey, "Escape");
    }
}

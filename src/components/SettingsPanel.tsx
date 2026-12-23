import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { X, Trash2, AlertTriangle, RefreshCw, Volume2, ShieldCheck } from "lucide-react";
import type { ApiUsage, CliModel, CliModels, DownloadEnd, DownloadProgress, ModelInfo, OutputMode, Settings } from "../lib/api";
import { api } from "../lib/api";
import { MODEL_CATALOG, RECOMMENDED_MODEL, fmtSize } from "../lib/models";
import { checkForUpdate, installUpdate } from "../lib/updater";
import { translate, type Lang, type StringKey } from "../lib/i18n";
import { knownPack, previewSound, SOUND_PACKS } from "../lib/sound";
import { PALETTES, applyAccent } from "../lib/theme";

const pct = (p: DownloadProgress) =>
  p.total > 0 ? Math.min(100, Math.floor((p.downloaded / p.total) * 100)) : 0;

// Translation targets. Value is the English name (sent to the model); label is
// the user-facing native name.
const LANGUAGES: { value: string; label: string }[] = [
  { value: "English", label: "English" },
  { value: "Arabic", label: "العربية" },
  { value: "French", label: "Français" },
  { value: "Spanish", label: "Español" },
  { value: "German", label: "Deutsch" },
  { value: "Italian", label: "Italiano" },
  { value: "Portuguese", label: "Português" },
  { value: "Turkish", label: "Türkçe" },
  { value: "Russian", label: "Русский" },
  { value: "Hindi", label: "हिन्दी" },
  { value: "Urdu", label: "اردو" },
  { value: "Persian", label: "فارسی" },
  { value: "Hebrew", label: "עברית" },
  { value: "Chinese", label: "中文" },
  { value: "Japanese", label: "日本語" },
  { value: "Korean", label: "한국어" },
];

// Target name -> language code (mirrors Rust `strict_lang_code`), so "translate
// from X into X" is never offered.
const TARGET_CODE: Record<string, string> = {
  English: "en",
  Arabic: "ar",
  French: "fr",
  Spanish: "es",
  German: "de",
  Italian: "it",
  Portuguese: "pt",
  Dutch: "nl",
  Turkish: "tr",
  Russian: "ru",
  Hindi: "hi",
  Urdu: "ur",
  Persian: "fa",
  Hebrew: "he",
  Chinese: "zh",
  Japanese: "ja",
  Korean: "ko",
};

// Mirrors Rust `effective_translate_from`: unset means auto-detect.
const translateFrom = (s: Settings) => s.translate_from ?? "auto";
// Mirrors Rust `translates_as_engineer`: the style applies only into English.
const translatesAsEngineer = (s: Settings) =>
  s.translate_style === "engineer" && TARGET_CODE[s.translate_target] === "en";

// API engine model picker, per provider. First entry is the default — the fast,
// cheap model, which is the right pick for the light text cleanup the enhance
// step does. "custom" has no list: those endpoints use their own model ids, so
// the user types it. New models get added here on release; nothing else changes.
const API_MODELS: Record<string, { value: string; label: string }[]> = {
  anthropic: [
    { value: "claude-haiku-4-5-20251001", label: "Claude Haiku 4.5 — fast, cheap" },
    { value: "claude-sonnet-4-6", label: "Claude Sonnet 4.6 — balanced" },
    { value: "claude-opus-4-8", label: "Claude Opus 4.8 — best quality" },
  ],
  openai: [
    { value: "gpt-4o-mini", label: "GPT-4o mini — fast, cheap" },
    { value: "gpt-4o", label: "GPT-4o — balanced" },
  ],
};
const DEFAULT_API_MODEL: Record<string, string> = {
  anthropic: "claude-haiku-4-5-20251001",
  openai: "gpt-4o-mini",
  custom: "",
};

// CLI (subscription) model choices come from the installed CLI (`api.cliModels`).
// Until it answers, or when it can't, these aliases still work: the CLI maps
// each to its newest model. Haiku is the default, right for light cleanup.
const CLI_FALLBACK: CliModel[] = ["haiku", "sonnet", "opus", "fable"].map((alias) => ({ alias, id: null }));
const CLI_EFFORTS_FALLBACK = ["low", "medium", "high", "xhigh", "max"];

const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

// "claude-sonnet-5-5" -> "Sonnet 5.5", "claude-haiku-4-5-20251001" -> "Haiku 4.5".
// Unresolved alias -> "Sonnet".
function cliModelName(m: CliModel): string {
  if (!m.id) return capital(m.alias);
  const parts = m.id.replace(/^claude-/, "").split("-");
  const family = parts.find((p) => !/^\d+$/.test(p)) ?? m.alias;
  const version = parts.filter((p) => /^\d{1,2}$/.test(p)).join(".");
  return version ? `${capital(family)} ${version}` : capital(family);
}

const CLI_TAGS: Record<string, StringKey> = {
  haiku: "cli_tag_haiku",
  sonnet: "cli_tag_sonnet",
  opus: "cli_tag_big",
  fable: "cli_tag_big",
};

// Recognition languages (what Whisper transcribes). "auto" is added in the UI.
// Value is the Whisper code; label is the native name. European entries carry
// their diacritics natively.
const REC_LANGS: { code: string; label: string }[] = [
  { code: "en", label: "English" },
  { code: "ar", label: "العربية" },
  { code: "fr", label: "Français" },
  { code: "de", label: "Deutsch" },
  { code: "es", label: "Español" },
  { code: "it", label: "Italiano" },
  { code: "pt", label: "Português" },
  { code: "nl", label: "Nederlands" },
];

// Retention windows offered to the user. 0 = keep everything.
const RETENTION: [number, StringKey][] = [
  [1, "retain_1d"],
  [7, "retain_1w"],
  [14, "retain_2w"],
  [30, "retain_1m"],
  [0, "retain_forever"],
];

// Idle windows before the model is freed from RAM. 0 = keep loaded.
const IDLE_UNLOAD: [number, StringKey][] = [
  [5, "idle_5"],
  [15, "idle_15"],
  [0, "idle_never"],
];

// Arabic dialect primes. value matches the Rust `dialect` setting.
const DIALECTS: [string, StringKey][] = [
  ["auto", "dialect_auto"],
  ["egyptian", "dialect_egyptian"],
  ["levantine", "dialect_levantine"],
  ["gulf", "dialect_gulf"],
  ["iraqi", "dialect_iraqi"],
  ["maghrebi", "dialect_maghrebi"],
];

interface Props {
  open: boolean;
  onClose: () => void;
  onSaved: (s: Settings) => void;
  onDataCleared?: () => void;
}

export default function SettingsPanel({ open, onClose, onSaved, onDataCleared }: Props) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [devices, setDevices] = useState<string[]>([]);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [progress, setProgress] = useState<Record<string, DownloadProgress>>({});
  const [warn, setWarn] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [testLevel, setTestLevel] = useState(0);
  const [usage, setUsage] = useState<ApiUsage | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [cleared, setCleared] = useState(false);
  const [version, setVersion] = useState("");
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateMsg, setUpdateMsg] = useState<string | null>(null);
  const [elevated, setElevated] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const settingsLangRef = useRef<Lang>("en");
  settingsLangRef.current = settings?.ui_lang ?? "en";
  const testingRef = useRef(false);
  testingRef.current = testing;

  const refreshModels = () => api.listModels().then(setModels).catch(() => {});

  // CLI models and effort levels, read from the installed CLI (cached a day on
  // the Rust side). `cliReq` drops a slow answer that a newer request replaced.
  const [cliList, setCliList] = useState<CliModels | null>(null);
  const [cliLoading, setCliLoading] = useState(false);
  const [cliFailed, setCliFailed] = useState(false);
  const cliReq = useRef(0);
  const loadCliModels = (command: string, refresh: boolean) => {
    const req = ++cliReq.current;
    setCliLoading(true);
    setCliFailed(false);
    api
      .cliModels(command, refresh)
      .then((list) => {
        if (req !== cliReq.current) return;
        setCliList(list);
        setCliFailed(list.models.every((m) => !m.id));
      })
      .catch(() => req === cliReq.current && setCliFailed(true))
      .finally(() => req === cliReq.current && setCliLoading(false));
  };
  const cliEngine = open && settings?.ai_engine === "cli";
  useEffect(() => {
    if (cliEngine && settings) loadCliModels(settings.cli_command, false);
    // Only on open / engine switch; the command field refreshes via the button.
  }, [cliEngine]);

  useEffect(() => {
    if (!open) return;
    api.getSettings().then(setSettings);
    api.listInputDevices().then(setDevices).catch(() => setDevices([]));
    api.getUsage().then(setUsage).catch(() => {});
    api.isElevated().then(setElevated).catch(() => setElevated(false));
    getVersion().then(setVersion).catch(() => {});
    setConfirmClear(false);
    setConfirmDelete(null);
    setCleared(false);
    setUpdateMsg(null);
    refreshModels();
  }, [open]);

  // While the panel is open, mode/language can still change from the tray, the
  // pill menu, or the header switchers. Merge those hot fields into the draft so
  // Save doesn't clobber them with a stale snapshot.
  useEffect(() => {
    if (!open) return;
    const off = listen<Settings>("settings-changed", (e) => {
      setSettings((s) =>
        s
          ? {
              ...s,
              output_mode: e.payload.output_mode,
              language_mode: e.payload.language_mode,
              translate_target: e.payload.translate_target,
            }
          : s
      );
    });
    return () => {
      off.then((f) => f());
    };
  }, [open]);

  // Live model-download events from the backend.
  useEffect(() => {
    if (!open) return;
    const offProg = listen<DownloadProgress>("model-download-progress", (e) =>
      setProgress((p) => ({ ...p, [e.payload.name]: e.payload }))
    );
    const offDone = listen<DownloadEnd>("model-download-done", (e) => {
      setProgress((p) => {
        const rest = { ...p };
        delete rest[e.payload.name];
        return rest;
      });
      refreshModels();
    });
    const offErr = listen<DownloadEnd>("model-download-error", (e) => {
      setProgress((p) => {
        const rest = { ...p };
        delete rest[e.payload.name];
        return rest;
      });
      setWarn(`${translate(settingsLangRef.current, "download_failed")}: ${e.payload.message}`);
    });
    return () => {
      offProg.then((f) => f());
      offDone.then((f) => f());
      offErr.then((f) => f());
    };
  }, [open]);

  // Lock the page behind the dialog: only the settings list may scroll.
  useEffect(() => {
    if (!open) return;
    const onWheel = (e: WheelEvent) => {
      const list = scrollRef.current;
      if (list && list.contains(e.target as Node)) return;
      e.preventDefault();
    };
    window.addEventListener("wheel", onWheel, { passive: false });
    return () => window.removeEventListener("wheel", onWheel);
  }, [open]);

  // Live level while testing the mic.
  useEffect(() => {
    if (!testing) return;
    const id = setInterval(async () => {
      try {
        setTestLevel(await api.getLevel());
      } catch {
        /* ignore */
      }
    }, 80);
    return () => clearInterval(id);
  }, [testing]);

  // Stop any mic test if the panel closes/unmounts.
  useEffect(() => {
    return () => {
      if (testingRef.current) api.cancelRecording().catch(() => {});
    };
  }, []);

  if (!open || !settings) return null;

  // Bind the translator to the language being edited so the panel updates live.
  const lang: Lang = settings.ui_lang;
  const t = (k: StringKey) => translate(lang, k);

  function patch(p: Partial<Settings>) {
    setSettings((s) => (s ? { ...s, ...p } : s));
  }

  function startDownload(name: string) {
    setWarn(null);
    setProgress((p) => ({ ...p, [name]: { name, downloaded: 0, total: 0 } }));
    api.downloadModel(name).catch((e) => {
      setProgress((p) => {
        const rest = { ...p };
        delete rest[name];
        return rest;
      });
      setWarn(String(e));
    });
  }

  function removeModel(name: string) {
    setConfirmDelete(null);
    api
      .deleteModel(name)
      .catch((e) => setWarn(String(e)))
      .finally(refreshModels);
  }

  // Applies at once, like Download and Delete, so the old model can be deleted
  // right after switching. The draft follows so a later Save keeps the choice.
  function switchModel(name: string) {
    setWarn(null);
    api
      .setModel(name)
      .then(() => patch({ model: name }))
      .catch((e) => setWarn(String(e)));
  }

  async function clearHistory() {
    try {
      await api.clearData();
      setConfirmClear(false);
      setCleared(true);
      onDataCleared?.();
      window.setTimeout(() => setCleared(false), 2500);
    } catch (e) {
      setConfirmClear(false);
      setWarn(String(e));
    }
  }

  async function checkUpdates() {
    setCheckingUpdate(true);
    setUpdateMsg(null);
    try {
      const upd = await checkForUpdate();
      if (!upd) {
        setUpdateMsg(t("up_to_date"));
      } else {
        setUpdateMsg(`${t("update_available")} v${upd.version}`);
        await installUpdate(upd); // downloads, installs, relaunches
      }
    } catch (e) {
      setUpdateMsg(String(e));
    } finally {
      setCheckingUpdate(false);
    }
  }

  async function startMicTest() {
    if (!settings) return;
    try {
      await api.startRecording(settings.input_device ?? null);
      setTesting(true);
    } catch (e) {
      setWarn(String(e));
    }
  }

  async function stopMicTest() {
    setTesting(false);
    setTestLevel(0);
    try {
      await api.cancelRecording();
    } catch {
      /* ignore */
    }
  }

  async function save() {
    if (!settings) return;
    // Auto-fill the provider's default model if the API engine is on and none is
    // set, so "didn't choose a model" never becomes an empty-model error.
    let toSave = settings;
    if (
      toSave.ai_engine === "api" &&
      toSave.api_provider !== "custom" &&
      !toSave.api_model
    ) {
      toSave = { ...toSave, api_model: DEFAULT_API_MODEL[toSave.api_provider] };
      setSettings(toSave);
    }
    setWarn(null);
    let ok: boolean;
    try {
      ok = await api.updateSettings(toSave);
    } catch (e) {
      setWarn(String(e));
      return;
    }
    // Saved either way; false only means the hotkey could not be registered,
    // so the panel stays open with the warning and the next Save retries it.
    onSaved(toSave);
    if (!ok) {
      setWarn(t("hotkey_warn"));
      return;
    }
    onClose();
  }

  return (
    <div
      dir={lang === "ar" ? "rtl" : "ltr"}
      className="fixed inset-0 z-20 grid place-items-center bg-black/50 p-6 backdrop-blur-sm"
    >
      <div className="flex max-h-[calc(100vh-3rem)] w-full max-w-md flex-col rounded-2xl border border-white/[0.08] bg-ink-900/85 shadow-2xl backdrop-blur-2xl">
        <div className="flex shrink-0 items-center justify-between p-6 pb-4">
          <h2 className="text-lg font-semibold">{t("settings")}</h2>
          <button onClick={onClose} className="tool-btn">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div ref={scrollRef} className="flex-1 space-y-5 overflow-y-auto overscroll-contain px-6 py-1">
          <Field label={t("app_language")}>
            <div className="flex gap-2">
              {(["en", "ar"] as const).map((m) => (
                <button
                  key={m}
                  onClick={() => patch({ ui_lang: m })}
                  className={[
                    "flex-1 rounded-lg px-3 py-2 text-sm transition",
                    settings.ui_lang === m
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {m === "en" ? "English" : "العربية"}
                </button>
              ))}
            </div>
          </Field>

          <Field label={t("output")}>
            <div className="grid grid-cols-2 gap-2">
              {(
                [
                  ["raw", "mode_raw", "mode_raw_desc"],
                  ["translate", "mode_translate", "mode_translate_desc"],
                  ["polish", "mode_polish", "mode_polish_desc"],
                  ["prompt", "mode_prompt", "mode_prompt_desc"],
                ] as [OutputMode, StringKey, StringKey][]
              ).map(([m, label]) => (
                <button
                  key={m}
                  onClick={() => patch({ output_mode: m })}
                  className={[
                    "rounded-lg px-3 py-2 text-sm transition",
                    settings.output_mode === m
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {t(label)}
                </button>
              ))}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">
              {t(
                settings.output_mode === "raw"
                  ? "mode_raw_desc"
                  : settings.output_mode === "translate"
                    ? translatesAsEngineer(settings)
                      ? "mode_translate_engineer_desc"
                      : TARGET_CODE[settings.translate_target] === "en"
                        ? "mode_translate_desc"
                        : "mode_translate_other_desc"
                    : settings.output_mode === "polish"
                      ? "mode_polish_desc"
                      : "mode_prompt_desc"
              )}
            </p>
          </Field>

          {settings.output_mode === "translate" && (
            <>
              <Field label={t("translate_from")}>
                <select
                  value={translateFrom(settings)}
                  onChange={(e) => patch({ translate_from: e.target.value })}
                  className="field"
                >
                  <option value="auto">{t("auto_detect")}</option>
                  {REC_LANGS.filter((l) => l.code !== TARGET_CODE[settings.translate_target]).map((l) => (
                    <option key={l.code} value={l.code}>
                      {l.label}
                    </option>
                  ))}
                </select>
                <p className="mt-1.5 text-xs text-ink-500">{t("translate_from_hint")}</p>
              </Field>
              <Field label={t("translate_to")}>
                <select
                  value={settings.translate_target}
                  onChange={(e) => {
                    const target = e.target.value;
                    // Never leave "from X into X": fall back to auto-detect.
                    const clash = TARGET_CODE[target] === translateFrom(settings);
                    patch(clash ? { translate_target: target, translate_from: "auto" } : { translate_target: target });
                  }}
                  className="field"
                >
                  {LANGUAGES.map((l) => (
                    <option key={l.value} value={l.value}>
                      {l.label}
                    </option>
                  ))}
                </select>
              </Field>
              {TARGET_CODE[settings.translate_target] === "en" && (
                <Toggle
                  label={t("translate_engineer")}
                  desc={t("translate_engineer_desc")}
                  checked={settings.translate_style === "engineer"}
                  onChange={(v) => patch({ translate_style: v ? "engineer" : "plain" })}
                />
              )}
            </>
          )}

          {settings.output_mode !== "raw" && (
            <Field label={t("ai_engine")}>
              <div className="flex gap-2">
                {(["cli", "api"] as const).map((m) => (
                  <button
                    key={m}
                    onClick={() => patch({ ai_engine: m })}
                    className={[
                      "flex-1 rounded-lg px-3 py-2 text-sm transition",
                      settings.ai_engine === m
                        ? "accent-grad text-white"
                        : "bg-white/[0.05] text-ink-400 hover:text-white",
                    ].join(" ")}
                  >
                    {m === "cli" ? t("engine_cli") : t("engine_api")}
                  </button>
                ))}
              </div>
              <p className="mt-1.5 text-xs text-ink-500">{t("engine_hint")}</p>

              {settings.ai_engine === "cli" ? (
                <div className="mt-2 space-y-2">
                  <input
                    value={settings.cli_command}
                    onChange={(e) => patch({ cli_command: e.target.value })}
                    placeholder="claude"
                    spellCheck={false}
                    dir="ltr"
                    className="field"
                  />
                  {(() => {
                    const current = settings.cli_model || "haiku";
                    const listed = cliList?.models.length ? cliList.models : CLI_FALLBACK;
                    // A saved alias the CLI no longer names stays selectable.
                    const models = listed.some((m) => m.alias === current)
                      ? listed
                      : [...listed, { alias: current, id: null }];
                    const effort = settings.cli_effort || "low";
                    const listedEfforts = cliList?.efforts.length ? cliList.efforts : CLI_EFFORTS_FALLBACK;
                    const efforts = listedEfforts.includes(effort) ? listedEfforts : [...listedEfforts, effort];
                    const effortKey = (e: string) => `cli_effort_${e}` as StringKey;
                    return (
                      <>
                        <div className="flex items-end gap-2">
                          <label className="block min-w-0 flex-1">
                            <span className="mb-1 block text-xs text-ink-500">{t("cli_model")}</span>
                            <select
                              value={current}
                              onChange={(e) => patch({ cli_model: e.target.value })}
                              className="field"
                              dir="ltr"
                            >
                              {models.map((m) => {
                                const tag = CLI_TAGS[m.alias];
                                return (
                                  <option key={m.alias} value={m.alias}>
                                    {cliModelName(m)}
                                    {tag ? ` · ${t(tag)}` : ""}
                                  </option>
                                );
                              })}
                            </select>
                          </label>
                          <button
                            type="button"
                            onClick={() => loadCliModels(settings.cli_command, true)}
                            disabled={cliLoading}
                            title={t("cli_models_refresh")}
                            aria-label={t("cli_models_refresh")}
                            className="mb-px rounded-lg bg-white/[0.05] p-2.5 text-ink-400 transition hover:text-white disabled:opacity-50"
                          >
                            <RefreshCw size={14} className={cliLoading ? "animate-spin" : ""} />
                          </button>
                        </div>
                        <label className="block">
                          <span className="mb-1 block text-xs text-ink-500">{t("cli_effort")}</span>
                          <select
                            value={effort}
                            onChange={(e) => patch({ cli_effort: e.target.value })}
                            className="field"
                          >
                            {efforts.map((e) => (
                              <option key={e} value={e}>
                                {CLI_EFFORTS_FALLBACK.includes(e) ? t(effortKey(e)) : capital(e)}
                              </option>
                            ))}
                          </select>
                        </label>
                        {cliLoading && <p className="text-xs text-ink-500">{t("cli_models_checking")}</p>}
                        {!cliLoading && cliFailed && (
                          <p className="text-xs text-amber-300/80">{t("cli_models_failed")}</p>
                        )}
                        <p className="text-xs text-ink-500">{t("cli_model_hint")}</p>
                        <p className="text-xs text-ink-500">{t("cli_effort_hint")}</p>
                      </>
                    );
                  })()}
                </div>
              ) : (
                <div className="mt-2 space-y-2">
                  <select
                    value={settings.api_provider}
                    onChange={(e) => {
                      const p = e.target.value as Settings["api_provider"];
                      // Auto-pick the provider's default model so the user never
                      // has to. Custom keeps whatever model id they typed.
                      patch(
                        p === "custom"
                          ? { api_provider: p }
                          : { api_provider: p, api_model: DEFAULT_API_MODEL[p] }
                      );
                    }}
                    className="field"
                  >
                    <option value="anthropic">Anthropic (Claude)</option>
                    <option value="openai">OpenAI (GPT)</option>
                    <option value="custom">Custom (OpenAI-compatible)</option>
                  </select>
                  <input
                    type="password"
                    value={settings.api_key}
                    onChange={(e) => patch({ api_key: e.target.value })}
                    placeholder={t("api_key")}
                    spellCheck={false}
                    dir="ltr"
                    autoComplete="off"
                    className="field"
                  />
                  {settings.api_provider === "custom" ? (
                    <input
                      value={settings.api_model}
                      onChange={(e) => patch({ api_model: e.target.value })}
                      placeholder="model-id"
                      spellCheck={false}
                      dir="ltr"
                      className="field"
                    />
                  ) : (
                    <label className="block">
                      <span className="mb-1 block text-xs text-ink-500">{t("api_model")}</span>
                      <select
                        value={settings.api_model || DEFAULT_API_MODEL[settings.api_provider]}
                        onChange={(e) => patch({ api_model: e.target.value })}
                        className="field"
                        dir="ltr"
                      >
                        {(API_MODELS[settings.api_provider] ?? []).map((m) => (
                          <option key={m.value} value={m.value}>
                            {m.label}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                  {settings.api_provider === "custom" && (
                    <input
                      value={settings.api_base_url}
                      onChange={(e) => patch({ api_base_url: e.target.value })}
                      placeholder="https://api.example.com/v1"
                      spellCheck={false}
                      dir="ltr"
                      className="field"
                    />
                  )}
                  <p className="text-xs text-ink-500">{t("api_key_hint")}</p>
                  {usage && (
                    <div className="flex items-center justify-between rounded-xl border border-white/[0.05] bg-white/[0.04] px-3 py-2 text-xs">
                      <span className="text-ink-300">
                        {t("usage")}:{" "}
                        <span className="tabular-nums text-ink-100">
                          {usage.input_tokens.toLocaleString()} /{" "}
                          {usage.output_tokens.toLocaleString()} / {usage.calls}
                        </span>{" "}
                        <span className="text-ink-500">({t("usage_line")})</span>
                      </span>
                      <button
                        onClick={() =>
                          api.resetUsage().then(() => api.getUsage().then(setUsage))
                        }
                        className="text-ink-400 hover:text-accent"
                      >
                        {t("reset")}
                      </button>
                    </div>
                  )}
                </div>
              )}
            </Field>
          )}

          <Field label={t("microphone")}>
            <div className="flex gap-2">
              <select
                value={settings.input_device ?? ""}
                onChange={(e) => patch({ input_device: e.target.value || null })}
                className="field flex-1"
              >
                <option value="">{t("system_default")}</option>
                {devices.map((d) => (
                  <option key={d} value={d}>
                    {d}
                  </option>
                ))}
              </select>
              <button
                onClick={() => api.listInputDevices().then(setDevices).catch(() => {})}
                className="shrink-0 rounded-lg border border-white/[0.06] bg-white/[0.05] px-3 text-xs text-ink-300 hover:text-white"
                title={t("refresh")}
              >
                {t("refresh")}
              </button>
            </div>
            <div className="mt-2 flex items-center gap-2">
              <button
                onClick={testing ? stopMicTest : startMicTest}
                className={[
                  "rounded-lg px-3 py-1.5 text-xs font-medium transition",
                  testing ? "accent-grad text-white" : "bg-white/[0.05] text-ink-200 hover:text-white",
                ].join(" ")}
              >
                {testing ? t("stop_test") : t("test_mic")}
              </button>
              <div className="h-2 flex-1 overflow-hidden rounded-full bg-white/10">
                <div
                  className="h-full rounded-full accent-grad transition-[width] duration-75"
                  style={{ width: `${Math.min(100, Math.round(testLevel * 140))}%` }}
                />
              </div>
            </div>
            <p className="mt-1 text-xs text-ink-500">{t("mic_test_hint")}</p>
          </Field>

          <FieldGroup label={t("model")}>
            <div className="space-y-1.5">
              {MODEL_CATALOG.map(({ id: m, mb, name, desc }) => {
                const info = models.find((x) => x.name === m);
                const present = info?.present ?? false;
                const active = settings.model === m;
                const prog = progress[m];
                const confirming = confirmDelete === m;
                const sizeMb = present && info && info.size_mb > 0 ? info.size_mb : mb;
                return (
                  <div
                    key={m}
                    className="flex items-center gap-2 rounded-xl border border-white/[0.05] bg-white/[0.04] px-3 py-2"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                        <span className="text-sm text-ink-100" title={m}>
                          {t(name)}
                        </span>
                        <span className="text-xs tabular-nums text-ink-500">{fmtSize(sizeMb)}</span>
                        {active && (
                          <span className="rounded bg-accent/20 px-1.5 py-0.5 text-[10px] text-accent">
                            {t("in_use")}
                          </span>
                        )}
                        {m === RECOMMENDED_MODEL && (
                          <span className="rounded bg-white/[0.08] px-1.5 py-0.5 text-[10px] text-ink-300">
                            {t("recommended")}
                          </span>
                        )}
                      </div>
                      <p className="mt-0.5 text-xs text-ink-500">{t(desc)}</p>
                      {confirming && (
                        <p className="mt-1 flex items-center gap-1.5 text-xs text-amber-300">
                          <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                          {t("model_delete_q")}
                        </p>
                      )}
                      {prog && (
                        <div className="mt-1 h-1.5 w-full overflow-hidden rounded-full bg-white/10">
                          <div
                            className="h-full accent-grad transition-all"
                            style={{ width: `${pct(prog)}%` }}
                          />
                        </div>
                      )}
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {prog ? (
                        <span className="text-xs tabular-nums text-ink-400">
                          {pct(prog)}%
                        </span>
                      ) : confirming ? (
                        // Cancel takes the trash button's spot and focus, so a
                        // double click or a second Enter can never confirm.
                        <div className="flex items-center gap-1.5">
                          <button
                            onClick={() => removeModel(m)}
                            className="rounded-md bg-red-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-red-500"
                          >
                            {t("delete")}
                          </button>
                          <button
                            autoFocus
                            onClick={() => setConfirmDelete(null)}
                            className="rounded-md px-2.5 py-1 text-xs text-ink-400 hover:text-white"
                          >
                            {t("cancel")}
                          </button>
                        </div>
                      ) : present ? (
                        !active && (
                          <>
                            <button
                              onClick={() => switchModel(m)}
                              className="rounded-lg border border-white/[0.08] bg-white/[0.06] px-2.5 py-1 text-xs text-ink-200 hover:text-white"
                            >
                              {t("use_model")}
                            </button>
                            <button
                              onClick={() => setConfirmDelete(m)}
                              className="tool-btn"
                              title={t("delete")}
                              aria-label={`${t("delete")} ${t(name)}`}
                            >
                              <Trash2 className="h-3.5 w-3.5" />
                            </button>
                          </>
                        )
                      ) : (
                        <button
                          onClick={() => startDownload(m)}
                          className="rounded-md accent-grad px-2.5 py-1 text-xs font-medium text-white transition hover:brightness-110"
                        >
                          {t("download")}
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">{t("bigger_better_arabic")}</p>
          </FieldGroup>

          <Field label={t("language")}>
            <select
              value={settings.language_mode}
              onChange={(e) => patch({ language_mode: e.target.value })}
              className="field"
            >
              <option value="auto">{t("auto_detect")}</option>
              {REC_LANGS.map((l) => (
                <option key={l.code} value={l.code}>
                  {l.label}
                </option>
              ))}
            </select>
            <p className="mt-1.5 text-xs text-ink-500">{t("language_hint")}</p>
          </Field>

          {(settings.language_mode === "ar" ||
            settings.language_mode === "auto" ||
            (settings.output_mode === "translate" && ["ar", "auto"].includes(translateFrom(settings)))) && (
            <Field label={t("dialect")}>
              <select
                value={settings.dialect}
                onChange={(e) => patch({ dialect: e.target.value })}
                className="field"
              >
                {DIALECTS.map(([value, label]) => (
                  <option key={value} value={value}>
                    {t(label)}
                  </option>
                ))}
              </select>
              <p className="mt-1.5 text-xs text-ink-500">{t("dialect_hint")}</p>
            </Field>
          )}

          <Field label={t("custom_vocab")}>
            <textarea
              value={settings.custom_vocab}
              onChange={(e) => patch({ custom_vocab: e.target.value })}
              placeholder={t("custom_vocab_placeholder")}
              rows={2}
              className="field resize-y"
              dir="auto"
            />
            <p className="mt-1.5 text-xs text-ink-500">{t("custom_vocab_hint")}</p>
          </Field>

          <Toggle
            label={t("restore_diacritics")}
            desc={t("restore_diacritics_desc")}
            checked={settings.restore_diacritics}
            onChange={(v) => patch({ restore_diacritics: v })}
          />

          {settings.language_mode === "en" && (
            <Toggle
              label={t("mix_arabic")}
              desc={t("mix_arabic_desc")}
              checked={settings.mix_arabic}
              onChange={(v) => patch({ mix_arabic: v })}
            />
          )}

          <Toggle
            label={t("voice_commands")}
            desc={t("voice_commands_desc")}
            checked={settings.voice_commands}
            onChange={(v) => patch({ voice_commands: v })}
          />

          <Field label={t("hotkey_mode")}>
            <div className="flex gap-2">
              {(["hold", "toggle"] as const).map((m) => (
                <button
                  key={m}
                  onClick={() => patch({ capture_mode: m })}
                  className={[
                    "flex-1 rounded-lg px-3 py-2 text-sm transition",
                    settings.capture_mode === m
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {m === "hold" ? t("push_to_talk") : t("toggle")}
                </button>
              ))}
            </div>
            <p className="mt-1 text-xs text-ink-500">{t("hotkey_mode_hint")}</p>
          </Field>

          <Field label={t("global_hotkey")}>
            <HotkeyRecorder
              value={settings.ptt_hotkey}
              placeholderSet={t("click_set_shortcut")}
              placeholderRecording={t("press_shortcut")}
              clearLabel={t("clear")}
              plainKeyWarning={t("hotkey_plain_warning")}
              onChange={(v) => {
                patch({ ptt_hotkey: v });
                setWarn(null);
              }}
            />
            <p className="mt-1 text-xs text-ink-500">{t("hotkey_hint")}</p>
          </Field>

          <Field label={t("toggle_window_hotkey")}>
            <HotkeyRecorder
              value={settings.toggle_hotkey}
              placeholderSet={t("click_set_shortcut")}
              placeholderRecording={t("press_shortcut")}
              clearLabel={t("clear")}
              plainKeyWarning={t("hotkey_plain_warning")}
              onChange={(v) => patch({ toggle_hotkey: v })}
            />
            <p className="mt-1 text-xs text-ink-500">{t("toggle_window_hotkey_hint")}</p>
          </Field>

          <Field label={t("cancel_hotkey")}>
            <HotkeyRecorder
              value={settings.cancel_hotkey}
              placeholderSet={t("click_set_shortcut")}
              placeholderRecording={t("press_shortcut")}
              clearLabel={t("clear")}
              allowEscape
              onChange={(v) => patch({ cancel_hotkey: v })}
            />
            <p className="mt-1 text-xs text-ink-500">{t("cancel_hotkey_hint")}</p>
          </Field>

          <Toggle
            label={t("type_into_active")}
            desc={t("type_into_active_desc")}
            checked={settings.auto_type}
            onChange={(v) => patch({ auto_type: v })}
          />
          <Toggle
            label={t("auto_copy")}
            desc={t("auto_copy_desc")}
            checked={settings.auto_copy}
            onChange={(v) => patch({ auto_copy: v })}
          />
          {settings.auto_type && (
            <Toggle
              label={t("keep_line_breaks")}
              desc={t("keep_line_breaks_desc")}
              checked={settings.keep_line_breaks}
              onChange={(v) => patch({ keep_line_breaks: v })}
            />
          )}
          <div className="space-y-3 rounded-xl border border-white/[0.05] bg-white/[0.03] p-3">
            <div className="flex items-start justify-between gap-3">
              <div className="min-w-0">
                <p className="text-sm text-ink-300">{t("admin_mode")}</p>
                <p className="text-xs text-ink-500">{t("admin_mode_desc")}</p>
              </div>
              {elevated ? (
                <span className="mt-0.5 inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-accent/30 bg-accent/10 px-2.5 py-1 text-xs text-accent-soft">
                  <ShieldCheck className="h-3.5 w-3.5" />
                  {t("admin_active")}
                </span>
              ) : (
                <button
                  onClick={() => api.relaunchAsAdmin().catch((e) => setWarn(String(e)))}
                  className="mt-0.5 inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-white/[0.08] bg-white/[0.06] px-2.5 py-1 text-xs text-ink-200 hover:text-white"
                >
                  <ShieldCheck className="h-3.5 w-3.5" />
                  {t("restart_as_admin")}
                </button>
              )}
            </div>
            <Toggle
              label={t("always_admin")}
              desc={t("always_admin_desc")}
              checked={settings.always_admin}
              onChange={(v) => patch({ always_admin: v })}
            />
          </div>
          <Toggle
            label={t("sound_cue")}
            desc={t("sound_cue_desc")}
            checked={settings.sound}
            onChange={(v) => patch({ sound: v })}
          />
          {settings.sound && (
            <>
              <FieldGroup label={t("sound_style")}>
                <div className="grid grid-cols-2 gap-2">
                  {SOUND_PACKS.map((p) => (
                    <button
                      key={p}
                      onClick={() => {
                        patch({ sound_pack: p });
                        previewSound(p, settings.sound_volume, "start");
                      }}
                      className={[
                        "rounded-lg px-3 py-2 text-sm transition",
                        knownPack(settings.sound_pack) === p
                          ? "accent-grad text-white"
                          : "bg-white/[0.05] text-ink-400 hover:text-white",
                      ].join(" ")}
                    >
                      {t(`sound_pack_${p}` as StringKey)}
                    </button>
                  ))}
                </div>
              </FieldGroup>
              <Field label={t("sound_volume")}>
                <div className="flex items-center gap-3">
                  <input
                    type="range"
                    min={0}
                    max={100}
                    step={1}
                    value={settings.sound_volume}
                    onChange={(e) => patch({ sound_volume: Number(e.target.value) })}
                    onMouseUp={() => previewSound(settings.sound_pack, settings.sound_volume, "start")}
                    className="h-1.5 flex-1 cursor-pointer accent-accent"
                  />
                  <span className="w-9 text-right text-xs tabular-nums text-ink-400">
                    {settings.sound_volume}%
                  </span>
                  <button
                    onClick={() => previewSound(settings.sound_pack, settings.sound_volume, "start")}
                    className="tool-btn"
                    title={t("sound_preview")}
                  >
                    <Volume2 className="h-4 w-4" />
                  </button>
                </div>
              </Field>
            </>
          )}
          <Field label={t("accent_color")}>
            <div className="flex flex-wrap gap-2">
              {PALETTES.map((p) => {
                const active = settings.accent === p.key;
                return (
                  <button
                    key={p.key}
                    onClick={() => {
                      patch({ accent: p.key });
                      applyAccent(p.key); // instant live preview
                    }}
                    title={t(p.label as StringKey)}
                    className={[
                      "flex items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs transition",
                      active
                        ? "border-white/25 bg-white/[0.08] text-white"
                        : "border-transparent bg-white/[0.04] text-ink-400 hover:text-white",
                    ].join(" ")}
                  >
                    <span
                      className="h-3.5 w-3.5 rounded-full ring-1 ring-inset ring-white/25"
                      style={{ background: p.swatch }}
                    />
                    {t(p.label as StringKey)}
                  </button>
                );
              })}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">{t("accent_color_hint")}</p>
          </Field>
          <Field label={t("mic_style")}>
            <div className="flex gap-2">
              {(["orb", "robot"] as const).map((m) => (
                <button
                  key={m}
                  onClick={() => patch({ mic_style: m })}
                  className={[
                    "flex-1 rounded-lg px-3 py-2 text-sm transition",
                    (settings.mic_style || "orb") === m
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {t(m === "orb" ? "mic_style_orb" : "mic_style_robot")}
                </button>
              ))}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">{t("mic_style_hint")}</p>
          </Field>
          <Field label={t("pill_style")}>
            <div className="grid grid-cols-4 gap-2">
              {(["wave", "pulse", "dots", "minimal"] as const).map((p) => (
                <button
                  key={p}
                  onClick={() => patch({ pill_style: p })}
                  className={[
                    "rounded-lg px-2 py-2 text-xs transition",
                    (settings.pill_style || "wave") === p
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {t(`pill_style_${p}` as StringKey)}
                </button>
              ))}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">{t("pill_style_hint")}</p>
          </Field>
          <Toggle
            label={t("noise_suppression")}
            desc={t("noise_suppression_desc")}
            checked={settings.noise_suppression}
            onChange={(v) => patch({ noise_suppression: v })}
          />

          <Field label={t("storage")}>
            <span className="mb-1.5 block text-sm text-ink-300">{t("auto_delete")}</span>
            <div className="grid grid-cols-2 gap-2">
              {RETENTION.map(([days, label]) => (
                <button
                  key={days}
                  onClick={() => patch({ retention_days: days })}
                  className={[
                    "rounded-lg px-3 py-2 text-sm transition",
                    settings.retention_days === days
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {t(label)}
                </button>
              ))}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">{t("auto_delete_hint")}</p>
            <p className="mt-1 text-xs text-accent-soft">{t("pinned_safe_hint")}</p>

            <span className="mb-1.5 mt-4 block text-sm text-ink-300">{t("free_memory")}</span>
            <div className="grid grid-cols-3 gap-2">
              {IDLE_UNLOAD.map(([mins, label]) => (
                <button
                  key={mins}
                  onClick={() => patch({ idle_unload_minutes: mins })}
                  className={[
                    "rounded-lg px-3 py-2 text-sm transition",
                    settings.idle_unload_minutes === mins
                      ? "accent-grad text-white"
                      : "bg-white/[0.05] text-ink-400 hover:text-white",
                  ].join(" ")}
                >
                  {t(label)}
                </button>
              ))}
            </div>
            <p className="mt-1.5 text-xs text-ink-500">{t("free_memory_hint")}</p>

            <div className="mt-3 rounded-lg border border-amber-500/20 bg-amber-500/5 p-3">
              <p className="text-sm text-ink-200">{t("clear_history")}</p>
              <p className="mt-0.5 text-xs text-ink-500">{t("clear_history_desc")}</p>
              {cleared ? (
                <p className="mt-2 text-xs font-medium text-accent-soft">{t("history_cleared")}</p>
              ) : confirmClear ? (
                <div className="mt-2 flex items-center gap-2">
                  <span className="flex items-center gap-1.5 text-xs text-amber-300">
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                    {t("clear_confirm_q")}
                  </span>
                  <div className="ms-auto flex gap-2">
                    <button
                      onClick={() => setConfirmClear(false)}
                      className="rounded-md px-2.5 py-1 text-xs text-ink-400 hover:text-white"
                    >
                      {t("cancel")}
                    </button>
                    <button
                      onClick={clearHistory}
                      className="rounded-md bg-red-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-red-500"
                    >
                      {t("clear_confirm_yes")}
                    </button>
                  </div>
                </div>
              ) : (
                <button
                  onClick={() => setConfirmClear(true)}
                  className="mt-2 inline-flex items-center gap-1.5 rounded-lg border border-white/[0.06] bg-white/[0.06] px-2.5 py-1 text-xs text-amber-300 hover:bg-white/[0.1]"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  {t("clear_history")}
                </button>
              )}
            </div>
          </Field>

          <Field label={t("about")}>
            <div className="flex items-center justify-between rounded-xl border border-white/[0.05] bg-white/[0.04] px-3 py-2 text-xs">
              <span className="text-ink-300">
                {t("app_version")}{" "}
                <span className="tabular-nums text-ink-100">{version || "…"}</span>
              </span>
              <button
                onClick={checkUpdates}
                disabled={checkingUpdate}
                className="inline-flex items-center gap-1.5 text-ink-400 transition hover:text-accent disabled:opacity-50"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${checkingUpdate ? "animate-spin" : ""}`} />
                {checkingUpdate ? t("checking") : t("check_updates")}
              </button>
            </div>
            {updateMsg && <p className="mt-1.5 text-xs text-ink-500">{updateMsg}</p>}
            <p className="mt-1.5 text-xs text-ink-500">
              {t("manual_dl")}{" "}
              <span className="selectable text-accent-soft">
                github.com/Mnourkh01/echoflow-releases/releases/latest
              </span>
            </p>
          </Field>
        </div>

        {warn && (
          <p className="shrink-0 px-6 pt-2 text-xs text-amber-400">{warn}</p>
        )}
        <div className="flex shrink-0 justify-end gap-2 p-6 pt-4">
          <button
            onClick={onClose}
            className="rounded-lg px-4 py-2 text-sm text-ink-400 hover:text-white"
          >
            {t("cancel")}
          </button>
          <button
            onClick={save}
            className="rounded-lg accent-grad px-4 py-2 text-sm font-medium text-white transition hover:brightness-110"
          >
            {t("save")}
          </button>
        </div>
      </div>
    </div>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="block">
      <span className="mb-1.5 block text-sm text-ink-300">{label}</span>
      {children}
    </label>
  );
}

// Field for a list of buttons. A <label> forwards any click on its text to the
// first button inside it (clicking a model's description started a download).
function FieldGroup({ label, children }: { label: string; children: ReactNode }) {
  const id = useId();
  return (
    <div role="group" aria-labelledby={id}>
      <span id={id} className="mb-1.5 block text-sm text-ink-300">
        {label}
      </span>
      {children}
    </div>
  );
}

function Toggle({
  label,
  desc,
  checked,
  onChange,
}: {
  label: string;
  desc: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <div className="flex items-start justify-between gap-3">
      <div>
        <p className="text-sm text-ink-300">{label}</p>
        <p className="text-xs text-ink-500">{desc}</p>
      </div>
      <button
        role="switch"
        aria-checked={checked}
        onClick={() => onChange(!checked)}
        className={[
          "mt-0.5 h-6 w-11 shrink-0 rounded-full p-0.5 transition",
          checked ? "accent-grad" : "bg-white/15",
        ].join(" ")}
      >
        <span
          className={[
            "block h-5 w-5 rounded-full bg-white transition-transform",
            checked ? "translate-x-5 rtl:-translate-x-5" : "translate-x-0",
          ].join(" ")}
        />
      </button>
    </div>
  );
}

// Map a key press to a Tauri accelerator string. Returns null for
// modifier-only or unsupported keys so we never store an invalid shortcut.
function eventToAccel(e: KeyboardEvent): string | null {
  const code = e.code;
  const modifierCodes = [
    "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight",
    "AltLeft", "AltRight", "MetaLeft", "MetaRight", "OSLeft", "OSRight",
  ];
  if (modifierCodes.includes(code)) return null;

  const mods: string[] = [];
  if (e.ctrlKey || e.metaKey) mods.push("CommandOrControl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");

  let key = "";
  if (/^Key[A-Z]$/.test(code)) key = code.slice(3);
  else if (/^Digit[0-9]$/.test(code)) key = code.slice(5);
  else if (/^F\d{1,2}$/.test(code)) key = code;
  else if (code === "Space") key = "Space";
  else if (code === "ArrowUp") key = "Up";
  else if (code === "ArrowDown") key = "Down";
  else if (code === "ArrowLeft") key = "Left";
  else if (code === "ArrowRight") key = "Right";
  else if (code === "Enter") key = "Enter";
  else if (code === "Tab") key = "Tab";
  else if (code === "Minus") key = "-";
  else if (code === "Equal") key = "=";
  else if (code === "Backquote") key = "`";
  else return null;

  return [...mods, key].join("+");
}

function HotkeyRecorder({
  value,
  onChange,
  placeholderSet,
  placeholderRecording,
  clearLabel,
  allowEscape = false,
  plainKeyWarning,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholderSet: string;
  placeholderRecording: string;
  clearLabel: string;
  allowEscape?: boolean;
  plainKeyWarning?: string; // shown when the combo has no Ctrl/Alt/Win
}) {
  const [recording, setRecording] = useState(false);

  useEffect(() => {
    if (!recording) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === "Escape") {
        // The cancel key defaults to Esc, so its recorder keeps Esc as a value.
        if (allowEscape && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
          onChange("Escape");
        }
        setRecording(false);
        return;
      }
      const accel = eventToAccel(e);
      if (accel) {
        onChange(accel);
        setRecording(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [recording, onChange, allowEscape]);

  // A global shortcut with no Ctrl/Alt/Win swallows that key in every app (a
  // Shift+Z hotkey means no capital Z anywhere). F-keys are safe. The cancel key
  // is only held while a take is live, so its recorder gets no warning text.
  const plainKey =
    !!plainKeyWarning &&
    !!value &&
    !/(^|\+)(CommandOrControl|Control|Ctrl|Alt|Super|Meta)(\+|$)/.test(value) &&
    !/(^|\+)F\d{1,2}$/.test(value);

  return (
    <>
    <button
      type="button"
      onClick={() => setRecording((r) => !r)}
      className="field flex w-full items-center justify-between text-left"
    >
      <span
        className={
          recording ? "text-accent" : value ? "text-ink-100" : "text-ink-500"
        }
        dir="ltr"
      >
        {recording ? placeholderRecording : value || placeholderSet}
      </span>
      {value && !recording && (
        <span
          onClick={(e) => {
            e.stopPropagation();
            onChange("");
          }}
          className="text-xs text-ink-500 hover:text-accent"
        >
          {clearLabel}
        </span>
      )}
    </button>
    {plainKey && <p className="mt-1.5 text-xs text-amber-300">{plainKeyWarning}</p>}
    </>
  );
}

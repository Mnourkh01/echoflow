import { createContext, useContext, type ReactNode } from "react";

export type Lang = "en" | "ar";

type Entry = { en: string; ar: string };

// One flat dictionary. Keep keys short and grouped by surface in comments.
const STRINGS = {
  // Header / app
  app_title: { en: "EchoFlow", ar: "EchoFlow" },
  settings: { en: "Settings", ar: "الإعدادات" },
  minimize_to_pill: { en: "Minimize to floating pill", ar: "تصغير إلى الشريط العائم" },
  model_missing: { en: "model missing", ar: "النموذج مفقود" },
  starting: { en: "starting", ar: "جارٍ البدء" },

  // Updates
  update_available: { en: "Update available", ar: "تحديث متاح" },
  update_notif_body: {
    en: "A new version is ready. Open EchoFlow to update.",
    ar: "إصدار جديد جاهز. افتح EchoFlow للتحديث.",
  },
  update_now: { en: "Update now", ar: "حدّث الآن" },
  updating: { en: "Updating", ar: "جارٍ التحديث" },
  up_to_date: { en: "You're on the latest version", ar: "أنت على أحدث إصدار" },
  check_updates: { en: "Check for updates", ar: "التحقق من التحديثات" },
  checking: { en: "Checking…", ar: "جارٍ التحقق…" },
  about: { en: "About", ar: "حول" },
  app_version: { en: "Version", ar: "الإصدار" },
  manual_dl: { en: "Manual download:", ar: "تنزيل يدوي:" },

  // First-run model choice
  first_run_title: { en: "Choose a speech model", ar: "اختر نموذج الكلام" },
  first_run_desc: {
    en: "EchoFlow turns speech into text on this PC, offline. Pick a model to download once. You can switch or delete models later in Settings.",
    ar: "يحوّل EchoFlow كلامك إلى نص على هذا الجهاز بدون إنترنت. اختر نموذجاً لتنزيله مرة واحدة. يمكنك تغييره أو حذفه لاحقاً من الإعدادات.",
  },

  // Output modes (shared by header switcher + settings)
  mode_raw: { en: "Raw text", ar: "نص كما هو" },
  mode_translate: { en: "Translate to English", ar: "ترجمة إلى الإنجليزية" },
  mode_polish: { en: "Clean writing", ar: "تحسين الصياغة" },
  mode_prompt: { en: "Vibe engineer", ar: "Vibe engineer" },
  mode_raw_desc: {
    en: "Writes what was said in your selected language, with no AI step, so words in another language are not translated.",
    ar: "يكتب ما قلته باللغة التي اخترتها بدون خطوة الذكاء الاصطناعي، لذلك لا تُترجم الكلمات من لغة أخرى.",
  },
  mode_translate_desc: {
    en: "Speak Arabic or English (any dialect, mixed words are fine). It works out what you mean and writes it in English in the right voice: precise technical terms for dev work, natural wording for emails and messages. Uses the local CLI.",
    ar: "تكلم بالعربي أو الإنجليزي (بأي لهجة، والكلمات المخلوطة لا مشكلة فيها). يفهم قصدك ويكتبه بالإنجليزية بالأسلوب المناسب: مصطلحات تقنية دقيقة لكلام البرمجة، وصياغة طبيعية للإيميلات والرسائل. يستخدم الـCLI المحلي.",
  },
  mode_translate_other_desc: {
    en: "Speak any language and get a clean, natural translation in the language you picked. Uses the local CLI.",
    ar: "تكلم بأي لغة واحصل على ترجمة واضحة وطبيعية باللغة التي اخترتها. يستخدم الـCLI المحلي.",
  },
  mode_translate_engineer_desc: {
    en: "Speak Arabic or English (any dialect, mixed words are fine) and get the clear English message a senior engineer would type, with the right technical terms. No code, nothing added. Uses the local CLI.",
    ar: "تكلم بالعربي أو الإنجليزي (بأي لهجة، والكلمات المخلوطة لا مشكلة فيها) واحصل على رسالة إنجليزية واضحة كما يكتبها مهندس خبير، مع المصطلحات التقنية الصحيحة. بدون كود وبدون إضافات. يستخدم الـCLI المحلي.",
  },
  mode_polish_desc: {
    en: "Works out what you mean and writes it in the right voice, in the language you spoke: precise technical terms for dev work, natural wording for emails and messages. Adds nothing you didn't say. Uses the local CLI.",
    ar: "يفهم قصدك ويكتبه بالأسلوب المناسب وبنفس اللغة التي تحدثت بها: مصطلحات تقنية دقيقة لكلام البرمجة، وصياغة طبيعية للإيميلات والرسائل. لا يضيف شيئاً لم تقله. يستخدم الـCLI المحلي.",
  },
  mode_prompt_desc: {
    en: "Turns rough speech into clean writing in a senior engineer's voice, with the right technical terms. No code, nothing added. Uses the local CLI.",
    ar: "يحوّل كلامك العفوي إلى نص مرتب بأسلوب مهندس خبير، مع المصطلحات التقنية الصحيحة. بدون كود وبدون إضافات. يستخدم الـCLI المحلي.",
  },

  // Record control
  transcribing: { en: "Transcribing", ar: "جارٍ التحويل" },
  no_speech_notice: { en: "No speech detected, discarded", ar: "لم يُكتشف كلام، تم التجاهل" },
  canceled_notice: { en: "Recording discarded", ar: "تم تجاهل التسجيل" },
  cancel_recording: { en: "Cancel", ar: "إلغاء" },
  wrong_language_notice: {
    en: "You didn't speak the language Translate listens for, so nothing was typed or sent to the AI. Set Translate from to Auto detect to speak any language.",
    ar: "لم تتكلم باللغة التي تستمع لها الترجمة، فلم يُكتب شيء ولم يُرسل شيء للذكاء الاصطناعي. اختر «كشف تلقائي» في «الترجمة من» لتتكلم بأي لغة.",
  },
  enhance_offline_notice: {
    en: "No connection, AI step skipped. Showing your raw words.",
    ar: "لا يوجد اتصال، تم تخطّي خطوة الذكاء الاصطناعي. عُرضت كلماتك كما هي.",
  },
  start_recording: { en: "Start recording", ar: "بدء التسجيل" },
  stop_recording: { en: "Stop recording", ar: "إيقاف التسجيل" },
  talk_hint_pre: { en: "Click or hold", ar: "انقر أو اضغط مطولاً" },
  talk_hint_post: { en: "to talk", ar: "للتحدث" },

  // History
  search_placeholder: { en: "Search transcripts", ar: "ابحث في النصوص" },
  nothing_saved: { en: "Nothing saved yet.", ar: "لا يوجد شيء محفوظ بعد." },
  no_results: { en: "No matches.", ar: "لا توجد نتائج." },
  no_speech_preview: { en: "(no speech)", ar: "(لا يوجد كلام)" },
  delete: { en: "Delete", ar: "حذف" },
  today: { en: "Today", ar: "اليوم" },
  yesterday: { en: "Yesterday", ar: "أمس" },

  // Prompts library
  tab_history: { en: "History", ar: "السجل" },
  tab_prompts: { en: "Prompts", ar: "البرومبتات" },
  no_prompts: { en: "No saved prompts yet.", ar: "لا توجد برومبتات محفوظة بعد." },
  save_as_prompt: { en: "Save as prompt", ar: "حفظ كبرومبت" },
  prompt_saved: { en: "Saved to prompts", ar: "حُفظ في البرومبتات" },
  no_prompt_selected: { en: "No prompt selected", ar: "لم يُختر برومبت" },
  no_prompt_hint: {
    en: "Pick a saved prompt to view and copy it. Save good ones from any result with 'Save as prompt'.",
    ar: "اختر برومبتاً محفوظاً لعرضه ونسخه. احفظ الجيد منها من أي نتيجة عبر 'حفظ كبرومبت'.",
  },
  copied: { en: "Copied", ar: "تم النسخ" },
  pin_keep: { en: "Pin (keep)", ar: "تثبيت (إبقاء)" },
  unpin: { en: "Unpin", ar: "إلغاء التثبيت" },
  pinned: { en: "Kept", ar: "محفوظ" },

  // Transcript view
  no_transcript: { en: "No transcript yet", ar: "لا يوجد نص بعد" },
  no_transcript_hint: {
    en: "Record something or pick an item from history. English and Arabic are detected automatically.",
    ar: "سجّل شيئاً أو اختر عنصراً من السجل. يتم التعرف على الإنجليزية والعربية تلقائياً.",
  },
  copy_text: { en: "Copy text", ar: "نسخ النص" },
  export_txt: { en: "Export .txt", ar: "تصدير .txt" },
  export_srt: { en: "Export .srt subtitles", ar: "تصدير ترجمات .srt" },
  export_docx: { en: "Export .docx", ar: "تصدير .docx" },
  no_speech_detected: { en: "(no speech detected)", ar: "(لم يُكتشف كلام)" },
  plain_text: { en: "Plain text", ar: "نص عادي" },
  timestamps: { en: "Timestamps", ar: "الطوابع الزمنية" },

  // Settings panel
  microphone: { en: "Microphone", ar: "الميكروفون" },
  system_default: { en: "System default", ar: "افتراضي النظام" },
  refresh: { en: "Refresh", ar: "تحديث" },
  test_mic: { en: "Test", ar: "اختبار" },
  stop_test: { en: "Stop", ar: "إيقاف" },
  mic_test_hint: {
    en: "Click Test and speak: the bar should move. Pick the mic or headset you want.",
    ar: "اضغط اختبار وتحدث: يجب أن يتحرك الشريط. اختر الميكروفون أو السماعة التي تريدها.",
  },
  translate_to: { en: "Translate into", ar: "الترجمة إلى" },
  translate_from: { en: "Translate from", ar: "الترجمة من" },
  translate_engineer: { en: "Always write like a senior engineer", ar: "اكتب دائماً بأسلوب مهندس خبير" },
  translate_engineer_desc: {
    en: "Off: the voice follows what you say, so dev talk reads like an engineer and a message reads like a message. On: always the engineer voice.",
    ar: "إيقاف: الأسلوب يتبع كلامك، فكلام البرمجة يُكتب كما يكتبه مهندس، والرسالة تُكتب كرسالة عادية. تشغيل: أسلوب المهندس دائماً.",
  },
  translate_from_hint: {
    en: "Auto detect works out which language you spoke. Pick one language and EchoFlow listens only for it, and types nothing when you speak another.",
    ar: "«كشف تلقائي» يعرف اللغة التي تكلمت بها. إذا اخترت لغة واحدة، يستمع EchoFlow لها فقط ولا يكتب شيئاً إذا تكلمت بلغة أخرى.",
  },
  enhance_rejected_notice: {
    en: "The AI reply didn't look like your words, so your original text was kept.",
    ar: "رد الذكاء الاصطناعي لم يكن كلامك، فأبقينا نصك الأصلي.",
  },
  model: { en: "Model", ar: "النموذج" },
  model_hint: {
    en: "Larger models are more accurate for Arabic but slower.",
    ar: "النماذج الأكبر أدق مع العربية لكنها أبطأ.",
  },
  not_downloaded: { en: "(not downloaded)", ar: "(غير مُنزَّل)" },
  download: { en: "Download", ar: "تنزيل" },
  downloading: { en: "Downloading", ar: "جارٍ التنزيل" },
  in_use: { en: "In use", ar: "قيد الاستخدام" },
  use_model: { en: "Use", ar: "استخدام" },
  download_failed: { en: "Download failed", ar: "فشل التنزيل" },
  bigger_better_arabic: {
    en: "Bigger models hear Arabic dialects far better, but are larger and slower.",
    ar: "النماذج الأكبر تسمع اللهجات العربية أفضل بكثير، لكنها أكبر حجماً وأبطأ.",
  },
  recommended: { en: "Recommended", ar: "مُوصى به" },
  downloaded: { en: "Downloaded", ar: "مُنزَّل" },
  use_this_model: { en: "Use this model", ar: "استخدم هذا النموذج" },
  model_delete_q: {
    en: "Delete this model? You can download it again later.",
    ar: "حذف هذا النموذج؟ يمكنك تنزيله مرة أخرى لاحقاً.",
  },

  // Speech model names and what each is good for (ids live in lib/models.ts)
  model_tiny: { en: "Mini", ar: "مصغّر" },
  model_tiny_desc: {
    en: "Smallest and fastest. Fine for short, clear English. Weak on Arabic.",
    ar: "الأصغر والأسرع. مناسب لجمل إنجليزية قصيرة وواضحة. ضعيف مع العربية.",
  },
  model_base: { en: "Basic", ar: "أساسي" },
  model_base_desc: {
    en: "Fast and light. Good for clear English on older PCs.",
    ar: "سريع وخفيف. جيد للإنجليزية الواضحة على الأجهزة القديمة.",
  },
  model_small: { en: "Balanced", ar: "متوازن" },
  model_small_desc: {
    en: "Good English and basic Arabic. Runs well on most PCs.",
    ar: "إنجليزية جيدة وعربية مقبولة. يعمل جيداً على معظم الأجهزة.",
  },
  model_medium: { en: "Accurate", ar: "دقيق" },
  model_medium_desc: {
    en: "Better with accents and Arabic. Slow without a graphics card.",
    ar: "أفضل مع اللهجات والعربية. بطيء بدون كرت شاشة.",
  },
  model_turbo_q5: { en: "Turbo", ar: "توربو" },
  model_turbo_q5_desc: {
    en: "Best for most people. Very good accuracy, fast with a graphics card.",
    ar: "الأفضل لمعظم الناس. دقة عالية جداً، وسريع مع كرت الشاشة.",
  },
  model_turbo: { en: "Turbo Plus", ar: "توربو بلس" },
  model_turbo_desc: {
    en: "Turbo at full size. A little more precise, about 3 times the download.",
    ar: "نسخة توربو الكاملة. أدق قليلاً، وحجمه حوالي 3 أضعاف.",
  },
  model_large: { en: "Maximum", ar: "الأقصى" },
  model_large_desc: {
    en: "Most accurate, best for Arabic dialects. Biggest and slowest.",
    ar: "الأدق، والأفضل للهجات العربية. الأكبر والأبطأ.",
  },
  language: { en: "Language", ar: "اللغة" },
  auto_detect: { en: "Auto detect", ar: "كشف تلقائي" },
  english: { en: "English", ar: "الإنجليزية" },
  arabic: { en: "Arabic", ar: "العربية" },
  dialect: { en: "Arabic dialect", ar: "اللهجة العربية" },
  dialect_hint: {
    en: "Used whenever Arabic is detected or chosen. Picking your dialect transcribes spoken Arabic better than the generic prime.",
    ar: "يُستخدم متى ما اكتُشفت العربية أو اختيرت. اختيار لهجتك يحوّل الكلام العربي أفضل من التهيئة العامة.",
  },
  custom_vocab: { en: "Custom vocabulary", ar: "مفردات مخصصة" },
  custom_vocab_placeholder: {
    en: "EchoFlow, Anthropic, Mnour, Tauri…",
    ar: "إيكوفلو، أنثروبيك، منور، تاوري…",
  },
  custom_vocab_hint: {
    en: "Names, brands, and jargon to recognize. Separate with commas. Helps the model spell tricky words correctly.",
    ar: "أسماء وعلامات ومصطلحات لتمييزها. افصلها بفواصل. يساعد النموذج على كتابة الكلمات الصعبة بشكل صحيح.",
  },
  dialect_auto: { en: "Auto (mixed)", ar: "تلقائي (مختلط)" },
  dialect_egyptian: { en: "Egyptian", ar: "مصري" },
  dialect_levantine: { en: "Levantine", ar: "شامي" },
  dialect_gulf: { en: "Gulf", ar: "خليجي" },
  dialect_iraqi: { en: "Iraqi", ar: "عراقي" },
  dialect_maghrebi: { en: "Maghrebi", ar: "مغاربي" },
  output: { en: "Output", ar: "المخرجات" },
  cli_command: { en: "AI command", ar: "أمر الذكاء الاصطناعي" },
  cli_command_hint: {
    en: "The local CLI used for Translate, Clean writing and Vibe engineer. Default: claude (your existing subscription, no API key).",
    ar: "الـCLI المحلي المستخدم للترجمة وتحسين الصياغة ووضع Vibe engineer. الافتراضي: claude (اشتراكك الحالي، بدون مفتاح API).",
  },
  cli_model: { en: "Model", ar: "النموذج" },
  cli_tag_haiku: { en: "fast", ar: "سريع" },
  cli_tag_sonnet: { en: "balanced", ar: "متوازن" },
  cli_tag_big: { en: "strongest, slower", ar: "الاقوى، ابطا" },
  cli_model_hint: {
    en: "Haiku is fast and ideal for quick cleanups. Step up to a bigger model for tougher text. The list comes from your installed CLI, so new models show up on their own.",
    ar: "Haiku سريع ومناسب للتحسينات السريعة. اختر نموذج اكبر للنصوص الاصعب. القائمة تاتي من الـCLI المثبت عندك، فالنماذج الجديدة تظهر لوحدها.",
  },
  cli_effort: { en: "Effort", ar: "مستوى الجهد" },
  cli_effort_low: { en: "Low · fastest, no thinking", ar: "منخفض · الاسرع، بدون تفكير" },
  cli_effort_medium: { en: "Medium", ar: "متوسط" },
  cli_effort_high: { en: "High", ar: "عالي" },
  cli_effort_xhigh: { en: "Extra high", ar: "عالي جدا" },
  cli_effort_max: { en: "Max · slowest", ar: "الاقصى · الابطا" },
  cli_effort_hint: {
    en: "Low answers in about a second. Higher effort lets the model think first: better on hard text, but each dictation waits longer.",
    ar: "المنخفض يرد في حوالي ثانية. الجهد الاعلى يخلي النموذج يفكر اولا: افضل للنص الصعب، لكن كل املاء ينتظر اكثر.",
  },
  cli_models_refresh: { en: "Refresh list", ar: "تحديث القائمة" },
  cli_models_checking: { en: "Checking the CLI…", ar: "جاري فحص الـCLI…" },
  cli_models_failed: {
    en: "Could not read models from the CLI. Showing the basic list.",
    ar: "تعذر قراءة النماذج من الـCLI. نعرض القائمة الاساسية.",
  },
  ai_engine: { en: "AI engine", ar: "محرك الذكاء الاصطناعي" },
  engine_cli: { en: "Local CLI", ar: "CLI محلي" },
  engine_api: { en: "My API key", ar: "مفتاح API الخاص بي" },
  engine_hint: {
    en: "CLI uses the Claude command already on this PC (free). API uses your own key and is billed by the provider.",
    ar: "الـCLI يستخدم أمر claude الموجود على هذا الجهاز (مجاني). API يستخدم مفتاحك الخاص ويُحاسَب من المزوّد.",
  },
  api_provider: { en: "Provider", ar: "المزوّد" },
  api_key: { en: "API key", ar: "مفتاح API" },
  api_key_hint: {
    en: "Stored locally on this device only. Billed by your provider per use.",
    ar: "يُحفظ محلياً على هذا الجهاز فقط. يُحاسَب من مزوّدك لكل استخدام.",
  },
  api_model: { en: "Model", ar: "النموذج" },
  api_base_url: { en: "Base URL", ar: "عنوان URL الأساسي" },
  usage: { en: "Token usage", ar: "استهلاك التوكنز" },
  usage_line: { en: "in / out / calls", ar: "إدخال / إخراج / مكالمات" },
  reset: { en: "Reset", ar: "تصفير" },
  hotkey_mode: { en: "Hotkey mode", ar: "نمط الاختصار" },
  push_to_talk: { en: "Push to talk", ar: "اضغط للتحدث" },
  toggle: { en: "Toggle", ar: "تبديل" },
  hotkey_mode_hint: {
    en: "Push to talk: hold the hotkey while speaking. Toggle: press once to start, press again to stop.",
    ar: "اضغط للتحدث: استمر بالضغط أثناء الكلام. تبديل: اضغط مرة للبدء ومرة أخرى للإيقاف.",
  },
  global_hotkey: { en: "Global hotkey", ar: "اختصار عام" },
  hotkey_hint: {
    en: "Click, then press the keys you want. Works even when this window is not focused.",
    ar: "انقر ثم اضغط المفاتيح التي تريدها. يعمل حتى عندما لا تكون هذه النافذة نشطة.",
  },
  toggle_window_hotkey: { en: "Show / hide window", ar: "إظهار / إخفاء النافذة" },
  toggle_window_hotkey_hint: {
    en: "Global shortcut to flip between the full window and the floating pill.",
    ar: "اختصار عام للتبديل بين النافذة الكاملة والشريط العائم.",
  },
  cancel_hotkey: { en: "Cancel shortcut", ar: "اختصار الإلغاء" },
  cancel_hotkey_hint: {
    en: "Throws away the current take from anywhere, even in pill mode. It only listens while recording or transcribing, so the rest of the time Esc works as usual in other apps. In hold mode, let go of the talk key first.",
    ar: "يلغي التسجيل الحالي من أي مكان، حتى في وضع الشريط العائم. يعمل فقط أثناء التسجيل أو التحويل، وفي باقي الوقت يعمل Esc بشكل طبيعي في البرامج الأخرى. في وضع الضغط المستمر، اترك زر التحدث أولاً.",
  },
  press_shortcut: { en: "Press your shortcut...", ar: "اضغط اختصارك..." },
  click_set_shortcut: { en: "Click to set a shortcut", ar: "انقر لتعيين اختصار" },
  clear: { en: "clear", ar: "مسح" },
  type_into_active: { en: "Type into the active app", ar: "الكتابة في التطبيق النشط" },
  type_into_active_desc: {
    en: "Insert the recognized text where your cursor is, in any app.",
    ar: "إدراج النص المُتعرَّف عليه عند مؤشرك في أي تطبيق.",
  },
  auto_copy: { en: "Copy result to clipboard", ar: "نسخ النتيجة إلى الحافظة" },
  auto_copy_desc: {
    en: "After each result, leave the text on your clipboard so you can paste it anywhere with Ctrl+V.",
    ar: "بعد كل نتيجة، يُبقي النص في الحافظة لتلصقه في أي مكان بـ Ctrl+V.",
  },
  admin_mode: { en: "Type into admin windows", ar: "الكتابة في نوافذ المسؤول" },
  admin_mode_desc: {
    en: "Windows blocks normal apps from typing into elevated windows (Task Manager, installers). Restart EchoFlow as administrator to dictate into those too.",
    ar: "يمنع ويندوز التطبيقات العادية من الكتابة في النوافذ المُرفّعة (مدير المهام، المثبّتات). أعد تشغيل EchoFlow كمسؤول لإملاء النص فيها أيضاً.",
  },
  admin_active: { en: "Running as administrator", ar: "يعمل كمسؤول" },
  restart_as_admin: { en: "Restart as administrator", ar: "إعادة التشغيل كمسؤول" },
  always_admin: { en: "Always run as administrator", ar: "التشغيل دائماً كمسؤول" },
  always_admin_desc: {
    en: "Relaunch elevated on every start so dictation reaches admin windows. Windows shows a UAC prompt at each launch.",
    ar: "إعادة التشغيل بصلاحيات مرتفعة عند كل بدء ليصل الإملاء إلى نوافذ المسؤول. يعرض ويندوز نافذة UAC عند كل تشغيل.",
  },
  save_failed_notice: {
    en: "Your text was delivered, but it could not be saved to history (disk full?).",
    ar: "وصل نصك، لكن ما قدرنا نحفظه في السجل (القرص ممتلئ؟).",
  },
  mic_lost_notice: {
    en: "The microphone stopped responding (unplugged?). What was recorded so far was transcribed.",
    ar: "المايك توقف عن الاستجابة (انفصل؟). تم تحويل اللي تسجل لحد الان الى نص.",
  },
  paste_blocked_notice: {
    en: "Couldn't type where you started. Your text is on the clipboard, paste with Ctrl+V. (Admin windows need Restart as administrator.)",
    ar: "تعذّرت الكتابة حيث بدأت. نصّك في الحافظة، الصقه بـ Ctrl+V. (نوافذ المسؤول تتطلب إعادة التشغيل كمسؤول.)",
  },
  keep_line_breaks: { en: "Keep line breaks", ar: "إبقاء فواصل الأسطر" },
  keep_line_breaks_desc: {
    en: "Off (default): typed as one line, never presses Enter, so terminals, chat boxes and search bars don't submit early. On: keeps newlines for editors and Word.",
    ar: "إيقاف (افتراضي): يُكتب في سطر واحد ولا يضغط Enter، فلا تُرسل الطرفية وصناديق الدردشة وأشرطة البحث مبكراً. تشغيل: يُبقي الأسطر للمحررات وWord.",
  },
  sound_cue: { en: "Sound cue", ar: "تنبيه صوتي" },
  sound_cue_desc: {
    en: "Soft tone when recording starts and stops.",
    ar: "نغمة خفيفة عند بدء التسجيل وإيقافه.",
  },
  sound_style: { en: "Sound", ar: "النغمة" },
  sound_volume: { en: "Volume", ar: "مستوى الصوت" },
  sound_preview: { en: "Preview", ar: "استماع" },
  sound_pack_pip: { en: "Pip", ar: "بيب" },
  sound_pack_pip_updown: { en: "Pip up and down", ar: "بيب صاعد ونازل" },
  mic_style: { en: "Mic style", ar: "شكل الميكروفون" },
  mic_style_orb: { en: "Classic", ar: "كلاسيكي" },
  mic_style_robot: { en: "Aura", ar: "هالة" },
  mic_style_hint: {
    en: "Aura swaps the record button for a living orb that morphs and glows with your voice. Tap it to react.",
    ar: "الهالة تستبدل زر التسجيل بكرة حية تتموّج وتتوهّج مع صوتك. انقر عليها لتتفاعل.",
  },
  pill_style: { en: "Pill style", ar: "شكل الشريط العائم" },
  pill_style_wave: { en: "Wave", ar: "موجة" },
  pill_style_pulse: { en: "Pulse", ar: "نبض" },
  pill_style_dots: { en: "Dots", ar: "نقاط" },
  pill_style_minimal: { en: "Line", ar: "خط" },
  pill_style_hint: {
    en: "How the floating pill shows your voice while recording.",
    ar: "كيف يعرض الشريط العائم صوتك أثناء التسجيل.",
  },
  accent_color: { en: "Accent color", ar: "لون التمييز" },
  accent_color_hint: {
    en: "Recolors the orb, glow, and highlights.",
    ar: "يغيّر لون الكرة والتوهّج والعناصر المميزة.",
  },
  accent_iris: { en: "Iris", ar: "بنفسجي" },
  accent_teal: { en: "Teal", ar: "فيروزي" },
  accent_amber: { en: "Amber", ar: "كهرماني" },
  accent_rose: { en: "Rose", ar: "وردي" },
  accent_emerald: { en: "Emerald", ar: "زمردي" },
  accent_sky: { en: "Sky", ar: "سماوي" },
  accent_crimson: { en: "Crimson", ar: "قرمزي" },
  accent_gold: { en: "Gold", ar: "ذهبي" },
  accent_fuchsia: { en: "Fuchsia", ar: "أرجواني" },
  accent_lime: { en: "Lime", ar: "ليموني" },
  accent_cobalt: { en: "Cobalt", ar: "كوبالت" },
  accent_violet: { en: "Violet", ar: "بنفسجي داكن" },
  accent_sunset: { en: "Sunset", ar: "غروب" },
  accent_ember: { en: "Ember", ar: "جمر" },
  accent_ocean: { en: "Ocean", ar: "محيط" },
  accent_candy: { en: "Candy", ar: "حلوى" },
  accent_lagoon: { en: "Lagoon", ar: "بحيرة" },
  voice_commands: { en: "Voice commands", ar: "أوامر صوتية" },
  voice_commands_desc: {
    en: "In raw mode, say \"new line\", \"period\", \"comma\", \"question mark\" to insert them.",
    ar: "في الوضع الخام، قل \"سطر جديد\"، \"نقطة\"، \"فاصلة\"، \"علامة استفهام\" لإدراجها.",
  },
  noise_suppression: { en: "Noise suppression", ar: "كبح الضوضاء" },
  noise_suppression_desc: {
    en: "Removes steady background noise (fans, traffic, hum) before transcribing. Only for noisy rooms: if your mic already cancels noise, leave it off, because it can cut soft or whispered words.",
    ar: "يزيل الضوضاء الثابتة في الخلفية (مراوح، ضجيج، طنين) قبل التحويل. للأماكن الصاخبة فقط: إذا كان الميكروفون يلغي الضوضاء بنفسه فاتركه مغلقاً، لأنه قد يقطع الكلام الهادئ أو الهمس.",
  },
  app_language: { en: "App language", ar: "لغة التطبيق" },

  // Storage / retention
  storage: { en: "Storage", ar: "التخزين" },
  auto_delete: { en: "Auto-delete old recordings", ar: "حذف التسجيلات القديمة تلقائياً" },
  auto_delete_hint: {
    en: "Keeps storage small. Recordings older than this are removed permanently. This is normal for a dictation app, your text is meant to be used, not archived forever.",
    ar: "يبقي التخزين صغيراً. تُحذف التسجيلات الأقدم من هذه المدة نهائياً. هذا طبيعي لتطبيق إملاء، فنصوصك للاستخدام لا للأرشفة للأبد.",
  },
  retain_1d: { en: "1 day", ar: "يوم واحد" },
  retain_1w: { en: "1 week", ar: "أسبوع" },
  retain_2w: { en: "2 weeks", ar: "أسبوعان" },
  retain_1m: { en: "1 month", ar: "شهر" },
  retain_forever: { en: "Keep all", ar: "الاحتفاظ بالكل" },
  clear_history: { en: "Clear history", ar: "مسح السجل" },
  clear_history_desc: {
    en: "Delete every saved recording and its audio. This cannot be undone.",
    ar: "حذف كل تسجيل محفوظ وملفه الصوتي. لا يمكن التراجع عن هذا.",
  },
  clear_confirm_q: { en: "Delete everything permanently?", ar: "حذف كل شيء نهائياً؟" },
  clear_confirm_yes: { en: "Yes, delete all", ar: "نعم، احذف الكل" },
  history_cleared: { en: "History cleared", ar: "تم مسح السجل" },
  pinned_safe_hint: {
    en: "Kept (pinned) recordings are never auto-deleted.",
    ar: "التسجيلات المحفوظة (المثبّتة) لا تُحذف تلقائياً أبداً.",
  },
  free_memory: { en: "Free memory when idle", ar: "تحرير الذاكرة عند الخمول" },
  free_memory_hint: {
    en: "Unloads the speech model from RAM after this idle time, then reloads it on your next dictation. Keeps the app light.",
    ar: "يُفرّغ نموذج الكلام من الذاكرة بعد مدة الخمول هذه، ثم يعيد تحميله عند الإملاء التالي. يبقي التطبيق خفيفاً.",
  },
  idle_5: { en: "5 min", ar: "5 دقائق" },
  idle_15: { en: "15 min", ar: "15 دقيقة" },
  idle_never: { en: "Never", ar: "أبداً" },

  // Recognition language + diacritics
  language_hint: {
    en: "The language you speak. Clean writing and Vibe engineer always write English or Arabic when you pick it, translating stray words (Vibe engineer keeps technical terms in English). Auto follows whatever you speak.",
    ar: "اللغة التي تتكلم بها. عند اختيار الإنجليزية أو العربية يكتب تحسين الصياغة ووضع Vibe engineer بها دائماً ويترجمان الكلمات الأخرى (وضع Vibe engineer يبقي المصطلحات التقنية بالإنجليزية). التلقائي يتبع ما تتكلم به.",
  },
  restore_diacritics: { en: "Restore accents (café, résumé)", ar: "استعادة العلامات (café، résumé)" },
  restore_diacritics_desc: {
    en: "Put diacritics back on common European loanwords in English output.",
    ar: "يعيد العلامات التشكيلية على الكلمات الأوروبية الدخيلة في المخرجات الإنجليزية.",
  },
  mix_arabic: { en: "I mix Arabic into English", ar: "أخلط العربي مع الإنجليزي" },
  mix_arabic_desc: {
    en: "With English selected, keep the Arabic words you say so Clean writing and Vibe engineer can translate them. Test it with your own voice.",
    ar: "مع اختيار الإنجليزي، يحتفظ بالكلمات العربية التي تقولها حتى يترجمها تحسين الصياغة ووضع Vibe engineer. جرّبه بصوتك.",
  },
  hotkey_plain_warning: {
    en: "Without Ctrl, Alt or Win, this key stops typing in every other app while EchoFlow runs.",
    ar: "بدون Ctrl أو Alt أو Win، هذا الحرف لن يُكتب في أي برنامج آخر ما دام EchoFlow يعمل.",
  },
  pill_on_clipboard: { en: "Press Ctrl+V", ar: "اضغط Ctrl+V" },
  pill_wrong_language: { en: "Wrong language", ar: "لغة مختلفة" },
  pill_typed_raw: { en: "Typed as spoken", ar: "كُتب كما قلته" },
  pill_no_speech: { en: "No speech heard", ar: "لم أسمع كلاماً" },
  pill_failed: { en: "Didn't work", ar: "لم ينجح" },

  // Onboarding walkthrough
  ob_skip: { en: "Skip", ar: "تخطّي" },
  ob_next: { en: "Next", ar: "التالي" },
  ob_back: { en: "Back", ar: "السابق" },
  ob_done: { en: "Get started", ar: "ابدأ الآن" },
  ob_welcome_t: { en: "Welcome to EchoFlow", ar: "مرحباً بك في EchoFlow" },
  ob_welcome_b: {
    en: "Offline voice to text for Windows. Your speech is transcribed locally with Whisper, no cloud, no account, nothing leaves your PC.",
    ar: "تحويل الصوت إلى نص دون اتصال على ويندوز. يُحوَّل كلامك محلياً عبر Whisper، بلا سحابة ولا حساب، ولا شيء يغادر جهازك.",
  },
  ob_ptt_t: { en: "Talk with one key", ar: "تحدّث بضغطة واحدة" },
  ob_ptt_b: {
    en: "Hold your global hotkey (default Ctrl+Shift+Space) anywhere and speak, or press once in Toggle mode. The text types straight into whatever app you're in.",
    ar: "اضغط مطوّلاً اختصارك العام (افتراضياً Ctrl+Shift+Space) في أي مكان وتحدث، أو اضغطه مرة في وضع التبديل. يُكتب النص مباشرة في التطبيق الذي تستخدمه.",
  },
  ob_modes_t: { en: "Four ways to output", ar: "أربع طرق للمخرجات" },
  ob_modes_b: {
    en: "Raw text, Clean writing, Vibe engineer, or Translate to English. Switch from the header or by right-clicking the tray icon.",
    ar: "نص كما هو، أو تحسين الصياغة، أو وضع Vibe engineer، أو الترجمة إلى الإنجليزية. بدّل بينها من الأعلى أو بالنقر بالزر الأيمن على أيقونة الشريط.",
  },
  ob_lang_t: { en: "Languages & accents", ar: "اللغات واللهجات" },
  ob_lang_b: {
    en: "English, Arabic with dialects, and European languages with full diacritics. Auto-detect handles mixed speech.",
    ar: "الإنجليزية، والعربية بلهجاتها، ولغات أوروبية بعلاماتها التشكيلية الكاملة. الكشف التلقائي يتعامل مع الكلام المختلط.",
  },
  ob_hist_t: { en: "History & prompts", ar: "السجل والبرومبتات" },
  ob_hist_b: {
    en: "Every transcript is saved locally and searchable. Pin the ones you want to keep and save good prompts to reuse.",
    ar: "يُحفظ كل نص محلياً وقابل للبحث. ثبّت ما تريد الاحتفاظ به واحفظ البرومبتات الجيدة لإعادة استخدامها.",
  },
  ob_setup_t: { en: "Make it yours", ar: "خصّصه لك" },
  ob_setup_b: {
    en: "Pick a bigger model for higher accuracy, choose your mic and hotkey, and set how long history is kept, all in Settings.",
    ar: "اختر نموذجاً أكبر لدقة أعلى، واختر ميكروفونك واختصارك، وحدّد مدة حفظ السجل، كلها في الإعدادات.",
  },

  cancel: { en: "Cancel", ar: "إلغاء" },
  dismiss: { en: "Dismiss", ar: "اغلاق" },
  save: { en: "Save", ar: "حفظ" },
  hotkey_warn: {
    en: "That shortcut could not be registered (another app may already use it). Pick a different one.",
    ar: "تعذّر تسجيل هذا الاختصار (قد يستخدمه تطبيق آخر). اختر اختصاراً مختلفاً.",
  },
} satisfies Record<string, Entry>;

export type StringKey = keyof typeof STRINGS;

export function translate(lang: Lang, key: StringKey): string {
  return STRINGS[key][lang];
}

const I18nContext = createContext<Lang>("en");

export function I18nProvider({ lang, children }: { lang: Lang; children: ReactNode }) {
  return <I18nContext.Provider value={lang}>{children}</I18nContext.Provider>;
}

/** Returns a bound translator for the current app language. */
export function useT() {
  const lang = useContext(I18nContext);
  const t = (key: StringKey) => translate(lang, key);
  return { t, lang };
}

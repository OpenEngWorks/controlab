//! Native ControLAB UI. Scientific calculations run in the Rust engine;
//! the interface preserves ControLAB’s visual identity using native egui widgets.
#[cfg(target_os = "android")]
pub mod android;
mod apps;
mod backend;
mod icons;
mod kit;
mod model;
mod overlays;
mod page;
mod results;
mod safe_area;
mod scripts;
mod studio;
mod texfmt;
mod theme;
use eframe::egui;
use model::{Module, Schema};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const ORDER: [&str; 6] = [
    "time",
    "routh",
    "lgr",
    "frequency",
    "controllers",
    "state-space",
];

/// Root font size (px) of the previous renderer at the 1920 px captures the metrics come from.
pub const MEASURED_REM: f32 = 16.68;

/// Breakpoints of `styles.css`: phone below 600 px, tablet below 1024 px.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Desktop,
    Tablet,
    Phone,
}

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub mode: Mode,
    /// `(pointer: coarse)`: Android, or `CONTROLAB_TOUCH` for captures.
    pub touch: bool,
    pub css_width: f32,
    pub keyboard_open: bool,
    /// `html { font-size: clamp(15px, 0.4vw + 9px, 18px) * scale }` relative to MEASURED_REM.
    pub rem: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            mode: Mode::Desktop,
            touch: false,
            rem: 1.0,
            css_width: 1920.0,
            keyboard_open: false,
        }
    }
}

impl Layout {
    fn new(css_width: f32, scale: f32, touch: bool) -> Self {
        let mode = if css_width < 600.0 {
            Mode::Phone
        } else if css_width < 1024.0 {
            Mode::Tablet
        } else {
            Mode::Desktop
        };
        let rem = (0.004 * css_width + 9.0).clamp(15.0, 18.0) * scale / MEASURED_REM;
        Self {
            mode,
            touch,
            rem,
            css_width,
            keyboard_open: false,
        }
    }
}

const TOAST_SECONDS: f64 = 2.8;
const MAX_SCRIPT_BYTES: usize = 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Recent {
    name: String,
    #[serde(default)]
    expr: String,
    #[serde(default)]
    nav: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    kind: String,
    timestamp: u64,
}

fn default_auto_check_updates() -> bool {
    true
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Preferences {
    /// Legacy flag from the first native preferences file.
    light: bool,
    /// `light`, `dark` or `system`, as `appearance.js`.
    theme: String,
    scale: u32,
    language: String,
    folder: String,
    recents: Vec<Recent>,
    #[serde(default = "default_auto_check_updates")]
    auto_check_updates: bool,
    last_update_check_unix: u64,
    update_etag: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            light: false,
            theme: String::new(),
            scale: 0,
            language: "pt-BR".into(),
            folder: String::new(),
            recents: Vec::new(),
            auto_check_updates: true,
            last_update_check_unix: 0,
            update_etag: None,
        }
    }
}

#[derive(Default)]
struct Document {
    name: String,
    path: String,
    source: String,
    saved: String,
}
impl Document {
    fn dirty(&self) -> bool {
        self.source != self.saved
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PreviewState {
    Waiting,
    Validating,
    Valid,
    Invalid,
}

pub struct Preview {
    tex: String,
    state: PreviewState,
    error: String,
    /// Expression the last successful preview validated.
    valid_for: String,
    due: Option<f64>,
    in_flight: Option<String>,
}

struct Analysis {
    revision: u64,
    // Snapshot of the submitted parameters, independent of subsequent edits.
    last_request: Option<Value>,
    refreshing_language: bool,
    values: BTreeMap<String, String>,
    result: Value,
    figures: Vec<(String, String, egui::TextureHandle)>,
    pending: bool,
    error: String,
    preview: Preview,
    zoom: f32,
    pan: egui::Vec2,
    response: String,
    /// LGR figure tabs: 0 gráfico, 1 passo a passo, 2 regras.
    view: usize,
    deductions: bool,
    deduction_filter: usize,
    mobile_tab: usize,
}
impl Analysis {
    fn new(module: &Module) -> Self {
        Self {
            revision: 0,
            last_request: None,
            refreshing_language: false,
            values: module.defaults(),
            result: Value::Null,
            figures: vec![],
            pending: false,
            error: String::new(),
            preview: Preview {
                tex: String::new(),
                state: PreviewState::Waiting,
                error: String::new(),
                valid_for: String::new(),
                due: Some(0.0),
                in_flight: None,
            },
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            response: "step".into(),
            view: 0,
            deductions: false,
            deduction_filter: 0,
            mobile_tab: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ToastKind {
    Success,
    Error,
    Info,
}

/// Pending user confirmation before launching an in-app update download/install.
#[derive(Clone)]
pub(crate) enum PendingUpdateInstall {
    DownloadAndInstall(controlab_updater::AvailableUpdate),
    InstallReady {
        update: controlab_updater::AvailableUpdate,
        file_path: std::path::PathBuf,
        integrity: controlab_updater::IntegrityStatus,
        signature: controlab_updater::SignatureStatus,
    },
}

/// Result of an OS file dialog running on a helper thread.
#[cfg_attr(target_os = "android", allow(dead_code))]
enum Picked {
    Open(std::path::PathBuf),
    Save(std::path::PathBuf),
    Folder(std::path::PathBuf),
    Export(std::path::PathBuf, Vec<u8>, &'static str),
}

pub struct Controlab {
    block_editor: Option<blocklab_gui::app::App>,
    block_open: bool,
    block_exit_requested: bool,
    backend: backend::Backend,
    formulas: results::Formulas,
    schema: Schema,
    analyses: BTreeMap<String, Analysis>,
    prefs: Preferences,
    light: bool,
    page: String,
    documents: Vec<Document>,
    active: Option<usize>,
    console: Vec<(String, &'static str)>,
    command: String,
    command_history: Vec<String>,
    history_index: usize,
    workspace: Value,
    files: Value,
    file_search: String,
    folder_input: String,
    history: Vec<String>,
    history_cursor: usize,
    parent: Option<String>,
    script_pending: bool,
    status: String,
    script_plots: Vec<Value>,
    show_figures: bool,
    hide_vars: bool,
    focus_layout: bool,
    settings: bool,
    toast: Option<(String, ToastKind, f64)>,
    picked: Arc<Mutex<Option<Picked>>>,
    pending_save: Option<usize>,
    pending_close: Option<usize>,
    plot_width: f32,
    layout: Layout,
    /// Phone Studio drawers (`studio-show-files` / `studio-show-vars`).
    show_files: bool,
    show_vars: bool,
    started: f64,
    updater: Option<controlab_updater::UpdateService>,
    updater_env: controlab_updater::EnvironmentInfo,
    updater_channel: controlab_updater::Channel,
    updater_state: controlab_updater::UpdaterState,
    updater_cache: controlab_updater::UpdateCheckCache,
    updater_policy: controlab_updater::AuthenticityPolicy,
    pending_update_install: Option<PendingUpdateInstall>,
    confirm: Option<(String, String)>,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    screenshot_requested: bool,
    quit_confirm: bool,
    allow_close: bool,
    now: f64,
    /// System bars, display cutout and soft keyboard, in egui points; zero on desktop.
    safe_area: safe_area::SafeArea,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    insets: safe_area::Tracker,
    /// Zoom factor of the next pass: `set_zoom_factor` only applies at its start.
    zoom: f32,
    /// Command Window banner with the script examples, until it is closed.
    examples_banner: bool,
}

pub fn app(cc: &eframe::CreationContext<'_>) -> Box<dyn eframe::App> {
    Box::new(Controlab::new(cc))
}

fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Controlab {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::fonts(&cc.egui_ctx);
        #[allow(unused_mut)]
        let mut prefs: Preferences = preferences_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if prefs.theme.is_empty() {
            prefs.theme = if prefs.light {
                "light".into()
            } else {
                "system".into()
            };
        }
        #[cfg(target_os = "android")]
        if prefs.folder.is_empty()
            && let Some(p) = android::workspace_dir()
        {
            let _ = std::fs::create_dir_all(&p);
            prefs.folder = p.to_string_lossy().into();
        }
        let schema: Schema = serde_json::from_str(include_str!("../modules.json"))
            .expect("validated module definitions");
        let mut app = Self::with(cc.egui_ctx.clone(), schema, prefs);
        app.apply_theme(&cc.egui_ctx);
        app.send(
            "folder",
            json!({"action":"script_request","operation":"list","path":app.prefs.folder}),
        );
        app.send(
            "state",
            json!({"action":"script_request","operation":"state"}),
        );
        let screenshot_mode = std::env::var_os("CONTROLAB_SCREENSHOT").is_some();
        if !screenshot_mode {
            app.start_updater(&cc.egui_ctx);
        }
        #[cfg(not(target_os = "android"))]
        if std::env::var_os("CONTROLAB_SCREENSHOT").is_some() {
            if let Ok(theme) = std::env::var("CONTROLAB_SCREENSHOT_THEME") {
                app.prefs.theme = theme;
                app.apply_theme(&cc.egui_ctx);
            }
            if let Ok(view) = std::env::var("CONTROLAB_SCREENSHOT_LGR_VIEW") {
                let lgr = app.analyses.get_mut("lgr").unwrap();
                lgr.view = view.parse().unwrap_or(0);
                lgr.deductions = std::env::var_os("CONTROLAB_SCREENSHOT_DEDUCTIONS").is_some();
            }
            if let Ok(drawer) = std::env::var("CONTROLAB_SCREENSHOT_DRAWER") {
                app.show_files = drawer == "files";
                app.show_vars = drawer == "vars";
            }
            app.settings = std::env::var_os("CONTROLAB_SCREENSHOT_SETTINGS").is_some();
            if let Ok(source) = std::env::var("CONTROLAB_SCREENSHOT_SCRIPT") {
                app.new_document();
                let i = app.active.unwrap();
                app.documents[i].source = source;
                app.run_current();
            }
            if std::env::var("CONTROLAB_SCREENSHOT_PAGE").as_deref() == Ok("apps") {
                app.page = "apps".into();
            }
            if let Ok(page) = std::env::var("CONTROLAB_SCREENSHOT_PAGE")
                && app.schema.contains_key(&page)
            {
                app.page = page.clone();
                if let Ok(raw_vals) = std::env::var("CONTROLAB_SCREENSHOT_VALUES")
                    && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_vals)
                    && let Some(analysis) = app.analyses.get_mut(&page)
                {
                    for (k, v) in map {
                        let s = v
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string());
                        analysis.values.insert(k, s);
                    }
                }
                if std::env::var_os("CONTROLAB_SCREENSHOT_EMPTY").is_none() {
                    app.calculate(&page, 1080.0);
                }
            }
            if let Ok(tab) = std::env::var("CONTROLAB_SCREENSHOT_TAB") {
                for a in app.analyses.values_mut() {
                    a.mobile_tab = tab.parse::<usize>().unwrap_or(0).min(2);
                }
            }
        }
        app
    }

    /// State with no I/O started; `new` and the tests build on it.
    fn with(ctx: egui::Context, schema: Schema, mut prefs: Preferences) -> Self {
        prefs.scale = match prefs.scale {
            0 => 100,
            scale => scale.clamp(80, 150),
        };
        if prefs.language != "en" {
            prefs.language = "pt-BR".into();
        }
        Self::apply_language(&ctx, &prefs.language);
        let analyses = schema
            .iter()
            .map(|(id, m)| (id.clone(), Analysis::new(m)))
            .collect();
        let updater_env = controlab_updater::detect_environment();
        let check_cfg = controlab_updater::CheckConfig::production(
            env!("CARGO_PKG_VERSION"),
            updater_env.clone(),
        );
        let updater_channel = check_cfg.channel;
        let updater_policy = check_cfg.authenticity;
        let updater_cache = controlab_updater::UpdateCheckCache {
            etag: prefs.update_etag.clone(),
            checked_at_unix: prefs.last_update_check_unix,
            last_result: None,
        };
        Self {
            block_editor: None,
            block_open: std::env::args().any(|a| a == "--diagram"),
            block_exit_requested: false,
            backend: backend::Backend::new(ctx.clone()),
            formulas: results::Formulas::new(ctx),
            schema,
            analyses,
            light: prefs.theme == "light",
            prefs,
            page: "home".into(),
            documents: vec![],
            active: None,
            console: vec![(
                "Pronto. Digite um comando abaixo, ou crie e abra scripts .m pelo ribbon.".into(),
                "info",
            )],
            command: String::new(),
            command_history: vec![],
            history_index: 0,
            workspace: json!([]),
            files: json!([]),
            file_search: String::new(),
            folder_input: String::new(),
            history: vec![],
            history_cursor: 0,
            parent: None,
            script_pending: false,
            status: "Pronto".into(),
            script_plots: vec![],
            show_figures: false,
            hide_vars: false,
            focus_layout: false,
            settings: false,
            toast: None,
            picked: Arc::new(Mutex::new(None)),
            pending_save: None,
            pending_close: None,
            plot_width: 1080.0,
            layout: Layout::default(),
            show_files: false,
            show_vars: false,
            started: 0.0,
            updater: None,
            updater_env,
            updater_channel,
            updater_state: controlab_updater::UpdaterState::Idle,
            updater_cache,
            updater_policy,
            pending_update_install: None,
            confirm: None,
            screenshot_requested: false,
            quit_confirm: false,
            allow_close: false,
            now: 0.0,
            safe_area: Default::default(),
            insets: Default::default(),
            zoom: 1.0,
            examples_banner: true,
        }
    }

    fn start_updater(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "android")]
        let (env, cache_dir, android_bridge) = (
            android::updater::detect_android_environment(),
            android::cache_dir(),
            Some(android::updater::JniAndroidUpdaterBridge::shared()),
        );
        #[cfg(not(target_os = "android"))]
        let (env, cache_dir, android_bridge) =
            (controlab_updater::detect_environment(), None, None);

        let wake_ctx = ctx.clone();
        let service_cfg = controlab_updater::ServiceConfig::production(
            env!("CARGO_PKG_VERSION"),
            env.clone(),
            cache_dir,
            android_bridge,
            Some(Arc::new(move || wake_ctx.request_repaint())),
        );
        self.updater_env = env;
        self.updater_channel = service_cfg.check.channel;
        self.updater_policy = service_cfg.check.authenticity.clone();
        let service = controlab_updater::UpdateService::start(service_cfg);

        let now = controlab_updater::now_unix_secs();
        if controlab_updater::should_auto_check(
            self.prefs.auto_check_updates,
            self.prefs.last_update_check_unix,
            now,
        ) {
            service.check(Some(self.updater_cache.clone()));
        }
        self.updater = Some(service);
    }

    pub(crate) fn trigger_update_check(&mut self) {
        if let Some(ref updater) = self.updater {
            updater.check(Some(self.updater_cache.clone()));
        } else {
            self.updater_state = controlab_updater::UpdaterState::Checking;
        }
    }

    pub(crate) fn trigger_update_download(
        &mut self,
        update: controlab_updater::AvailableUpdate,
        auto_install: bool,
    ) {
        if auto_install && !self.prepare_update_install() {
            return;
        }
        if let Some(ref updater) = self.updater {
            if auto_install {
                self.updater_state = controlab_updater::UpdaterState::Downloading {
                    total_bytes: update.artifact.as_ref().map_or(0, |a| a.size),
                    update: Box::new(update.clone()),
                    downloaded_bytes: 0,
                    speed_bps: 0,
                    auto_install,
                };
            }
            updater.download(update, auto_install);
        }
    }

    pub(crate) fn trigger_update_install(
        &mut self,
        update: controlab_updater::AvailableUpdate,
        file_path: std::path::PathBuf,
        integrity: controlab_updater::IntegrityStatus,
        signature: controlab_updater::SignatureStatus,
    ) {
        if !self.prepare_update_install() {
            return;
        }
        if let Some(ref updater) = self.updater {
            self.updater_state = controlab_updater::UpdaterState::Installing {
                update: Box::new(update.clone()),
                file_path: file_path.clone(),
                message: "Preparando e iniciando o instalador nativo...".into(),
            };
            updater.install(update, file_path, integrity, signature);
        }
    }

    pub(crate) fn cancel_update(&mut self) {
        if let Some(ref updater) = self.updater {
            updater.cancel();
        }
    }

    pub(crate) fn has_unsaved_work(&self) -> bool {
        self.documents.iter().any(Document::dirty)
            || self
                .block_editor
                .as_ref()
                .is_some_and(blocklab_gui::app::App::is_dirty)
    }

    fn prepare_update_install(&mut self) -> bool {
        if self.has_unsaved_work() {
            self.toast(
                "Salve os scripts e diagramas modificados antes de continuar.",
                ToastKind::Error,
            );
            return false;
        }
        self.save_preferences();
        true
    }

    fn installing_update(&self) -> bool {
        use controlab_updater::UpdaterState;
        matches!(
            self.updater_state,
            UpdaterState::Downloading {
                auto_install: true,
                ..
            } | UpdaterState::Verifying {
                auto_install: true,
                ..
            } | UpdaterState::Installing { .. }
        )
    }

    pub(crate) fn request_restart(&mut self, ctx: &egui::Context) {
        if !self.prepare_update_install() {
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let target = self
                .updater_env
                .appimage_path
                .clone()
                // After an RPM/DEB replacement /proc/self/exe can point to a deleted inode.
                .or_else(|| self.updater_env.current_exe.clone())
                .or_else(|| std::env::current_exe().ok());
            if let Some(exe) = target {
                if let Err(err) = std::process::Command::new(&exe).spawn() {
                    self.toast(
                        format!("Não foi possível reiniciar automaticamente: {err}"),
                        ToastKind::Error,
                    );
                    return;
                }
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        #[cfg(target_os = "android")]
        {
            let _ = ctx;
            self.toast(
                "Feche e abra o ControLAB pelo launcher do Android para carregar a nova versão.",
                ToastKind::Info,
            );
        }
    }

    fn poll_updater(&mut self, ctx: &egui::Context) {
        let events = match &self.updater {
            Some(updater) => updater.poll(),
            None => return,
        };
        for event in events {
            match event {
                controlab_updater::UpdateEvent::StateChanged(next) => {
                    if let controlab_updater::UpdaterState::Available(ref upd) = next
                        && !self.settings
                    {
                        self.toast(
                            format!(
                                "Nova versão do ControLAB disponível: v{} (abra Configurações).",
                                upd.version
                            ),
                            ToastKind::Info,
                        );
                    }
                    let restart = matches!(
                        next,
                        controlab_updater::UpdaterState::Completed {
                            restart_required: true,
                            ..
                        }
                    );
                    self.updater_state = next;
                    if restart {
                        self.request_restart(ctx);
                    }
                }
                controlab_updater::UpdateEvent::CacheUpdated(cache) => {
                    self.prefs.last_update_check_unix = cache.checked_at_unix;
                    self.prefs.update_etag = cache.etag.clone();
                    self.updater_cache = *cache;
                    self.save_preferences();
                }
                controlab_updater::UpdateEvent::RequestAppExit { message } => {
                    self.save_preferences();
                    self.toast(message, ToastKind::Info);
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        self.light = match self.prefs.theme.as_str() {
            "light" => true,
            "dark" => false,
            _ => ctx.system_theme().is_none_or(|t| t == egui::Theme::Light),
        };
        theme::apply(ctx, self.light);
    }

    /// An analysis app is open, rather than Início or the Apps gallery.
    fn in_app(&self) -> bool {
        self.schema.contains_key(&self.page)
    }

    fn palette(&self) -> theme::Palette {
        theme::palette(self.light)
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toast = Some((text.into(), kind, self.now + TOAST_SECONDS));
    }

    fn apply_language(ctx: &egui::Context, language: &str) {
        blocklab_gui::i18n::set_english(ctx, language == "en");
        #[cfg(not(target_os = "android"))]
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(blocklab_gui::i18n::tr(
            ctx,
            "ControLAB - Sistemas de Controle",
        )));
    }

    fn change_language(&mut self, ctx: &egui::Context, language: String) {
        if self.prefs.language == language {
            return;
        }
        Self::apply_language(ctx, &language);
        self.prefs.language = language;
        self.save_preferences();

        // The engine also draws localized labels inside PNG/SVG figures. Regenerate
        // only submitted analyses, never execute a script or submit unsaved edits.
        for id in ORDER {
            let a = self.analyses.get_mut(id).unwrap();
            let Some(request) = a.last_request.clone() else {
                continue;
            };
            if !a.pending && a.result.is_null() && a.error.is_empty() {
                continue;
            }
            a.refreshing_language |= !a.pending;
            a.revision += 1;
            a.pending = true;
            a.figures.clear();
            a.result = Value::Null;
            a.error.clear();
            let tag = format!("{id}@{}", a.revision);
            self.send(&tag, request);
        }
    }

    fn send(&mut self, tag: &str, mut payload: Value) {
        if tag.starts_with("preview:") || tag.contains('@') {
            payload["language"] = json!(self.prefs.language);
        }
        if let Err(error) = self.backend.submit(tag.into(), payload) {
            if tag == "formulas" {
                // Formulas keep their readable text; this is not a calculation failure.
                self.formulas.receive(&Value::Null);
                return;
            }
            if let Some(a) = self
                .analyses
                .get_mut(tag.split_once('@').map_or(tag, |(id, _)| id))
            {
                a.pending = false;
                a.error = error.clone();
            }
            if tag == "script" || tag == "clear" || tag.starts_with("save:") {
                self.script_pending = false;
            }
            self.status = error;
        }
    }

    fn add_recent(&mut self, recent: Recent) {
        self.prefs
            .recents
            .retain(|r| !(r.name == recent.name && r.nav == recent.nav && r.file == recent.file));
        self.prefs.recents.insert(0, recent);
        self.prefs.recents.truncate(30);
    }

    fn expression_field(&self, id: &str) -> &'static str {
        if self.schema[id]
            .fields
            .iter()
            .any(|f| f.name == "plant_expr")
        {
            "plant_expr"
        } else {
            "expr"
        }
    }

    /// Sends the calculation of module `id` with the current form, as `run()` did.
    fn calculate(&mut self, id: &str, plot_width: f32) {
        let module = &self.schema[id];
        let a = &self.analyses[id];
        if a.pending {
            return;
        }
        match module.payload(&a.values, self.light) {
            Ok(mut payload) => {
                payload["response_type"] = json!(a.response);
                if id == "controllers" {
                    payload["verify_requirements"] = json!(true);
                }
                if plot_width > 100.0 {
                    payload["width"] = json!(plot_width.round());
                }
                payload["dpi"] = json!(100);
                let a = self.analyses.get_mut(id).unwrap();
                a.pending = true;
                a.last_request = Some(payload.clone());
                a.refreshing_language = false;
                a.error.clear();
                a.mobile_tab = 1;
                a.revision += 1;
                let tag = format!("{id}@{}", a.revision);
                self.send(&tag, payload);
            }
            Err(e) => {
                self.analyses.get_mut(id).unwrap().error = e.clone();
                self.toast(format!("Erro: {e}"), ToastKind::Error);
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Some((tag, reply)) = self.backend.poll() {
            let reply = reply.unwrap_or_else(|error| json!({"success":false,"error":error}));
            if tag == "formulas" {
                self.formulas.receive(&reply);
                continue;
            }
            let success = reply["success"].as_bool().unwrap_or(false);
            let error = reply["error"]
                .as_str()
                .or(reply["diagnostic"]["message"].as_str())
                .unwrap_or("Falha na operação")
                .to_owned();
            if let Some(id) = tag.strip_prefix("preview:") {
                let field = self.expression_field(id);
                let Some(a) = self.analyses.get_mut(id) else {
                    continue;
                };
                let Some(sent) = a.preview.in_flight.take() else {
                    continue;
                };
                if a.values.get(field).map(|v| v.trim()) != Some(sent.trim()) {
                    continue; // Superseded by a newer edit.
                }
                if success {
                    a.preview.tex = reply["latex_fac"]
                        .as_str()
                        .or(reply["latex_exp"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    a.preview.state = PreviewState::Valid;
                    a.preview.valid_for = sent;
                    a.preview.error.clear();
                } else {
                    a.preview.state = PreviewState::Invalid;
                    a.preview.error = error
                        .split_once(": ")
                        .map_or(error.clone(), |(_, m)| m.to_owned());
                }
                continue;
            }
            if let Some((id, revision)) = tag.split_once('@') {
                if let Ok(revision) = revision.parse::<u64>() {
                    self.finish_calculation(ctx, id, revision, reply, success, error);
                }
                continue;
            }
            self.finish_script(&tag, reply, success, error);
        }
    }

    fn finish_calculation(
        &mut self,
        ctx: &egui::Context,
        tag: &str,
        revision: u64,
        reply: Value,
        success: bool,
        error: String,
    ) {
        if !self
            .analyses
            .get(tag)
            .is_some_and(|a| a.revision == revision && a.pending)
        {
            return;
        }
        let field = self.expression_field(tag);
        let title = self.schema[tag].title.clone();
        let a = self.analyses.get_mut(tag).unwrap();
        a.pending = false;
        let refreshing = std::mem::take(&mut a.refreshing_language);
        if !success {
            a.error = error.clone();
            let message = if tag == "routh" {
                format!("Erro na análise: {error}")
            } else {
                format!("Erro: {error}")
            };
            self.toast(message, ToastKind::Error);
            return;
        }
        a.error.clear();
        a.figures = results::plots(ctx, tag, &reply);
        a.result = reply;
        if refreshing {
            return;
        }
        a.zoom = 1.0;
        a.pan = egui::Vec2::ZERO;
        let expr = a.values.get(field).cloned().unwrap_or_default();
        let requirements_failed = tag == "controllers"
            && a.result["details"]["verification"]["requirements_passed"].as_bool() == Some(false);
        let message = match tag {
            "routh" => "Estabilidade calculada com sucesso!".to_owned(),
            "lgr" => "LGR calculado e traçado com sucesso!".to_owned(),
            "controllers" if requirements_failed => {
                "Controlador calculado, mas especificações obrigatórias não foram atendidas."
                    .to_owned()
            }
            _ if self.prefs.language == "en" => {
                format!("{} complete.", blocklab_gui::i18n::tr(ctx, &title))
            }
            _ => format!("{title} concluída."),
        };
        let name = if expr.is_empty() { title } else { expr.clone() };
        self.add_recent(Recent {
            name,
            expr,
            nav: tag.into(),
            file: String::new(),
            kind: "math".into(),
            timestamp: unix_millis(),
        });
        self.toast(
            message,
            if requirements_failed {
                ToastKind::Error
            } else {
                ToastKind::Success
            },
        );
    }

    fn finish_script(&mut self, tag: &str, reply: Value, success: bool, error: String) {
        match tag {
            "state" => {
                if reply["workspace"].is_array() {
                    self.workspace = reply["workspace"].clone();
                }
            }
            "whos" => {
                let rows: Vec<String> = texfmt::list(&reply["workspace"])
                    .iter()
                    .map(|v| {
                        ["name", "type", "dimensions", "value"]
                            .map(|k| v[k].as_str().unwrap_or(""))
                            .join("\t")
                    })
                    .collect();
                self.log(
                    if rows.is_empty() {
                        "Workspace vazio.".into()
                    } else {
                        rows.join("\n")
                    },
                    "output",
                );
            }
            "run" => {
                if success {
                    let name = reply["name"].as_str().unwrap_or("script.m").to_owned();
                    self.execute(
                        reply["source"].as_str().unwrap_or_default().to_owned(),
                        name,
                    );
                } else {
                    self.log(error, "error");
                }
            }
            "folder" | "cd" | "history" => {
                if !success {
                    if tag == "cd" {
                        self.log(error, "error");
                    }
                    self.status = "Pasta indisponível".into();
                    return;
                }
                self.files = reply["files"].clone();
                self.prefs.folder = reply["folder"].as_str().unwrap_or_default().into();
                self.parent = reply["parent"].as_str().map(str::to_owned);
                self.folder_input = self.prefs.folder.clone();
                if tag != "history"
                    && self.history.get(self.history_cursor) != Some(&self.prefs.folder)
                {
                    if !self.history.is_empty() {
                        self.history.truncate(self.history_cursor + 1);
                    }
                    self.history.push(self.prefs.folder.clone());
                    if self.history.len() > 50 {
                        self.history.remove(0);
                    }
                    self.history_cursor = self.history.len() - 1;
                }
            }
            "read" => {
                if !success {
                    self.log(error.clone(), "error");
                    self.toast(error, ToastKind::Error);
                    return;
                }
                let source = reply["source"].as_str().unwrap_or_default().to_owned();
                let path = reply["path"].as_str().unwrap_or_default().to_owned();
                let name = reply["name"].as_str().unwrap_or("script.m").to_owned();
                if let Some(index) = self.documents.iter().position(|d| d.path == path) {
                    self.active = Some(index);
                } else {
                    self.documents.push(Document {
                        name: name.clone(),
                        path: path.clone(),
                        source: source.clone(),
                        saved: source,
                    });
                    self.active = Some(self.documents.len() - 1);
                }
                self.add_recent(Recent {
                    name: name.clone(),
                    expr: String::new(),
                    nav: String::new(),
                    file: path,
                    kind: "script".into(),
                    timestamp: unix_millis(),
                });
                self.show_figures = false;
                self.page = "home".into();
                self.show_files = false;
                self.status = format!("Aberto: {name}");
            }
            _ if tag.starts_with("save:") => {
                let index = tag["save:".len()..].parse::<usize>().ok();
                self.script_pending = false;
                if success {
                    if let Some(d) = index.and_then(|i| self.documents.get_mut(i)) {
                        // Editing is disabled while saving, so the acknowledged buffer is exact.
                        d.path = reply["path"].as_str().unwrap_or_default().into();
                        d.name = reply["name"].as_str().unwrap_or("script.m").into();
                        d.saved = d.source.clone();
                        let (name, path) = (d.name.clone(), d.path.clone());
                        self.status = format!("Salvo: {name}");
                        self.add_recent(Recent {
                            name,
                            expr: String::new(),
                            nav: String::new(),
                            file: path,
                            kind: "script".into(),
                            timestamp: unix_millis(),
                        });
                    }
                    self.send("folder", json!({"action":"script_request","operation":"list","path":self.prefs.folder}));
                } else if reply["exists"].as_bool() == Some(true) {
                    self.pending_save = index;
                    self.confirm = Some((
                        "Substituir arquivo".into(),
                        format!(
                            "O arquivo {} já existe. Substituir?",
                            reply["path"].as_str().unwrap_or("")
                        ),
                    ));
                } else {
                    self.log(error.clone(), "error");
                    self.toast(error, ToastKind::Error);
                }
            }
            "script" | "clear" => {
                self.script_pending = false;
                if let Some(output) = reply["output"].as_str()
                    && !output.trim().is_empty()
                {
                    self.log(output.trim_end().to_owned(), "output");
                }
                if reply["workspace"].is_array() {
                    self.workspace = reply["workspace"].clone();
                }
                if let Some(plots) = reply["plots"].as_array()
                    && !plots.is_empty()
                {
                    self.script_plots.extend(plots.iter().cloned());
                    let excess = self.script_plots.len().saturating_sub(16);
                    self.script_plots.drain(..excess);
                    self.show_figures = true;
                }
                if let Some(d) = reply["diagnostic"].as_object() {
                    self.log(
                        format!(
                            "Linha {}, coluna {}: {}",
                            d["line"],
                            d["column"],
                            d["message"].as_str().unwrap_or("")
                        ),
                        "error",
                    );
                    self.status = "Erro de execução".into();
                } else if !success {
                    self.log(error, "error");
                    self.status = "Execução indisponível".into();
                } else if tag == "clear" {
                    self.status = "Workspace limpo".into();
                } else {
                    self.status =
                        format!("Concluído em {:.2} s", (self.now - self.started).max(0.0));
                }
            }
            _ => {}
        }
    }

    fn log(&mut self, text: String, kind: &'static str) {
        self.console.push((text, kind));
        let excess = self.console.len().saturating_sub(2000);
        self.console.drain(..excess);
    }

    fn new_document(&mut self) {
        let next = self.documents.len() + 1;
        self.documents.push(Document {
            name: if self.prefs.language == "en" {
                format!("Untitled {next}.m")
            } else {
                format!("Sem título {next}.m")
            },
            ..Default::default()
        });
        self.active = Some(self.documents.len() - 1);
        self.show_figures = false;
        self.page = "home".into();
    }

    fn execute(&mut self, source: String, label: String) {
        if self.script_pending {
            self.log("Aguarde a execução atual terminar.".into(), "error");
            return;
        }
        if source.len() > MAX_SCRIPT_BYTES {
            self.log("Script excede 1 MiB.".into(), "error");
            return;
        }
        self.log(format!(">> {label}"), "cmd");
        self.started = self.now;
        self.script_pending = true;
        self.status = "Executando…".into();
        self.send(
            "script",
            json!({"action":"script_request","operation":"execute","source":source}),
        );
    }

    fn run_current(&mut self) {
        match self.active {
            Some(i) => {
                let (source, name) = (
                    self.documents[i].source.clone(),
                    self.documents[i].name.clone(),
                );
                self.execute(source, name);
            }
            None => self.status = "Abra ou crie um script para executar".into(),
        }
    }

    fn clear_workspace(&mut self) {
        if self.script_pending {
            return;
        }
        self.script_pending = true;
        self.send(
            "clear",
            json!({"action":"script_request","operation":"clear"}),
        );
    }

    /// Console commands the previous Studio handled itself; anything else goes to the engine.
    fn execute_command(&mut self, raw: &str) {
        let command = raw.trim();
        if command.is_empty() {
            return;
        }
        if command == "clc" {
            self.console.clear();
            return;
        }
        let folder = std::path::Path::new(&self.prefs.folder).to_path_buf();
        match command {
            "clear" => self.clear_workspace(),
            "help" | "ajuda" => self.log(
                if self.prefs.language == "en" {
                    HELP_EN
                } else {
                    HELP.trim_end()
                }
                .into(),
                "output",
            ),
            "pwd" => self.log(self.prefs.folder.clone(), "output"),
            "ls" | "dir" => {
                let names: Vec<&str> = texfmt::list(&self.files)
                    .iter()
                    .filter_map(|f| f["name"].as_str())
                    .collect();
                let text = if names.is_empty() {
                    "(pasta vazia)".to_owned()
                } else {
                    names.join("\n")
                };
                self.log(text, "output");
            }
            "whos" => self.send(
                "whos",
                json!({"action":"script_request","operation":"state"}),
            ),
            _ => {
                if let Some(target) = cd_target(command) {
                    let path = folder.join(target).to_string_lossy().into_owned();
                    self.send(
                        "cd",
                        json!({"action":"script_request","operation":"list","path":path}),
                    );
                } else if let Some(file) = run_target(command) {
                    let path = folder.join(file).to_string_lossy().into_owned();
                    self.send(
                        "run",
                        json!({"action":"script_request","operation":"read","path":path}),
                    );
                } else {
                    self.execute(command.to_owned(), command.to_owned());
                }
            }
        }
    }

    fn save_document(&mut self) {
        if self.script_pending {
            return;
        }
        let Some(i) = self.active else { return };
        if self.documents[i].source.len() > MAX_SCRIPT_BYTES {
            self.log("Script excede 1 MiB.".into(), "error");
            return;
        }
        let path = self.documents[i].path.clone();
        if path.is_empty() {
            let name = if self.documents[i].name.starts_with("Sem título") {
                "script.m".to_owned()
            } else {
                self.documents[i].name.clone()
            };
            self.pending_save = Some(i);
            self.pick(Some(name), "save");
        } else {
            // The document already owns this file: save in place, as the previous Studio did.
            self.write_document(i, path, true);
        }
    }

    fn write_document(&mut self, index: usize, path: String, overwrite: bool) {
        self.script_pending = true;
        self.send(&format!("save:{index}"), json!({"action":"script_request","operation":"save","path":path,"source":self.documents[index].source,"overwrite":overwrite}));
    }

    fn pick(&mut self, name: Option<String>, kind: &'static str) {
        self.pick_export(name, kind, Vec::new());
    }

    /// Opens an OS dialog on a helper thread; the choice is applied on a later frame.
    #[allow(unused_variables)]
    fn pick_export(&mut self, name: Option<String>, kind: &'static str, bytes: Vec<u8>) {
        #[cfg(not(target_os = "android"))]
        {
            let slot = self.picked.clone();
            let folder = self.prefs.folder.clone();
            let english = self.prefs.language == "en";
            std::thread::spawn(move || {
                let dialog = rfd::FileDialog::new().set_directory(&folder);
                let choice = match kind {
                    "open" => dialog
                        .add_filter(
                            if english {
                                "MATLAB script"
                            } else {
                                "Script MATLAB"
                            },
                            &["m"],
                        )
                        .pick_file()
                        .map(Picked::Open),
                    "save" => dialog
                        .add_filter(
                            if english {
                                "MATLAB script"
                            } else {
                                "Script MATLAB"
                            },
                            &["m"],
                        )
                        .set_file_name(name.unwrap_or_default())
                        .save_file()
                        .map(|p| {
                            let m = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m"));
                            Picked::Save(if m { p } else { p.with_extension("m") })
                        }),
                    "folder" => dialog.pick_folder().map(Picked::Folder),
                    format => {
                        let svg = format == "svg";
                        let (label, ext) = if svg {
                            (
                                if english {
                                    "SVG vector plot"
                                } else {
                                    "Gráfico Vetorial SVG"
                                },
                                "svg",
                            )
                        } else {
                            (if english { "PNG image" } else { "Imagem PNG" }, "png")
                        };
                        dialog
                            .add_filter(label, &[ext])
                            .set_file_name(name.unwrap_or_default())
                            .save_file()
                            .map(|p| Picked::Export(p, bytes, if svg { "svg" } else { "png" }))
                    }
                };
                if let Some(choice) = choice {
                    *slot.lock().unwrap() = Some(choice);
                }
            });
        }
    }

    fn apply_picked(&mut self) {
        let Some(choice) = self.picked.lock().unwrap().take() else {
            return;
        };
        match choice {
            Picked::Open(path) => self.send(
                "read",
                json!({"action":"script_request","operation":"read","path":path}),
            ),
            Picked::Folder(path) => self.send(
                "folder",
                json!({"action":"script_request","operation":"list","path":path}),
            ),
            Picked::Save(path) => {
                if let Some(i) = self.pending_save.take()
                    && i < self.documents.len()
                {
                    // The OS dialog already confirmed any replacement.
                    self.write_document(i, path.to_string_lossy().into_owned(), true);
                }
            }
            Picked::Export(path, bytes, format) => match std::fs::write(&path, bytes) {
                Ok(()) => self.toast(
                    if format == "svg" {
                        "Gráfico Vetorial SVG salvo com sucesso!"
                    } else {
                        "Imagem PNG salva com sucesso!"
                    },
                    ToastKind::Success,
                ),
                Err(e) => self.toast(format!("Erro ao salvar: {e}"), ToastKind::Error),
            },
        }
    }

    fn figure_bytes(&self, id: &str, svg: bool) -> Option<Vec<u8>> {
        let a = &self.analyses[id];
        let r = &a.result;
        let plot = &r["plots"][&a.response];
        if svg {
            return plot["svg"]
                .as_str()
                .or(r["svg"].as_str())
                .or(r["plot_svg"].as_str())
                .map(|s| s.as_bytes().to_vec());
        }
        let png = plot["image"]
            .as_str()
            .or(r["image"].as_str())
            .or(r["plot_image"].as_str())?;
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(png.strip_prefix("data:image/png;base64,").unwrap_or(png))
            .ok()
    }

    /// Exports the active figure of module `id` through the OS save dialog.
    fn export_figure(&mut self, id: &str, format: &'static str) {
        if let Some(bytes) = self.figure_bytes(id, format == "svg") {
            let name = format!(
                "{}.{format}",
                self.schema[id].filename.as_deref().unwrap_or(id)
            );
            self.pick_export(Some(name), format, bytes);
        }
    }

    fn copy_figure(&mut self, ctx: &egui::Context, id: &str) {
        let image = self.figure_bytes(id, false).and_then(|bytes| {
            let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
            Some(egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            ))
        });
        if let Some(image) = image {
            ctx.copy_image(image);
            self.toast(
                "Gráfico copiado para a Área de Transferência!",
                ToastKind::Success,
            );
        }
    }

    /// Debounced previews: instant formatting while typing, scientific engine validation after a pause.
    fn schedule_previews(&mut self) {
        let ids: Vec<String> = self.analyses.keys().cloned().collect();
        for id in ids {
            if id == "routh" {
                // The Routh preview is typeset locally, without engine validation.
                self.analyses.get_mut(&id).unwrap().preview.due = None;
                continue;
            }
            let field = self.expression_field(&id);
            let a = self.analyses.get_mut(&id).unwrap();
            let Some(due) = a.preview.due else { continue };
            if due > self.now || a.preview.in_flight.is_some() {
                continue;
            }
            a.preview.due = None;
            let raw = a
                .values
                .get(field)
                .map(|v| v.trim().to_owned())
                .unwrap_or_default();
            if raw.is_empty() || raw == a.preview.valid_for {
                continue;
            }
            a.preview.in_flight = Some(raw.clone());
            self.send(
                &format!("preview:{id}"),
                json!({"action":"preview","mode":"expr","expr":raw}),
            );
        }
    }

    fn save_preferences(&self) {
        if cfg!(test) || std::env::var_os("CONTROLAB_SCREENSHOT").is_some() {
            return;
        }
        if let Some(p) = preferences_path() {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(bytes) = serde_json::to_vec(&self.prefs) {
                let _ = std::fs::write(p, bytes);
            }
        }
    }

    /// One frame of the whole interface; tests drive it with synthetic input.
    fn frame(&mut self, ui: &mut egui::Ui) {
        let safe = ui.ctx().content_rect();
        let outer = ui.max_rect();
        if safe.min.distance(outer.min) > 0.1 || safe.max.distance(outer.max) > 0.1 {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            child.set_clip_rect(safe);
            self.frame_contents(&mut child);
            ui.advance_cursor_after_rect(safe);
            self.system_bars(ui, outer, safe);
        } else {
            self.frame_contents(ui);
        }
    }

    /// Backgrounds under the system bars, cutout and keyboard continue the panels at each edge;
    /// everything else stays inside `safe`.
    fn system_bars(&mut self, ui: &egui::Ui, outer: egui::Rect, safe: egui::Rect) {
        let p = self.palette();
        let home = !self.in_app();
        let bottom = if self.layout.mode == Mode::Phone {
            kit::bottom_nav_colors(&p).0
        } else if home {
            p.bg
        } else {
            p.surface
        };
        let side = if home { p.bg } else { p.surface };
        // Tablet pages and the Studio start with the module rail.
        let left = if self.layout.mode == Mode::Tablet {
            p.surface
        } else {
            side
        };
        let pos = egui::pos2;
        for (min, max, color) in [
            (outer.min, pos(outer.max.x, safe.min.y), p.shell),
            (pos(outer.min.x, safe.max.y), outer.max, bottom),
            (
                pos(outer.min.x, safe.min.y),
                pos(safe.min.x, safe.max.y),
                left,
            ),
            (
                pos(safe.max.x, safe.min.y),
                pos(outer.max.x, safe.max.y),
                side,
            ),
        ] {
            let strip = egui::Rect::from_min_max(min, max);
            if strip.is_positive() {
                ui.painter().rect_filled(strip, 0, color);
            }
        }
        #[cfg(target_os = "android")]
        self.insets.bar_icons(p.shell, bottom);
    }

    fn frame_contents(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.now = ctx.input(|i| i.time);
        // Media queries use CSS px, which do not change with the egui zoom.
        let zoom = ctx.zoom_factor();
        // Context::viewport_rect rounds to GUI units; use the unrounded input dimensions
        // so a 600/1024 px window does not slip below its CSS breakpoint at non-unit zoom.
        let css_width = (ctx.input(|i| i.viewport_rect().width()) * zoom * 100.0).round() / 100.0;
        let touch = cfg!(target_os = "android")
            || ctx.input(|i| i.has_touch_screen())
            || std::env::var_os("CONTROLAB_TOUCH").is_some();
        self.layout = Layout::new(css_width, self.prefs.scale as f32 / 100.0, touch);
        self.layout.keyboard_open = touch && (ctx.text_edit_focused() || self.safe_area.ime > 0.0);
        kit::set_layout(&ctx, self.layout);
        // One zoom for the entire context, including overlays and the diagram viewport.
        let target = self.layout.rem;
        self.zoom = target;
        if (zoom - target).abs() > 0.001 {
            ctx.set_zoom_factor(target);
            ctx.request_repaint();
        }
        let p = self.palette();

        let title = match self.page.as_str() {
            "home" => "Início",
            "apps" => "Apps",
            id => apps::title(id).unwrap_or("Apps"),
        };
        egui::Panel::top("shell")
            .exact_size(46.0)
            .frame(egui::Frame::NONE)
            // The active tab continues into the page below without a dividing line.
            .show_separator_line(false)
            .show(ui, |ui| {
                let desktop = self.layout.mode == Mode::Desktop;
                match kit::top_bar(ui, &p, &self.page, title, desktop) {
                    Some(kit::ShellAction::Navigate(id)) => self.page = id.into(),
                    Some(kit::ShellAction::Settings) => self.settings = true,
                    None => {}
                }
            });
        if self.layout.mode == Mode::Phone && !self.layout.keyboard_open {
            // `.sci-bottom-nav`: module navigation of the phone layout.
            let page = self.page.clone();
            egui::Panel::bottom("bottom-nav")
                .exact_size(3.5 * MEASURED_REM)
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    if let Some(id) = kit::bottom_nav(ui, &p, &page) {
                        self.page = id.into();
                    }
                });
        }
        match self.page.as_str() {
            "home" => self.studio(ui),
            "apps" => self.apps_page(ui),
            _ => self.module_page(ui),
        }
        self.overlays(&ctx);
    }
}

impl eframe::App for Controlab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.prefs.theme == "system" {
            let light = ctx.system_theme().is_none_or(|t| t == egui::Theme::Light);
            if light != self.light {
                self.apply_theme(&ctx);
            }
        }
        self.poll(&ctx);
        self.poll_updater(&ctx);
        // An external installer may close the app at any time after confirmation.
        // Keep the progress and cancellation controls accessible, but pause editors.
        let installing = self.installing_update();
        if installing {
            self.settings = true;
            ui.disable();
        } else {
            self.apply_picked();
        }
        self.now = ctx.input(|i| i.time);
        self.schedule_previews();
        if !installing
            && self.in_app()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
        {
            let page = self.page.clone();
            self.calculate(&page, 1080.0);
        }
        if self.page == "home" && !self.settings && self.confirm.is_none() {
            if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
                self.run_current();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
                self.save_document();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::N)) {
                self.new_document();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
                self.pick(None, "open");
            }
        }
        #[cfg(not(target_os = "android"))]
        self.frame(ui);
        #[cfg(target_os = "android")]
        if !self.block_open {
            self.frame(ui);
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && let Some(editor) = self.block_editor.as_mut().filter(|e| e.is_dirty())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            editor.pending = Some(blocklab_gui::file_actions::Pending::Close);
            self.block_exit_requested = true;
            ctx.request_repaint();
        }
        if self.block_open && !installing {
            let editor = self.block_editor.get_or_insert_with(|| {
                let mut app = blocklab_gui::app::App::new(
                    &ctx,
                    blocklab_gui::app::startup_diagram(),
                    None,
                    blocklab_core::format::Mode::Symbolic,
                );
                app.show_home();
                if let Some(path) = diagram_preferences_path() {
                    app.prefs = blocklab_gui::prefs::Prefs::load(&path);
                    app.prefs_path = Some(path);
                }
                let args: Vec<String> = std::env::args().collect();
                if let Some(path) = args
                    .iter()
                    .position(|a| a == "--diagram")
                    .and_then(|i| args.get(i + 1))
                {
                    match blocklab_gui::files::load(std::path::Path::new(path)) {
                        Ok(diagram) => app.reset(diagram, Some(path.into())),
                        Err(error) => app.error = Some(error),
                    }
                }
                app
            });
            #[cfg(target_os = "android")]
            let closed = {
                editor.safe_area = blocklab_gui::safe_area::SafeArea {
                    top: self.safe_area.top,
                    bottom: self.safe_area.bottom.max(self.safe_area.ime),
                    left: self.safe_area.left,
                    right: self.safe_area.right,
                };
                eframe::App::ui(editor, ui, _frame);
                let surface = blocklab_gui::theme::tokens(ui.visuals()).surface;
                self.insets.bar_icons(surface, surface);
                editor.allow_close
            };
            #[cfg(not(target_os = "android"))]
            let closed = {
                let mut closed = false;
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of("block-diagram"),
                    egui::ViewportBuilder::default()
                        .with_title(blocklab_gui::i18n::tr(
                            &ctx,
                            "controLAB — Diagrama de Blocos",
                        ))
                        .with_inner_size([1100.0, 760.0]),
                    |ctx, _| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            eframe::App::ui(editor, ui, _frame);
                        });
                        closed = editor.allow_close
                            || ctx.input(|i| i.viewport().close_requested())
                                && (!editor.is_dirty() || editor.allow_close);
                    },
                );
                closed
            };
            if !closed && self.block_exit_requested && editor.pending.is_none() {
                self.block_exit_requested = false;
            }
            if closed {
                self.block_open = false;
                self.block_editor = None;
                self.apply_theme(&ctx);
                if self.block_exit_requested {
                    self.block_exit_requested = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if let Some(payload) = self.formulas.next_request() {
            self.send("formulas", payload);
        }
        if self.toast.is_some()
            || self.updater_state.is_busy()
            || self.analyses.values().any(|a| a.preview.due.is_some())
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && !self.block_exit_requested
            && self.documents.iter().any(Document::dirty)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_confirm = true;
        }
        #[cfg(not(target_os = "android"))]
        if let Ok(path) = std::env::var("CONTROLAB_SCREENSHOT") {
            let settled =
                self.analyses.values().all(|a| {
                    !a.pending && a.preview.in_flight.is_none() && a.preview.due.is_none()
                }) && !self.formulas.busy();
            if !self.screenshot_requested {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            if !self.screenshot_requested && settled && self.now > 1.5 {
                self.toast = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                self.screenshot_requested = true;
            }
            for event in ctx.input(|i| i.events.clone()) {
                if let egui::Event::Screenshot { image, .. } = event {
                    let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                    if let Err(e) = image::save_buffer(
                        &path,
                        &bytes,
                        image.size[0] as u32,
                        image.size[1] as u32,
                        image::ColorType::Rgba8,
                    ) {
                        eprintln!("{e}");
                    }
                    // A captured script is never saved; do not ask to discard it.
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
    #[cfg_attr(not(target_os = "android"), allow(unused_variables))]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "android")]
        {
            self.safe_area = self.insets.hook(ctx, raw_input, self.zoom);
        }
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_preferences();
    }
}

const HELP_EN: &str = "ControLAB · .m scripts
F5 to run · Ctrl+S to save · Ctrl+O to open · Ctrl+N for a new script
Example: A=[1 2;3 4]; disp(A*A)
Plots: x=0:0.1:6; plot(x,sin(x))
Control: G=tf([1],[1 2 1]); step(G)
Command Window: clear, clc, whos, pwd, ls, cd <folder>, run('file.m')
The interpreter supports a subset of MATLAB. User-defined functions and control flow are unavailable.";

const HELP: &str = "Scripts .m · ControLAB\n\
F5: executar · Ctrl+S: salvar · Ctrl+O: abrir · Ctrl+N: novo script\n\
Exemplo: A=[1 2;3 4]; disp(A*A)\n\
Gráficos: x=0:0.1:6; plot(x,sin(x))\n\
Controle: G=tf([1],[1 2 1]); step(G)\n\
Command Window: clear, clc, whos, pwd, ls, cd <pasta>, run('arquivo.m')\n\
O interpretador suporta um subconjunto de MATLAB; funções de usuário e controle de fluxo ainda não estão disponíveis.\n";

/// `cd <pasta>`: the folder may be absolute or relative to the current one.
fn cd_target(command: &str) -> Option<&str> {
    let rest = command.strip_prefix("cd")?;
    rest.starts_with(char::is_whitespace)
        .then(|| rest.trim())
        .filter(|target| !target.is_empty())
}

/// `run('arquivo.m')`, optionally followed by `;`.
fn run_target(command: &str) -> Option<&str> {
    let call = command.strip_suffix(';').unwrap_or(command).trim_end();
    let name = call
        .strip_prefix("run(")?
        .strip_suffix(')')?
        .trim()
        .strip_prefix('\'')?
        .strip_suffix('\'')?;
    (!name.is_empty() && !name.contains('\'')).then_some(name)
}

fn preferences_path() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "android")]
    {
        android::config_dir().map(|p| p.join("preferences.json"))
    }
    #[cfg(not(target_os = "android"))]
    {
        dirs::config_dir().map(|p| p.join("controlab-native/preferences.json"))
    }
}

fn diagram_preferences_path() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "android")]
    {
        android::config_dir().map(|p| p.join("diagrams/preferences.txt"))
    }
    #[cfg(not(target_os = "android"))]
    {
        dirs::config_dir().map(|p| p.join("controlab-native/diagrams/preferences.txt"))
    }
}

#[cfg(test)]
mod ui_tests;

//! «Правка кода»: the board firmware (`../firmware`, D2 1887ВЕ7Т) edited in the
//! studio or in an editor of your choice, built with its CMake presets and
//! flashed one of two ways:
//! - Code Master (the usual way): the studio builds `dds_fw.hex`, shows it,
//!   copies it to a folder (flash drive, share) or starts your Code Master command;
//! - Atmel-ICE (for tests): avrdude writes the flash and reads it back to compare.
//!
//! Desktop only: the web UI cannot run compilers or a programmer.

use crate::app::{Shared, Tone};
use crate::editor::{self, EditorKind};
use crate::firmware::{self as fw, Job, JobKind, Preset, Route};
use crate::theme::Pal;
use crate::widgets as w;
use eframe::egui::{self, Color32, Key, RichText};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// (hex path, its mtime) → (sum, stored word, stored == sum).
type CsSeen = (PathBuf, Option<SystemTime>, Result<(u16, u16, bool), String>);

pub struct CodeState {
    pub root: Option<PathBuf>,
    pub preset: Preset,
    pub route: Route,
    pub editor: EditorKind,
    pub editor_cmd: String,
    /// Code Master project file, opened with the desktop shortcut (Windows).
    pub cm_project: String,
    /// Folder the built .hex is copied to after a good build (Code Master route).
    pub export_dir: String,
    pub autobuild: bool,
    /// ROM checksum (TL7 scheme) into dds_fw.hex and dds_fw_csReal.bin after every build.
    pub cs: bool,
    /// Rare case: a fixed checksum (`dds_fw_cs.bin`), hex text; empty = none.
    pub cs_target: String,
    /// (hex path, its mtime) → what its end holds.
    cs_seen: Option<CsSeen>,
    files: Vec<PathBuf>,
    filter: String,
    open: Option<PathBuf>,
    text: String,
    saved: String,
    disk: Option<SystemTime>,
    goto: Option<u32>,
    cursor_line: u32,
    job: Option<Job>,
    pending_build: bool,
    watch: HashMap<PathBuf, SystemTime>,
    watch_at: Option<Instant>,
    settings_open: bool,
    tools: Option<(bool, bool, bool)>,
}

impl Default for CodeState {
    fn default() -> Self {
        CodeState {
            root: fw::default_root(),
            preset: Preset::Debug,
            route: Route::CodeMaster,
            editor: EditorKind::Auto,
            editor_cmd: String::new(),
            cm_project: String::new(),
            export_dir: String::new(),
            autobuild: false,
            cs: true,
            cs_target: String::new(),
            cs_seen: None,
            files: vec![],
            filter: String::new(),
            open: None,
            text: String::new(),
            saved: String::new(),
            disk: None,
            goto: None,
            cursor_line: 1,
            job: None,
            pending_build: false,
            watch: HashMap::new(),
            watch_at: None,
            settings_open: false,
            tools: None,
        }
    }
}

impl CodeState {
    /// Settings from the app storage (`fw` key, JSON).
    pub fn load(s: Option<String>) -> Self {
        let mut st = CodeState::default();
        let Some(v) = s.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return st };
        let get = |k: &str| v[k].as_str().unwrap_or("").to_string();
        if let Some(r) = v["root"].as_str().map(PathBuf::from).filter(|p| fw::is_firmware(p)) {
            st.root = Some(r);
        }
        st.preset = if get("preset") == "release" { Preset::Release } else { Preset::Debug };
        st.route = Route::from_id(&get("route"));
        st.editor = EditorKind::from_id(&get("editor"));
        st.editor_cmd = get("editor_cmd");
        st.cm_project = get("cm_project");
        st.export_dir = get("export_dir");
        st.autobuild = v["autobuild"].as_bool().unwrap_or(false);
        st.cs = v["cs"].as_bool().unwrap_or(true);
        st.cs_target = get("cs_target");
        st
    }

    pub fn to_json(&self) -> String {
        json!({
            "root": self.root.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "preset": if self.preset == Preset::Release { "release" } else { "debug" },
            "route": self.route.id(),
            "editor": self.editor.id(),
            "editor_cmd": self.editor_cmd,
            "cm_project": self.cm_project,
            "export_dir": self.export_dir,
            "autobuild": self.autobuild,
            "cs": self.cs,
            "cs_target": self.cs_target,
        })
        .to_string()
    }

    /// Screenshot tour: show a source file open in the editor.
    pub fn demo(&mut self) {
        if self.open.is_none() {
            if let Some(r) = self.root.clone() {
                let _ = self.open_file(r.join("src/main.c"), Some(1));
            }
        }
    }

    /// The fixed checksum for `dds_fw_cs.bin`, if one is set.
    fn target(&self) -> Option<u16> {
        u16::from_str_radix(self.cs_target.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
    }

    fn dirty(&self) -> bool {
        self.open.is_some() && self.text != self.saved
    }

    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.running())
    }

    fn start(&mut self, ctx: &egui::Context, kind: JobKind) -> Option<(Tone, String)> {
        let Some(root) = self.root.clone() else {
            return Some((Tone::Err, "Не выбрана папка прошивки".into()));
        };
        if self.busy() {
            return Some((Tone::Info, "Дождитесь окончания текущей задачи".into()));
        }
        self.job = Some(Job::start(root, kind, self.preset, self.cs, self.target(), ctx.clone()));
        self.pending_build = false;
        None
    }

    fn open_file(&mut self, path: PathBuf, line: Option<u32>) -> Result<(), String> {
        if self.open.as_ref() != Some(&path) {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            self.text = text.replace("\r\n", "\n");
            self.saved = self.text.clone();
            self.disk = fw::mtime(&path);
            self.open = Some(path);
        }
        self.goto = line.or(Some(1));
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        let Some(p) = self.open.clone() else { return Ok(()) };
        // keep CRLF files CRLF
        let crlf = std::fs::read(&p).map(|b| b.windows(2).any(|w| w == b"\r\n")).unwrap_or(false);
        let out = if crlf { self.text.replace('\n', "\r\n") } else { self.text.clone() };
        std::fs::write(&p, out).map_err(|e| format!("{}: {e}", p.display()))?;
        self.saved = self.text.clone();
        self.disk = fw::mtime(&p);
        if let Some(t) = self.disk {
            self.watch.insert(p, t);
        }
        Ok(())
    }

    fn resolved_editor(&self) -> Option<editor::Editor> {
        editor::resolve(self.editor, &self.editor_cmd)
    }

    fn external(&self, path: &Path, line: u32) -> Result<(), String> {
        match self.resolved_editor() {
            Some(e) => e.open(path, line),
            None => Err("Редактор не найден — выберите его в настройках ниже".into()),
        }
    }

    /// Every frame, from the shell: finish jobs, watch files, start pending builds.
    /// Returns a toast for the shell to show.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<(Tone, String)> {
        let mut toast = None;
        if let Some(j) = self.job.as_mut() {
            if j.finished.is_none() {
                if let Some(out) = j.outcome() {
                    j.finished = Some(Instant::now());
                    let lines = j.text();
                    let kind = j.kind;
                    toast = Some(match out {
                        Err(e) => (Tone::Err, format!("{}: {}", kind.title(), e)),
                        Ok(()) => (Tone::Ok, self.after_ok(kind, &lines)),
                    });
                }
            }
        }
        let now = Instant::now();
        if self.watch_at.is_none_or(|t| now - t > Duration::from_millis(1000)) {
            self.watch_at = Some(now);
            self.refresh_files();
            // reload the open file if it changed on disk and was not edited here
            if let Some(p) = self.open.clone() {
                let m = fw::mtime(&p);
                if m != self.disk && !self.dirty() {
                    if let Ok(t) = std::fs::read_to_string(&p) {
                        self.text = t.replace("\r\n", "\n");
                        self.saved = self.text.clone();
                    }
                    self.disk = m;
                }
            }
        }
        if self.autobuild {
            ctx.request_repaint_after(Duration::from_millis(1000));
        }
        if self.pending_build && !self.busy() && self.root.is_some() {
            if let Some(t) = self.start(ctx, JobKind::Build) {
                toast = Some(t);
            }
        }
        toast
    }

    fn after_ok(&mut self, kind: JobKind, lines: &[String]) -> String {
        let root = self.root.clone().unwrap_or_default();
        let hex = fw::hex_path(&root, self.preset);
        match kind {
            JobKind::Build if self.route == Route::CodeMaster && !self.export_dir.trim().is_empty() => {
                match export(&hex, self.export_dir.trim()) {
                    Ok(names) => format!("Собрано, в {} скопированы {}", self.export_dir.trim(), names.join(", ")),
                    Err(e) => format!("Собрано, но копия не удалась: {e}"),
                }
            }
            JobKind::Build => format!("Собрано: {}", hex.display()),
            JobKind::BuildFlash if fw::flash_verified(lines) => {
                "Прошито через Atmel-ICE, flash сверена с dds_fw.hex".into()
            }
            JobKind::BuildFlash => "Прошито через Atmel-ICE (строку сверки avrdude в выводе не нашёл)".into(),
            JobKind::Verify if fw::flash_verified(lines) => "Flash совпадает с dds_fw.hex".into(),
            k => format!("{}: готово", k.title()),
        }
    }

    fn refresh_files(&mut self) {
        let Some(root) = self.root.clone() else {
            self.files.clear();
            return;
        };
        self.files = fw::tree(&root);
        if !self.autobuild {
            self.watch.clear();
            return;
        }
        let mut changed = false;
        for f in self.files.iter().filter(|f| f.starts_with("src") || f.ends_with("CMakeLists.txt")) {
            let p = root.join(f);
            if let Some(m) = fw::mtime(&p) {
                match self.watch.insert(p, m) {
                    Some(old) if old != m => changed = true,
                    _ => {}
                }
            }
        }
        // saved in another editor (a save here starts the build itself)
        if changed {
            self.pending_build = true;
        }
    }
}

fn line_start(text: &str, line: u32) -> usize {
    if line <= 1 {
        return 0;
    }
    let mut n = 1;
    for (i, c) in text.chars().enumerate() {
        if c == '\n' {
            n += 1;
            if n == line {
                return i + 1;
            }
        }
    }
    text.chars().count()
}

fn line_of(text: &str, char_idx: usize) -> u32 {
    1 + text.chars().take(char_idx).filter(|c| *c == '\n').count() as u32
}

fn file_manager() -> &'static str {
    if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(windows) {
        "Проводнике"
    } else {
        "файловом менеджере"
    }
}

fn primary_label(route: Route) -> &'static str {
    match route {
        Route::AtmelIce => "⚡ Собрать и прошить",
        Route::CodeMaster => "⚡ Собрать для Code Master",
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut CodeState) {
    let p = sh.pal;
    let ctx = ui.ctx().clone();
    let mut toast: Option<(Tone, String)> = None;
    let busy = st.busy();

    // ⌘/Ctrl+S saves, ⌘/Ctrl+B builds, ⌘/Ctrl+Shift+B builds and flashes
    let (save_key, build_key, build_key2) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::COMMAND, Key::S),
            i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::B),
            i.consume_key(egui::Modifiers::COMMAND, Key::B),
        )
    });

    let primary_kind = if st.route == Route::AtmelIce { JobKind::BuildFlash } else { JobKind::Build };
    let mut start: Option<JobKind> = None;
    if build_key {
        start = Some(primary_kind);
    } else if build_key2 {
        start = Some(JobKind::Build);
    }
    if save_key {
        toast = do_save(st);
    }

    let tip = match st.route {
        Route::AtmelIce => "Сохранить, собрать, записать через Atmel-ICE и сверить flash с dds_fw.hex (⌘/Ctrl+Shift+B)",
        Route::CodeMaster => "Сохранить и собрать dds_fw.hex для прошивки в Code Master (⌘/Ctrl+Shift+B)",
    };
    w::page_header(
        ui,
        &p,
        "✎",
        "Правка кода",
        "Прошивка контроллера D2 (1887ВЕ7Т): правка, сборка, прошивка через Code Master или Atmel-ICE",
        |ui| {
            if busy {
                if w::button(ui, &p, "■ Стоп", w::Btn::Danger).clicked() {
                    if let Some(j) = &st.job {
                        j.stop();
                    }
                }
                ui.add(egui::Spinner::new().size(16.0).color(p.accent));
            } else {
                if w::button_en(ui, &p, primary_label(st.route), w::Btn::Primary, st.root.is_some())
                    .on_hover_text(tip)
                    .clicked()
                {
                    start = Some(primary_kind);
                }
                if w::button_en(ui, &p, "Собрать", w::Btn::Subtle, st.root.is_some())
                    .on_hover_text("Сохранить и собрать (⌘/Ctrl+B)")
                    .clicked()
                {
                    start = Some(JobKind::Build);
                }
            }
        },
    );

    toolbar(ui, &p, st);
    ui.add_space(8.0);

    let Some(root) = st.root.clone() else {
        w::hint(ui, &p, p.warn, |ui| {
            ui.label("Папка прошивки не найдена. Укажите папку firmware репозитория DDS (в ней CMakePresets.json и src/main.c).");
            if w::button(ui, &p, "Выбрать папку прошивки…", w::Btn::Primary).clicked() {
                pick_root(st, &mut toast);
            }
        });
        if let Some(t) = toast {
            sh.toast(t.0, t.1);
        }
        return;
    };

    // main area: tree | editor, then log + result
    let total_h = ui.available_height().max(420.0);
    let log_h = (total_h * 0.34).clamp(170.0, 320.0);
    let top_h = total_h - log_h - 12.0;
    ui.horizontal_top(|ui| {
        let tree_w = 250.0;
        ui.allocate_ui_with_layout(egui::vec2(tree_w, top_h), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(egui::vec2(tree_w, top_h));
            files_panel(ui, &p, st, &root, &mut toast);
        });
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), top_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(egui::vec2(ui.available_width(), top_h));
                editor_panel(ui, &p, st, &mut start, &mut toast);
            },
        );
    });
    ui.add_space(10.0);
    ui.horizontal_top(|ui| {
        let side_w = 360.0_f32.min(ui.available_width() * 0.4);
        let log_w = ui.available_width() - side_w - 10.0;
        ui.allocate_ui_with_layout(egui::vec2(log_w, log_h), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(egui::vec2(log_w, log_h));
            log_panel(ui, &p, st, &root, &mut toast);
        });
        ui.allocate_ui_with_layout(egui::vec2(side_w, log_h), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(egui::vec2(side_w, log_h));
            egui::ScrollArea::vertical().id_salt("fw-side").show(ui, |ui| {
                result_panel(ui, &p, st, &root, &mut start, &mut toast);
            });
        });
    });

    if let Some(k) = start {
        if st.dirty() {
            if let Some(t) = do_save(st) {
                toast = Some(t);
            }
        }
        if let Some(t) = st.start(&ctx, k) {
            toast = Some(t);
        }
    }
    if let Some(t) = toast {
        sh.toast(t.0, t.1);
    }
}

fn do_save(st: &mut CodeState) -> Option<(Tone, String)> {
    if !st.dirty() {
        return None;
    }
    match st.save() {
        Err(e) => Some((Tone::Err, e)),
        Ok(()) => {
            if st.autobuild {
                st.pending_build = true;
            }
            let name = st.open.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            Some((Tone::Ok, format!("Сохранено: {}", name.unwrap_or_default())))
        }
    }
}

/// Windows: the desktop shortcut found (or not) and «Открыть проект в Code Master».
fn codemaster_row(ui: &mut egui::Ui, p: &Pal, st: &mut CodeState, toast: &mut Option<(Tone, String)>) {
    let lnk = fw::find_codemaster();
    match &lnk {
        Some(l) => {
            let name = l.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(RichText::new(format!("Ярлык: {name}")).size(11.5).color(p.muted))
                .on_hover_text(l.to_string_lossy());
        }
        None => {
            ui.label(RichText::new("Ярлык Code Master на рабочем столе не найден").size(11.5).color(p.warn));
        }
    }
    let project = Some(st.cm_project.trim()).filter(|s| !s.is_empty()).map(PathBuf::from);
    let tip = match &project {
        Some(p) => format!("Запустить ярлык с проектом {}", p.display()),
        None => "Проект не выбран (настройки ниже): откроется Code Master без проекта".into(),
    };
    if ui
        .add_enabled(lnk.is_some(), w::small(p, "Открыть проект в Code Master", w::Btn::Subtle))
        .on_hover_text(tip)
        .clicked()
    {
        if let Some(l) = &lnk {
            *toast = Some(match fw::open_codemaster(l, project.as_deref()) {
                Ok(()) => (Tone::Info, "Code Master запускается".into()),
                Err(e) => (Tone::Err, e),
            });
        }
    }
}

/// Any .hex (e.g. from Code Master) → `<name>.bin`, `<name>_csReal.bin` (and `_cs.bin`) next to it;
/// the .hex itself is left as it is.
fn cs_files(src: &Path, target: Option<u16>) -> (Tone, String) {
    match crate::romsum::convert(src, target, false) {
        Err(e) => (Tone::Err, format!("{}: {e}", src.display())),
        Ok(w) => {
            let names: Vec<String> =
                w.files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
            (Tone::Ok, format!("КС {:04X} → {}", w.sum, names.join(", ")))
        }
    }
}

/// Copy dds_fw.hex and the .bin files with the checksum that exist into `dir`.
fn export(hex: &Path, dir: &str) -> Result<Vec<String>, String> {
    let mut names = vec![];
    for f in [hex.to_path_buf(), hex.with_file_name("dds_fw_csReal.bin"), hex.with_file_name("dds_fw_cs.bin")] {
        if !f.is_file() {
            continue;
        }
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dst = Path::new(dir).join(&name);
        std::fs::copy(&f, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        names.push(name);
    }
    Ok(names)
}

fn pick_root(st: &mut CodeState, toast: &mut Option<(Tone, String)>) {
    if let Some(d) = rfd::FileDialog::new().set_title("Папка прошивки DDS (firmware)").pick_folder() {
        if fw::is_firmware(&d) {
            st.root = Some(d);
            st.open = None;
            st.watch.clear();
            st.refresh_files();
        } else {
            *toast = Some((Tone::Err, format!("{}: нет CMakePresets.json и src/main.c", d.display())));
        }
    }
}

fn toolbar(ui: &mut egui::Ui, p: &Pal, st: &mut CodeState) {
    let (cmake, gcc, avrdude) =
        *st.tools.get_or_insert_with(|| (fw::have_tool("cmake"), fw::have_tool("avr-gcc"), fw::have_tool("avrdude")));
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Сборка").size(12.0).color(p.muted));
        if let Some(v) = w::segmented(ui, p, st.preset, &[(Preset::Debug, "Debug"), (Preset::Release, "Release")]) {
            st.preset = v;
        }
        ui.label(RichText::new(st.preset.label()).size(11.0).color(p.muted));
        ui.add_space(10.0);
        ui.label(RichText::new("Прошивка").size(12.0).color(p.muted));
        if let Some(v) =
            w::segmented(ui, p, st.route, &[(Route::CodeMaster, "Code Master"), (Route::AtmelIce, "Atmel-ICE (тест)")])
        {
            st.route = v;
        }
        ui.add_space(10.0);
        w::toggle(ui, p, &mut st.autobuild)
            .on_hover_text("Собирать после каждого сохранения — здесь или во внешнем редакторе");
        ui.label(RichText::new("Автосборка").size(12.0).color(p.fg2));
        ui.add_space(10.0);
        let badge = |ui: &mut egui::Ui, name: &str, ok: bool, why: &str| {
            let r = w::badge(ui, p, name, if ok { p.ok } else { p.err });
            r.on_hover_text(if ok {
                format!("{name}: найден")
            } else {
                format!("{name} не найден. {why}")
            });
        };
        badge(ui, "cmake", cmake, "brew install cmake ninja");
        badge(ui, "avr-gcc", gcc, "brew install osx-cross/avr/avr-gcc@14 (см. START.md)");
        if st.route == Route::AtmelIce {
            badge(ui, "avrdude", avrdude, "brew install avrdude (нужна версия 7.1+)");
        }
        if w::icon_button(ui, p, "⟳", false).on_hover_text("Проверить инструменты ещё раз").clicked()
        {
            st.tools = None;
        }
    });
}

fn files_panel(ui: &mut egui::Ui, p: &Pal, st: &mut CodeState, root: &Path, toast: &mut Option<(Tone, String)>) {
    w::card_frame(p).inner_margin(8).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text("🔍 файл…").desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let q = st.filter.trim().to_lowercase();
        let ed_label = st.resolved_editor().map(|e| e.kind.label()).unwrap_or("редакторе");
        let mut open: Option<PathBuf> = None;
        let mut ext: Option<PathBuf> = None;
        egui::ScrollArea::vertical().id_salt("fw-tree").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let mut dir: Option<PathBuf> = None;
            for f in st.files.iter().filter(|f| q.is_empty() || f.to_string_lossy().to_lowercase().contains(&q)) {
                let parent = f.parent().map(Path::to_path_buf).unwrap_or_default();
                if dir.as_ref() != Some(&parent) {
                    let name = if parent.as_os_str().is_empty() {
                        "firmware".into()
                    } else {
                        parent.to_string_lossy().into_owned()
                    };
                    ui.add_space(3.0);
                    ui.label(RichText::new(format!("📁 {name}")).size(11.0).color(p.muted));
                    dir = Some(parent);
                }
                let full = root.join(f);
                let on = st.open.as_ref() == Some(&full);
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let label = if on && st.dirty() { format!("   ● {name}") } else { format!("   {name}") };
                let r = ui.selectable_label(on, RichText::new(label).monospace().size(12.0));
                if r.clicked() {
                    open = Some(full.clone());
                }
                r.context_menu(|ui| {
                    if ui.button("Открыть в студии").clicked() {
                        open = Some(full.clone());
                        ui.close();
                    }
                    if ui.button(format!("Открыть в {ed_label}")).clicked() {
                        ext = Some(full.clone());
                        ui.close();
                    }
                    if ui.button(format!("Показать в {}", file_manager())).clicked() {
                        if let Err(e) = fw::reveal(&full) {
                            *toast = Some((Tone::Err, e));
                        }
                        ui.close();
                    }
                    if ui.button("Копировать путь").clicked() {
                        ui.ctx().copy_text(full.to_string_lossy().into_owned());
                        ui.close();
                    }
                });
            }
        });
        if let Some(f) = open {
            if st.dirty() && st.open.as_ref() != Some(&f) {
                if let Some(t) = do_save(st) {
                    *toast = Some(t);
                }
            }
            if let Err(e) = st.open_file(f, None) {
                *toast = Some((Tone::Err, e));
            }
        }
        if let Some(f) = ext {
            if let Err(e) = st.external(&f, 1) {
                *toast = Some((Tone::Err, e));
            }
        }
    });
}

fn editor_panel(
    ui: &mut egui::Ui,
    p: &Pal,
    st: &mut CodeState,
    start: &mut Option<JobKind>,
    toast: &mut Option<(Tone, String)>,
) {
    w::card_frame(p).inner_margin(8).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        let Some(path) = st.open.clone() else {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Выберите файл слева — правьте здесь или во внешнем редакторе.").color(p.muted));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Правая кнопка мыши — меню файла. ⌘/Ctrl+S — сохранить, ⌘/Ctrl+B — собрать.")
                        .size(11.5)
                        .color(p.muted),
                );
            });
            return;
        };
        let root = st.root.clone().unwrap_or_default();
        let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().into_owned();
        let ed = st.resolved_editor();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&rel).monospace().strong().size(12.5));
            if st.dirty() {
                w::badge(ui, p, "не сохранено", p.warn);
            }
            ui.label(RichText::new(format!("строка {}", st.cursor_line)).size(11.0).color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = format!("↗ {}", ed.as_ref().map(|e| e.kind.label()).unwrap_or("Редактор"));
                let tip = if ed.as_ref().is_some_and(|e| e.jumps_to_line()) {
                    "Открыть эту строку во внешнем редакторе"
                } else {
                    "Открыть файл во внешнем редакторе (этот редактор не умеет переходить на строку)"
                };
                if ui.add(w::small(p, &label, w::Btn::Subtle)).on_hover_text(tip).clicked() {
                    if let Err(e) = st.external(&path, st.cursor_line) {
                        *toast = Some((Tone::Err, e));
                    }
                }
                if ui.add_enabled(st.dirty(), w::small(p, "💾 Сохранить", w::Btn::Subtle)).clicked() {
                    *toast = do_save(st);
                }
            });
        });
        ui.add_space(4.0);
        let font = egui::FontId::monospace(12.5);
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let n_lines = st.text.lines().count().max(1) + usize::from(st.text.ends_with('\n'));
        let id = egui::Id::new(("fw-editor", &path));
        let goto = st.goto.take();
        if let Some(line) = goto {
            {
                let mut s = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                let c = egui::text::CCursor::new(line_start(&st.text, line));
                s.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                s.store(ui.ctx(), id);
            }
        }
        let mut sa = egui::ScrollArea::both().id_salt(("fw-editor-scroll", &path)).auto_shrink(false);
        if let Some(line) = goto {
            sa = sa.vertical_scroll_offset(((line as f32 - 6.0).max(0.0)) * row_h);
        }
        sa.show(ui, |ui| {
            ui.horizontal_top(|ui| {
                // gutter: numbers painted at the galley's own rows, so they never drift
                let (gutter, _) = ui.allocate_exact_size(egui::vec2(44.0, 1.0), egui::Sense::hover());
                let out = egui::TextEdit::multiline(&mut st.text)
                    .id(id)
                    .font(font.clone())
                    .code_editor()
                    .lock_focus(true)
                    .frame(false)
                    .desired_rows(n_lines)
                    .desired_width(ui.available_width().max(700.0))
                    .show(ui);
                let painter = ui.painter();
                let mut n = 1;
                let mut new_line = true;
                for row in &out.galley.rows {
                    if new_line {
                        let y = out.galley_pos.y + row.pos.y;
                        painter.text(
                            egui::pos2(gutter.right() - 8.0, y),
                            egui::Align2::RIGHT_TOP,
                            n.to_string(),
                            font.clone(),
                            p.muted,
                        );
                        n += 1;
                    }
                    new_line = row.row.ends_with_newline;
                }
                if let Some(r) = out.cursor_range {
                    st.cursor_line = line_of(&st.text, r.primary.index);
                }
                if goto.is_some() {
                    out.response.request_focus();
                }
                out.response.context_menu(|ui| {
                    if ui.add_enabled(st.text != st.saved, egui::Button::new("💾 Сохранить   ⌘/Ctrl+S")).clicked()
                    {
                        *toast = do_save(st);
                        ui.close();
                    }
                    let ed_label = ed.as_ref().map(|e| e.kind.label()).unwrap_or("редакторе");
                    if ui.button(format!("Открыть строку {} в {ed_label}", st.cursor_line)).clicked() {
                        if let Err(e) = st.external(&path, st.cursor_line) {
                            *toast = Some((Tone::Err, e));
                        }
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Собрать   ⌘/Ctrl+B").clicked() {
                        *start = Some(JobKind::Build);
                        ui.close();
                    }
                    if ui.button(primary_label(st.route)).clicked() {
                        *start = Some(if st.route == Route::AtmelIce { JobKind::BuildFlash } else { JobKind::Build });
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(format!("Показать в {}", file_manager())).clicked() {
                        let _ = fw::reveal(&path);
                        ui.close();
                    }
                    if ui.button("Копировать путь и строку").clicked() {
                        ui.ctx().copy_text(format!("{}:{}", path.display(), st.cursor_line));
                        ui.close();
                    }
                });
            });
        });
    });
}

fn line_color(p: &Pal, l: &str) -> Color32 {
    let lower = l.to_lowercase();
    if l.starts_with('✖') || lower.contains("error") || lower.contains("mismatch") {
        p.err
    } else if lower.contains("warning") {
        p.warn
    } else if l.starts_with('▶') {
        p.accent
    } else if l.starts_with('✔') || lower.contains("verified") {
        p.ok
    } else {
        p.fg2
    }
}

fn log_panel(ui: &mut egui::Ui, p: &Pal, st: &mut CodeState, root: &Path, toast: &mut Option<(Tone, String)>) {
    w::card_frame(p).inner_margin(8).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        let lines = st.job.as_ref().map(|j| j.text()).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Вывод сборки").strong().size(12.5));
            if let Some(j) = &st.job {
                let secs = j.finished.unwrap_or_else(Instant::now).duration_since(j.started).as_secs_f32();
                let (t, c) = match j.outcome() {
                    None => (format!("{} · {}… {:.0} с", j.kind.title(), j.preset.name(), secs), p.accent),
                    Some(Ok(())) => (format!("{} · {} · готово за {:.1} с", j.kind.title(), j.preset.name(), secs), p.ok),
                    Some(Err(_)) => (format!("{} · {} · ошибка", j.kind.title(), j.preset.name()), p.err),
                };
                ui.label(RichText::new(t).size(11.5).color(c));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !lines.is_empty() && ui.add(w::small(p, "Копировать", w::Btn::Ghost)).clicked() {
                    ui.ctx().copy_text(lines.join("\n"));
                }
            });
        });
        ui.separator();
        if lines.is_empty() {
            ui.label(
                RichText::new("Здесь появится вывод cmake, avr-gcc и avrdude. Ошибку компилятора можно щёлкнуть — откроется строка.")
                    .size(11.5)
                    .color(p.muted),
            );
            return;
        }
        let mut goto: Option<(PathBuf, u32)> = None;
        egui::ScrollArea::both().id_salt("fw-log").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            let from = lines.len().saturating_sub(1500);
            for l in &lines[from..] {
                let c = line_color(p, l);
                let text = RichText::new(l).monospace().size(11.5).color(c);
                if let Some((f, n, _)) = fw::diagnostic(root, l) {
                    let r = ui.add(egui::Label::new(text.underline()).sense(egui::Sense::click()));
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Открыть строку").clicked() {
                        goto = Some((f, n));
                    }
                } else {
                    ui.label(text);
                }
            }
        });
        if let Some((f, n)) = goto {
            if st.dirty() && st.open.as_ref() != Some(&f) {
                *toast = do_save(st);
            }
            if let Err(e) = st.open_file(f, Some(n)) {
                *toast = Some((Tone::Err, e));
            } else {
                st.goto = Some(n);
            }
        }
    });
}

fn result_panel(
    ui: &mut egui::Ui,
    p: &Pal,
    st: &mut CodeState,
    root: &Path,
    start: &mut Option<JobKind>,
    toast: &mut Option<(Tone, String)>,
) {
    let busy = st.busy();
    let hex = fw::hex_path(root, st.preset);
    let hex_t = fw::mtime(&hex);
    let elf_t = fw::mtime(&fw::elf_path(root, st.preset));
    w::card(ui, p, "Прошивка", "", |ui| {
        match hex_t {
            None => {
                ui.label(
                    RichText::new(format!("dds_fw.hex ({}) ещё не собран", st.preset.name())).size(12.0).color(p.muted),
                );
            }
            Some(t) => {
                let age = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
                let ago = if age < 90 {
                    format!("{age} с назад")
                } else if age < 5400 {
                    format!("{} мин назад", age / 60)
                } else {
                    format!("{} ч назад", age / 3600)
                };
                ui.label(RichText::new(format!("dds_fw.hex · {} · {ago}", st.preset.name())).monospace().size(12.0));
                let fresh = st.cs_seen.as_ref().is_some_and(|c| c.0 == hex && c.1 == hex_t);
                if !fresh {
                    let c = std::fs::read_to_string(&hex)
                        .map_err(|e| e.to_string())
                        .and_then(|t| crate::romsum::parse(&t))
                        .map(|im| (im.sum(), im.stored(), im.ok()));
                    st.cs_seen = Some((hex.clone(), hex_t, c));
                }
                match st.cs_seen.as_ref().map(|c| &c.2) {
                    Some(Ok((sum, _, true))) => {
                        ui.label(RichText::new(format!("✔ КС {sum:04X} в конце ПЗУ (0x1FFFE)")).size(12.0).color(p.ok))
                            .on_hover_text(
                                "Как в PriborTL7: сумма 16-битных слов (старший байт первым) с 0x00000 по 0x1FFFD, \
                                 пустое = FF, записана в последнее слово flash. Обычно прошивают dds_fw_csReal.bin.",
                            );
                    }
                    Some(Ok((sum, _, false))) => {
                        ui.label(RichText::new(format!("КС в конце нет (сумма {sum:04X})")).size(12.0).color(p.warn));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("КС: {e}")).size(12.0).color(p.err));
                    }
                    None => {}
                }
                let newer = fw::newest_source(root, &st.files).zip(elf_t).is_some_and(|(s, e)| s > e);
                if newer || st.dirty() {
                    w::badge(ui, p, "исходники новее прошивки", p.warn);
                }
            }
        }
        if let Some(j) = &st.job {
            let m = fw::memory_usage(&j.text());
            if !m.is_empty() {
                ui.add_space(4.0);
                for (region, used, size, pct) in m {
                    w::kv(ui, p, &region, &format!("{used} из {size} · {pct}"));
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    hex_t.is_some(),
                    w::small(p, format!("Показать в {}", file_manager()).as_str(), w::Btn::Subtle),
                )
                .clicked()
            {
                if let Err(e) = fw::reveal(&hex) {
                    *toast = Some((Tone::Err, e));
                }
            }
            if ui.add_enabled(hex_t.is_some(), w::small(p, "Копировать путь", w::Btn::Subtle)).clicked() {
                ui.ctx().copy_text(hex.to_string_lossy().into_owned());
            }
        });
        ui.add_space(6.0);
        match st.route {
            Route::CodeMaster => {
                ui.label(RichText::new("Code Master").strong().size(12.0));
                ui.add(
                    egui::Label::new(
                        RichText::new(if cfg!(windows) {
                            "Студия собирает dds_fw.hex и dds_fw_csReal.bin с КС; «Открыть проект в Code Master» запускает его ярлыком с рабочего стола, прошиваете там как обычно."
                        } else {
                            "Code Master работает только на Windows. Студия собирает dds_fw.hex и dds_fw_csReal.bin с КС и копирует их в папку из настроек (флешка или общая папка с Windows-машиной); прошиваете оттуда в Code Master."
                        })
                            .size(11.5)
                            .color(p.muted),
                    )
                    .wrap(),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            hex_t.is_some() && !st.export_dir.trim().is_empty(),
                            w::small(p, "Копировать в папку", w::Btn::Subtle),
                        )
                        .on_hover_text(if st.export_dir.trim().is_empty() {
                            "Папка не задана — настройки ниже".to_string()
                        } else {
                            st.export_dir.clone()
                        })
                        .clicked()
                    {
                        *toast = Some(match export(&hex, st.export_dir.trim()) {
                            Ok(names) => (Tone::Ok, format!("Скопировано: {}", names.join(", "))),
                            Err(e) => (Tone::Err, e),
                        });
                    }
                });
                if cfg!(windows) {
                    codemaster_row(ui, p, st, toast);
                }
            }
            Route::AtmelIce => {
                ui.label(RichText::new("Atmel-ICE (avrdude)").strong().size(12.0));
                ui.add(
                    egui::Label::new(
                        RichText::new("Запись без стирания, затем avrdude читает flash и сверяет с dds_fw.hex. Atmel-ICE на X3 (JTAG) плату не питает — подайте своё питание. Фьюзы студия не пишет: для них задачи FW в VS Code.")
                            .size(11.5)
                            .color(p.muted),
                    )
                    .wrap(),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy, w::small(p, "Проверить связь", w::Btn::Subtle))
                        .on_hover_text("avrdude -v: напряжение цели и сигнатура 1E 97 02")
                        .clicked()
                    {
                        *start = Some(JobKind::Probe);
                    }
                    if ui
                        .add_enabled(!busy && hex_t.is_some(), w::small(p, "Сверить flash", w::Btn::Subtle))
                        .on_hover_text("Прочитать flash и сравнить с dds_fw.hex, без записи")
                        .clicked()
                    {
                        *start = Some(JobKind::Verify);
                    }
                    if ui
                        .add_enabled(!busy, w::small(p, "Резервная копия", w::Btn::Subtle))
                        .on_hover_text("flash, EEPROM, фьюзы, lock и калибровка → firmware/backup")
                        .clicked()
                    {
                        *start = Some(JobKind::Backup);
                    }
                });
            }
        }
        ui.add_space(6.0);
        if ui
            .add(w::small(p, "КС для другого .hex…", w::Btn::Subtle))
            .on_hover_text("Например, .hex из Code Master: рядом появятся <имя>.bin и <имя>_csReal.bin (и _cs.bin, если задана целевая КС)")
            .clicked()
        {
            if let Some(src) = rfd::FileDialog::new().add_filter("Intel HEX", &["hex", "ihx"]).pick_file() {
                *toast = Some(cs_files(&src, st.target()));
            }
        }
        if ui
            .add_enabled(!busy, w::small(p, "Тесты на ПК", w::Btn::Ghost))
            .on_hover_text("cmake host-tests + ctest: логика прошивки без платы")
            .clicked()
        {
            *start = Some(JobKind::Tests);
        }
    });
    ui.add_space(8.0);
    let open = st.settings_open;
    let r = ui.add(
        egui::Button::new(RichText::new(if open { "▾ Настройки" } else { "▸ Настройки" }).size(12.0)).frame(false),
    );
    if r.clicked() {
        st.settings_open = !open;
    }
    if !st.settings_open {
        return;
    }
    w::card(ui, p, "", "", |ui| {
        ui.label(RichText::new("Внешний редактор").size(11.5).color(p.muted));
        let opts: Vec<(EditorKind, String)> = EditorKind::ALL
            .iter()
            .map(|k| {
                let found = matches!(k, EditorKind::Auto | EditorKind::Custom) || editor::find(*k).is_some();
                (*k, if found { k.label().to_string() } else { format!("{} (не найден)", k.label()) })
            })
            .collect();
        if let Some(k) = w::select(ui, "fw-editor-kind", &st.editor, &opts, 220.0) {
            st.editor = k;
        }
        if st.editor == EditorKind::Custom {
            ui.add(
                egui::TextEdit::singleline(&mut st.editor_cmd)
                    .hint_text("code -g {file}:{line}")
                    .desired_width(f32::INFINITY),
            );
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            w::toggle(ui, p, &mut st.cs);
            ui.label(RichText::new("КС ПЗУ в конец прошивки после сборки").size(12.0).color(p.fg2));
        });
        ui.label(RichText::new("Целевая КС для dds_fw_cs.bin — только в крайних случаях").size(11.5).color(p.muted));
        ui.add(
            egui::TextEdit::singleline(&mut st.cs_target).hint_text("пусто — не делать _cs.bin").desired_width(120.0),
        );
        if !st.cs_target.trim().is_empty() && st.target().is_none() {
            ui.label(RichText::new("нужно 4 hex-цифры, например C494").size(11.0).color(p.err));
        }
        // Code Master runs only on Windows
        if cfg!(windows) {
            ui.add_space(6.0);
            ui.label(RichText::new("Рабочая область Code Master (.iww)").size(11.5).color(p.muted));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut st.cm_project)
                        .hint_text("не выбран — откроется Code Master без проекта")
                        .desired_width(ui.available_width() - 40.0),
                );
                if ui.add(w::small(p, "…", w::Btn::Subtle)).clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .set_title("Рабочая область Code Master (.iww)")
                        .add_filter("Code Master", &["iww", "ipp"])
                        .pick_file()
                    {
                        st.cm_project = f.to_string_lossy().into_owned();
                    }
                }
            });
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Папка для копии dds_fw.hex и _csReal.bin после сборки").size(11.5).color(p.muted));
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut st.export_dir)
                    .hint_text("не копировать")
                    .desired_width(ui.available_width() - 40.0),
            );
            if ui.add(w::small(p, "…", w::Btn::Subtle)).clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    st.export_dir = d.to_string_lossy().into_owned();
                }
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Папка прошивки").size(11.5).color(p.muted));
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(root.to_string_lossy()).monospace().size(11.0)).truncate());
        });
        if ui.add(w::small(p, "Выбрать другую…", w::Btn::Subtle)).clicked() {
            pick_root(st, toast);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_helpers() {
        let t = "a\nbb\nccc\n";
        assert_eq!(line_start(t, 1), 0);
        assert_eq!(line_start(t, 2), 2);
        assert_eq!(line_start(t, 3), 5);
        assert_eq!(line_of(t, 0), 1);
        assert_eq!(line_of(t, 3), 2);
        assert_eq!(line_of(t, 5), 3);
    }

    #[test]
    fn settings_round_trip() {
        let st = CodeState {
            preset: Preset::Release,
            route: Route::AtmelIce,
            editor: EditorKind::Zed,
            cm_project: r"C:\P\dds.prj".into(),
            autobuild: true,
            ..Default::default()
        };
        let back = CodeState::load(Some(st.to_json()));
        assert_eq!(back.preset, Preset::Release);
        assert_eq!(back.route, Route::AtmelIce);
        assert_eq!(back.editor, EditorKind::Zed);
        assert_eq!(back.cm_project, r"C:\P\dds.prj");
        assert!(back.autobuild);
    }

    #[test]
    fn finds_firmware_in_repo() {
        let r = fw::default_root().expect("firmware next to the studio");
        assert!(fw::tree(&r).iter().any(|f| f.ends_with("src/main.c")));
    }
}

//! Board firmware (`../firmware`, controller D2 1887ВЕ7Т) seen from the studio:
//! where the project is, which files it has, and the build / flash commands.
//!
//! Commands run the firmware's own CMake presets, so the studio builds exactly
//! what VS Code tasks and the command line build:
//! - build: `cmake --preset avr-debug|avr-release` (once) and `cmake --build --preset …`;
//! - Atmel-ICE: the CMake targets `flash` (avrdude writes without erasing and reads
//!   the flash back to compare it with `dds_fw.hex`), `verify`, `probe`, `backup`;
//! - Code Master: the studio only builds `dds_fw.hex` (and can copy it to a folder,
//!   e.g. a flash drive or a share for the Windows machine); flashing is done there.
//!
//! A job runs its steps one after another on its own thread; its output lines go
//! to a shared buffer the view reads each frame.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

/// Build configuration = CMake preset of the firmware.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Preset {
    #[default]
    Debug,
    Release,
}

impl Preset {
    pub fn name(self) -> &'static str {
        match self {
            Preset::Debug => "avr-debug",
            Preset::Release => "avr-release",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Preset::Debug => "Debug (лог UART, JTAG)",
            Preset::Release => "Release (серийная)",
        }
    }
}

/// How the built firmware gets into the board.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Route {
    /// The usual way: the studio builds `dds_fw.hex`, Code Master flashes it.
    #[default]
    CodeMaster,
    /// For tests: avrdude + Atmel-ICE straight from the studio.
    AtmelIce,
}

impl Route {
    pub fn id(self) -> &'static str {
        match self {
            Route::CodeMaster => "codemaster",
            Route::AtmelIce => "atmelice",
        }
    }
    pub fn from_id(s: &str) -> Self {
        if s == "atmelice" {
            Route::AtmelIce
        } else {
            Route::CodeMaster
        }
    }
}

/// What a job does (for the title, the toast and what happens after it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Build,
    BuildFlash,
    Verify,
    Probe,
    Backup,
    Tests,
}

impl JobKind {
    pub fn title(self) -> &'static str {
        match self {
            JobKind::Build => "Сборка",
            JobKind::BuildFlash => "Сборка и прошивка",
            JobKind::Verify => "Сверка flash с файлом",
            JobKind::Probe => "Проверка связи с МК",
            JobKind::Backup => "Резервная копия",
            JobKind::Tests => "Тесты на ПК",
        }
    }
}

/// One command of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    pub prog: String,
    pub args: Vec<String>,
}

fn step(title: &str, prog: &str, args: &[&str]) -> Step {
    Step { title: title.into(), prog: prog.into(), args: args.iter().map(|s| s.to_string()).collect() }
}

/// PATH for child processes: the app started from Finder or the Dock gets only
/// /usr/bin:/bin:/usr/sbin:/sbin, so the Homebrew prefixes are added.
pub fn tool_path() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    if !cfg!(windows) {
        let mut extra: Vec<PathBuf> = vec!["/opt/homebrew/bin".into(), "/usr/local/bin".into()];
        // Homebrew's avr-gcc@N is keg-only: its bin is not linked into the prefix
        for prefix in ["/opt/homebrew/opt", "/usr/local/opt"] {
            if let Ok(rd) = std::fs::read_dir(prefix) {
                let mut kegs: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("avr-gcc")))
                    .map(|p| p.join("bin"))
                    .filter(|p| p.join("avr-gcc").is_file())
                    .collect();
                kegs.sort();
                kegs.reverse(); // newest version first
                extra.extend(kegs);
            }
        }
        for d in extra {
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Full path of a tool given by bare name; unknown → the name unchanged.
pub fn find_tool(name: &str) -> PathBuf {
    let given = Path::new(name);
    if name.is_empty() || given.components().count() > 1 {
        return given.to_path_buf();
    }
    let file = if cfg!(windows) && given.extension().is_none() { format!("{name}.exe") } else { name.to_string() };
    std::env::split_paths(&tool_path())
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .unwrap_or_else(|| given.to_path_buf())
}

/// Is a tool installed (found on PATH or in the Homebrew prefixes)?
pub fn have_tool(name: &str) -> bool {
    find_tool(name).is_absolute()
}

/// The firmware folder: the one next to the studio sources when run from the
/// repository, else `~/Project/DDS/firmware`.
pub fn default_root() -> Option<PathBuf> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../firmware");
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let mut cands = vec![here];
    if let Some(h) = home {
        cands.push(h.join("Project/DDS/firmware"));
    }
    if cfg!(windows) {
        cands.push(r"C:\Project\DDS\firmware".into());
    }
    cands.into_iter().find(|p| is_firmware(p)).map(|p| p.canonicalize().unwrap_or(p))
}

/// A folder that holds the DDS firmware project.
pub fn is_firmware(p: &Path) -> bool {
    p.join("CMakePresets.json").is_file() && p.join("src/main.c").is_file()
}

pub fn build_dir(root: &Path, p: Preset) -> PathBuf {
    root.join("build").join(p.name())
}

pub fn hex_path(root: &Path, p: Preset) -> PathBuf {
    build_dir(root, p).join("dds_fw.hex")
}

pub fn elf_path(root: &Path, p: Preset) -> PathBuf {
    build_dir(root, p).join("dds_fw.elf")
}

fn configured(root: &Path, p: Preset) -> bool {
    build_dir(root, p).join("CMakeCache.txt").is_file()
}

/// The steps of a job. Configure runs only when the build folder is new.
/// Internal step: the ROM checksum into the built .hex and the .bin files (see `romsum`).
pub const CS_STEP: &str = "@cs";

pub fn steps(root: &Path, kind: JobKind, p: Preset, cs: bool) -> Vec<Step> {
    let n = p.name();
    let mut v = vec![];
    let configure = |v: &mut Vec<Step>| {
        if !configured(root, p) {
            v.push(step(&format!("Настройка {n}"), "cmake", &["--preset", n]));
        }
    };
    let build = |v: &mut Vec<Step>| v.push(step("Сборка dds_fw", "cmake", &["--build", "--preset", n]));
    let target = |v: &mut Vec<Step>, title: &str, t: &str| {
        v.push(step(title, "cmake", &["--build", "--preset", n, "--target", t]));
    };
    match kind {
        JobKind::Build => {
            configure(&mut v);
            build(&mut v);
            if cs {
                v.push(step("КС ПЗУ в конец dds_fw.hex и dds_fw_csReal.bin", CS_STEP, &[]));
            }
        }
        JobKind::BuildFlash => {
            configure(&mut v);
            build(&mut v);
            if cs {
                v.push(step("КС ПЗУ в конец dds_fw.hex и dds_fw_csReal.bin", CS_STEP, &[]));
            }
            target(&mut v, "Запись и сверка (avrdude, Atmel-ICE)", "flash");
        }
        JobKind::Verify => {
            configure(&mut v);
            target(&mut v, "Сверка flash с dds_fw.hex", "verify");
        }
        JobKind::Probe => {
            configure(&mut v);
            target(&mut v, "Связь с МК: напряжение, сигнатура", "probe");
        }
        JobKind::Backup => {
            configure(&mut v);
            target(&mut v, "Резервная копия flash, EEPROM, фьюзов", "backup");
        }
        JobKind::Tests => {
            if !root.join("build/host-tests/CMakeCache.txt").is_file() {
                v.push(step("Настройка host-tests", "cmake", &["--preset", "host-tests"]));
            }
            v.push(step("Сборка тестов", "cmake", &["--build", "--preset", "host-tests"]));
            v.push(step("Запуск тестов", "ctest", &["--test-dir", "build/host-tests", "--output-on-failure"]));
        }
    }
    v
}

/// A running or finished job.
pub struct Job {
    pub kind: JobKind,
    pub preset: Preset,
    pub started: Instant,
    pub lines: Arc<Mutex<Vec<String>>>,
    /// None while running; Some(Ok) / Some(Err(reason)) when done.
    pub result: Arc<Mutex<Option<Result<(), String>>>>,
    child: Arc<Mutex<Option<Child>>>,
    cancel: Arc<Mutex<bool>>,
    pub finished: Option<Instant>,
}

impl Job {
    pub fn start(
        root: PathBuf,
        kind: JobKind,
        preset: Preset,
        cs: bool,
        target: Option<u16>,
        ctx: eframe::egui::Context,
    ) -> Job {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let result = Arc::new(Mutex::new(None));
        let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let cancel = Arc::new(Mutex::new(false));
        let job = Job {
            kind,
            preset,
            started: Instant::now(),
            lines: lines.clone(),
            result: result.clone(),
            child: child.clone(),
            cancel: cancel.clone(),
            finished: None,
        };
        let all = steps(&root, kind, preset, cs);
        std::thread::spawn(move || {
            let push = |s: String| {
                lines.lock().unwrap().push(s);
                ctx.request_repaint();
            };
            let mut out = Ok(());
            for s in &all {
                if *cancel.lock().unwrap() {
                    out = Err("остановлено".into());
                    break;
                }
                if s.prog == CS_STEP {
                    push(format!("▶ {}", s.title));
                } else {
                    push(format!("▶ {}: {} {}", s.title, s.prog, s.args.join(" ")));
                }
                let r = if s.prog == CS_STEP {
                    crate::romsum::convert(&hex_path(&root, preset), target, true).map(|w| {
                        push(format!(
                            "КС {:04X}: сумма слов 0x00000–0x1FFFD, записана в 0x1FFFE (dds_fw.hex и dds_fw_csReal.bin), программа до 0x{:05X}",
                            w.sum, w.end
                        ));
                        if let Some((t, fix)) = w.target {
                            push(format!("dds_fw_cs.bin: целевая КС {t:04X}, слово подбора {fix:04X} сразу после программы"));
                        }
                    })
                } else {
                    run_step(&root, s, &lines, &child, &ctx)
                };
                match r {
                    Ok(()) => {}
                    Err(e) => {
                        out = Err(if *cancel.lock().unwrap() {
                            "остановлено".into()
                        } else {
                            format!("{}: {}", s.title, e)
                        });
                        break;
                    }
                }
            }
            match &out {
                Ok(()) => push("✔ Готово".into()),
                Err(e) => push(format!("✖ {e}")),
            }
            *result.lock().unwrap() = Some(out);
            ctx.request_repaint();
        });
        job
    }

    pub fn running(&self) -> bool {
        self.result.lock().unwrap().is_none()
    }

    pub fn outcome(&self) -> Option<Result<(), String>> {
        self.result.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        *self.cancel.lock().unwrap() = true;
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }

    pub fn text(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}

fn run_step(
    root: &Path,
    s: &Step,
    lines: &Arc<Mutex<Vec<String>>>,
    slot: &Arc<Mutex<Option<Child>>>,
    ctx: &eframe::egui::Context,
) -> Result<(), String> {
    let prog = find_tool(&s.prog);
    let mut cmd = Command::new(&prog);
    cmd.args(&s.args)
        .current_dir(root)
        .env("PATH", tool_path())
        // ninja and cmake: plain output, no colour escapes in the log
        .env("CLICOLOR_FORCE", "0")
        .env("NINJA_STATUS", "[%f/%t] ")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("не найдена программа «{}» — установите её (см. START.md)", s.prog)
        } else {
            format!("{}: {e}", prog.display())
        }
    })?;
    let readers: Vec<_> = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|e| Box::new(e) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|r| {
        let lines = lines.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(r).lines().map_while(Result::ok) {
                lines.lock().unwrap().push(l);
                ctx.request_repaint();
            }
        })
    })
    .collect();
    *slot.lock().unwrap() = Some(child);
    let status = loop {
        let st = slot.lock().unwrap().as_mut().map(|c| c.try_wait());
        match st {
            Some(Ok(Some(st))) => break Ok(st),
            Some(Ok(None)) => std::thread::sleep(std::time::Duration::from_millis(40)),
            Some(Err(e)) => break Err(e.to_string()),
            None => break Err("процесс потерян".into()),
        }
    };
    for r in readers {
        let _ = r.join();
    }
    *slot.lock().unwrap() = None;
    let st = status?;
    if st.success() {
        Ok(())
    } else {
        Err(match st.code() {
            Some(c) => format!("код выхода {c}"),
            None => "процесс прерван".into(),
        })
    }
}

/// Memory use from `-Wl,--print-memory-usage`: (region, used, size, percent).
pub fn memory_usage(lines: &[String]) -> Vec<(String, String, String, String)> {
    let mut out: Vec<(String, String, String, String)> = vec![];
    for l in lines {
        let w: Vec<&str> = l.split_whitespace().collect();
        // "text:  6234 B  128 KB  4.76%"
        if w.len() >= 6 && w[0].ends_with(':') && w.last().is_some_and(|p| p.ends_with('%')) {
            let region = w[0].trim_end_matches(':').to_string();
            let used = format!("{} {}", w[1], w[2]);
            let size = format!("{} {}", w[3], w[4]);
            let pct = w[5].to_string();
            out.retain(|r| r.0 != region);
            out.push((region, used, size, pct));
        }
    }
    out
}

/// avrdude reported the flash read back equal to the file.
pub fn flash_verified(lines: &[String]) -> bool {
    lines.iter().any(|l| {
        let l = l.to_lowercase();
        l.contains("flash") && l.contains("verified") && !l.contains("mismatch")
    })
}

/// A compiler message `path:line[:col]: error|warning: …` → (file, line, is_error).
pub fn diagnostic(root: &Path, line: &str) -> Option<(PathBuf, u32, bool)> {
    let is_err = line.contains(": error:") || line.contains(": fatal error:");
    let is_warn = line.contains(": warning:");
    if !is_err && !is_warn {
        return None;
    }
    // Windows drive letter: skip "C:" before splitting on ':'
    let skip = if line.len() > 2 && line.as_bytes()[1] == b':' { 2 } else { 0 };
    let rest = &line[skip..];
    let mut parts = rest.splitn(3, ':');
    let file = format!("{}{}", &line[..skip], parts.next()?);
    let n: u32 = parts.next()?.trim().parse().ok()?;
    let mut p = PathBuf::from(file.trim());
    if p.is_relative() {
        // ninja runs in build/<preset>: paths are relative to it, or to the root
        let cands = [root.join(&p), root.join("build/avr-debug").join(&p), root.join("build/avr-release").join(&p)];
        p = cands.into_iter().find(|c| c.is_file())?;
    }
    Some((p.canonicalize().unwrap_or(p), n, is_err))
}

/// File kinds shown in the tree.
fn listed(p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name == "CMakeLists.txt" || name == "CMakePresets.json" {
        return true;
    }
    matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "h" | "S" | "s" | "cmake" | "conf" | "md" | "in"))
}

/// Firmware files, folders first, as paths relative to `root`.
pub fn tree(root: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut ents: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        ents.sort_by_key(|p| (!p.is_dir(), p.file_name().map(|n| n.to_ascii_lowercase())));
        for p in ents {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || ["build", "backup", "node_modules"].contains(&name) {
                continue;
            }
            if p.is_dir() {
                if depth < 4 {
                    walk(root, &p, out, depth + 1);
                }
            } else if listed(&p) {
                if let Ok(r) = p.strip_prefix(root) {
                    out.push(r.to_path_buf());
                }
            }
        }
    }
    let mut out = vec![];
    walk(root, root, &mut out, 0);
    // sources first, then tests and the rest; root files last
    let rank = |p: &PathBuf| -> usize {
        let first = p.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        if p.components().count() == 1 {
            return 9;
        }
        ["src", "tests", "config", "cmake", "sim", "tools"].iter().position(|d| *d == first).unwrap_or(8)
    };
    out.sort_by_key(rank); // stable: keeps the folder order inside each group
    out
}

/// Newest modification time among source files (for "sources newer than the build").
pub fn newest_source(root: &Path, files: &[PathBuf]) -> Option<SystemTime> {
    files.iter().filter_map(|f| std::fs::metadata(root.join(f)).and_then(|m| m.modified()).ok()).max()
}

pub fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Show a file in Finder / Explorer.
pub fn reveal(p: &Path) -> Result<(), String> {
    let r = if cfg!(target_os = "macos") {
        Command::new("open").arg("-R").arg(p).spawn()
    } else if cfg!(windows) {
        Command::new("explorer").arg(format!("/select,{}", p.display())).spawn()
    } else {
        Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn()
    };
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// A shortcut name that means Code Master: «CodeMaster-96», «Code Master», «CM-96»…
/// (the installed one is CodeMaster-96 1.32.00, `CM-96.exe`).
pub fn is_codemaster_name(name: &str) -> bool {
    let n: String = name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    n.contains("codemaster") || (n.starts_with("cm") && n[2..].chars().next().is_some_and(|c| c.is_ascii_digit()))
}

/// The desktops a Windows shortcut can be on: the user's, the OneDrive one, the public one.
pub fn desktop_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from) {
        v.push(home.join("Desktop"));
        v.push(home.join("OneDrive").join("Desktop"));
        v.push(home.join("OneDrive").join("Рабочий стол"));
    }
    if let Some(od) = std::env::var_os("OneDrive").map(PathBuf::from) {
        v.push(od.join("Desktop"));
    }
    v.push(std::env::var_os("PUBLIC").map(PathBuf::from).unwrap_or_else(|| r"C:\Users\Public".into()).join("Desktop"));
    v
}

/// The Code Master shortcut (.lnk) on one of `dirs`.
pub fn find_codemaster_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let mut hits: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
            .filter(|p| p.file_stem().and_then(|n| n.to_str()).is_some_and(is_codemaster_name))
            .collect();
        hits.sort();
        if let Some(h) = hits.into_iter().next() {
            return Some(h);
        }
    }
    None
}

/// The Code Master shortcut on the desktop (Windows).
pub fn find_codemaster() -> Option<PathBuf> {
    find_codemaster_in(&desktop_dirs())
}

/// PowerShell single-quoted string.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Command line that starts the shortcut with the project as its argument
/// (ShellExecute through PowerShell `Start-Process`, which follows .lnk files).
pub fn codemaster_ps(shortcut: &Path, project: Option<&Path>) -> String {
    let mut c = format!("Start-Process -FilePath {}", ps_quote(&shortcut.to_string_lossy()));
    if let Some(p) = project {
        // the argument goes to Code Master as one word, spaces included
        c.push_str(&format!(" -ArgumentList {}", ps_quote(&format!("\"{}\"", p.to_string_lossy()))));
    }
    c
}

/// Open the Code Master project with the desktop shortcut (Windows only).
pub fn open_codemaster(shortcut: &Path, project: Option<&Path>) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Code Master работает только на Windows".into());
    }
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &codemaster_ps(shortcut, project)]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("powershell: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_use_presets_and_targets() {
        let root = Path::new("/nonexistent-fw");
        let s = steps(root, JobKind::BuildFlash, Preset::Release, true);
        assert_eq!(s[0].args, ["--preset", "avr-release"]);
        assert_eq!(s[1].args, ["--build", "--preset", "avr-release"]);
        assert_eq!(s[2].prog, CS_STEP, "the checksum goes into the .hex before it is flashed");
        assert_eq!(s[3].args, ["--build", "--preset", "avr-release", "--target", "flash"]);
        assert!(steps(root, JobKind::Build, Preset::Debug, false).iter().all(|s| s.prog != CS_STEP));
        assert_eq!(steps(root, JobKind::Probe, Preset::Debug, true).last().unwrap().args.last().unwrap(), "probe");
        assert_eq!(steps(root, JobKind::Tests, Preset::Debug, true).last().unwrap().prog, "ctest");
        // fuses are never written from the studio
        for k in [JobKind::Build, JobKind::BuildFlash, JobKind::Verify, JobKind::Probe, JobKind::Backup] {
            assert!(steps(root, k, Preset::Debug, true).iter().all(|s| !s.args.iter().any(|a| a.contains("fuse"))));
        }
    }

    #[test]
    fn parses_memory_usage() {
        let l = vec![
            "Memory region         Used Size  Region Size  %age Used".to_string(),
            "            text:        6234 B       128 KB      4.76%".to_string(),
            "            data:         412 B         4 KB     10.06%".to_string(),
        ];
        let m = memory_usage(&l);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0], ("text".into(), "6234 B".into(), "128 KB".into(), "4.76%".into()));
    }

    #[test]
    fn verified_and_diagnostics() {
        assert!(flash_verified(&["avrdude: 6234 bytes of flash verified".into()]));
        assert!(!flash_verified(&["avrdude: verification mismatch".into()]));
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let d = diagnostic(&root, "main.rs:12:5: error: expected ';'").unwrap();
        assert_eq!(d.1, 12);
        assert!(d.2);
        assert!(diagnostic(&root, "just text").is_none());
        assert!(diagnostic(&root, "nofile.c:3:1: warning: x").is_none());
    }

    #[test]
    fn routes_round_trip() {
        assert_eq!(Route::from_id(Route::AtmelIce.id()), Route::AtmelIce);
        assert_eq!(Route::from_id("x"), Route::CodeMaster);
    }

    /// The host tests of the real firmware through a job (skipped without cmake).
    #[test]
    fn job_runs_host_tests() {
        let Some(root) = default_root() else { return };
        if !have_tool("cmake") || !have_tool("ninja") {
            return;
        }
        let job = Job::start(root, JobKind::Tests, Preset::Debug, false, None, eframe::egui::Context::default());
        let t0 = Instant::now();
        while job.running() && t0.elapsed().as_secs() < 240 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let text = job.text().join("\n");
        assert_eq!(job.outcome(), Some(Ok(())), "{text}");
        assert!(text.contains("tests passed"), "{text}");
    }

    /// Real avr-gcc build with the checksum step (skipped without avr-gcc).
    #[test]
    fn job_builds_hex_with_crc() {
        let Some(root) = default_root() else { return };
        if !have_tool("cmake") || !have_tool("avr-gcc") {
            return;
        }
        let job = Job::start(root.clone(), JobKind::Build, Preset::Debug, true, None, eframe::egui::Context::default());
        let t0 = Instant::now();
        while job.running() && t0.elapsed().as_secs() < 300 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let text = job.text().join("\n");
        assert_eq!(job.outcome(), Some(Ok(())), "{text}");
        assert!(!memory_usage(&job.text()).is_empty() || text.contains("no work to do"), "{text}");
        let hex = std::fs::read_to_string(hex_path(&root, Preset::Debug)).unwrap();
        assert!(crate::romsum::parse(&hex).unwrap().ok(), "{text}");
        assert!(hex_path(&root, Preset::Debug).with_file_name("dds_fw_csReal.bin").is_file());
    }

    #[test]
    fn finds_codemaster_shortcut() {
        assert!(is_codemaster_name("Code Master"));
        assert!(is_codemaster_name("CodeMaster-96"));
        assert!(is_codemaster_name("CM-96"));
        assert!(!is_codemaster_name("Cmake"));
        assert!(!is_codemaster_name("Atmel Studio"));
        let base = std::env::temp_dir().join(format!("dds-cm-{}", std::process::id()));
        let (a, b) = (base.join("user"), base.join("public"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("Zed.lnk"), "").unwrap();
        std::fs::write(b.join("Code Master AVR.lnk"), "").unwrap();
        std::fs::write(b.join("codemaster.txt"), "").unwrap();
        assert_eq!(find_codemaster_in(&[a.clone(), b.clone()]), Some(b.join("Code Master AVR.lnk")));
        assert_eq!(find_codemaster_in(&[a]), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn codemaster_command_line() {
        let c = codemaster_ps(Path::new(r"C:\Users\m\Desktop\Code Master.lnk"), Some(Path::new(r"C:\P\it's dds.prj")));
        assert_eq!(
            c,
            r#"Start-Process -FilePath 'C:\Users\m\Desktop\Code Master.lnk' -ArgumentList '"C:\P\it''s dds.prj"'"#
        );
        assert!(!codemaster_ps(Path::new("x.lnk"), None).contains("ArgumentList"));
    }
}

//! The text editor a firmware source opens in outside the studio: Zed, VS Code,
//! Cursor, the system's plain editor (TextEdit / Notepad) or a command of your
//! own. An app started from the Dock or Explorer does not inherit the shell
//! PATH, so each editor's install locations are checked before PATH.
//! Same rules as Pill Studio's `core/editor.rs`.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
pub enum EditorKind {
    /// The first installed of Zed, Cursor, VS Code; else the plain editor.
    #[default]
    Auto,
    Zed,
    VsCode,
    Cursor,
    /// TextEdit on macOS, Notepad on Windows, xdg-open elsewhere. No line jump.
    System,
    /// A command of your own, with `{file}` and `{line}` placeholders.
    Custom,
}

impl EditorKind {
    pub const ALL: [EditorKind; 6] = [Self::Auto, Self::Zed, Self::VsCode, Self::Cursor, Self::System, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Автоматически",
            Self::Zed => "Zed",
            Self::VsCode => "VS Code",
            Self::Cursor => "Cursor",
            Self::System => {
                if cfg!(windows) {
                    "Блокнот"
                } else if cfg!(target_os = "macos") {
                    "TextEdit"
                } else {
                    "Системный редактор"
                }
            }
            Self::Custom => "Своя команда",
        }
    }

    /// Stable id for the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Zed => "zed",
            Self::VsCode => "vscode",
            Self::Cursor => "cursor",
            Self::System => "system",
            Self::Custom => "custom",
        }
    }

    pub fn from_id(s: &str) -> Self {
        Self::ALL.into_iter().find(|k| k.id() == s).unwrap_or_default()
    }
}

/// A resolved editor: which one and the program to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    pub kind: EditorKind,
    pub exe: String,
    /// Only for `Custom`: the whole command line with placeholders.
    pub template: String,
}

impl Editor {
    /// Program and arguments that open `file` at `line`.
    pub fn command(&self, file: &str, line: u32) -> (String, Vec<String>) {
        let at = format!("{file}:{line}");
        match self.kind {
            EditorKind::Zed => (self.exe.clone(), vec![at]),
            EditorKind::VsCode | EditorKind::Cursor | EditorKind::Auto => (self.exe.clone(), vec!["-g".into(), at]),
            EditorKind::System => {
                if cfg!(target_os = "macos") {
                    ("open".into(), vec!["-a".into(), "TextEdit".into(), file.into()])
                } else {
                    (self.exe.clone(), vec![file.into()])
                }
            }
            EditorKind::Custom => custom(&self.template, file, line),
        }
    }

    pub fn jumps_to_line(&self) -> bool {
        self.kind != EditorKind::System
            && !(self.kind == EditorKind::Custom
                && self.template.contains("{file}")
                && !self.template.contains("{line}"))
    }

    /// Start the editor on `file` at `line` (detached).
    pub fn open(&self, file: &Path, line: u32) -> Result<(), String> {
        let (exe, args) = self.command(&file.to_string_lossy(), line.max(1));
        if exe.is_empty() {
            return Err("не задана команда редактора".into());
        }
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(&args).env("PATH", crate::firmware::tool_path());
        cmd.spawn().map(|_| ()).map_err(|e| format!("{exe}: {e}"))
    }
}

/// Split a command line on spaces outside quotes.
pub fn split(cmd: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (vec![], String::new(), None);
    for c in cmd.chars() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            (' ', None) => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `code -g {file}:{line}` style template. A bare program keeps the `-g file:line` call.
fn custom(template: &str, file: &str, line: u32) -> (String, Vec<String>) {
    if !template.contains("{file}") {
        let exe = template.trim().trim_matches('"').to_string();
        return (exe, vec!["-g".into(), format!("{file}:{line}")]);
    }
    let mut words = split(template).into_iter().map(|w| w.replace("{file}", file).replace("{line}", &line.to_string()));
    let exe = words.next().unwrap_or_default();
    (exe, words.collect())
}

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

fn local_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default()
}

fn first_file(cands: Vec<PathBuf>, on_path: &str) -> Option<String> {
    cands.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned()).or_else(|| {
        let p = crate::firmware::find_tool(on_path);
        p.is_absolute().then(|| p.to_string_lossy().into_owned())
    })
}

/// Where this editor's command-line launcher is installed.
pub fn find(kind: EditorKind) -> Option<String> {
    let home = home();
    let local = local_data();
    match kind {
        EditorKind::Zed => first_file(
            vec![
                "/Applications/Zed.app/Contents/MacOS/cli".into(),
                home.join("Applications/Zed.app/Contents/MacOS/cli"),
                "/usr/local/bin/zed".into(),
                home.join(".local/bin/zed"),
                local.join(r"Programs\Zed\bin\zed.exe"),
            ],
            "zed",
        ),
        EditorKind::VsCode => first_file(
            vec![
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code".into(),
                home.join("Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"),
                "/usr/local/bin/code".into(),
                "/opt/homebrew/bin/code".into(),
                local.join(r"Programs\Microsoft VS Code\bin\code.cmd"),
                "/usr/bin/code".into(),
            ],
            "code",
        ),
        EditorKind::Cursor => first_file(
            vec![
                "/Applications/Cursor.app/Contents/Resources/app/bin/cursor".into(),
                home.join("Applications/Cursor.app/Contents/Resources/app/bin/cursor"),
                "/usr/local/bin/cursor".into(),
                "/opt/homebrew/bin/cursor".into(),
                local.join(r"Programs\cursor\resources\app\bin\cursor.cmd"),
                "/usr/bin/cursor".into(),
            ],
            "cursor",
        ),
        EditorKind::System => Some(if cfg!(windows) {
            "notepad.exe".into()
        } else if cfg!(target_os = "macos") {
            "open".into()
        } else {
            "xdg-open".into()
        }),
        EditorKind::Auto | EditorKind::Custom => None,
    }
}

/// The editor to use for `kind` (and the custom command, if any).
pub fn resolve(kind: EditorKind, cmd: &str) -> Option<Editor> {
    let cmd = cmd.trim();
    let make = |kind, exe: String| Editor { kind, exe, template: String::new() };
    match kind {
        EditorKind::Auto => [EditorKind::Zed, EditorKind::Cursor, EditorKind::VsCode, EditorKind::System]
            .into_iter()
            .find_map(|k| find(k).map(|exe| make(k, exe))),
        EditorKind::Custom => (!cmd.is_empty()).then(|| Editor { kind, exe: String::new(), template: cmd.into() }),
        k => find(k).map(|exe| make(k, exe)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(kind: EditorKind, exe: &str, template: &str) -> Editor {
        Editor { kind, exe: exe.into(), template: template.into() }
    }

    #[test]
    fn command_lines() {
        assert_eq!(ed(EditorKind::Zed, "zed", "").command("/a/b.c", 7), ("zed".into(), vec!["/a/b.c:7".into()]));
        assert_eq!(
            ed(EditorKind::VsCode, "code", "").command("/a/b.c", 7),
            ("code".into(), vec!["-g".into(), "/a/b.c:7".into()])
        );
        assert_eq!(
            ed(EditorKind::Custom, "", r#""/Apps/My Ed/ed" --line {line} {file}"#).command("/a/b c.c", 3),
            ("/Apps/My Ed/ed".into(), vec!["--line".into(), "3".into(), "/a/b c.c".into()])
        );
        assert_eq!(
            ed(EditorKind::Custom, "", "cursor").command("/x.c", 1),
            ("cursor".into(), vec!["-g".into(), "/x.c:1".into()])
        );
    }

    #[test]
    fn ids_round_trip() {
        for k in EditorKind::ALL {
            assert_eq!(EditorKind::from_id(k.id()), k);
        }
        assert_eq!(EditorKind::from_id("???"), EditorKind::Auto);
        assert!(resolve(EditorKind::Custom, "  ").is_none());
    }

    #[test]
    fn line_jump_flag() {
        assert!(!ed(EditorKind::System, "notepad.exe", "").jumps_to_line());
        assert!(ed(EditorKind::Zed, "zed", "").jumps_to_line());
        assert!(!ed(EditorKind::Custom, "", "nano {file}").jumps_to_line());
    }
}

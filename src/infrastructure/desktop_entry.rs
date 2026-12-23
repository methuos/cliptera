//! Linux: Cliptera's entry in the applications menu when it runs from its
//! unpacked archive. Desktops show a window with the name and icon of the
//! menu entry named like the window (`cliptera.desktop`, see
//! [`crate::ui::APP_ID`]); without one the dock shows "Unknown" and a blank
//! icon. The .deb installs its own entry. The archive makes one on its first
//! start and moves it along when the folder moves. With it, saved projects
//! become a file type, so that a double-click on one opens it in Cliptera.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::app_update::ARCHIVE_MARK;

/// The entry's file name: the windows' name with `.desktop`.
const FILE: &str = "cliptera.desktop";
/// The entry the .deb installs. Only the program and icon change here.
const TEMPLATE: &str = include_str!("../../packaging/cliptera.desktop");
/// Defines the file type of saved projects; the .deb installs it, too.
const TYPE: &str = include_str!("../../packaging/cliptera.xml");
/// Its place in the folder of file types.
const TYPE_FILE: &str = "packages/cliptera.xml";
/// Marks an entry Cliptera wrote for an unpacked archive and names its
/// folder. An entry without it, such as one written by hand, is left alone.
const MARK: &str = "X-Cliptera-Archive";
/// The icon inside the archive.
const ICON: &str = "share/icons/hicolor/scalable/apps/cliptera.svg";

/// What [`update`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Wrote the entry: the first start, or the folder moved.
    Written,
    /// Removed an entry it once wrote whose program is gone.
    Removed,
    Unchanged,
}

/// Brings the running Cliptera's menu entry up to date; see the module.
/// Call it before the first window opens.
pub fn register() {
    let Some(dirs) = directories::BaseDirs::new() else {
        return;
    };
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let dir = dirs.data_dir().join("applications");
    match update(&dir, &program) {
        Ok(Outcome::Unchanged) => {}
        Ok(outcome) => {
            let done = if outcome == Outcome::Written {
                "Added Cliptera to the applications menu"
            } else {
                "Removed the menu entry of a Cliptera folder that is gone"
            };
            tracing::info!("{done}: {}", dir.join(FILE).display());
            refresh("update-desktop-database", &dir);
        }
        Err(error) => tracing::warn!("Could not add Cliptera to the applications menu: {error}"),
    }
    let types = dirs.data_dir().join("mime");
    match update_type(&types, &dir) {
        Ok(true) => refresh("update-mime-database", &types),
        Ok(false) => {}
        Err(error) => tracing::warn!("Could not make saved projects a file type: {error}"),
    }
}

/// Writes, keeps or removes the entry in `dir` (the user's
/// `~/.local/share/applications`) for the Cliptera program at `program`.
pub fn update(dir: &Path, program: &Path) -> io::Result<Outcome> {
    let file = dir.join(FILE);
    let existing = read(&file)?;
    let ours = existing.as_deref().is_some_and(written_by_cliptera);
    let works = existing
        .as_deref()
        .and_then(program_of)
        .is_some_and(|program| found(&program));
    let Some(root) = archive_root(program) else {
        // The .deb or a build. An entry left by a deleted archive would hide
        // the .deb's own entry, so it goes.
        if ours && !works {
            std::fs::remove_file(&file)?;
            return Ok(Outcome::Removed);
        }
        return Ok(Outcome::Unchanged);
    };
    // An entry someone else made, such as one written by hand, is kept
    // while the program it starts is there.
    if existing.is_some() && !ours && works {
        return Ok(Outcome::Unchanged);
    }
    // Desktop entries are UTF-8: a folder name that isn't gets no entry.
    let Some(wanted) = entry(&root, program) else {
        return Ok(Outcome::Unchanged);
    };
    if existing.as_deref() == Some(wanted.as_str()) {
        return Ok(Outcome::Unchanged);
    }
    write(&file, &wanted)?;
    Ok(Outcome::Written)
}

/// Defines the file type of saved projects in `types` (the user's
/// `~/.local/share/mime`) while the entry in `menu`, which opens them, is one
/// Cliptera wrote, and no longer. Returns whether that changed anything.
fn update_type(types: &Path, menu: &Path) -> io::Result<bool> {
    let wanted = read(&menu.join(FILE))?.is_some_and(|entry| written_by_cliptera(&entry));
    let file = types.join(TYPE_FILE);
    let defined = read(&file)?.as_deref() == Some(TYPE);
    if wanted == defined {
        return Ok(false);
    }
    if wanted {
        write(&file, TYPE)?;
    } else {
        std::fs::remove_file(&file)?;
    }
    Ok(true)
}

/// The text of `file`, if there is one.
fn read(file: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes `text` to `file`, whole or not at all, in a folder made for it.
fn write(file: &Path, text: &str) -> io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    temporary.write_all(text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    temporary.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/// The folder of the unpacked archive that `program` runs from: it is
/// `<folder>/bin/cliptera`, and the folder has the archive's mark.
fn archive_root(program: &Path) -> Option<PathBuf> {
    let bin = program.parent()?;
    let root = bin.parent()?;
    (bin.file_name()? == "bin" && root.join(ARCHIVE_MARK).is_file()).then(|| root.to_path_buf())
}

/// The entry for the archive unpacked into `root`.
fn entry(root: &Path, program: &Path) -> Option<String> {
    let path = program.to_str()?;
    let icon = root.join(ICON);
    let icon = if icon.is_file() {
        escape(icon.to_str()?)
    } else {
        "cliptera".to_owned()
    };
    let mut text = String::new();
    for line in TEMPLATE.lines() {
        if let Some(arguments) = line.strip_prefix("Exec=cliptera") {
            text += &format!("Exec={}{arguments}\n", exec_argument(path));
            // Hides the entry once the folder is deleted.
            text += &format!("TryExec={}\n", escape(path));
        } else if line.starts_with("Icon=") {
            text += &format!("Icon={icon}\n");
        } else {
            text += line;
            text.push('\n');
        }
    }
    text += &format!("{MARK}={}\n", escape(root.to_str()?));
    Some(text)
}

fn written_by_cliptera(entry: &str) -> bool {
    entry
        .lines()
        .any(|line| line.split_once('=').is_some_and(|(key, _)| key == MARK))
}

/// The program an entry starts: its TryExec, or else the first word of its
/// Exec line.
fn program_of(entry: &str) -> Option<String> {
    let value = |key: &str| {
        entry
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .map(unescape)
    };
    if let Some(program) = value("TryExec=").filter(|program| !program.is_empty()) {
        return Some(program);
    }
    let exec = value("Exec=")?;
    let exec = exec.trim_start();
    let word = match exec.strip_prefix('"') {
        Some(quoted) => {
            let mut word = String::new();
            let mut chars = quoted.chars();
            loop {
                match chars.next()? {
                    '"' => break word,
                    '\\' => word.push(chars.next()?),
                    c => word.push(c),
                }
            }
        }
        None => exec.split_whitespace().next()?.to_owned(),
    };
    Some(word.replace("%%", "%"))
}

/// Whether `program` is there, as a path or by name on PATH.
fn found(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// `program` as the first word of an Exec line: in quotes, with the
/// characters the quotes don't protect escaped, and `%` doubled.
fn exec_argument(program: &str) -> String {
    let mut quoted = String::from("\"");
    for c in program.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    escape(&quoted)
}

/// A string value of a desktop entry.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            '\r' => escaped.push_str("\\r"),
            _ => escaped.push(c),
        }
    }
    escaped
}

fn unescape(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => text.push(' '),
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('r') => text.push('\r'),
            Some(other) => text.push(other),
            None => text.push('\\'),
        }
    }
    text
}

/// Has `program` read `dir` again: "Open with" lists find the entry then, and
/// the desktop knows the file type. The menu notices the entry by itself.
/// Cliptera doesn't wait for it.
fn refresh(program: &str, dir: &Path) {
    let mut command = Command::new(program);
    command
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    super::managed_tools::without_runtime(&mut command);
    std::thread::spawn(move || {
        let _ = command.status();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An unpacked archive in `parent/name`, with its program and icon.
    fn archive(parent: &Path, name: &str) -> (PathBuf, PathBuf) {
        let root = parent.join(name);
        let program = root.join("bin/cliptera");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        std::fs::write(root.join(ARCHIVE_MARK), "").unwrap();
        let icon = root.join(ICON);
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        std::fs::write(&icon, "<svg/>").unwrap();
        (root, program)
    }

    fn entry_in(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(FILE)).unwrap()
    }

    #[test]
    fn the_entry_is_named_like_the_windows() {
        assert_eq!(FILE, format!("{}.desktop", crate::ui::APP_ID));
        let class = TEMPLATE
            .lines()
            .find_map(|line| line.strip_prefix("StartupWMClass="));
        assert_eq!(class, Some(crate::ui::APP_ID));
        assert!(TEMPLATE
            .lines()
            .any(|line| line.starts_with("Exec=cliptera ")));
        assert!(TEMPLATE.lines().any(|line| line.starts_with("Icon=")));
    }

    #[test]
    fn an_archive_adds_itself_to_the_menu_and_follows_its_folder() {
        let home = tempfile::tempdir().unwrap();
        let menu = home.path().join("share/applications");
        let (root, program) = archive(home.path(), "Cliptera");

        assert_eq!(update(&menu, &program).unwrap(), Outcome::Written);
        let text = entry_in(&menu);
        let has = |line: String| assert!(text.lines().any(|l| l == line), "{line} in\n{text}");
        has(format!("Exec=\"{}\" %U", program.display()));
        has(format!("TryExec={}", program.display()));
        has(format!("Icon={}", root.join(ICON).display()));
        has(format!("{MARK}={}", root.display()));
        has("Name=Cliptera".into());
        has("StartupWMClass=cliptera".into());
        assert!(!text.contains("Exec=cliptera"));
        assert_eq!(update(&menu, &program).unwrap(), Outcome::Unchanged);

        let (moved, program) = archive(home.path(), "Moved");
        assert_eq!(update(&menu, &program).unwrap(), Outcome::Written);
        assert!(entry_in(&menu).contains(&format!("TryExec={}", program.display())));
        assert!(!entry_in(&menu).contains(&root.display().to_string()));
        assert!(entry_in(&menu).contains(&format!("{MARK}={}", moved.display())));
    }

    #[test]
    fn an_entry_written_by_someone_else_is_kept_while_it_works() {
        let home = tempfile::tempdir().unwrap();
        let menu = home.path().join("applications");
        std::fs::create_dir_all(&menu).unwrap();
        let (old, _) = archive(home.path(), "old cliptera");
        let old_program = old.join("bin/cliptera");
        let own = format!(
            "[Desktop Entry]\nName=Mine\nExec={} %U\nIcon=cliptera\n",
            exec_argument(old_program.to_str().unwrap())
        );
        std::fs::write(menu.join(FILE), &own).unwrap();
        let (_, program) = archive(home.path(), "Cliptera");

        assert_eq!(update(&menu, &program).unwrap(), Outcome::Unchanged);
        assert_eq!(entry_in(&menu), own);

        // Its program deleted, the entry would start nothing.
        std::fs::remove_file(&old_program).unwrap();
        assert_eq!(update(&menu, &program).unwrap(), Outcome::Written);
        assert!(entry_in(&menu).contains(&format!("TryExec={}", program.display())));
    }

    #[test]
    fn only_an_entry_of_a_deleted_archive_is_removed() {
        let home = tempfile::tempdir().unwrap();
        let menu = home.path().join("applications");
        let (_, program) = archive(home.path(), "Cliptera");
        update(&menu, &program).unwrap();
        let installed = home.path().join("usr/bin/cliptera");

        // Not an archive, and no entry: nothing is made.
        let empty = home.path().join("empty");
        assert_eq!(update(&empty, &installed).unwrap(), Outcome::Unchanged);
        assert!(!empty.exists());
        // The archive is still there.
        assert_eq!(update(&menu, &installed).unwrap(), Outcome::Unchanged);
        assert!(menu.join(FILE).is_file());

        std::fs::remove_file(&program).unwrap();
        assert_eq!(update(&menu, &installed).unwrap(), Outcome::Removed);
        assert!(!menu.join(FILE).exists());
    }

    #[test]
    fn saved_projects_are_a_file_type_while_the_entry_is_there() {
        use crate::domain::project::EXTENSION;

        // The entry opens the type that the definition gives the files.
        let name = "application/x-cliptera-project";
        assert!(TYPE.contains(&format!("<mime-type type=\"{name}\">")));
        assert!(TYPE.contains(&format!("<glob pattern=\"*.{EXTENSION}\"/>")));
        assert!(TEMPLATE
            .lines()
            .any(|line| line.starts_with("MimeType=") && line.contains(&format!("{name};"))));

        let home = tempfile::tempdir().unwrap();
        let (menu, types) = (home.path().join("applications"), home.path().join("mime"));
        let file = types.join(TYPE_FILE);
        // Without an entry nothing would open them.
        assert!(!update_type(&types, &menu).unwrap() && !types.exists());

        let (_, program) = archive(home.path(), "Cliptera");
        update(&menu, &program).unwrap();
        assert!(update_type(&types, &menu).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), TYPE);
        assert!(!update_type(&types, &menu).unwrap(), "already there");
        // An earlier Cliptera's is brought up to date.
        std::fs::write(&file, "<mime-info/>").unwrap();
        assert!(update_type(&types, &menu).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), TYPE);

        // It goes with the entry; one that isn't Cliptera's stays.
        std::fs::remove_file(menu.join(FILE)).unwrap();
        assert!(update_type(&types, &menu).unwrap() && !file.exists());
        std::fs::write(&file, "<mime-info/>").unwrap();
        assert!(!update_type(&types, &menu).unwrap() && file.is_file());
    }

    #[test]
    fn a_folder_without_the_mark_is_not_an_archive() {
        let home = tempfile::tempdir().unwrap();
        let menu = home.path().join("applications");
        let (root, program) = archive(home.path(), "Cliptera");
        std::fs::remove_file(root.join(ARCHIVE_MARK)).unwrap();
        assert_eq!(update(&menu, &program).unwrap(), Outcome::Unchanged);
        assert!(!menu.exists());
    }

    #[test]
    fn unusual_folder_names_are_quoted_for_the_desktop() {
        assert_eq!(exec_argument("/a/cliptera"), "\"/a/cliptera\"");
        // Inside the quotes `$`, `"`, `` ` `` and `\` are escaped, then every
        // backslash again for the file; `%` is doubled.
        assert_eq!(
            exec_argument("/a b/$x\"y%z\\w`"),
            r#""/a b/\\$x\\"y%%z\\\\w\\`""#
        );
        let path = "/odd\\name\twith\nlines";
        assert_eq!(unescape(&escape(path)), path);
        let entry = format!("[Desktop Entry]\nTryExec={}\n", escape(path));
        assert_eq!(program_of(&entry).as_deref(), Some(path));

        // Read back from Exec when there is no TryExec.
        let path = "/a b/$x\"y%z\\w`/cliptera";
        let entry = format!("[Desktop Entry]\nExec={} %U\n", exec_argument(path));
        assert_eq!(program_of(&entry).as_deref(), Some(path));
        let entry = "[Desktop Entry]\nExec=cliptera %U\n";
        assert_eq!(program_of(entry).as_deref(), Some("cliptera"));
        assert_eq!(program_of("[Desktop Entry]\nName=x\n"), None);
    }
}

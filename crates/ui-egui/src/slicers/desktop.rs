//! Freedesktop desktop-entry parsing and bounded discovery of installed slicer applications.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ENTRY_BYTES: usize = 256 * 1024;
const MAX_FILES: usize = 2000;
const MAX_DEPTH: usize = 4;

/// An installed application that declares support for at least one slicer input format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    exec: Vec<String>,
    pub opens_3mf: bool,
    pub opens_stl: bool,
}

impl App {
    /// Expand the stored Exec arguments for one file, without splitting or re-expanding the file.
    pub fn argv(&self, file: &str) -> Vec<String> {
        let mut argv = Vec::new();
        let mut has_file_code = false;
        for argument in &self.exec {
            let (expanded, file_code) = expand_exec_argument(argument, file);
            has_file_code |= file_code;
            // An explicitly quoted empty argument is meaningful; one emptied by removing % codes is not.
            if expanded.is_empty() && !argument.is_empty() && !file_code {
                continue;
            }
            argv.push(expanded);
        }
        if !has_file_code {
            argv.push(file.to_owned());
        }
        argv
    }
}

/// Parse only the `[Desktop Entry]` group of a desktop file.
pub fn parse_entry(id: &str, text: &str, language: &str) -> Option<App> {
    if text.len() > MAX_ENTRY_BYTES {
        return None;
    }
    let entries = desktop_entries(text);
    if entry_value(&entries, "Type").map(str::trim) != Some("Application") {
        return None;
    }
    if entry_value(&entries, "Hidden").is_some_and(|value| value.trim() == "true")
        || entry_value(&entries, "NoDisplay").is_some_and(|value| value.trim() == "true")
    {
        return None;
    }

    let name = name_for_language(&entries, language)?;
    if name.is_empty() {
        return None;
    }
    let exec = parse_exec(entry_value(&entries, "Exec")?)?;
    let program = exec.first()?;
    if program.is_empty() || program_has_field_code(program) {
        return None;
    }

    let mime_types = entry_value(&entries, "MimeType")?;
    let mut opens_3mf = false;
    let mut opens_stl = false;
    for mime_type in mime_types.split(';').map(str::trim) {
        match mime_type {
            "model/3mf" | "application/vnd.ms-3mfdocument" | "application/vnd.ms-package.3dmanufacturing-3dmodel+xml" => {
                opens_3mf = true;
            }
            "model/stl" | "model/x.stl-ascii" | "model/x.stl-binary" | "application/sla" | "application/vnd.ms-pki.stl" => {
                opens_stl = true;
            }
            _ => {}
        }
    }
    if !opens_3mf && !opens_stl {
        return None;
    }

    Some(App { id: id.to_owned(), name, exec, opens_3mf, opens_stl })
}

/// Scan the supplied data directories, giving the first directory owning an ID precedence.
pub fn installed(data_dirs: &[PathBuf]) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    let mut files = 0;
    let mut directories = 0;
    for data_dir in data_dirs {
        if files >= MAX_FILES {
            break;
        }
        let applications = data_dir.join("applications");
        scan_directory(&applications, &applications, 0, &mut seen, &mut apps, &mut files, &mut directories);
    }
    apps.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    apps
}

/// Resolve XDG data directories in their specified precedence order.
pub fn data_dirs(var: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let xdg_home = var("XDG_DATA_HOME").filter(|value| Path::new(value.as_str()).is_absolute()).map(PathBuf::from);
    let data_home =
        xdg_home.or_else(|| var("HOME").filter(|value| Path::new(value.as_str()).is_absolute()).map(|home| PathBuf::from(home).join(".local/share")));

    let mut result = Vec::new();
    let mut seen = HashSet::new();
    if let Some(home) = data_home {
        push_data_dir(&mut result, &mut seen, home.clone());
        push_data_dir(&mut result, &mut seen, home.join("flatpak/exports/share"));
    }

    let xdg_dirs = var("XDG_DATA_DIRS");
    match xdg_dirs.as_deref() {
        None | Some("") => {
            push_data_dir(&mut result, &mut seen, PathBuf::from("/usr/local/share"));
            push_data_dir(&mut result, &mut seen, PathBuf::from("/usr/share"));
        }
        Some(value) => {
            for item in value.split(':') {
                if !item.is_empty() {
                    push_data_dir(&mut result, &mut seen, PathBuf::from(item));
                }
            }
        }
    }
    push_data_dir(&mut result, &mut seen, PathBuf::from("/var/lib/flatpak/exports/share"));
    result
}

fn push_data_dir(result: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf) {
    if path.is_absolute() && seen.insert(path.clone()) {
        result.push(path);
    }
}

fn desktop_entries(text: &str) -> Vec<(String, String)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut entries = Vec::new();
    let mut in_desktop_entry = false;
    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            entries.push((key.trim().to_owned(), value.to_owned()));
        }
    }
    entries
}

fn entry_value<'a>(entries: &'a [(String, String)], key: &str) -> Option<&'a str> {
    entries.iter().rev().find(|(candidate, _)| candidate.as_str() == key).map(|(_, value)| value.as_str())
}

fn name_for_language(entries: &[(String, String)], language: &str) -> Option<String> {
    let base = entry_value(entries, "Name")?;
    if base.is_empty() {
        return None;
    }
    let normalized = language.split(['.', '@']).next().unwrap_or(language).replace('-', "_");
    let mut candidates = vec![normalized.clone()];
    if let Some((base_language, _)) = normalized.split_once('_') {
        candidates.push(base_language.to_owned());
    }
    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        let key = format!("Name[{candidate}]");
        if let Some(value) = entry_value(entries, &key) {
            return unescape_desktop(value);
        }
    }
    unescape_desktop(base)
}

/// Apply desktop-file string escapes before the Exec quoting pass.
fn unescape_desktop(value: &str) -> Option<String> {
    unescape(value, false)
}

fn unescape_exec(value: &str) -> Option<String> {
    unescape(value, true)
}

fn unescape(value: &str, exec: bool) -> Option<String> {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        let next = chars.next()?;
        match next {
            's' => output.push(' '),
            'n' => output.push('\n'),
            't' => output.push('\t'),
            'r' => output.push('\r'),
            '\\' => output.push('\\'),
            // Accept the Exec quoting escapes directly as well as their desktop-file encoding.
            '"' | '`' | '$' if exec => {
                output.push('\\');
                output.push(next);
            }
            _ => return None,
        }
    }
    Some(output)
}

fn parse_exec(value: &str) -> Option<Vec<String>> {
    let value = unescape_exec(value)?;
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = value.chars();

    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' => quoted = false,
                '\\' => {
                    let Some(next) = chars.next() else {
                        word.push('\\');
                        break;
                    };
                    match next {
                        '"' | '`' | '$' | '\\' => word.push(next),
                        _ => return None,
                    }
                }
                _ => word.push(ch),
            }
            continue;
        }

        match ch {
            '"' => {
                quoted = true;
                started = true;
            }
            ' ' | '\t' | '\n' | '\r' => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            _ => {
                word.push(ch);
                started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if started {
        words.push(word);
    }
    if words.is_empty() { None } else { Some(words) }
}

fn program_has_field_code(program: &str) -> bool {
    let mut chars = program.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            continue;
        }
        match chars.next() {
            Some('%') => {}
            Some(_) => return true,
            None => {}
        }
    }
    false
}

fn expand_exec_argument(argument: &str, file: &str) -> (String, bool) {
    let mut output = String::new();
    let mut has_file_code = false;
    let mut chars = argument.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            output.push(ch);
            continue;
        }
        let Some(code) = chars.next() else {
            output.push('%');
            break;
        };
        match code {
            '%' => output.push('%'),
            'f' | 'F' | 'u' | 'U' => {
                output.push_str(file);
                has_file_code = true;
            }
            _ => {}
        }
    }
    (output, has_file_code)
}

fn sorted_entries(directory: &Path) -> Vec<fs::DirEntry> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).take(MAX_FILES).collect();
    entries.sort_by_key(|e| e.file_name());
    entries
}

fn scan_directory(
    applications: &Path,
    directory: &Path,
    depth: usize,
    seen: &mut HashSet<String>,
    apps: &mut Vec<App>,
    files: &mut usize,
    directories: &mut usize,
) {
    if *files >= MAX_FILES || *directories >= MAX_FILES {
        return;
    }
    *directories += 1;
    for entry in sorted_entries(directory) {
        if *files >= MAX_FILES {
            return;
        }
        let path = entry.path();
        // Through links: that is how Flatpak, Nix and AppImage tools export entries. Depth and
        // file counts bound a link that loops.
        let Ok(file_type) = fs::metadata(&path).map(|m| m.file_type()) else {
            continue;
        };
        if file_type.is_dir() {
            if depth < MAX_DEPTH {
                scan_directory(applications, &path, depth + 1, seen, apps, files, directories);
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        *files += 1;
        if path.extension().and_then(|extension| extension.to_str()) != Some("desktop") {
            continue;
        }
        let Ok(relative) = path.strip_prefix(applications) else {
            continue;
        };
        let Some(id) = desktop_id(relative) else {
            continue;
        };
        // Claim the ID before reading: hidden, invalid and unreadable entries still win precedence.
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(text) = read_entry(&path) else {
            continue;
        };
        if let Some(app) = parse_entry(&id, &text, "") {
            apps.push(app);
        }
    }
}

fn desktop_id(relative: &Path) -> Option<String> {
    let mut components = Vec::new();
    for component in relative.components() {
        components.push(component.as_os_str().to_str()?);
    }
    if components.is_empty() { None } else { Some(components.join("-")) }
}

fn read_entry(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ENTRY_BYTES as u64 {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut limited = file.take(MAX_ENTRY_BYTES as u64 + 1);
    let mut bytes = Vec::new();
    limited.read_to_end(&mut bytes).ok()?;
    if bytes.len() > MAX_ENTRY_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn entry(name: &str, exec: &str, mime_types: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nMimeType={mime_types};\n")
    }

    fn argv_for(text: &str, file: &str) -> Option<Vec<String>> {
        parse_entry("test.desktop", text, "en").map(|app| app.argv(file))
    }

    fn temp_root(label: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("axialcad-slicers-{label}-{unique}-{serial}"));
        let _ = fs::remove_dir_all(&root);
        assert!(fs::create_dir_all(&root).is_ok());
        root
    }

    fn write_test_file(path: &Path, contents: impl AsRef<[u8]>) {
        if let Some(parent) = path.parent() {
            assert!(fs::create_dir_all(parent).is_ok());
        }
        assert!(fs::write(path, contents).is_ok());
    }

    #[test]
    fn parses_supported_mime_types_and_keeps_file_as_one_argument() {
        let text = entry("Slicer", "slicer --file=%f", "model/3mf;model/stl");
        let app = parse_entry("slicer.desktop", &text, "en");
        assert_eq!(app.as_ref().map(|app| (app.name.clone(), app.opens_3mf, app.opens_stl)), Some(("Slicer".to_string(), true, true)));
        assert_eq!(app.map(|app| app.argv("a b; rm -rf ~.stl")), Some(strings(&["slicer", "--file=a b; rm -rf ~.stl"])));

        for mime_type in ["model/3mf", "application/vnd.ms-3mfdocument", "application/vnd.ms-package.3dmanufacturing-3dmodel+xml"] {
            let text = entry("3MF", "slicer %f", mime_type);
            assert_eq!(parse_entry("3mf.desktop", &text, "en").map(|app| app.opens_3mf), Some(true));
        }
        for mime_type in ["model/stl", "model/x.stl-ascii", "model/x.stl-binary", "application/sla", "application/vnd.ms-pki.stl"] {
            let text = entry("STL", "slicer %f", mime_type);
            assert_eq!(parse_entry("stl.desktop", &text, "en").map(|app| app.opens_stl), Some(true));
        }
    }

    #[test]
    fn rejects_entries_that_are_not_visible_supported_applications() {
        let valid = entry("Slicer", "slicer %f", "model/stl");
        assert!(parse_entry("x", &valid.replace("Type=Application", "Type=Link"), "en").is_none());
        assert!(parse_entry("x", &valid.replace("Type=Application", "Type=Application\nHidden=true"), "en").is_none());
        assert!(parse_entry("x", &valid.replace("Type=Application", "Type=Application\nNoDisplay=true"), "en").is_none());
        assert!(parse_entry("x", &valid.replace("Name=Slicer\n", ""), "en").is_none());
        assert!(parse_entry("x", &valid.replace("Exec=slicer %f\n", ""), "en").is_none());
        assert!(parse_entry("x", &entry("Bad", "\"unterminated %f", "model/stl"), "en").is_none());
        assert!(parse_entry("x", &entry("Bad", r"slicer \q %f", "model/stl"), "en").is_none());
        assert!(parse_entry("x", &entry("Bad", "slicer %f", "text/plain"), "en").is_none());
        assert!(parse_entry("x", "[Other]\nType=Application\nName=Wrong\nExec=wrong %f\nMimeType=model/stl;\n", "en").is_none());
    }

    #[test]
    fn localized_names_override_with_language_fallback() {
        let text = "[Desktop Entry]\nType=Application\nName=Base\nName[pt]=Português\nName[pt_BR]=Brasil\nName[es]=Español\nExec=slicer %f\nMimeType=model/stl;\n";
        assert_eq!(parse_entry("x", text, "pt_BR").map(|app| app.name), Some("Brasil".to_string()));
        assert_eq!(parse_entry("x", text, "pt_PT").map(|app| app.name), Some("Português".to_string()));
        assert_eq!(parse_entry("x", text, "es").map(|app| app.name), Some("Español".to_string()));
        assert_eq!(parse_entry("x", text, "fr").map(|app| app.name), Some("Base".to_string()));
        assert_eq!(parse_entry("x", &entry("My\\sSlicer", "slicer %f", "model/stl"), "en").map(|app| app.name), Some("My Slicer".to_string()));
    }

    #[test]
    fn expands_exec_field_codes_without_reexpanding_the_file() {
        let text = entry("Codes", r#"slicer %% %i %c --file=%f"#, "model/stl");
        assert_eq!(argv_for(&text, "a %f ; \"b\".stl"), Some(strings(&["slicer", "%", "--file=a %f ; \"b\".stl"])));
        let append = entry("Append", "slicer %i", "model/stl");
        assert_eq!(argv_for(&append, "a b.stl"), Some(strings(&["slicer", "a b.stl"])));
        let empty = entry("Empty", r#"slicer "" %i %f"#, "model/stl");
        assert_eq!(argv_for(&empty, "x.stl"), Some(strings(&["slicer", "", "x.stl"])));
    }

    #[test]
    fn parses_exec_quotes_and_both_escape_layers() {
        let text = r#"[Desktop Entry]
Type=Application
Name=Escapes
Exec="slicer program" "quote:\"" "tick:\`" "dollar:\$" "slash:\\\\" "two\swords" %f
MimeType=model/stl;
"#;
        assert_eq!(argv_for(text, "x.stl"), Some(strings(&["slicer program", "quote:\"", "tick:`", "dollar:$", "slash:\\", "two words", "x.stl"])));
    }

    #[test]
    fn rejects_field_codes_in_the_program_but_allows_escaped_percent() {
        for exec in ["%f", "slicer%f", "%i"] {
            let text = entry("Bad", exec, "model/stl");
            assert!(parse_entry("bad.desktop", &text, "en").is_none());
        }
        let text = entry("Percent", "%%f", "model/stl");
        assert_eq!(argv_for(&text, "x.stl"), Some(strings(&["%f", "x.stl"])));
    }

    #[test]
    fn installed_honours_precedence_sorting_and_file_limits() {
        let root = temp_root("installed");
        let first = root.join("first");
        let second = root.join("second");

        let hidden = entry("Hidden", "hidden %f", "model/3mf").replace("Type=Application", "Type=Application\nHidden=true");
        write_test_file(&first.join("applications/hidden.desktop"), hidden);
        write_test_file(&second.join("applications/hidden.desktop"), entry("LaterHidden", "later %f", "model/3mf"));
        write_test_file(&first.join("applications/nested/slicer.desktop"), entry("Zulu", "first %f", "model/stl"));
        write_test_file(&second.join("applications/nested/slicer.desktop"), entry("Later", "later %f", "model/3mf"));
        write_test_file(&second.join("applications/alpha.desktop"), entry("Alpha", "alpha %f", "application/vnd.ms-3mfdocument"));

        write_test_file(&first.join("applications/binary.desktop"), &[0xff, 0xfe][..]);
        write_test_file(&second.join("applications/binary.desktop"), entry("LaterBinary", "later %f", "model/stl"));
        write_test_file(&first.join("applications/large.desktop"), vec![b'x'; MAX_ENTRY_BYTES + 1]);
        write_test_file(&second.join("applications/large.desktop"), entry("LaterLarge", "later %f", "model/stl"));
        write_test_file(&first.join("applications/one/two/three/four/five/too-deep.desktop"), entry("TooDeep", "deep %f", "model/stl"));

        let apps = installed(&[first, second]);
        let summary: Vec<(String, String, bool, bool)> =
            apps.iter().map(|app| (app.id.clone(), app.name.clone(), app.opens_3mf, app.opens_stl)).collect();
        assert_eq!(
            summary,
            vec![
                ("alpha.desktop".to_string(), "Alpha".to_string(), true, false),
                ("nested-slicer.desktop".to_string(), "Zulu".to_string(), false, true),
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn data_dirs_defaults_filters_and_deduplicates() {
        let dirs = data_dirs(|key| match key {
            "HOME" => Some("/home/test".to_string()),
            "XDG_DATA_DIRS" => Some("/usr/local/share:/usr/share:relative:/usr/share".to_string()),
            _ => None,
        });
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/home/test/.local/share"),
                PathBuf::from("/home/test/.local/share/flatpak/exports/share"),
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
                PathBuf::from("/var/lib/flatpak/exports/share"),
            ]
        );

        let custom = data_dirs(|key| match key {
            "XDG_DATA_HOME" => Some("/opt/data".to_string()),
            "XDG_DATA_DIRS" => Some("/opt/data:/srv/data".to_string()),
            _ => None,
        });
        assert_eq!(
            custom,
            vec![
                PathBuf::from("/opt/data"),
                PathBuf::from("/opt/data/flatpak/exports/share"),
                PathBuf::from("/srv/data"),
                PathBuf::from("/var/lib/flatpak/exports/share"),
            ]
        );

        let relative = data_dirs(|key| match key {
            "XDG_DATA_HOME" => Some("relative".to_string()),
            "HOME" => Some("also-relative".to_string()),
            "XDG_DATA_DIRS" => Some("relative:/abs".to_string()),
            _ => None,
        });
        assert_eq!(relative, vec![PathBuf::from("/abs"), PathBuf::from("/var/lib/flatpak/exports/share")]);
        assert_eq!(
            data_dirs(|_| None),
            vec![PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share"), PathBuf::from("/var/lib/flatpak/exports/share"),]
        );
    }

    /// Flatpak, Nix and AppImage tools export their entries as links to files elsewhere.
    #[cfg(unix)]
    #[test]
    fn installed_follows_linked_entries() {
        let root = temp_root("linked");
        let real = root.join("app/export/slicer.desktop");
        write_test_file(&real, entry("Linked", "slicer %f", "model/3mf"));
        let applications = root.join("data/applications");
        assert!(fs::create_dir_all(&applications).is_ok());
        assert!(std::os::unix::fs::symlink(&real, applications.join("slicer.desktop")).is_ok());
        assert!(std::os::unix::fs::symlink(root.join("gone"), applications.join("broken.desktop")).is_ok());
        let names: Vec<String> = installed(&[root.join("data")]).into_iter().map(|app| app.name).collect();
        assert_eq!(names, strings(&["Linked"]));
        let _ = fs::remove_dir_all(root);
    }
}

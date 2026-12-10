//! What the kill switch covers beyond the files on its list.
//!
//! Windows Filtering Platform names a program by its exact path. It cannot
//! match a folder: a `FWP_MATCH_PREFIX` condition on the program identity is
//! accepted and then never matches. So Lumen works out the paths itself:
//!
//! - Versions. A program that lives in a folder named after its version (a
//!   Store package, Squirrel's `app-1.0.9035`, `2.1.335\b4d854cb6e07`) moves
//!   on every update. Every installed version is filtered, and a new one is
//!   added as soon as it is installed (`watch` in commands::kill_switch).
//! - Programs a listed program starts. Its own components (a command-line tool an
//!   app downloads into its data folder) are added to the list. Shared
//!   tools such as node.exe or git.exe are only suggested: a filter blocks a
//!   file for every program that runs it, not only for the one that started it.
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

/// Versions of one program kept at most; more are leftovers of updates.
const VERSIONS: usize = 16;

/// A folder level of a program's path.
#[derive(Clone, Debug, PartialEq)]
enum Level {
    /// A folder that keeps its name (original case).
    Exact(String),
    /// A version: `2.1.335`, `v1.2`, or Squirrel's `app-1.0.9035`.
    Version { squirrel: bool },
    /// A build hash below a version: `b4d854cb6e07`.
    Hash,
    /// A Store package folder, `Name_Version_Arch_Resource_Publisher`.
    Package {
        name: String,
        arch: String,
        publisher: String,
    },
}

/// A program whose path changes from version to version.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    /// The folder above the first level that changes.
    anchor: PathBuf,
    levels: Vec<Level>,
    /// The program's file name, as listed.
    file: String,
}

/// A path as Windows compares it: lower case, backslashes, no `\\?\` prefix.
pub fn lower(path: &str) -> String {
    let path = path.replace('/', "\\").to_lowercase();
    path.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(path)
}

/// The root (`C:\`) and the names below it; `None` for anything but an
/// absolute path on a drive.
fn parts(path: &Path) -> Option<(PathBuf, Vec<String>)> {
    let mut root = PathBuf::new();
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir if names.is_empty() => {
                root.push(component.as_os_str())
            }
            Component::Normal(name) => names.push(name.to_str()?.to_owned()),
            _ => return None,
        }
    }
    (root.has_root() && !names.is_empty()).then_some((root, names))
}

/// `Some(squirrel)` for a version folder name.
fn version_like(name: &str) -> Option<bool> {
    let name = name.to_ascii_lowercase();
    let (squirrel, rest) = match name.strip_prefix("app-") {
        Some(rest) => (true, rest),
        None => (false, name.strip_prefix('v').unwrap_or(&name)),
    };
    let groups: Vec<&str> = rest.split('.').collect();
    ((2..=4).contains(&groups.len())
        && groups.iter().all(|group| {
            (1..=9).contains(&group.len()) && group.bytes().all(|b| b.is_ascii_digit())
        }))
    .then_some(squirrel)
}

fn hash_like(name: &str) -> bool {
    (8..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_hexdigit())
        && name.bytes().any(|b| b.is_ascii_digit())
        && name.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Name, architecture and publisher of a Store package folder, lower case.
fn package(folder: &str) -> Option<(String, String, String)> {
    let folder = folder.to_ascii_lowercase();
    let parts: Vec<&str> = folder.split('_').collect();
    let [name, version, arch, _resource, publisher] = parts.as_slice() else {
        return None;
    };
    (!name.is_empty()
        && version_like(version) == Some(false)
        && !arch.is_empty()
        && publisher.len() == 13
        && publisher.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then(|| (name.to_string(), arch.to_string(), publisher.to_string()))
}

impl Level {
    /// Whether a folder `name` fills this level.
    fn accepts(&self, name: &str) -> bool {
        match self {
            Level::Exact(exact) => exact.to_lowercase() == name.to_lowercase(),
            Level::Version { squirrel } => version_like(name) == Some(*squirrel),
            Level::Hash => hash_like(name),
            Level::Package {
                name: package_name,
                arch,
                publisher,
            } => package(name).is_some_and(|(other, other_arch, other_publisher)| {
                other == *package_name && other_arch == *arch && other_publisher == *publisher
            }),
        }
    }
}

/// The versioned layout of `path`; `None` when no folder in it is a version.
pub fn pattern(path: &str) -> Option<Pattern> {
    let (root, names) = parts(Path::new(path))?;
    let (file, folders) = names.split_last()?;
    let in_store = |index: usize| {
        index > 0
            && folders[index - 1].eq_ignore_ascii_case("windowsapps")
            && package(&folders[index]).is_some()
    };
    let start = (0..folders.len())
        .find(|&index| version_like(&folders[index]).is_some() || in_store(index))?;
    let mut anchor = root;
    anchor.extend(&folders[..start]);
    let levels = (start..folders.len())
        .map(|index| {
            let name = &folders[index];
            if index == start && in_store(index) {
                let (name, arch, publisher) = package(name).unwrap_or_default();
                Level::Package {
                    name,
                    arch,
                    publisher,
                }
            } else if let Some(squirrel) = version_like(name) {
                Level::Version { squirrel }
            } else if index > start && hash_like(name) {
                Level::Hash
            } else {
                Level::Exact(name.clone())
            }
        })
        .collect();
    Some(Pattern {
        anchor,
        levels,
        file: file.clone(),
    })
}

impl Pattern {
    /// Whether `path` is this program in some version.
    pub fn matches(&self, path: &str) -> bool {
        let path = lower(path);
        let anchor = lower(&self.anchor.to_string_lossy());
        let Some(rest) = path.strip_prefix(anchor.trim_end_matches('\\')) else {
            return false;
        };
        let Some(rest) = rest.strip_prefix('\\') else {
            return false;
        };
        let names: Vec<&str> = rest.split('\\').collect();
        let Some((file, folders)) = names.split_last() else {
            return false;
        };
        folders.len() == self.levels.len()
            && *file == self.file.to_lowercase()
            && self
                .levels
                .iter()
                .zip(folders)
                .all(|(level, name)| level.accepts(name))
    }

    /// The program's file in every version installed, newest first.
    pub fn expand(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        match self.levels.split_first() {
            // Users may not list WindowsApps; the package manager knows the folders.
            Some((
                Level::Package {
                    name, publisher, ..
                },
                rest,
            )) => {
                let folders = installed_packages(&format!("{name}_{publisher}"));
                for folder in &folders {
                    let accepted = folder
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| self.levels[0].accepts(name));
                    if accepted {
                        walk(folder, rest, &self.file, &mut found);
                    }
                }
                if folders.is_empty() {
                    walk(&self.anchor, &self.levels, &self.file, &mut found);
                }
            }
            _ => walk(&self.anchor, &self.levels, &self.file, &mut found),
        }
        found.sort_by_key(|path| {
            std::cmp::Reverse(
                std::fs::metadata(path)
                    .and_then(|metadata| metadata.modified())
                    .ok(),
            )
        });
        found.dedup_by(|a, b| lower(&a.to_string_lossy()) == lower(&b.to_string_lossy()));
        found
    }
}

fn walk(folder: &Path, levels: &[Level], file: &str, found: &mut Vec<PathBuf>) {
    if found.len() >= VERSIONS {
        return;
    }
    match levels.split_first() {
        None => {
            let path = folder.join(file);
            if path.is_file() {
                found.push(path);
            }
        }
        Some((Level::Exact(name), rest)) => walk(&folder.join(name), rest, file, found),
        Some((level, rest)) => {
            let Ok(entries) = std::fs::read_dir(folder) else {
                return;
            };
            for entry in entries.flatten().take(512) {
                let accepted = entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| level.accepts(name));
                if accepted && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    walk(&entry.path(), rest, file, found);
                }
            }
        }
    }
}

/// Install folders of the Store packages of `family` (`Name_Publisher`) that
/// this user has.
fn installed_packages(family: &str) -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::Packaging::Appx::{
        GetPackagePathByFullName, GetPackagesByPackageFamily,
    };
    let family: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
    let (mut count, mut length) = (0u32, 0u32);
    unsafe {
        GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            std::ptr::null_mut(),
            &mut length,
            std::ptr::null_mut(),
        );
    }
    if count == 0 || length == 0 {
        return Vec::new();
    }
    let mut names = vec![std::ptr::null_mut(); count as usize];
    let mut buffer = vec![0u16; length as usize];
    let listed = unsafe {
        GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            names.as_mut_ptr(),
            &mut length,
            buffer.as_mut_ptr(),
        )
    };
    if listed != 0 {
        return Vec::new();
    }
    names
        .iter()
        .take(count as usize)
        .filter_map(|&name| {
            let mut size = 0u32;
            unsafe { GetPackagePathByFullName(name, &mut size, std::ptr::null_mut()) };
            if size == 0 {
                return None;
            }
            let mut path = vec![0u16; size as usize];
            let read = unsafe { GetPackagePathByFullName(name, &mut size, path.as_mut_ptr()) };
            (read == 0).then(|| {
                PathBuf::from(
                    String::from_utf16_lossy(&path)
                        .trim_end_matches('\0')
                        .to_owned(),
                )
            })
        })
        .collect()
}

/// Whether `path` is the listed `program`, in this or another version.
pub fn same_program(program: &str, path: &str) -> bool {
    Program::new(program).matches(path)
}

/// A listed program, read once for matching many paths.
pub struct Program {
    path: String,
    pattern: Option<Pattern>,
}

impl Program {
    pub fn new(path: &str) -> Self {
        Self {
            path: lower(path),
            pattern: pattern(path),
        }
    }

    /// Whether `path` is this program, in this or another version.
    pub fn matches(&self, path: &str) -> bool {
        self.path == lower(path)
            || self
                .pattern
                .as_ref()
                .is_some_and(|known| known.matches(path))
    }
}

/// The index of the program `path` is, if it is one of `programs`.
pub fn find(programs: &[Program], path: &str) -> Option<usize> {
    programs.iter().position(|program| program.matches(path))
}

/// Folder and file names that say where something lives, not what it is.
const PLACES: &[&str] = &[
    "amd64",
    "app",
    "appdata",
    "apps",
    "arm64",
    "bin",
    "build",
    "cache",
    "client",
    "code",
    "common",
    "core",
    "current",
    "data",
    "default",
    "desktop",
    "dist",
    "documents",
    "downloads",
    "exe",
    "extension",
    "extensions",
    "files",
    "helper",
    "helpers",
    "host",
    "latest",
    "launcher",
    "lib",
    "libexec",
    "local",
    "locallow",
    "main",
    "microsoft",
    "modules",
    "native",
    "neutral",
    "node",
    "package",
    "packages",
    "plugin",
    "plugins",
    "portable",
    "program",
    "programdata",
    "programs",
    "public",
    "release",
    "resources",
    "roaming",
    "runtime",
    "runtimes",
    "server",
    "service",
    "services",
    "setup",
    "shared",
    "system32",
    "syswow64",
    "temp",
    "tmp",
    "tool",
    "tools",
    "update",
    "updater",
    "users",
    "win32",
    "win64",
    "windows",
    "windowsapps",
    "x64",
    "x86",
];

/// The words of a path that name a program: `acme`, `k2v7q4rjxfjjc` and
/// `studio` in `C:\Users\me\AppData\Local\Acme-Data\acme_k2v7q4rjxfjjc\studio.exe`.
/// The user name is left out: every program in a profile has it.
fn words(path: &str) -> HashSet<String> {
    let path = lower(path);
    let names: Vec<&str> = path.split('\\').skip(1).collect();
    let mut words = HashSet::new();
    for (index, name) in names.iter().enumerate() {
        if index > 0 && names[index - 1] == "users" {
            continue;
        }
        let name = name.strip_suffix(".exe").unwrap_or(name);
        for word in name.split(|c: char| !c.is_alphanumeric()) {
            if word.chars().count() >= 3
                && !word.chars().all(|c| c.is_ascii_digit())
                && !PLACES.contains(&word)
            {
                words.insert(word.to_owned());
            }
        }
    }
    words
}

/// Whether `path` is a part of the listed `program` rather than a tool it
/// uses: their paths share a word that names the program.
pub fn belongs_to(path: &str, program: &str) -> bool {
    !words(path).is_disjoint(&words(program))
}

/// The name a program gives itself (its file description, as Task Manager
/// shows it), else its file name: an app and its own tool may share one.
pub fn program_name(path: &str) -> String {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    let file = || {
        Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_owned())
    };
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return file();
    }
    let mut data = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return file();
    }
    let query = |key: &str| -> Option<(*const u8, u32)> {
        let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
        let mut value = std::ptr::null_mut();
        let mut length = 0u32;
        let found =
            unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut value, &mut length) };
        (found != 0 && !value.is_null() && length > 0).then_some((value as *const u8, length))
    };
    // The languages the file has strings in; US English as a last resort.
    let mut languages = vec![(0x0409u16, 0x04b0u16), (0x0409, 0x04e4)];
    if let Some((value, length)) = query(r"\VarFileInfo\Translation") {
        let pairs = unsafe { std::slice::from_raw_parts(value as *const u16, length as usize / 2) };
        let found: Vec<(u16, u16)> = pairs
            .chunks_exact(2)
            .map(|pair| (pair[0], pair[1]))
            .collect();
        languages.splice(0..0, found);
    }
    for field in ["FileDescription", "ProductName"] {
        for (language, codepage) in &languages {
            let key = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\{field}");
            if let Some((value, length)) = query(&key) {
                // `length` counts characters, the terminating null included.
                let text =
                    unsafe { std::slice::from_raw_parts(value as *const u16, length as usize) };
                let text = String::from_utf16_lossy(text);
                let text = text.trim_end_matches('\0').trim();
                if !text.is_empty() {
                    return text.to_owned();
                }
            }
        }
    }
    file()
}

/// A running process.
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Creation time, so a parent id reused by a later process is not a parent.
    pub created: u64,
    pub path: String,
}

/// Processes whose file Lumen may read.
pub fn processes() -> Vec<Process> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE},
        System::{Diagnostics::ToolHelp::*, Threading::*},
    };
    let mut result = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return result;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut path = vec![0u16; 32768];
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !process.is_null() {
                let mut size = path.len() as u32;
                let mut times = [FILETIME::default(); 4];
                let [created, exited, kernel, user] = &mut times;
                if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0
                    && GetProcessTimes(process, created, exited, kernel, user) != 0
                {
                    result.push(Process {
                        pid: entry.th32ProcessID,
                        parent: entry.th32ParentProcessID,
                        created: (u64::from(created.dwHighDateTime) << 32)
                            | u64::from(created.dwLowDateTime),
                        path: String::from_utf16_lossy(&path[..size as usize]),
                    });
                }
                CloseHandle(process);
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    result
}

/// Programs that processes of listed programs started, directly or through
/// others, and that are not listed themselves: each path once, with the index
/// `listed` gives the nearest listed program above it.
pub fn launched(
    processes: &[Process],
    listed: impl Fn(&str) -> Option<usize>,
) -> Vec<(String, usize)> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let programs: HashMap<u32, Option<usize>> =
        processes.iter().map(|p| (p.pid, listed(&p.path))).collect();
    let mut result: Vec<(String, usize)> = Vec::new();
    for process in processes {
        if programs[&process.pid].is_some() {
            continue;
        }
        let mut current = process;
        let mut origin = None;
        // Bounded: a parent id may be reused by an unrelated process.
        for _ in 0..64 {
            let Some(parent) = by_pid.get(&current.parent) else {
                break;
            };
            // A process started after this one cannot be its parent.
            if parent.pid == current.pid || parent.created > current.created {
                break;
            }
            origin = programs[&parent.pid];
            if origin.is_some() {
                break;
            }
            current = parent;
        }
        let known = result
            .iter()
            .any(|(path, _)| lower(path) == lower(&process.path));
        if let (Some(origin), false) = (origin, known) {
            result.push((process.path.clone(), origin));
        }
    }
    result
}

/// Maximum executables collected from one app's folder tree.
const FOLDER_EXES_LIMIT: usize = 64;

/// Shared directories whose sibling `.exe` files belong to unrelated programs
/// and must never be swept into one app's kill switch scope.
const SHARED_FOLDERS: &[&str] = &[
    "windows",
    "system32",
    "syswow64",
    "program files",
    "program files (x86)",
    "programdata",
    "users",
    "desktop",
    "downloads",
    "documents",
    "appdata",
    "local",
    "roaming",
    "locallow",
    "programs",
    "windowsapps",
    "temp",
    "tmp",
];

/// Whether `dir` looks like a dedicated application folder rather than a drive
/// root, user profile folder, or shared install directory.
pub fn is_safe_app_folder(dir: &Path) -> bool {
    let Some((_, names)) = parts(dir) else {
        return false;
    };
    if names.is_empty() {
        return false;
    }
    let last = names.last().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    if SHARED_FOLDERS.contains(&last.as_str()) {
        return false;
    }
    // `C:\Users\<user>` itself is a user profile root, not an app folder.
    if names.len() == 2 && names[0].eq_ignore_ascii_case("users") {
        return false;
    }
    // A single top-level folder like `C:\Tools` could still hold an app,
    // except known system/shared roots which are already filtered above.
    true
}

fn collect_exes(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if found.len() >= FOLDER_EXES_LIMIT {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten().take(512) {
        if found.len() >= FOLDER_EXES_LIMIT {
            break;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_file() {
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                found.push(path);
            }
        } else if kind.is_dir() && depth > 0 {
            collect_exes(&path, depth - 1, found);
        }
    }
}

/// Every `.exe` in the application's dedicated folder (up to depth 2), so
/// helpers and sibling binaries are covered immediately without waiting for
/// them to launch. Returns empty if the parent is a shared directory.
pub fn folder_executables(app: &str) -> Vec<PathBuf> {
    let Some(parent) = Path::new(app).parent() else {
        return Vec::new();
    };
    if !is_safe_app_folder(parent) || !parent.is_dir() {
        return Vec::new();
    }
    let mut found = Vec::new();
    collect_exes(parent, 2, &mut found);
    found.sort_by_key(|p| lower(&p.to_string_lossy()));
    found.dedup_by(|a, b| lower(&a.to_string_lossy()) == lower(&b.to_string_lossy()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const STUDIO: &str =
        r"C:\Program Files\WindowsApps\Acme.Studio_18.35363.2.0_x64__k2v7q4rjxfjjc\app\studio.exe";
    const STUDIO_CLI: &str = r"C:\Users\me\AppData\Local\Acme-Data\acme_k2v7q4rjxfjjc\studio-cli\2.1.335\b4d854cb6e07\studio.exe";

    #[test]
    fn finds_the_folders_that_change() {
        let store = pattern(STUDIO).unwrap();
        assert_eq!(store.anchor, PathBuf::from(r"C:\Program Files\WindowsApps"));
        assert_eq!(
            store.levels,
            vec![
                Level::Package {
                    name: "acme.studio".into(),
                    arch: "x64".into(),
                    publisher: "k2v7q4rjxfjjc".into()
                },
                Level::Exact("app".into())
            ]
        );
        let code = pattern(STUDIO_CLI).unwrap();
        assert_eq!(
            code.levels,
            vec![Level::Version { squirrel: false }, Level::Hash]
        );
        let squirrel = pattern(r"C:\Users\me\AppData\Local\Discord\app-1.0.9035\Discord.exe");
        assert_eq!(
            squirrel.unwrap().levels,
            vec![Level::Version { squirrel: true }]
        );
        for fixed in [
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Users\me\AppData\Local\Programs\Atlas\Atlas.exe",
            r"D:\Games\deadbeef12\game.exe",
            "game.exe",
        ] {
            assert_eq!(pattern(fixed), None, "{fixed}");
        }
    }

    #[test]
    fn matches_other_versions_only() {
        let store = pattern(STUDIO).unwrap();
        assert!(store.matches(
            r"c:\program files\windowsapps\Acme.Studio_18.40000.1.0_x64__k2v7q4rjxfjjc\app\Studio.exe"
        ));
        for other in [
            // Another publisher, architecture, file or folder.
            r"C:\Program Files\WindowsApps\Acme.Studio_18.40000.1.0_x64__aaaaaaaaaaaaa\app\studio.exe",
            r"C:\Program Files\WindowsApps\Acme.Studio_18.40000.1.0_arm64__k2v7q4rjxfjjc\app\studio.exe",
            r"C:\Program Files\WindowsApps\Acme.Studio_18.40000.1.0_x64__k2v7q4rjxfjjc\app\other.exe",
            r"C:\Program Files\WindowsApps\Acme.Studio_18.40000.1.0_x64__k2v7q4rjxfjjc\studio.exe",
        ] {
            assert!(!store.matches(other), "{other}");
        }
        let code = pattern(STUDIO_CLI).unwrap();
        assert!(code.matches(
            r"C:\Users\me\AppData\Local\Acme-Data\acme_k2v7q4rjxfjjc\studio-cli\2.2.0\0123abcd4567\studio.exe"
        ));
        assert!(!code.matches(
            r"C:\Users\me\AppData\Local\Acme-Data\acme_k2v7q4rjxfjjc\studio-cli\latest\0123abcd4567\studio.exe"
        ));
        assert!(same_program(STUDIO_CLI, &STUDIO_CLI.to_uppercase()));
        assert!(same_program(r"C:\Apps\app.exe", r"c:/apps/APP.exe"));
        assert!(!same_program(r"C:\Apps\app.exe", r"C:\Apps\1.0\app.exe"));
    }

    #[test]
    fn expands_to_every_installed_version() {
        let root = tempfile::tempdir().unwrap();
        let make = |relative: &str| {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"").unwrap();
            path
        };
        let first = make(r"tool\2.1.335\b4d854cb6e07\tool.exe");
        let second = make(r"tool\2.2.0\0123abcd4567\tool.exe");
        make(r"tool\2.3.0\0123abcd4567\other.exe");
        make(r"tool\downloads\0123abcd4567\tool.exe");
        let found = pattern(&first.to_string_lossy()).unwrap().expand();
        let mut found: Vec<String> = found.iter().map(|p| lower(&p.to_string_lossy())).collect();
        found.sort();
        let mut wanted = vec![
            lower(&first.to_string_lossy()),
            lower(&second.to_string_lossy()),
        ];
        wanted.sort();
        assert_eq!(found, wanted);
    }

    #[test]
    fn tells_a_component_from_a_shared_tool() {
        assert!(belongs_to(STUDIO_CLI, STUDIO));
        assert!(belongs_to(
            r"C:\Users\me\AppData\Local\Programs\Atlas\resources\bin\language_server.exe",
            r"C:\Users\me\AppData\Local\Programs\Atlas\Atlas.exe"
        ));
        for tool in [
            r"C:\Program Files\nodejs\node.exe",
            r"C:\Program Files\Git\cmd\git.exe",
            r"C:\Users\me\.cargo\bin\cargo.exe",
            r"C:\Users\me\AppData\Local\Programs\photo-sync\photo-sync.exe",
        ] {
            assert!(!belongs_to(tool, STUDIO), "{tool}");
        }
        // The user name is in every profile path; it names no program.
        assert!(!belongs_to(
            r"C:\Users\acme\AppData\Local\Programs\Tool\tool.exe",
            STUDIO
        ));
    }

    /// `LUMEN_VERSIONED_EXE`: an installed program with a version in its
    /// path, such as a Store app. Run with `--ignored --nocapture`.
    #[test]
    #[ignore = "needs an installed program named by LUMEN_VERSIONED_EXE"]
    fn expands_an_installed_program() {
        let path = std::env::var("LUMEN_VERSIONED_EXE").expect("LUMEN_VERSIONED_EXE");
        let known = pattern(&path).expect("a version in the path");
        // Without administrator rights WindowsApps cannot be listed.
        if let Some(Level::Package {
            name, publisher, ..
        }) = known.levels.first()
        {
            assert!(!installed_packages(&format!("{name}_{publisher}")).is_empty());
        }
        let found = known.expand();
        println!("{found:#?}");
        assert!(found
            .iter()
            .any(|found| lower(&found.to_string_lossy()) == lower(&path)));
    }

    #[test]
    fn names_a_program() {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let notepad = format!(r"{system}\System32\notepad.exe");
        let name = program_name(&notepad);
        assert!(
            !name.is_empty() && !name.eq_ignore_ascii_case("notepad.exe"),
            "{name}"
        );
        assert_eq!(program_name(r"C:\Missing\gone.exe"), "gone.exe");
    }

    #[test]
    fn reads_the_running_processes() {
        let own = std::env::current_exe().unwrap();
        let processes = processes();
        let me = processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .expect("this test process");
        assert!(same_program(&own.to_string_lossy(), &me.path));
        assert!(me.created > 0);
    }

    fn process(pid: u32, parent: u32, created: u64, path: &str) -> Process {
        Process {
            pid,
            parent,
            created,
            path: path.into(),
        }
    }

    #[test]
    fn follows_the_process_tree() {
        let processes = [
            process(10, 1, 100, STUDIO),
            process(11, 10, 110, STUDIO_CLI),
            process(12, 11, 120, r"C:\Program Files\nodejs\node.exe"),
            process(13, 11, 121, r"C:\Program Files\nodejs\NODE.exe"),
            process(14, 12, 130, r"C:\Program Files\Git\cmd\git.exe"),
            // Its parent id belongs to a process started after it: not a child.
            process(15, 10, 90, r"C:\Tools\old.exe"),
            process(20, 1, 100, r"C:\Tools\unrelated.exe"),
            process(21, 20, 110, r"C:\Tools\child.exe"),
        ];
        let listed = |path: &str| same_program(STUDIO, path).then_some(0);
        let found = launched(&processes, listed);
        let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                STUDIO_CLI,
                r"C:\Program Files\nodejs\node.exe",
                r"C:\Program Files\Git\cmd\git.exe"
            ]
        );
        assert!(found.iter().all(|(_, origin)| *origin == 0));
    }

    #[test]
    fn folder_scope_skips_shared_roots_and_collects_helpers() {
        assert!(!is_safe_app_folder(Path::new(r"C:\")));
        assert!(!is_safe_app_folder(Path::new(r"C:\Program Files")));
        assert!(!is_safe_app_folder(Path::new(r"C:\Users\alice")));
        assert!(!is_safe_app_folder(Path::new(r"C:\Users\alice\Downloads")));
        assert!(!is_safe_app_folder(Path::new(
            r"C:\Users\alice\AppData\Local\Programs"
        )));
        assert!(is_safe_app_folder(Path::new(
            r"C:\Users\alice\AppData\Local\Programs\Claude"
        )));

        let root = tempfile::tempdir().unwrap();
        let app_dir = root.path().join("MyApp");
        let helper_dir = app_dir.join("resources").join("bin");
        let too_deep = helper_dir.join("deep");
        std::fs::create_dir_all(&too_deep).unwrap();
        let main_exe = app_dir.join("app.exe");
        let helper_exe = helper_dir.join("helper.exe");
        let deep_exe = too_deep.join("deep.exe");
        std::fs::write(&main_exe, b"").unwrap();
        std::fs::write(&helper_exe, b"").unwrap();
        std::fs::write(&deep_exe, b"").unwrap();

        let found = folder_executables(&main_exe.to_string_lossy());
        assert!(found.contains(&main_exe));
        assert!(found.contains(&helper_exe));
        assert!(!found.contains(&deep_exe));
    }
}

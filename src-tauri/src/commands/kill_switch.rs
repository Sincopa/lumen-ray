//! Settings > Kill switch: programs that may reach the network only through
//! Lumen. Windows only; see platform::kill_switch, and kill_switch_scope for
//! the versions and the programs a listed one starts.
#[cfg(windows)]
use crate::storage::repository::KillSwitch;
use crate::{
    app::state::AppState,
    domain::errors::{BackendError, Result},
};
use std::sync::Arc;
#[cfg(windows)]
use std::{collections::HashSet, path::Path, time::Duration, time::Instant};

// Other platforms only name these types in their (refusing) commands.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchApp {
    pub path: String,
    pub name: String,
    /// No version of the program is installed, or its disk is not connected.
    /// A filter it had stays for this path.
    pub missing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The listed program that started this one: Lumen added it as a part of
    /// that program.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// A version installed since the filters were, which Windows does not
    /// block yet: the service could not take it without a permission prompt.
    pub unprotected: bool,
}

/// A program a listed one started that is not a part of it, such as node.exe:
/// a filter would block it for every program that runs it, so only the user
/// adds it.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchSuggestion {
    pub path: String,
    pub name: String,
    pub origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardStatusDto {
    /// `"off" | "allowed" | "checking" | "blocked"`
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    pub frozen_count: usize,
    pub locked_count: usize,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchStatusDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard: Option<GuardStatusDto>,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchDto {
    pub enabled: bool,
    pub apps: Vec<KillSwitchApp>,
    /// Whether Windows holds the filters; absent when neither Lumen nor the
    /// service could tell (see `get_kill_switch_status`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// Some program on the list is not blocked yet (`unprotected`).
    pub pending: bool,
    pub suggestions: Vec<KillSwitchSuggestion>,
    pub freeze_processes: bool,
    pub block_launch: bool,
    pub geo_check: bool,
    pub blocked_countries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard: Option<GuardStatusDto>,
}

/// What Lumen learned this session; the filters themselves are in Windows.
#[cfg(windows)]
struct Runtime {
    /// The files last sent to the service while it did not take them, and
    /// when to try again without a change.
    failed: Option<(Vec<String>, Instant)>,
    /// Listed programs (lower case) with a version the filters do not cover,
    /// while the service does not take it.
    unprotected: HashSet<String>,
    /// Whether Windows held the filters at the last change.
    active: Option<bool>,
    /// Last live guard status reported by the service.
    guard: Option<GuardStatusDto>,
    /// Path and origin of programs listed ones started, newest first.
    suggestions: Vec<(String, String)>,
}

#[cfg(windows)]
static RUNTIME: std::sync::Mutex<Option<Runtime>> = std::sync::Mutex::new(None);

#[cfg(windows)]
fn runtime<T>(use_it: impl FnOnce(&mut Runtime) -> T) -> T {
    let mut runtime = RUNTIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    use_it(runtime.get_or_insert_with(|| Runtime {
        failed: None,
        unprotected: HashSet::new(),
        active: None,
        guard: None,
        suggestions: Vec::new(),
    }))
}

#[cfg(windows)]
fn guard_dto(snapshot: crate::platform::kill_switch_guard::GuardSnapshot) -> GuardStatusDto {
    GuardStatusDto {
        state: snapshot.state,
        country: snapshot.country,
        frozen_count: snapshot.frozen_count,
        locked_count: snapshot.locked_count,
    }
}

#[cfg(windows)]
fn apply_options(settings: &KillSwitch) -> crate::platform::kill_switch::ApplyOptions {
    if settings.enabled && !settings.apps.is_empty() {
        crate::platform::kill_switch::ApplyOptions {
            freeze_processes: settings.freeze_processes,
            block_launch: settings.block_launch,
            geo_check: settings.geo_check,
            blocked_countries: settings.blocked_countries.clone(),
        }
    } else {
        crate::platform::kill_switch::ApplyOptions::default()
    }
}

/// How often Lumen looks for new versions and programs listed ones start.
#[cfg(windows)]
const SURVEY: Duration = Duration::from_secs(3);
/// How long Lumen waits to offer the service the same files again.
#[cfg(windows)]
const RETRY: Duration = Duration::from_secs(300);
#[cfg(windows)]
const SUGGESTIONS: usize = 32;
#[cfg(windows)]
const IGNORED: usize = 256;

#[cfg(windows)]
fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

/// `active` is what the service reported, if it was asked.
#[cfg(windows)]
async fn describe(settings: KillSwitch, active: Option<bool>) -> Result<KillSwitchDto> {
    use crate::platform::{
        icons::get_app_icon,
        kill_switch_scope::{lower, program_name},
    };
    let (unprotected, known, guard, suggestions) = runtime(|runtime| {
        (
            runtime.unprotected.clone(),
            runtime.active,
            runtime.guard.clone(),
            runtime.suggestions.clone(),
        )
    });
    tokio::task::spawn_blocking(move || KillSwitchDto {
        enabled: settings.enabled,
        apps: settings
            .apps
            .iter()
            .map(|path| KillSwitchApp {
                path: path.clone(),
                name: program_name(path),
                missing: !Path::new(path).is_file(),
                icon: get_app_icon(path),
                origin: settings.origins.get(&lower(path)).cloned(),
                unprotected: settings.enabled && unprotected.contains(&lower(path)),
            })
            .collect(),
        active: active
            .or(known)
            .or_else(crate::platform::kill_switch::installed),
        pending: settings.enabled && !unprotected.is_empty(),
        suggestions: suggestions
            .into_iter()
            .filter(|_| settings.enabled)
            .map(|(path, origin)| KillSwitchSuggestion {
                name: program_name(&path),
                icon: get_app_icon(&path),
                path,
                origin,
            })
            .collect(),
        freeze_processes: settings.freeze_processes,
        block_launch: settings.block_launch,
        geo_check: settings.geo_check,
        blocked_countries: settings.blocked_countries,
        guard,
    })
    .await
    .map_err(|_| BackendError::new("KILL_SWITCH_FAILED", "Could not read the kill switch"))
}

#[cfg(windows)]
async fn save(state: &AppState, settings: KillSwitch) -> Result<()> {
    let _guard = state.mutations.lock().await;
    let mut repo = state.repository.read().await.clone();
    repo.kill_switch = settings;
    state.store.save(&repo)?;
    *state.repository.write().await = repo;
    Ok(())
}

/// Settings and the list, without asking the service: Settings opens on it.
#[cfg(windows)]
#[tauri::command]
pub async fn get_kill_switch(state: tauri::State<'_, Arc<AppState>>) -> Result<KillSwitchDto> {
    let settings = state.repository.read().await.kill_switch.clone();
    describe(settings, None).await
}

/// Whether Windows holds the filters and the live guard state. Lumen runs
/// without administrator rights and may not read them, so the service is asked;
/// it is started if needed but never installed.
#[cfg(windows)]
#[tauri::command]
pub async fn get_kill_switch_status() -> Result<KillSwitchStatusDto> {
    let local = tokio::task::spawn_blocking(crate::platform::kill_switch::installed)
        .await
        .ok()
        .flatten();
    let remote = crate::platform::kill_switch::status().await;
    let active = remote.as_ref().and_then(|s| s.active).or(local);
    let guard = remote.map(|s| guard_dto(s.guard));
    runtime(|runtime| {
        if active.is_some() {
            runtime.active = active;
        }
        if guard.is_some() {
            runtime.guard = guard.clone();
        }
    });
    Ok(KillSwitchStatusDto { active, guard })
}

/// Changes are serialized: each one replaces every filter.
#[cfg(windows)]
static CHANGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The files the filters and guard name for `apps`: each program, every
/// installed version of it, and sibling `.exe` files in its dedicated folder.
#[cfg(windows)]
fn targets(apps: &[String]) -> Vec<String> {
    use crate::platform::{
        kill_switch::{self, MAX_APPS},
        kill_switch_scope as scope,
    };
    let windows = kill_switch::windows_directory();
    let own: Vec<_> = std::env::current_exe().into_iter().collect();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    let versions: Vec<String> = apps
        .iter()
        .flat_map(|app| {
            scope::pattern(app)
                .map(|pattern| pattern.expand())
                .unwrap_or_default()
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
        })
        .collect();
    let folder_exes: Vec<String> = apps
        .iter()
        .chain(versions.iter())
        .flat_map(|app| scope::folder_executables(app))
        .map(|path| path.to_string_lossy().into_owned())
        .filter(|path| kill_switch::validate(std::slice::from_ref(path), windows.as_deref(), &own).is_ok())
        .collect();
    for path in apps
        .iter()
        .cloned()
        .chain(versions)
        .chain(folder_exes)
    {
        if seen.insert(scope::lower(&path)) {
            result.push(path);
        }
    }
    if result.len() > MAX_APPS {
        log::warn!(
            "Kill switch: {} files, only {MAX_APPS} filtered",
            result.len()
        );
        result.truncate(MAX_APPS);
    }
    result
}

/// The lower-case paths the filters cover after the service took `targets`.
#[cfg(windows)]
fn covered(targets: &[String], missing: &[String]) -> Vec<String> {
    use crate::platform::kill_switch_scope::lower;
    let missing: HashSet<String> = missing.iter().map(|path| lower(path)).collect();
    targets
        .iter()
        .map(|path| lower(path))
        .filter(|path| !missing.contains(path))
        .collect()
}

/// The settings after the user saved `apps`: Lumen's notes on programs that
/// stay are kept, and a program taken off the list is not added again.
#[cfg(windows)]
fn edited(previous: &KillSwitch, enabled: bool, apps: Vec<String>) -> KillSwitch {
    use crate::platform::kill_switch_scope::{lower, Program};
    let listed: Vec<Program> = apps.iter().map(|app| Program::new(app)).collect();
    let on_list = |path: &str| listed.iter().any(|program| program.matches(path));
    let mut origins = previous.origins.clone();
    origins.retain(|path, _| apps.iter().any(|app| lower(app) == *path));
    let mut ignored = previous.ignored.clone();
    for removed in previous.apps.iter().filter(|old| !on_list(old)) {
        let removed = lower(removed);
        if !ignored.contains(&removed) {
            ignored.push(removed);
        }
    }
    ignored.retain(|path| !apps.iter().any(|app| Program::new(path).matches(app)));
    let excess = ignored.len().saturating_sub(IGNORED);
    ignored.drain(..excess);
    KillSwitch {
        enabled,
        apps,
        origins,
        ignored,
        filtered: previous.filtered.clone(),
        freeze_processes: previous.freeze_processes,
        block_launch: previous.block_launch,
        geo_check: previous.geo_check,
        blocked_countries: previous.blocked_countries.clone(),
    }
}

#[cfg(windows)]
#[tauri::command]
pub async fn set_kill_switch(
    state: tauri::State<'_, Arc<AppState>>,
    enabled: bool,
    apps: Vec<String>,
    freeze_processes: Option<bool>,
    block_launch: Option<bool>,
    geo_check: Option<bool>,
    blocked_countries: Option<Vec<String>>,
) -> Result<KillSwitchDto> {
    use crate::platform::{kill_switch, kill_switch_guard, kill_switch_scope::Program};
    let _change = CHANGE.lock().await;
    if apps.len() > kill_switch::MAX_LISTED {
        return Err(BackendError::new(
            "KILL_SWITCH_INVALID",
            "Too many programs",
        ));
    }
    let own: Vec<_> = std::env::current_exe().into_iter().collect();
    let apps = kill_switch::validate(&apps, kill_switch::windows_directory().as_deref(), &own)?;
    // One entry per program: another version of a listed one is the same.
    let mut listed: Vec<Program> = Vec::new();
    let apps: Vec<String> = apps
        .into_iter()
        .filter(|app| {
            let known = listed.iter().any(|program| program.matches(app));
            listed.push(Program::new(app));
            !known
        })
        .collect();
    let previous = state.repository.read().await.kill_switch.clone();
    let mut settings = edited(&previous, enabled, apps);
    if let Some(value) = freeze_processes {
        settings.freeze_processes = value;
    }
    if let Some(value) = block_launch {
        settings.block_launch = value;
    }
    if let Some(value) = geo_check {
        settings.geo_check = value;
    }
    if let Some(countries) = blocked_countries {
        settings.blocked_countries = kill_switch_guard::normalize_countries(&countries);
    }
    // Filters exist only for a list that is switched on. Editing the list while
    // the switch is off, or switching on an empty one, needs no administrator
    // rights. Saving an unchanged list that is on installs it again.
    let wanted = if enabled && !settings.apps.is_empty() {
        let apps = settings.apps.clone();
        tokio::task::spawn_blocking(move || targets(&apps))
            .await
            .map_err(|_| BackendError::new("KILL_SWITCH_FAILED", "Could not read the list"))?
    } else {
        Vec::new()
    };
    let installed = previous.enabled && !previous.apps.is_empty();
    let options = apply_options(&settings);
    let mut guard_status = None;
    let active = if !wanted.is_empty() || installed {
        let applied = kill_switch::request(wanted.clone(), options, true).await?;
        settings.filtered = Some(covered(&wanted, &applied.missing));
        guard_status = Some(guard_dto(applied.guard));
        applied.active
    } else {
        // Windows should hold no filters. Ones Lumen does not know about (its
        // settings were lost, or not saved after a change) are removed when the
        // service can do it without asking.
        match kill_switch::request(Vec::new(), options, false).await {
            Ok(applied) => {
                settings.filtered = Some(Vec::new());
                guard_status = Some(guard_dto(applied.guard));
                applied.active
            }
            Err(error) => {
                log::info!("Kill switch filters not checked: {}", error.code);
                None
            }
        }
    };
    runtime(|runtime| {
        runtime.failed = None;
        runtime.unprotected.clear();
        runtime.active = active;
        if guard_status.is_some() {
            runtime.guard = guard_status;
        }
        let listed: Vec<Program> = settings.apps.iter().map(|app| Program::new(app)).collect();
        runtime
            .suggestions
            .retain(|(path, _)| enabled && !listed.iter().any(|program| program.matches(path)));
    });
    save(&state, settings.clone()).await?;
    describe(settings, active).await
}

/// Immediately unlocks every locked file, resumes every frozen process, removes
/// WFP filters, and turns the kill switch off.
#[cfg(windows)]
#[tauri::command]
pub async fn emergency_unlock_kill_switch(
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<KillSwitchDto> {
    let _change = CHANGE.lock().await;
    crate::platform::kill_switch::emergency_unlock().await?;
    let mut settings = state.repository.read().await.kill_switch.clone();
    settings.enabled = false;
    settings.filtered = Some(Vec::new());
    runtime(|runtime| {
        runtime.failed = None;
        runtime.unprotected.clear();
        runtime.active = Some(false);
        runtime.guard = Some(GuardStatusDto {
            state: "off".into(),
            country: None,
            frozen_count: 0,
            locked_count: 0,
        });
        runtime.suggestions.clear();
    });
    save(&state, settings.clone()).await?;
    describe(settings, Some(false)).await
}

/// Takes a suggested program off the suggestions for good; adding it to the
/// list brings it back.
#[cfg(windows)]
#[tauri::command]
pub async fn dismiss_kill_switch_suggestion(
    state: tauri::State<'_, Arc<AppState>>,
    path: String,
) -> Result<KillSwitchDto> {
    use crate::platform::kill_switch_scope::{lower, same_program};
    let _change = CHANGE.lock().await;
    let mut settings = state.repository.read().await.kill_switch.clone();
    let key = lower(&path);
    if !settings.ignored.contains(&key) {
        settings.ignored.push(key);
        let excess = settings.ignored.len().saturating_sub(IGNORED);
        settings.ignored.drain(..excess);
    }
    runtime(|runtime| {
        runtime
            .suggestions
            .retain(|(known, _)| !same_program(&path, known))
    });
    save(&state, settings.clone()).await?;
    describe(settings, None).await
}

/// What one look at the disk and the running programs found.
#[cfg(windows)]
struct Survey {
    settings: KillSwitch,
    /// Programs listed ones started that are not a part of them: path and origin.
    suggestions: Vec<(String, String)>,
    targets: Vec<String>,
    /// For each listed program (lower case), its installed files (lower case).
    installed: Vec<(String, Vec<String>)>,
}

/// Each program whose file is gone moves to its newest installed version: an
/// update put it in a new folder. Two entries that became one program merge.
#[cfg(windows)]
fn follow_updates(settings: &mut KillSwitch, newest: impl Fn(&str) -> Option<String>) {
    use crate::platform::kill_switch_scope::{lower, Program};
    let mut apps: Vec<String> = Vec::new();
    let mut listed: Vec<Program> = Vec::new();
    for app in std::mem::take(&mut settings.apps) {
        let app = match newest(&app) {
            Some(newest) if !Path::new(&app).is_file() => {
                if let Some(origin) = settings.origins.remove(&lower(&app)) {
                    settings.origins.insert(lower(&newest), origin);
                }
                newest
            }
            _ => app,
        };
        if !listed.iter().any(|program| program.matches(&app)) {
            listed.push(Program::new(&app));
            apps.push(app);
        }
    }
    settings.apps = apps;
}

/// Adds the programs listed ones started that are a part of them, and returns
/// the rest as suggestions. `allowed` refuses what cannot be blocked.
#[cfg(windows)]
fn adopt(
    settings: &mut KillSwitch,
    found: Vec<(String, usize)>,
    allowed: impl Fn(&str) -> bool,
) -> Vec<(String, String)> {
    use crate::platform::{
        kill_switch::MAX_LISTED,
        kill_switch_scope::{belongs_to, lower, program_name, Program},
    };
    let ignored: Vec<Program> = settings
        .ignored
        .iter()
        .map(|path| Program::new(path))
        .collect();
    let mut suggestions = Vec::new();
    for (path, origin) in found {
        let Some(program) = settings.apps.get(origin).cloned() else {
            continue;
        };
        if ignored.iter().any(|ignored| ignored.matches(&path)) || !allowed(&path) {
            continue;
        }
        let name = program_name(&program);
        if belongs_to(&path, &program) && settings.apps.len() < MAX_LISTED {
            log::info!(
                "Kill switch: {} is a part of {name}, added",
                file_name(&path)
            );
            settings.origins.insert(lower(&path), name);
            settings.apps.push(path);
        } else {
            suggestions.push((path, name));
        }
    }
    suggestions
}

#[cfg(windows)]
fn survey(mut settings: KillSwitch) -> Survey {
    use crate::platform::{kill_switch, kill_switch_scope as scope};
    follow_updates(&mut settings, |app| {
        let newest = scope::pattern(app)?.expand().into_iter().next()?;
        Some(newest.to_string_lossy().into_owned())
    });
    let programs: Vec<scope::Program> = settings
        .apps
        .iter()
        .map(|app| scope::Program::new(app))
        .collect();
    let found = scope::launched(&scope::processes(), |path| scope::find(&programs, path));
    let windows = kill_switch::windows_directory();
    let own: Vec<_> = std::env::current_exe().into_iter().collect();
    let suggestions = adopt(&mut settings, found, |path| {
        kill_switch::validate(&[path.to_owned()], windows.as_deref(), &own).is_ok()
    });
    let targets = targets(&settings.apps);
    let programs: Vec<scope::Program> = settings
        .apps
        .iter()
        .map(|app| scope::Program::new(app))
        .collect();
    let mut installed: Vec<(String, Vec<String>)> = settings
        .apps
        .iter()
        .map(|app| (scope::lower(app), Vec::new()))
        .collect();
    for target in targets.iter().filter(|target| Path::new(target).is_file()) {
        if let Some(index) = scope::find(&programs, target) {
            installed[index].1.push(scope::lower(target));
        }
    }
    Survey {
        settings,
        suggestions,
        targets,
        installed,
    }
}

/// One look: new versions, programs listed ones started, and the filters
/// brought up to date when the service can do it without asking. Whether the
/// page should show something new.
#[cfg(windows)]
async fn pass(state: &AppState) -> bool {
    use crate::platform::kill_switch_scope::{lower, Program};
    let _change = CHANGE.lock().await;
    let settings = state.repository.read().await.kill_switch.clone();
    if !settings.enabled || settings.apps.is_empty() {
        return runtime(|runtime| {
            let shown = !runtime.unprotected.is_empty() || !runtime.suggestions.is_empty();
            runtime.failed = None;
            runtime.unprotected.clear();
            runtime.suggestions.clear();
            shown
        });
    }
    let Ok(survey) = tokio::task::spawn_blocking({
        let settings = settings.clone();
        move || survey(settings)
    })
    .await
    else {
        return false;
    };
    let mut next = survey.settings;
    // Settings saved before Lumen kept `filtered`: the filters name the list.
    let known = |next: &KillSwitch| -> HashSet<String> {
        match &next.filtered {
            Some(filtered) => filtered.iter().cloned().collect(),
            None => settings.apps.iter().map(|app| lower(app)).collect(),
        }
    };
    let filtered = known(&next);
    let wanted: HashSet<String> = survey.targets.iter().map(|path| lower(path)).collect();
    let uncovered = |filtered: &HashSet<String>| -> HashSet<String> {
        survey
            .installed
            .iter()
            .filter(|(_, files)| files.iter().any(|file| !filtered.contains(file)))
            .map(|(app, _)| app.clone())
            .collect()
    };
    // Filters of files no longer installed are dropped too; that alone never
    // shows a warning.
    let stale = !filtered.is_subset(&wanted) || !uncovered(&filtered).is_empty();
    let due = stale
        && runtime(|runtime| match &runtime.failed {
            Some((targets, at)) => *targets != survey.targets || Instant::now() >= *at,
            None => true,
        });
    let mut active = None;
    let mut guard_status = None;
    if due {
        let options = apply_options(&next);
        match crate::platform::kill_switch::request(survey.targets.clone(), options, false).await {
            Ok(applied) => {
                if !applied.missing.is_empty() {
                    log::warn!(
                        "Kill switch: {} listed programs are missing",
                        applied.missing.len()
                    );
                }
                next.filtered = Some(covered(&survey.targets, &applied.missing));
                active = Some(applied.active);
                guard_status = Some(guard_dto(applied.guard));
                runtime(|runtime| runtime.failed = None);
            }
            Err(error) => {
                log::info!("Kill switch filters not refreshed: {}", error.code);
                runtime(|runtime| {
                    runtime.failed = Some((survey.targets.clone(), Instant::now() + RETRY))
                });
            }
        }
    } else if !stale {
        runtime(|runtime| runtime.failed = None);
    }
    let mut shown = false;
    if next != settings {
        match save(state, next.clone()).await {
            Ok(()) => shown = true,
            Err(error) => log::warn!("Kill switch list not saved: {}", error.code),
        }
    }
    let filtered = known(&next);
    let listed: Vec<Program> = next.apps.iter().map(|app| Program::new(app)).collect();
    let ignored: Vec<Program> = next.ignored.iter().map(|path| Program::new(path)).collect();
    runtime(|runtime| {
        let unprotected = if runtime.failed.is_some() {
            uncovered(&filtered)
        } else {
            HashSet::new()
        };
        shown |= unprotected != runtime.unprotected;
        runtime.unprotected = unprotected;
        if let Some(now) = active.filter(|now| *now != runtime.active) {
            runtime.active = now;
            shown = true;
        }
        if let Some(guard) = guard_status {
            runtime.guard = Some(guard);
        }
        let before = runtime.suggestions.clone();
        for (path, origin) in survey.suggestions.into_iter().rev() {
            runtime
                .suggestions
                .retain(|(known, _)| lower(known) != lower(&path));
            runtime.suggestions.insert(0, (path, origin));
        }
        runtime.suggestions.retain(|(path, _)| {
            !listed.iter().any(|program| program.matches(path))
                && !ignored.iter().any(|program| program.matches(path))
                && Path::new(path).is_file()
        });
        runtime.suggestions.truncate(SUGGESTIONS);
        // Order alone is no news.
        let paths = |list: &[(String, String)]| -> HashSet<String> {
            list.iter().map(|(path, _)| lower(path)).collect()
        };
        shown |= paths(&before) != paths(&runtime.suggestions);
    });
    shown
}

/// Keeps the filters in step with what is installed and running while the
/// switch is on: a new version of a listed program is added as soon as it is
/// installed, and so is a part of one that it starts (see kill_switch_scope).
/// The first look, at launch, also reinstalls filters a program that was
/// missing lacked. The filters are persistent, so a service that cannot be
/// reached (an update of Lumen waits for its prompt) leaves them in place.
#[cfg(windows)]
pub fn watch(state: Arc<AppState>, app: tauri::AppHandle) {
    use tauri::Emitter;
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(SURVEY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if pass(&state).await {
                let _ = app.emit("kill-switch://changed", ());
            }
        }
    });
}

#[cfg(not(windows))]
fn unsupported() -> BackendError {
    BackendError::new(
        "PLATFORM_UNSUPPORTED",
        "The kill switch is available on Windows only",
    )
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn get_kill_switch(_state: tauri::State<'_, Arc<AppState>>) -> Result<KillSwitchDto> {
    Err(unsupported())
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn set_kill_switch(
    _state: tauri::State<'_, Arc<AppState>>,
    _enabled: bool,
    _apps: Vec<String>,
    _freeze_processes: Option<bool>,
    _block_launch: Option<bool>,
    _geo_check: Option<bool>,
    _blocked_countries: Option<Vec<String>>,
) -> Result<KillSwitchDto> {
    Err(unsupported())
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn get_kill_switch_status() -> Result<KillSwitchStatusDto> {
    Err(unsupported())
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn dismiss_kill_switch_suggestion(
    _state: tauri::State<'_, Arc<AppState>>,
    _path: String,
) -> Result<KillSwitchDto> {
    Err(unsupported())
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn emergency_unlock_kill_switch(
    _state: tauri::State<'_, Arc<AppState>>,
) -> Result<KillSwitchDto> {
    Err(unsupported())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const STUDIO: &str =
        r"C:\Program Files\WindowsApps\Acme.Studio_18.0.0.0_x64__k2v7q4rjxfjjc\app\studio.exe";
    const CLI: &str = r"C:\Users\me\AppData\Local\Acme-Data\acme_k2v7q4rjxfjjc\studio-cli\2.1.335\b4d854cb6e07\studio.exe";
    const NODE: &str = r"C:\Program Files\nodejs\node.exe";

    fn list(apps: &[&str]) -> KillSwitch {
        KillSwitch {
            enabled: true,
            apps: apps.iter().map(|app| app.to_string()).collect(),
            ..KillSwitch::default()
        }
    }

    #[test]
    fn adds_parts_and_suggests_tools() {
        let mut settings = list(&[STUDIO]);
        let found = vec![(CLI.to_owned(), 0), (NODE.to_owned(), 0)];
        let suggestions = adopt(&mut settings, found, |_| true);
        assert_eq!(settings.apps, vec![STUDIO, CLI]);
        assert_eq!(
            settings
                .origins
                .get(&CLI.to_lowercase())
                .map(String::as_str),
            Some("studio.exe")
        );
        assert_eq!(
            suggestions,
            vec![(NODE.to_owned(), "studio.exe".to_owned())]
        );
        // What cannot be blocked, or was taken off the list, is left alone.
        let mut settings = list(&[STUDIO]);
        settings.ignored = vec![CLI.to_lowercase()];
        let found = vec![(CLI.to_owned(), 0), (NODE.to_owned(), 0)];
        assert!(adopt(&mut settings, found, |path| path != NODE).is_empty());
        assert_eq!(settings.apps, vec![STUDIO]);
    }

    #[test]
    fn a_program_taken_off_stays_off() {
        let mut previous = list(&[STUDIO, CLI]);
        previous
            .origins
            .insert(CLI.to_lowercase(), "studio.exe".to_owned());
        let settings = edited(&previous, true, vec![STUDIO.to_owned()]);
        assert!(settings.origins.is_empty());
        assert_eq!(settings.ignored, vec![CLI.to_lowercase()]);
        // Adding it again, in any version, takes it off the ignored list.
        let newer = CLI.replace("2.1.335", "2.2.0");
        let settings = edited(&settings, true, vec![STUDIO.to_owned(), newer]);
        assert!(settings.ignored.is_empty());
    }

    #[test]
    fn a_moved_program_follows_its_update() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join(r"tool\1.0.0\tool.exe");
        let new = root.path().join(r"tool\1.1.0\tool.exe");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, b"").unwrap();
        let (old, new) = (
            old.to_string_lossy().into_owned(),
            new.to_string_lossy().into_owned(),
        );
        let mut settings = list(&[&old, &new]);
        settings
            .origins
            .insert(old.to_lowercase(), "app.exe".to_owned());
        follow_updates(&mut settings, |_| Some(new.clone()));
        assert_eq!(settings.apps, vec![new.clone()]);
        assert_eq!(
            settings
                .origins
                .get(&new.to_lowercase())
                .map(String::as_str),
            Some("app.exe")
        );
        // A program still in its place stays there.
        let mut settings = list(&[&new]);
        follow_updates(&mut settings, |_| Some(old.clone()));
        assert_eq!(settings.apps, vec![new]);
    }

    /// `LUMEN_LISTED`: a running program. Prints what a look at this machine
    /// adds and suggests. Run with `--ignored --nocapture`.
    #[test]
    #[ignore = "needs a running program named by LUMEN_LISTED"]
    fn surveys_this_machine() {
        let listed = std::env::var("LUMEN_LISTED").expect("LUMEN_LISTED");
        let found = survey(list(&[&listed]));
        println!("list: {:#?}", found.settings.apps);
        println!("origins: {:#?}", found.settings.origins);
        println!("suggestions: {:#?}", found.suggestions);
        println!("files: {:#?}", found.targets);
        assert!(found.targets.len() >= found.settings.apps.len());
    }

    /// Installs real filters for a copy of curl with a version in its path,
    /// then updates it the way installers do: a new version folder, the old
    /// one removed. The look Lumen takes every few seconds moves the list to
    /// the new version and filters it. Needs an elevated shell and internet
    /// access; `LUMEN_PHYSICAL_IP` as for kill_switch_blocks_a_listed_program.
    #[test]
    #[ignore]
    fn a_new_version_is_blocked_too() {
        use crate::platform::kill_switch::{apply, clear, Restore};
        let _restore = Restore::take();
        let physical = std::env::var("LUMEN_PHYSICAL_IP").ok();
        let root = tempfile::tempdir().unwrap();
        let install = |version: &str| {
            let folder = root.path().join("tool").join(version);
            std::fs::create_dir_all(&folder).unwrap();
            let curl = folder.join("curl-kill-switch-test.exe");
            std::fs::copy(r"C:\Windows\System32\curl.exe", &curl).unwrap();
            curl
        };
        // Online: through LumenTun if there is one, else at all.
        let online = |curl: &Path| {
            let mut command = std::process::Command::new(curl);
            command.args(["-sS", "-o", "NUL", "--max-time", "8"]);
            if let Some(address) = physical.as_deref() {
                command.args(["--interface", address]);
            }
            command
                .arg("https://www.microsoft.com")
                .status()
                .unwrap()
                .success()
        };
        let old = install("1.0.0");
        assert!(online(&old), "curl works before the filters");
        let settings = list(&[&old.to_string_lossy()]);
        apply(&survey(settings.clone()).targets).unwrap();
        let blocked_before = !online(&old);
        let new = install("1.1.0");
        std::fs::remove_dir_all(old.parent().unwrap()).unwrap();
        let update_unseen = online(&new);
        let next = survey(settings);
        apply(&next.targets).unwrap();
        let blocked_after = !online(&new);
        clear().unwrap();
        let restored = online(&new);
        assert!(blocked_before, "the listed version reached the internet");
        assert!(
            update_unseen,
            "the new version was blocked before Lumen saw it"
        );
        assert_eq!(next.settings.apps, vec![new.to_string_lossy().into_owned()]);
        assert!(blocked_after, "the new version reached the internet");
        assert!(restored, "the program stayed blocked after clear");
    }

    #[test]
    fn earlier_settings_have_no_filter_note() {
        let earlier: KillSwitch =
            serde_json::from_str(r#"{"enabled":true,"apps":["C:\\A\\a.exe"]}"#).unwrap();
        assert_eq!(earlier.apps, vec![r"C:\A\a.exe"]);
        assert_eq!(earlier.filtered, None);
        assert!(earlier.origins.is_empty() && earlier.ignored.is_empty());
    }

    #[test]
    fn missing_files_are_not_covered() {
        let targets = vec![r"C:\A\a.exe".to_owned(), r"C:\B\b.exe".to_owned()];
        assert_eq!(
            covered(&targets, &[r"C:\B\B.exe".to_owned()]),
            vec![r"c:\a\a.exe".to_owned()]
        );
    }
}

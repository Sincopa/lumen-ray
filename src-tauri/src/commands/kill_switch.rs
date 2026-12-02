//! Settings > Kill switch: programs that may reach the network only through
//! Lumen. Windows only; see platform::kill_switch.
#[cfg(windows)]
use crate::storage::repository::KillSwitch;
use crate::{
    app::state::AppState,
    domain::errors::{BackendError, Result},
};
use std::sync::Arc;

// Other platforms only name these types in their (refusing) commands.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchApp {
    pub path: String,
    pub name: String,
    /// The file is gone (the program was removed or moved by an update): it
    /// has no filter until it is added again from its new place.
    pub missing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchDto {
    pub enabled: bool,
    pub apps: Vec<KillSwitchApp>,
    /// Whether Windows holds the filters; absent when Lumen may not read them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
}

#[cfg(windows)]
async fn describe(settings: KillSwitch) -> Result<KillSwitchDto> {
    tokio::task::spawn_blocking(move || KillSwitchDto {
        enabled: settings.enabled,
        apps: settings
            .apps
            .iter()
            .map(|path| {
                let file = std::path::Path::new(path);
                KillSwitchApp {
                    path: path.clone(),
                    name: file
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone()),
                    missing: !file.is_file(),
                    icon: crate::platform::icons::get_app_icon(path),
                }
            })
            .collect(),
        active: crate::platform::kill_switch::installed(),
    })
    .await
    .map_err(|_| BackendError::new("KILL_SWITCH_FAILED", "Could not read the kill switch"))
}

#[cfg(windows)]
#[tauri::command]
pub async fn get_kill_switch(state: tauri::State<'_, Arc<AppState>>) -> Result<KillSwitchDto> {
    let settings = state.repository.read().await.kill_switch.clone();
    describe(settings).await
}

/// Changes are serialized: each one replaces every filter.
#[cfg(windows)]
static CHANGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(windows)]
#[tauri::command]
pub async fn set_kill_switch(
    state: tauri::State<'_, Arc<AppState>>,
    enabled: bool,
    apps: Vec<String>,
) -> Result<KillSwitchDto> {
    use crate::platform::kill_switch;
    let _change = CHANGE.lock().await;
    let own: Vec<_> = std::env::current_exe().into_iter().collect();
    let apps = kill_switch::validate(&apps, kill_switch::windows_directory().as_deref(), &own)?;
    let previous = state.repository.read().await.kill_switch.clone();
    // Filters exist only for a list that is switched on. Editing the list while
    // the switch is off, or switching on an empty one, needs no administrator
    // rights. Saving an unchanged list that is on installs it again.
    let wanted = if enabled { apps.clone() } else { Vec::new() };
    let installed = previous.enabled && !previous.apps.is_empty();
    if !wanted.is_empty() || installed {
        kill_switch::request(wanted, true).await?;
    }
    let settings = KillSwitch { enabled, apps };
    {
        let _guard = state.mutations.lock().await;
        let mut repo = state.repository.read().await.clone();
        repo.kill_switch = settings.clone();
        state.store.save(&repo)?;
        *state.repository.write().await = repo;
    }
    describe(settings).await
}

/// Reinstall the saved filters at launch when the service can do it without
/// asking: after an update of Lumen, or a program that was missing is back.
/// The filters are persistent, so a service that cannot be reached leaves the
/// previous ones in place.
#[cfg(windows)]
pub fn restore(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let settings = state.repository.read().await.kill_switch.clone();
        if !settings.enabled {
            return;
        }
        let _change = CHANGE.lock().await;
        match crate::platform::kill_switch::request(settings.apps, false).await {
            Ok(missing) if !missing.is_empty() => {
                log::warn!("Kill switch: {} listed programs are missing", missing.len())
            }
            Ok(_) => {}
            Err(error) => log::info!("Kill switch filters not refreshed: {}", error.code),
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
) -> Result<KillSwitchDto> {
    Err(unsupported())
}

use crate::{
    app::state::AppState,
    domain::errors::{BackendError, Result},
    xray::geo::{self, GeoDatabaseInfo, GeoUpdateCheck},
};
use std::sync::Arc;
use tauri::Emitter;

#[tauri::command]
pub async fn get_geo_database_info(
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<GeoDatabaseInfo> {
    let data = state.data.clone();
    tokio::task::spawn_blocking(move || geo::info(&data))
        .await
        .map_err(|_| BackendError::new("GEO_UPDATE_FAILED", "Could not inspect geo databases"))
}

#[tauri::command]
pub async fn check_geo_update(
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<GeoUpdateCheck> {
    geo::check(&state.data).await
}

#[tauri::command]
pub async fn update_geo_databases(
    state: tauri::State<'_, Arc<AppState>>,
    app: tauri::AppHandle,
) -> Result<GeoDatabaseInfo> {
    let _guard = state.updates.lock().await;
    let core = state.core.read().await.clone();
    let previous = std::fs::read(geo::metadata_path(&state.data)).ok();
    let progress_app = app.clone();
    let mut reported: Option<u64> = None;
    let (info, changed) = geo::update(&state.data, &core, move |downloaded, total| {
        let step = downloaded.saturating_mul(100).checked_div(total);
        if step.is_none() || step != reported {
            reported = step;
            let _ = progress_app.emit("geo-update-progress", (downloaded, total));
        }
    })
    .await?;
    if !changed {
        return Ok(info);
    }
    let generation = state
        .connection_generation
        .load(std::sync::atomic::Ordering::Acquire);
    let active = state
        .snapshot
        .read()
        .await
        .info
        .as_ref()
        .map(|i| i.server_id.clone());
    let apply = async {
        let repo = state.repository.read().await.clone();
        if let Some(id) = &repo.selected_server_id {
            let config = crate::xray::config::build(&repo, id, 10808, 10809, false)?;
            crate::engine::xray::validate(
                &core,
                &serde_json::to_vec(&config)
                    .map_err(|_| crate::domain::errors::BackendError::invalid())?,
            )
            .await?;
        }
        if let Some(id) = &active {
            crate::services::vpn_service::connect_if_current(&state, &app, id.clone(), generation)
                .await?;
        }
        Ok::<_, crate::domain::errors::BackendError>(())
    }
    .await;
    if let Err(error) = apply {
        if let Some(previous) = previous {
            geo::restore_metadata(&state.data, &previous)?;
            if let Some(id) = active.filter(|_| error.code != "CANCELLED") {
                let _ = crate::services::vpn_service::connect_if_current(
                    &state,
                    &app,
                    id,
                    generation + 1,
                )
                .await;
            }
        }
        return Err(error);
    }
    if active.is_none() {
        let warm_state = state.inner().clone();
        tauri::async_runtime::spawn(async move {
            crate::services::vpn_service::prewarm(&warm_state).await;
        });
    }
    Ok(info)
}

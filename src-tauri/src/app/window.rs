use tauri::Manager;

pub fn reveal(app: &tauri::AppHandle) -> Option<tauri::WebviewWindow> {
    let window = app.get_webview_window("main")?;
    set_background(&window, false);
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    Some(window)
}

pub fn conceal(window: &tauri::WebviewWindow) {
    let _ = window.hide();
    set_background(window, true);
}

pub fn follow_state(window: &tauri::Window) {
    let Some(window) = window.app_handle().get_webview_window(window.label()) else {
        return;
    };
    let hidden = !window.is_visible().unwrap_or(true) || window.is_minimized().unwrap_or(false);
    set_background(&window, hidden);
}

#[cfg(windows)]
fn set_background(window: &tauri::WebviewWindow, background: bool) {
    use std::sync::atomic::{AtomicU8, Ordering};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows_core::Interface;
    static STATE: AtomicU8 = AtomicU8::new(0);
    let next = if background { 2 } else { 1 };
    if STATE.swap(next, Ordering::SeqCst) == next {
        return;
    }
    let _ = window.with_webview(move |webview| unsafe {
        let controller = webview.controller();
        let _ = controller.SetIsVisible(!background);
        if let Ok(core) = controller
            .CoreWebView2()
            .and_then(|core| core.cast::<ICoreWebView2_19>())
        {
            let _ = core.SetMemoryUsageTargetLevel(if background {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            });
        }
    });
}

#[cfg(not(windows))]
fn set_background(_window: &tauri::WebviewWindow, _background: bool) {}

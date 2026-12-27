//! Tauri IPC Command Handlers for `orbitdesk-settings.exe` matching `src/shared/ipc.ts` 1-to-1.
//!
//! All config mutations persist atomically to `%APPDATA%\OrbitDesk\orbitdesk.config.json`
//! so the running pure-Rust native host (`orbitdesk.exe`) hot-reloads changes immediately.

use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::schema::{
    AuditLogEntry, BootstrapPayload, DiagnosticsSnapshot, HitShape, OrbitDeskConfig,
    RestoreTrashResult, RuntimeSnapshot, SystemBarConfig, ToastEvent, TrashOutcome, TrashStats,
};
use crate::state::AppState;

pub fn emit_state_updated(app: &AppHandle, payload: &BootstrapPayload) {
    let _ = app.emit("orbitdesk://state-updated", payload);
}

pub fn emit_toast(app: &AppHandle, level: &str, title: &str, detail: Option<String>) {
    let _ = app.emit(
        "orbitdesk://toast",
        ToastEvent {
            level: level.to_string(),
            title: title.to_string(),
            detail,
        },
    );
}

pub fn sync_webview_memory_level(app: &AppHandle, low_memory: bool) {
    #[cfg(target_os = "windows")]
    crate::platform::windows::webview_perf::apply_memory_level_to_settings_window(app, low_memory);
    #[cfg(not(target_os = "windows"))]
    let _ = (app, low_memory);
}

#[tauri::command]
pub fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapPayload, String> {
    Ok(state.bootstrap_payload())
}

#[tauri::command]
pub fn sync_desktop_now(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BootstrapPayload, String> {
    let (payload, _changed) = state.sync_desktop_now()?;
    emit_state_updated(&app, &payload);
    Ok(payload)
}

#[tauri::command]
pub fn auto_classify_desktop(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BootstrapPayload, String> {
    let payload = state.auto_classify_desktop()?;
    emit_state_updated(&app, &payload);
    emit_toast(
        &app,
        "info",
        "已完成桌面智能分类",
        Some("所有桌面原文件保持原位未移动，仅更新物理投影布局".to_string()),
    );
    Ok(payload)
}

#[tauri::command]
pub fn launch_item(
    state: State<'_, AppState>,
    target_path: String,
    args: Option<String>,
) -> Result<(), String> {
    state
        .platform
        .launch_item(&target_path, args.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn trash_files(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<Vec<TrashOutcome>, String> {
    let outcomes = state.platform.move_to_trash(&paths);

    let mut records = Vec::new();
    let mut blocked_messages = Vec::new();

    for outcome in &outcomes {
        if outcome.success {
            if let Some(rec) = outcome.record.clone() {
                records.push(rec);
            }
        } else if let Some(reason) = &outcome.blocked_reason {
            blocked_messages.push(format!("{}: {}", outcome.file_name, reason));
        }
    }

    if !records.is_empty() {
        let payload = state.record_trashed_items(records)?;
        emit_state_updated(&app, &payload);
    } else {
        let (_stats, payload) = state.refresh_trash_stats(false);
        emit_state_updated(&app, &payload);
    }

    if !blocked_messages.is_empty() {
        emit_toast(
            &app,
            "warn",
            "有项目未能确认回收，请核对系统回收站",
            Some(blocked_messages.join(" | ")),
        );
    }

    Ok(outcomes)
}

#[tauri::command]
pub fn restore_last_trashed(
    app: AppHandle,
    state: State<'_, AppState>,
    record_id: Option<String>,
) -> Result<RestoreTrashResult, String> {
    let record = state.trash_record(record_id.as_deref())
        .ok_or_else(|| "没有匹配的回收记录，请打开系统回收站".to_string())?;
    let res = state.platform.restore_record(&record).map_err(|e| e.to_string())?;

    if res.restored {
        let payload = state.remove_restored_history_entry(&record.id)?;
        emit_state_updated(&app, &payload);
        emit_toast(&app, "info", "已从回收站撤回文件", res.file_name.clone());
    } else {
        emit_toast(&app, "warn", "未能撤回文件", Some(res.message.clone()));
    }

    Ok(res)
}

#[tauri::command]
pub fn open_trash_folder(state: State<'_, AppState>) -> Result<(), String> {
    state
        .platform
        .open_trash_folder()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn empty_trash(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.platform.empty_trash().map_err(|e| e.to_string())?;
    let (_stats, payload) = state.refresh_trash_stats(true);
    emit_state_updated(&app, &payload);
    Ok(())
}

#[tauri::command]
pub fn query_trash_stats(state: State<'_, AppState>) -> Result<TrashStats, String> {
    state
        .platform
        .query_trash_stats()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_native_icons_hidden(
    app: AppHandle,
    state: State<'_, AppState>,
    hidden: bool,
) -> Result<RuntimeSnapshot, String> {
    let (runtime, payload) = state.set_native_icons_hidden(hidden)?;
    emit_state_updated(&app, &payload);
    Ok(runtime)
}

#[tauri::command]
pub fn set_paused_takeover(
    app: AppHandle,
    state: State<'_, AppState>,
    paused: bool,
) -> Result<RuntimeSnapshot, String> {
    let (runtime, payload) = state.set_paused_takeover(paused)?;
    emit_state_updated(&app, &payload);
    Ok(runtime)
}

#[tauri::command]
pub fn set_edit_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<BootstrapPayload, String> {
    let payload = state.set_edit_mode(enabled);
    emit_state_updated(&app, &payload);
    Ok(payload)
}

#[tauri::command]
pub fn complete_onboarding(
    app: AppHandle,
    state: State<'_, AppState>,
    hide_native_icons: bool,
) -> Result<BootstrapPayload, String> {
    let payload = state.complete_onboarding(hide_native_icons)?;
    emit_state_updated(&app, &payload);
    Ok(payload)
}

#[tauri::command]
pub fn set_theme(
    app: AppHandle,
    state: State<'_, AppState>,
    theme_id: String,
) -> Result<OrbitDeskConfig, String> {
    let (config, payload) = state.set_theme(&theme_id)?;
    emit_state_updated(&app, &payload);
    Ok(config)
}

#[tauri::command]
pub fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: OrbitDeskConfig,
) -> Result<OrbitDeskConfig, String> {
    let (saved, payload) = state.update_config(config)?;
    sync_webview_memory_level(&app, saved.performance.low_memory_web_view);
    emit_state_updated(&app, &payload);
    Ok(saved)
}

#[tauri::command]
pub fn update_canvas_hit_regions(
    _state: State<'_, AppState>,
    _shapes: Vec<HitShape>,
    _dpr: f64,
) -> Result<(), String> {
    // Desktop hit-testing is handled natively inside `orbitdesk.exe` (Phase 4).
    Ok(())
}

#[tauri::command]
pub fn set_launch_at_startup(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<BootstrapPayload, String> {
    let payload = state.set_launch_at_startup(enabled)?;
    emit_state_updated(&app, &payload);
    Ok(payload)
}

#[tauri::command]
pub fn apply_system_bar_config(
    app: AppHandle,
    state: State<'_, AppState>,
    bar_config: SystemBarConfig,
) -> Result<BootstrapPayload, String> {
    let payload = state.apply_system_bar_config(bar_config)?;
    emit_state_updated(&app, &payload);
    if let Some(reason) = payload.runtime.system_bar_capabilities.degraded_reason.clone() {
        emit_toast(&app, "warn", "任务栏美化已安全降级", Some(reason));
    }
    Ok(payload)
}

#[tauri::command]
pub fn restore_system_bar(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BootstrapPayload, String> {
    let payload = state.restore_system_bar()?;
    emit_state_updated(&app, &payload);
    emit_toast(&app, "info", "已恢复原生系统任务栏", None);
    Ok(payload)
}

#[tauri::command]
pub fn get_security_audit_log(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<AuditLogEntry>, String> {
    Ok(state
        .platform
        .read_security_audit_log(limit.unwrap_or(50)))
}

#[tauri::command]
pub fn export_config_json(state: State<'_, AppState>) -> Result<String, String> {
    state.export_config_json()
}

#[tauri::command]
pub fn import_config_json(
    app: AppHandle,
    state: State<'_, AppState>,
    json: String,
) -> Result<BootstrapPayload, String> {
    let imported = state.import_config_json(&json)?;
    sync_webview_memory_level(&app, imported.config.performance.low_memory_web_view);
    emit_state_updated(&app, &imported);
    emit_toast(&app, "info", "配置已导入并生效", None);
    Ok(imported)
}

#[tauri::command]
pub fn reset_config_to_defaults(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BootstrapPayload, String> {
    let reset = state.reset_config_to_defaults()?;
    sync_webview_memory_level(&app, reset.config.performance.low_memory_web_view);
    emit_state_updated(&app, &reset);
    emit_toast(&app, "info", "已重置为默认配置", None);
    Ok(reset)
}

#[tauri::command]
pub fn get_diagnostics(state: State<'_, AppState>) -> Result<DiagnosticsSnapshot, String> {
    Ok(state.build_diagnostics())
}

#[tauri::command]
pub fn open_settings_window(app: AppHandle) -> Result<(), String> {
    open_or_focus_settings_window(&app)
}

pub fn open_or_focus_settings_window(app: &AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }

    let _win = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("OrbitDesk 控制中心")
        .inner_size(980.0, 680.0)
        .min_inner_size(760.0, 520.0)
        .center()
        .resizable(true)
        .decorations(true)
        .build()
        .map_err(|e| format!("Failed to create settings window: {e}"))?;

    Ok(())
}

/// Launch sibling pure-Rust desktop host (`orbitdesk.exe`) if not already running.
/// Returns `true` if a new host process was launched, `false` if already running.
#[tauri::command]
pub fn launch_native_host(app: AppHandle) -> Result<bool, String> {
    #[cfg(target_os = "windows")]
    {
        let launched = crate::platform::windows::webview_perf::launch_native_host_process()?;
        if launched {
            emit_toast(
                &app,
                "info",
                "已启动桌面引力场",
                Some("纯 Rust 桌面宿主 (orbitdesk.exe) 已启动，关闭本窗口后保持 0 WebView2 常驻".to_string()),
            );
        } else {
            emit_toast(
                &app,
                "info",
                "桌面引力场已在运行",
                Some("检测到 orbitdesk.exe 原生宿主已在线".to_string()),
            );
        }
        Ok(launched)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Err("当前平台暂不支持一键启动原生桌面宿主".to_string())
    }
}

/// Request a normal exit and keep settings open if recovery cannot be confirmed.
#[tauri::command]
pub fn request_graceful_exit(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    crate::platform::windows::webview_perf::terminate_native_host_gracefully()?;

    app.exit(0);
    Ok(())
}

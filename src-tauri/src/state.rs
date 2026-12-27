//! Canonical Application State, Atomic Config Persistence, Smart Desktop Classifier,
//! Offline Diff Sync & Self-Heal.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::platform::{
    append_rolling_app_log, config_root_dir, create_platform_adapter, write_file_atomic,
    PlatformAdapter,
};
use crate::schema::{
    AnchorItem, AnchorMorphology, AnchorSourceType, BlackHoleConfig, BootstrapPayload,
    CanvasViewportOrigin, DesktopProjectionConfig, DiagnosticsSnapshot, HoverStyle,
    InteractionMode, MonitorAnchorCoord, MonitorDescriptor, MorphologyConfig, OrbitDeskConfig,
    PerformanceConfig, PhysicsAnchor, PhysicsParams, RuntimeSnapshot, SnapEdge, SyncSummary,
    SystemBarCapabilities, SystemBarConfig, SystemBarStyleMode, TargetFps, ThemeConfig, ThemeId,
    TrashStats, TrashedItemRecord, CURRENT_SCHEMA_VERSION,
};

const MAX_TRASH_HISTORY: usize = 30;
const DEFAULT_MAX_VISIBLE_ITEMS: usize = 14;
const DEFAULT_ICON_CACHE_SIZE_PX: u32 = 64;

pub struct AppState {
    pub platform: Arc<dyn PlatformAdapter>,
    inner: Mutex<StateInner>,
}

#[path = "../../crates/shared/config_store.rs"]
mod config_store;

struct StateInner {
    saved: OrbitDeskConfig,
    config: OrbitDeskConfig,
    revision: u64,
    edit_mode: bool,
    paused_by_user: bool,
    hibernated: bool,
    native_icons_hidden_actual: bool,
    launch_at_startup_actual: bool,
    trash_stats: TrashStats,
    monitors: Vec<MonitorDescriptor>,
    canvas_viewport_origin: CanvasViewportOrigin,
    canvas_physical_rect: Option<(i32, i32, i32, i32)>,
    system_bar_capabilities: SystemBarCapabilities,
    sync_summary: SyncSummary,
}

impl AppState {
    pub fn initialize() -> Self {
        let platform = create_platform_adapter();

        let monitors = platform.list_monitors().unwrap_or_else(|_| {
            vec![MonitorDescriptor {
                id: "primary".to_string(),
                name: "Primary Display".to_string(),
                is_primary: true,
                scale_factor: 1.0,
                work_x: 0,
                work_y: 0,
                work_width: 1920,
                work_height: 1080,
            }]
        });

        let primary = monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .cloned()
            .unwrap_or(MonitorDescriptor {
                id: "primary".to_string(),
                name: "Primary Display".to_string(),
                is_primary: true,
                scale_factor: 1.0,
                work_x: 0,
                work_y: 0,
                work_width: 1920,
                work_height: 1080,
            });
        let primary_id = primary.id.clone();

        let mut config = config_store::load_initial(&primary_id);
        let mut saved = config.clone();
        let sync_summary = reconcile_desktop_entries(platform.as_ref(), &mut config, &primary_id);

        // Reflect true startup registration state without mutating live desktop session on Settings launch
        let launch_at_startup_actual = platform.get_launch_at_startup();
        config.performance.launch_at_startup = launch_at_startup_actual;

        if !config_file_path().is_file()
            || sync_summary.added_offline > 0
            || sync_summary.removed_offline > 0
        {
            if let Err(e) = config_store::commit(&config_file_path(), &config_backup_path(), &saved, &mut config) {
                eprintln!("OrbitDesk initialization: {e}");
            }
            saved = config.clone();
        }

        let system_bar_capabilities = platform.get_system_bar_capabilities();
        let native_icons_hidden_actual = platform
            .is_native_desktop_icons_hidden()
            .unwrap_or(config.desktop.native_icons_hidden);
        let trash_stats = platform.query_trash_stats().unwrap_or_default();

        let scale = primary.scale_factor.max(1.0);
        let initial_origin = CanvasViewportOrigin {
            x: 0.0,
            y: 0.0,
            monitor_width: (primary.work_width as f64) / scale,
            monitor_height: (primary.work_height as f64) / scale,
            is_compacted: config.performance.compact_canvas_bounds,
        };

        Self {
            platform,
            inner: Mutex::new(StateInner {
                saved,
                config,
                revision: 1,
                edit_mode: false,
                paused_by_user: false,
                hibernated: false,
                native_icons_hidden_actual,
                launch_at_startup_actual,
                trash_stats,
                monitors,
                canvas_viewport_origin: initial_origin,
                canvas_physical_rect: None,
                system_bar_capabilities,
                sync_summary,
            }),
        }
    }

    fn lock_inner(&self) -> MutexGuard<'_, StateInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn bootstrap_payload(&self) -> BootstrapPayload {
        let guard = self.lock_inner();
        build_bootstrap_payload(&guard, self.platform.platform_name())
    }

    pub fn config_snapshot(&self) -> OrbitDeskConfig {
        let guard = self.lock_inner();
        guard.config.clone()
    }

    pub fn system_bar_config(&self) -> SystemBarConfig {
        let guard = self.lock_inner();
        guard.config.system_bar.clone()
    }

    pub fn primary_monitor(&self) -> MonitorDescriptor {
        let guard = self.lock_inner();
        guard
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| guard.monitors.first())
            .cloned()
            .unwrap_or(MonitorDescriptor {
                id: "primary".to_string(),
                name: "Primary Display".to_string(),
                is_primary: true,
                scale_factor: 1.0,
                work_x: 0,
                work_y: 0,
                work_width: 1920,
                work_height: 1080,
            })
    }

    pub fn performance_config(&self) -> PerformanceConfig {
        let guard = self.lock_inner();
        guard.config.performance.clone()
    }

    pub fn is_paused_by_user(&self) -> bool {
        let guard = self.lock_inner();
        guard.paused_by_user
    }

    pub fn is_edit_mode(&self) -> bool {
        let guard = self.lock_inner();
        guard.edit_mode
    }

    pub fn is_hibernated(&self) -> bool {
        let guard = self.lock_inner();
        guard.hibernated
    }

    pub fn is_onboarding_completed(&self) -> bool {
        let guard = self.lock_inner();
        guard.config.desktop.onboarding_completed
    }

    pub fn is_native_icons_hidden_actual(&self) -> bool {
        let guard = self.lock_inner();
        guard.native_icons_hidden_actual
    }

    pub fn last_canvas_physical_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let guard = self.lock_inner();
        guard.canvas_physical_rect
    }

    /// Update stored `CanvasViewportOrigin` and applied physical rect in `AppState`.
    pub fn set_canvas_bounds_state(
        &self,
        origin: CanvasViewportOrigin,
        phys_rect: (i32, i32, i32, i32),
    ) -> bool {
        let mut guard = self.lock_inner();
        let origin_changed = (guard.canvas_viewport_origin.x - origin.x).abs() > 0.5
            || (guard.canvas_viewport_origin.y - origin.y).abs() > 0.5
            || (guard.canvas_viewport_origin.monitor_width - origin.monitor_width).abs() > 0.5
            || (guard.canvas_viewport_origin.monitor_height - origin.monitor_height).abs() > 0.5
            || guard.canvas_viewport_origin.is_compacted != origin.is_compacted;

        guard.canvas_viewport_origin = origin;
        guard.canvas_physical_rect = Some(phys_rect);
        if origin_changed {
            guard.revision += 1;
        }
        origin_changed
    }

    /// Build live memory + WebView2 optimization diagnostics snapshot.
    pub fn build_diagnostics(&self) -> DiagnosticsSnapshot {
        let (app_private_mb, webview_total_private_mb, webview_total_working_set_mb, process_count) =
            self.platform.query_process_diagnostics();

        #[cfg(target_os = "windows")]
        let low_memory_applied = crate::platform::windows::webview_perf::is_low_memory_applied();
        #[cfg(not(target_os = "windows"))]
        let low_memory_applied = false;

        let guard = self.lock_inner();
        let primary = guard
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| guard.monitors.first());
        let (canvas_w, canvas_h) = guard
            .canvas_physical_rect
            .map(|(_, _, w, h)| (w, h))
            .unwrap_or_else(|| {
                primary
                    .map(|m| (m.work_width, m.work_height))
                    .unwrap_or((1920, 1080))
            });

        DiagnosticsSnapshot {
            guard_ready: crate::platform::guard_ready(),
            app_private_mb,
            webview_total_private_mb,
            webview_total_working_set_mb,
            process_count,
            canvas_physical_width: canvas_w,
            canvas_physical_height: canvas_h,
            is_compacted: guard.canvas_viewport_origin.is_compacted,
            low_memory_applied,
            is_hibernated: guard.hibernated || guard.paused_by_user,
        }
    }

    /// Run read-only incremental diff sync against real desktop folders.
    pub fn sync_desktop_now(&self) -> Result<(BootstrapPayload, bool), String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();
        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        let changed = summary.added_offline > 0 || summary.removed_offline > 0;
        guard.sync_summary = summary;
        guard.trash_stats = self.platform.query_trash_stats().unwrap_or_default();
        if let Ok(monitors) = self.platform.list_monitors() {
            guard.monitors = monitors;
        }
        guard.revision += 1;
        if changed || guard.config.desktop.last_sync_at.is_some() {
            guard.save().map_err(|e| e.to_string())?;
        }
        Ok((
            build_bootstrap_payload(&guard, self.platform.platform_name()),
            changed,
        ))
    }

    /// High-Density Desktop Smart Classifier (STRICTLY READ-ONLY PROJECTION — never moves any file!).
    /// Reorganizes all synced & user items (preserving `pinned` flags) into 4 balanced physical anchors.
    pub fn auto_classify_desktop(&self) -> Result<BootstrapPayload, String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();

        // Refresh live desktop entries first so newly added desktop files are included & cached
        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        guard.sync_summary = summary;

        // Collect all existing items across all anchors without losing pinned flags or user items
        let mut seen_keys: HashSet<String> = HashSet::new();
        let mut all_items: Vec<AnchorItem> = Vec::new();
        for anchor in &guard.config.anchors {
            for item in &anchor.items {
                let key = normalize_path_key(&item.target_path);
                if seen_keys.insert(key) {
                    all_items.push(item.clone());
                }
            }
        }

        let mut dev_items: Vec<AnchorItem> = Vec::new();
        let mut apps_items: Vec<AnchorItem> = Vec::new();
        let mut docs_items: Vec<AnchorItem> = Vec::new();
        let mut folder_items: Vec<AnchorItem> = Vec::new();

        for mut item in all_items {
            match classify_anchor_bucket(&item) {
                ClassifiedBucket::Dev => {
                    item.category = Some("dev".to_string());
                    dev_items.push(item);
                }
                ClassifiedBucket::Apps => {
                    item.category = Some("apps".to_string());
                    apps_items.push(item);
                }
                ClassifiedBucket::Docs => {
                    item.category = Some("docs".to_string());
                    docs_items.push(item);
                }
                ClassifiedBucket::Folders => {
                    item.category = Some("folders".to_string());
                    folder_items.push(item);
                }
            }
        }

        // Always sort `pinned: true` items to the front of each anchor's items list
        sort_items_pinned_first(&mut dev_items);
        sort_items_pinned_first(&mut apps_items);
        sort_items_pinned_first(&mut docs_items);
        sort_items_pinned_first(&mut folder_items);

        let anchors = vec![
            PhysicsAnchor {
                id: "anchor-dev-rope".to_string(),
                name: "开发与效率".to_string(),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Rope,
                anchor_points: vec![
                    MonitorAnchorCoord {
                        monitor_id: primary_id.clone(),
                        x_ratio: 0.14,
                        y_ratio: 0.0,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::Top,
                    },
                    MonitorAnchorCoord {
                        monitor_id: primary_id.clone(),
                        x_ratio: 0.84,
                        y_ratio: 0.0,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::Top,
                    },
                ],
                morphology_config: MorphologyConfig {
                    rope_sag: Some(0.24),
                    ..Default::default()
                },
                physics_params: PhysicsParams {
                    stiffness: 0.16,
                    damping: 0.88,
                    gravity: 0.42,
                    sway_amplitude: 0.35,
                },
                hover_style: HoverStyle::Fisheye,
                hover_scale: 1.45,
                compact_mode: false,
                max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
                items: dev_items,
            },
            PhysicsAnchor {
                id: "anchor-apps-branch".to_string(),
                name: "常用应用".to_string(),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Branch,
                anchor_points: vec![MonitorAnchorCoord {
                    monitor_id: primary_id.clone(),
                    x_ratio: 1.0,
                    y_ratio: 0.34,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::Right,
                }],
                morphology_config: MorphologyConfig {
                    branch_angle_deg: Some(180.0),
                    branch_spread_deg: Some(58.0),
                    branch_length_px: Some(230.0),
                    ..Default::default()
                },
                physics_params: PhysicsParams {
                    stiffness: 0.18,
                    damping: 0.86,
                    gravity: 0.28,
                    sway_amplitude: 0.30,
                },
                hover_style: HoverStyle::Fan,
                hover_scale: 1.40,
                compact_mode: false,
                max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
                items: apps_items,
            },
            PhysicsAnchor {
                id: "anchor-docs-branch".to_string(),
                name: "文档与资料".to_string(),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Branch,
                anchor_points: vec![MonitorAnchorCoord {
                    monitor_id: primary_id.clone(),
                    x_ratio: 0.0,
                    y_ratio: 0.36,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::Left,
                }],
                morphology_config: MorphologyConfig {
                    branch_angle_deg: Some(0.0),
                    branch_spread_deg: Some(58.0),
                    branch_length_px: Some(230.0),
                    ..Default::default()
                },
                physics_params: PhysicsParams {
                    stiffness: 0.18,
                    damping: 0.86,
                    gravity: 0.25,
                    sway_amplitude: 0.28,
                },
                hover_style: HoverStyle::Fan,
                hover_scale: 1.38,
                compact_mode: true,
                max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
                items: docs_items,
            },
            PhysicsAnchor {
                id: "anchor-folders-orbit".to_string(),
                name: "文件夹与空间".to_string(),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Orbit,
                anchor_points: vec![MonitorAnchorCoord {
                    monitor_id: primary_id,
                    x_ratio: 0.15,
                    y_ratio: 0.78,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::BottomLeft,
                }],
                morphology_config: MorphologyConfig {
                    orbit_radius_px: Some(92.0),
                    orbit_auto_rotate_speed: Some(0.18),
                    ..Default::default()
                },
                physics_params: PhysicsParams {
                    stiffness: 0.15,
                    damping: 0.90,
                    gravity: 0.0,
                    sway_amplitude: 0.20,
                },
                hover_style: HoverStyle::Fisheye,
                hover_scale: 1.42,
                compact_mode: false,
                max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
                items: folder_items,
            },
        ];

        guard.config.anchors = anchors;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn set_edit_mode(&self, enabled: bool) -> BootstrapPayload {
        let mut guard = self.lock_inner();
        guard.edit_mode = enabled;
        guard.revision += 1;
        build_bootstrap_payload(&guard, self.platform.platform_name())
    }

    pub fn set_launch_at_startup(&self, enabled: bool) -> Result<BootstrapPayload, String> {
        let actual = self
            .platform
            .set_launch_at_startup(enabled)
            .map_err(|e| e.to_string())?;
        let mut guard = self.lock_inner();
        guard.config.performance.launch_at_startup = actual;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.launch_at_startup_actual = actual;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn apply_system_bar_config(
        &self,
        bar_config: SystemBarConfig,
    ) -> Result<BootstrapPayload, String> {
        self.platform
            .apply_system_bar_style(&bar_config)
            .map_err(|e| e.to_string())?;
        let caps = self.platform.get_system_bar_capabilities();
        let mut guard = self.lock_inner();
        guard.config.system_bar = bar_config;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.system_bar_capabilities = caps;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn restore_system_bar(&self) -> Result<BootstrapPayload, String> {
        self.platform
            .restore_system_bar()
            .map_err(|e| e.to_string())?;
        let caps = self.platform.get_system_bar_capabilities();
        let mut guard = self.lock_inner();
        guard.config.system_bar.enabled = false;
        guard.config.system_bar.mode = SystemBarStyleMode::Native;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.system_bar_capabilities = caps;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn refresh_system_bar_capabilities(&self) -> BootstrapPayload {
        let caps = self.platform.get_system_bar_capabilities();
        let mut guard = self.lock_inner();
        guard.system_bar_capabilities = caps;
        guard.revision += 1;
        build_bootstrap_payload(&guard, self.platform.platform_name())
    }

    pub fn export_config_json(&self) -> Result<String, String> {
        let guard = self.lock_inner();
        serde_json::to_string_pretty(&guard.config).map_err(|e| e.to_string())
    }

    pub fn import_config_json(&self, json: &str) -> Result<BootstrapPayload, String> {
        let trimmed = json.trim_start_matches('\u{FEFF}');
        let mut parsed: OrbitDeskConfig =
            serde_json::from_str(trimmed).map_err(|e| format!("配置 JSON 解析失败: {e}"))?;
        // Imported layouts must not supply arbitrary recovery records.
        let current = self.config_snapshot();
        parsed.updated_at = current.updated_at;
        parsed.black_hole.recent_trashed_history = current.black_hole.recent_trashed_history;
        let (_saved, payload) = self.update_config(parsed)?;
        Ok(payload)
    }

    pub fn reset_config_to_defaults(&self) -> Result<BootstrapPayload, String> {
        let primary_id = self.primary_monitor().id;
        let _ = self.platform.restore_system_bar();
        let mut fresh = default_config(&primary_id);
        fresh.desktop.onboarding_completed = true;
        fresh.performance.launch_at_startup = self.platform.get_launch_at_startup();

        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut fresh, &primary_id);
        let caps = self.platform.get_system_bar_capabilities();
        let actual_hidden = self
            .platform
            .set_native_desktop_icons_hidden(false)
            .unwrap_or(false);
        fresh.desktop.native_icons_hidden = actual_hidden;

        let mut guard = self.lock_inner();
        guard.config = fresh;
        guard.sync_summary = summary;
        guard.system_bar_capabilities = caps;
        guard.native_icons_hidden_actual = actual_hidden;
        guard.launch_at_startup_actual = guard.config.performance.launch_at_startup;
        guard.edit_mode = false;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;

        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn record_trashed_items(&self, records: Vec<TrashedItemRecord>) -> Result<BootstrapPayload, String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();
        for rec in records.into_iter().rev() {
            guard.config.black_hole.recent_trashed_history.insert(0, rec);
        }
        guard
            .config
            .black_hole
            .recent_trashed_history
            .truncate(MAX_TRASH_HISTORY);
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();

        // Immediately sync desktop so recycled desktop items vanish from anchors
        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        guard.sync_summary = summary;
        guard.trash_stats = self.platform.query_trash_stats().unwrap_or_default();
        guard.revision += 1;
        guard.sync_history().map_err(|e| format!("系统操作已完成，但记录保存失败，请核对系统回收站。{e}"))?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn trash_record(&self, id: Option<&str>) -> Option<TrashedItemRecord> {
        let guard = self.lock_inner();
        let records = &guard.config.black_hole.recent_trashed_history;
        match id {
            Some(id) => records.iter().find(|r| r.id == id),
            None => records.first(),
        }.cloned()
    }

    pub fn remove_restored_history_entry(&self, record_id: &str) -> Result<BootstrapPayload, String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();
        guard.config.black_hole.recent_trashed_history.retain(|r| r.id != record_id);
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        guard.sync_summary = summary;
        guard.trash_stats = self.platform.query_trash_stats().unwrap_or_default();
        guard.revision += 1;
        guard.sync_history().map_err(|e| format!("系统操作已完成，但记录保存失败，请核对系统回收站。{e}"))?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn refresh_trash_stats(&self, cleared_all: bool) -> (TrashStats, BootstrapPayload) {
        let mut guard = self.lock_inner();
        let query = self.platform.query_trash_stats();
        let confirmed_empty = query.as_ref().is_ok_and(|s| s.item_count == 0);
        let stats = query.unwrap_or_else(|_| guard.trash_stats.clone());
        guard.trash_stats = stats.clone();
        if cleared_all && confirmed_empty {
            guard.config.black_hole.recent_trashed_history.clear();
            guard.config.updated_at = chrono::Utc::now().to_rfc3339();
            if let Err(e) = guard.sync_history() { eprintln!("OrbitDesk history: {e}"); }
        }
        guard.revision += 1;
        let payload = build_bootstrap_payload(&guard, self.platform.platform_name());
        (stats, payload)
    }

    pub fn set_native_icons_hidden(
        &self,
        hidden: bool,
    ) -> Result<(RuntimeSnapshot, BootstrapPayload), String> {
        let mut guard = self.lock_inner();
        if hidden {
            if guard.paused_by_user { return Err("请先恢复桌面接管".into()); }
            config_store::require_visible_anchor(&guard.config)?;
        }
        let actual = self
            .platform
            .set_native_desktop_icons_hidden(hidden)
            .map_err(|e| e.to_string())?;
        guard.config.desktop.native_icons_hidden = actual;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.native_icons_hidden_actual = actual;
        guard.revision += 1;
        if let Err(e) = guard.save() {
            if actual {
                guard.native_icons_hidden_actual = self.platform.set_native_desktop_icons_hidden(false)
                    .map_err(|restore| format!("{e}，图标恢复失败 {restore}"))?;
            }
            return Err(e.to_string());
        }
        let payload = build_bootstrap_payload(&guard, self.platform.platform_name());
        let runtime = payload.runtime.clone();
        Ok((runtime, payload))
    }

    pub fn set_paused_takeover(
        &self,
        paused: bool,
    ) -> Result<(RuntimeSnapshot, BootstrapPayload), String> {
        let desired_icons_hidden = {
            let guard = self.lock_inner();
            if paused {
                false // Always reveal native desktop when paused!
            } else {
                guard.config.desktop.native_icons_hidden && config_store::require_visible_anchor(&guard.config).is_ok()
            }
        };

        let actual_hidden = self
            .platform
            .set_native_desktop_icons_hidden(desired_icons_hidden)
            .map_err(|e| e.to_string())?;

        let mut guard = self.lock_inner();
        guard.paused_by_user = paused;
        if paused {
            guard.edit_mode = false;
        }
        guard.native_icons_hidden_actual = actual_hidden;
        guard.revision += 1;
        let payload = build_bootstrap_payload(&guard, self.platform.platform_name());
        let runtime = payload.runtime.clone();
        Ok((runtime, payload))
    }

    pub fn complete_onboarding(&self, hide_native_icons: bool) -> Result<BootstrapPayload, String> {
        if hide_native_icons { config_store::require_visible_anchor(&self.lock_inner().config)?; }
        let actual_hidden = self
            .platform
            .set_native_desktop_icons_hidden(hide_native_icons)
            .map_err(|e| e.to_string())?;
        let mut guard = self.lock_inner();
        guard.config.desktop.onboarding_completed = true;
        guard.config.desktop.native_icons_hidden = actual_hidden;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.native_icons_hidden_actual = actual_hidden;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

    pub fn set_theme(&self, theme_id: &str) -> Result<(OrbitDeskConfig, BootstrapPayload), String> {
        let parsed = ThemeId::from_str_id(theme_id)
            .ok_or_else(|| format!("Unsupported themeId: {theme_id}"))?;
        let mut guard = self.lock_inner();
        guard.config.theme.active_theme_id = parsed;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        let cfg = guard.config.clone();
        let payload = build_bootstrap_payload(&guard, self.platform.platform_name());
        Ok((cfg, payload))
    }

    pub fn update_config(
        &self,
        mut new_config: OrbitDeskConfig,
    ) -> Result<(OrbitDeskConfig, BootstrapPayload), String> {
        let mut guard = self.lock_inner();
        if new_config.updated_at != guard.config.updated_at {
            return Err("设置已更新，请刷新并重试".into());
        }
        if new_config.desktop.native_icons_hidden {
            config_store::require_visible_anchor(&new_config)?;
        }
        new_config.black_hole.recent_trashed_history = guard.config.black_hole.recent_trashed_history.clone();
        new_config.schema_version = CURRENT_SCHEMA_VERSION;
        new_config.updated_at = chrono::Utc::now().to_rfc3339();

        let (prev_hidden, prev_startup, paused) = (
            guard.config.desktop.native_icons_hidden,
            guard.launch_at_startup_actual,
            guard.paused_by_user,
        );
        let mut actual_hidden = guard.native_icons_hidden_actual;

        if !paused && new_config.desktop.native_icons_hidden != prev_hidden {
            actual_hidden = self
                .platform
                .set_native_desktop_icons_hidden(new_config.desktop.native_icons_hidden)
                .map_err(|e| e.to_string())?;
            new_config.desktop.native_icons_hidden = actual_hidden;
        }

        let mut actual_startup = prev_startup;
        if new_config.performance.launch_at_startup != prev_startup {
            if let Ok(applied) = self
                .platform
                .set_launch_at_startup(new_config.performance.launch_at_startup)
            {
                actual_startup = applied;
                new_config.performance.launch_at_startup = applied;
            }
        }

        if serde_json::to_value(&guard.config.system_bar).ok() != serde_json::to_value(&new_config.system_bar).ok() {
            self.platform.apply_system_bar_style(&new_config.system_bar).map_err(|e| e.to_string())?;
        }
        let caps = self.platform.get_system_bar_capabilities();

        // Keep pinned items sorted to the front inside every anchor
        for anchor in &mut new_config.anchors {
            sort_items_pinned_first(&mut anchor.items);
        }

        guard.config = new_config;
        guard.native_icons_hidden_actual = actual_hidden;
        guard.launch_at_startup_actual = actual_startup;
        guard.system_bar_capabilities = caps;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        let payload = build_bootstrap_payload(&guard, self.platform.platform_name());
        Ok((guard.config.clone(), payload))
    }

    pub fn update_hibernated(&self, hibernated: bool) -> Option<BootstrapPayload> {
        let mut guard = self.lock_inner();
        if guard.hibernated == hibernated {
            return None;
        }
        guard.hibernated = hibernated;
        guard.revision += 1;
        Some(build_bootstrap_payload(&guard, self.platform.platform_name()))
    }

}

fn build_bootstrap_payload(inner: &StateInner, platform_name: &str) -> BootstrapPayload {
    let interaction_mode = if inner.paused_by_user {
        InteractionMode::Paused
    } else if inner.hibernated {
        InteractionMode::Hibernated
    } else if inner.edit_mode {
        InteractionMode::Edit
    } else {
        InteractionMode::Live
    };

    BootstrapPayload {
        config: inner.config.clone(),
        runtime: RuntimeSnapshot {
            revision: inner.revision,
            platform: platform_name.to_string(),
            interaction_mode,
            edit_mode: inner.edit_mode,
            paused_by_user: inner.paused_by_user,
            native_icons_hidden_actual: inner.native_icons_hidden_actual,
            launch_at_startup_actual: inner.launch_at_startup_actual,
            trash_stats: inner.trash_stats.clone(),
            monitors: inner.monitors.clone(),
            canvas_viewport_origin: inner.canvas_viewport_origin.clone(),
            system_bar_capabilities: inner.system_bar_capabilities.clone(),
            sync_summary: inner.sync_summary.clone(),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClassifiedBucket {
    Dev,
    Apps,
    Docs,
    Folders,
}

fn classify_anchor_bucket(item: &AnchorItem) -> ClassifiedBucket {
    // 1. Directories always map to "文件夹与空间"
    if item.source_type == AnchorSourceType::Folder {
        return ClassifiedBucket::Folders;
    }

    let label_lower = item.label.to_lowercase();
    let path_obj = Path::new(&item.target_path);
    let file_name_lower = path_obj
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    let ext_lower = path_obj
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    let combined = format!("{label_lower} {file_name_lower}");

    // 2. Developer, terminal, compiler & CAD/engineering tools -> "开发与效率"
    const DEV_KEYWORDS: &[&str] = &[
        "vscode",
        "vs code",
        "visual studio",
        "cursor",
        "windsurf",
        "antigravity",
        "claude",
        "codex",
        "trae",
        "jetbrains",
        "intellij",
        "pycharm",
        "clion",
        "webstorm",
        "rustrover",
        "goland",
        "datagrip",
        "android studio",
        "sublime",
        "notepad++",
        "neovim",
        "vim",
        "emacs",
        "zed",
        "terminal",
        "powershell",
        "pwsh",
        "git bash",
        "github",
        "gitlab",
        "docker",
        "wsl",
        "python",
        "anaconda",
        "conda",
        "nodejs",
        "node.js",
        "rust",
        "cargo",
        "cmake",
        "ansys",
        "matlab",
        "simulink",
        "keil",
        "stm32",
        "solidworks",
        "autocad",
        "vivado",
        "quartus",
        "altium",
        "kicad",
        "blender",
        "unity",
        "unreal",
        "postman",
        "insomnia",
        "dbeaver",
        "navicat",
        "wireshark",
        "fiddler",
        "vmware",
        "virtualbox",
        "mobaxterm",
        "xshell",
        "putty",
        "winscp",
        "ollama",
        "lm studio",
        "comfyui",
    ];
    let is_dev_token = DEV_KEYWORDS.iter().any(|kw| combined.contains(kw))
        || label_lower == "code"
        || label_lower == "git"
        || label_lower == "cmd"
        || label_lower == "node"
        || label_lower == "cad";

    if is_dev_token {
        return ClassifiedBucket::Dev;
    }

    // 3. Documents, spreadsheets, slides, archives, images, media -> "文档与资料"
    const DOC_EXTENSIONS: &[&str] = &[
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "markdown", "csv",
        "zip", "rar", "7z", "tar", "gz", "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg",
        "mp4", "mkv", "avi", "mov", "mp3", "wav", "flac", "rtf", "epub", "json", "yaml", "yml",
        "xml", "log",
    ];
    if DOC_EXTENSIONS.contains(&ext_lower.as_str()) {
        return ClassifiedBucket::Docs;
    }

    // 4. Common daily apps & `.lnk`/`.exe`/`.url` shortcuts -> "常用应用"
    const APP_KEYWORDS: &[&str] = &[
        "chrome",
        "edge",
        "firefox",
        "brave",
        "arc",
        "opera",
        "wechat",
        "微信",
        "qq",
        "tim",
        "feishu",
        "飞书",
        "lark",
        "dingtalk",
        "钉钉",
        "discord",
        "telegram",
        "slack",
        "zoom",
        "teams",
        "steam",
        "epic",
        "wegame",
        "battle.net",
        "adobe",
        "photoshop",
        "premiere",
        "illustrator",
        "after effects",
        "acrobat",
        "office",
        "word",
        "excel",
        "powerpoint",
        "wps",
        "onenote",
        "outlook",
        "notion",
        "obsidian",
        "music",
        "音乐",
        "网易云",
        "spotify",
        "foobar",
        "video",
        "视频",
        "bilibili",
        "vlc",
        "potplayer",
        "obs",
        "剪映",
        "capcut",
        "clash",
        "v2ray",
        "mihomo",
    ];
    let is_app_keyword = APP_KEYWORDS.iter().any(|kw| combined.contains(kw));
    let is_app_source = matches!(
        item.source_type,
        AnchorSourceType::App | AnchorSourceType::Shortcut | AnchorSourceType::Url
    ) || matches!(ext_lower.as_str(), "lnk" | "exe" | "url" | "appref-ms");

    if is_app_keyword || is_app_source {
        return ClassifiedBucket::Apps;
    }

    // 5. Fallback: uncategorized items -> "文件夹与空间"
    ClassifiedBucket::Folders
}

fn sort_items_pinned_first(items: &mut [AnchorItem]) {
    items.sort_by_key(|item| !item.pinned);
}

pub fn config_file_path() -> PathBuf {
    config_root_dir().join("orbitdesk.config.json")
}

pub fn config_backup_path() -> PathBuf {
    config_root_dir().join("orbitdesk.config.bak.json")
}

fn strip_utf8_bom_bytes(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn load_config_from_paths(
    path: &Path,
    backup: &Path,
    primary_monitor_id: &str,
) -> OrbitDeskConfig {
    if path.is_file() {
        match std::fs::read(path) {
            Ok(bytes) => {
                let trimmed = strip_utf8_bom_bytes(&bytes);
                match serde_json::from_slice::<OrbitDeskConfig>(trimmed) {
                    Ok(cfg) => return cfg,
                    Err(parse_err) => {
                        let ts = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
                        let corrupt_name = format!("orbitdesk.config.corrupt.{ts}.json");
                        let corrupt_path = path
                            .parent()
                            .map(|p| p.join(&corrupt_name))
                            .unwrap_or_else(|| PathBuf::from(&corrupt_name));
                        let _ = std::fs::copy(path, &corrupt_path);
                        append_rolling_app_log(
                            "WARN",
                            &format!(
                                "Config JSON parse failed ({parse_err}); preserved corrupt file at '{}', attempting rollback from backup '{}'",
                                corrupt_path.display(),
                                backup.display()
                            ),
                        );

                        if let Ok(bak_bytes) = std::fs::read(backup) {
                            let bak_trimmed = strip_utf8_bom_bytes(&bak_bytes);
                            if let Ok(recovered) =
                                serde_json::from_slice::<OrbitDeskConfig>(bak_trimmed)
                            {
                                append_rolling_app_log(
                                    "WARN",
                                    "Config rollback succeeded from orbitdesk.config.bak.json",
                                );
                                let _ = write_file_atomic(path, &bak_bytes);
                                return recovered;
                            }
                        }

                        append_rolling_app_log(
                            "ERROR",
                            "Config rollback failed (backup missing or invalid); falling back to safe defaults",
                        );
                        return default_config(primary_monitor_id);
                    }
                }
            }
            Err(read_err) => {
                append_rolling_app_log(
                    "WARN",
                    &format!(
                        "Failed reading config '{}' ({read_err}); trying backup",
                        path.display()
                    ),
                );
            }
        }
    }

    if let Ok(bak_bytes) = std::fs::read(backup) {
        let bak_trimmed = strip_utf8_bom_bytes(&bak_bytes);
        if let Ok(cfg) = serde_json::from_slice::<OrbitDeskConfig>(bak_trimmed) {
            append_rolling_app_log(
                "WARN",
                "Recovered missing primary config from orbitdesk.config.bak.json",
            );
            return cfg;
        }
    }

    default_config(primary_monitor_id)
}

fn save_config_to_paths(
    path: &Path,
    backup: &Path,
    config: &OrbitDeskConfig,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(config)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    // Only update `.bak.json` when existing primary config is valid OrbitDeskConfig JSON!
    if path.is_file() {
        if let Ok(existing_bytes) = std::fs::read(path) {
            let trimmed = strip_utf8_bom_bytes(&existing_bytes);
            if serde_json::from_slice::<OrbitDeskConfig>(trimmed).is_ok() {
                write_file_atomic(backup, &existing_bytes)?;
            } else {
                append_rolling_app_log(
                    "WARN",
                    "Skipped updating orbitdesk.config.bak.json because existing primary config is invalid JSON",
                );
            }
        }
    }

    write_file_atomic(path, &bytes)
}

fn default_primary_rope_anchor(primary_monitor_id: &str) -> PhysicsAnchor {
    PhysicsAnchor {
        id: "anchor-desktop-rope".to_string(),
        name: "桌面同步吊绳".to_string(),
        enabled: true,
        monitor_id: primary_monitor_id.to_string(),
        morphology: AnchorMorphology::Rope,
        anchor_points: vec![
            MonitorAnchorCoord {
                monitor_id: primary_monitor_id.to_string(),
                x_ratio: 0.14,
                y_ratio: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::Top,
            },
            MonitorAnchorCoord {
                monitor_id: primary_monitor_id.to_string(),
                x_ratio: 0.86,
                y_ratio: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::Top,
            },
        ],
        morphology_config: MorphologyConfig {
            rope_sag: Some(0.24),
            ..Default::default()
        },
        physics_params: PhysicsParams {
            stiffness: 0.16,
            damping: 0.88,
            gravity: 0.42,
            sway_amplitude: 0.35,
        },
        hover_style: HoverStyle::Fisheye,
        hover_scale: 1.45,
        compact_mode: false,
        max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
        items: Vec::new(),
    }
}

fn default_config(primary_monitor_id: &str) -> OrbitDeskConfig {
    OrbitDeskConfig {
        schema_version: CURRENT_SCHEMA_VERSION,
        updated_at: chrono::Utc::now().to_rfc3339(),
        theme: ThemeConfig {
            active_theme_id: ThemeId::DeepSpace,
            accent_override: None,
            glass_opacity: 0.72,
        },
        black_hole: BlackHoleConfig {
            enabled: true,
            position: MonitorAnchorCoord {
                monitor_id: primary_monitor_id.to_string(),
                x_ratio: 0.90,
                y_ratio: 0.86,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::BottomRight,
            },
            radius: 74.0,
            gravity_strength: 1.0,
            show_drop_hud: true,
            recent_trashed_history: Vec::new(),
        },
        anchors: vec![default_primary_rope_anchor(primary_monitor_id)],
        system_bar: SystemBarConfig {
            enabled: false,
            mode: SystemBarStyleMode::Native,
            tint_color: "#0c1222".to_string(),
            opacity: 0.8,
            dynamic_on_maximized: false,
            maximized_mode: SystemBarStyleMode::Native,
            experimental_visual_tree_mod: false,
            floating_capsule: false,
        },
        desktop: DesktopProjectionConfig {
            native_icons_hidden: false,
            restore_icons_on_exit: true,
            onboarding_completed: false,
            last_sync_at: None,
        },
        performance: PerformanceConfig {
            target_fps: TargetFps::Auto,
            pause_on_fullscreen: true,
            pause_on_battery: false,
            reduce_motion: false,
            launch_at_startup: false,
            compact_canvas_bounds: true,
            low_memory_web_view: true,
        },
    }
}

fn normalize_path_key(p: &str) -> String {
    let mut s = p.replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// Offline / Live Incremental Diff Sync (Read-Only Projection — NEVER moves desktop files).
fn reconcile_desktop_entries(
    platform: &dyn PlatformAdapter,
    config: &mut OrbitDeskConfig,
    primary_monitor_id: &str,
) -> SyncSummary {
    let entries = match platform.scan_desktop_entries() {
        Ok(list) => list,
        Err(_) => {
            return SyncSummary::default();
        }
    };

    if config.anchors.is_empty() {
        config
            .anchors
            .push(default_primary_rope_anchor(primary_monitor_id));
    }

    let live_desktop_keys: HashSet<String> = entries
        .iter()
        .map(|e| normalize_path_key(&e.path))
        .collect();

    // 1. Remove stale projected items whose real desktop files no longer exist
    let mut removed_offline = 0usize;
    let mut icons_upgraded = false;

    for anchor in &mut config.anchors {
        let before = anchor.items.len();
        anchor.items.retain(|item| {
            if !item.synced_from_desktop {
                return true;
            }
            live_desktop_keys.contains(&normalize_path_key(&item.target_path))
        });
        removed_offline += before.saturating_sub(anchor.items.len());

        // Ensure every item uses the compact 64x64 icon cache key (auto-upgrading legacy 128px keys)
        for item in &mut anchor.items {
            if let Ok(key) =
                platform.ensure_icon_cached(&item.target_path, DEFAULT_ICON_CACHE_SIZE_PX)
            {
                if item.icon_cache_key != key {
                    item.icon_cache_key = key;
                    icons_upgraded = true;
                }
            }
        }
    }

    // 2. Collect all target paths already present in any anchor
    let mut existing_keys: HashSet<String> = HashSet::new();
    for anchor in &config.anchors {
        for item in &anchor.items {
            existing_keys.insert(normalize_path_key(&item.target_path));
        }
    }

    // 3. Route newly discovered desktop files: if classified anchors exist, route to matching bucket,
    //    otherwise append to primary rope anchor (`anchor-desktop-rope`) or first enabled anchor.
    let default_target_idx = config
        .anchors
        .iter()
        .position(|a| a.id == "anchor-desktop-rope")
        .or_else(|| config.anchors.iter().position(|a| a.enabled))
        .unwrap_or(0);

    let mut added_offline = 0usize;
    let now = chrono::Utc::now().to_rfc3339();

    for entry in &entries {
        let key = normalize_path_key(&entry.path);
        if existing_keys.contains(&key) {
            continue;
        }
        let icon_key = platform
            .ensure_icon_cached(&entry.path, DEFAULT_ICON_CACHE_SIZE_PX)
            .unwrap_or_default();

        let new_item = AnchorItem {
            id: uuid::Uuid::new_v4().to_string(),
            label: entry.label.clone(),
            target_path: entry.path.clone(),
            args: None,
            icon_cache_key: icon_key,
            badge_color: None,
            source_type: entry.source_type.clone(),
            synced_from_desktop: true,
            pinned: false,
            category: None,
            added_at: now.clone(),
        };

        let preferred_anchor_id = match classify_anchor_bucket(&new_item) {
            ClassifiedBucket::Dev => "anchor-dev-rope",
            ClassifiedBucket::Apps => "anchor-apps-branch",
            ClassifiedBucket::Docs => "anchor-docs-branch",
            ClassifiedBucket::Folders => "anchor-folders-orbit",
        };
        let target_idx = config
            .anchors
            .iter()
            .position(|a| a.id == preferred_anchor_id)
            .unwrap_or(default_target_idx);

        config.anchors[target_idx].items.push(new_item);
        existing_keys.insert(key);
        added_offline += 1;
    }

    for anchor in &mut config.anchors {
        sort_items_pinned_first(&mut anchor.items);
    }

    config.desktop.last_sync_at = Some(now.clone());
    if added_offline > 0 || removed_offline > 0 || icons_upgraded {
        config.updated_at = now;
    }

    SyncSummary {
        added_offline,
        removed_offline,
        total_desktop_items: entries.len(),
    }
}

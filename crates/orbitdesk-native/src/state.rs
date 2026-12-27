//! Canonical Application State, Atomic Config Persistence, Smart Desktop Classifier,
//! Offline/Live Diff Sync, Item/Anchor Mutations & Crash Self-Heal (Pure-Rust Native Host).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::engine::rope::resolve_monitor_anchor_coord;
use crate::logging;
use crate::platform::{
    config_root_dir, create_platform_adapter, write_file_atomic,
    PlatformAdapter,
};
use crate::schema::{
    AnchorItem, AnchorMorphology, AnchorSourceType, BlackHoleConfig, DesktopProjectionConfig,
    HoverStyle, MonitorAnchorCoord, MonitorDescriptor, MorphologyConfig, OrbitDeskConfig,
    PerformanceConfig, PhysicsAnchor, PhysicsParams, SnapEdge, SyncSummary, SystemBarCapabilities,
    SystemBarConfig, SystemBarStyleMode, TargetFps, ThemeConfig, ThemeId, TrashStats,
    TrashedItemRecord, CURRENT_SCHEMA_VERSION,
};

/// Result of appending externally dropped files/shortcuts onto the nearest physics anchor
/// as strictly read-only projection references (`synced_from_desktop: false`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropAddResult {
    pub anchor_id: String,
    pub anchor_name: String,
    pub added_count: usize,
    pub duplicate_count: usize,
}

const MAX_TRASH_HISTORY: usize = 30;
const DEFAULT_MAX_VISIBLE_ITEMS: usize = 14;
const DEFAULT_ICON_CACHE_SIZE_PX: u32 = 64;

pub struct AppState {
    pub platform: Arc<dyn PlatformAdapter>,
    inner: Mutex<StateInner>,
}

#[path = "../../shared/config_store.rs"]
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
        let initial = config.clone();
        let sync_summary = reconcile_desktop_entries(platform.as_ref(), &mut config, &primary_id);

        // Reflect true startup registration state
        let launch_at_startup_actual = platform.get_launch_at_startup();
        config.performance.launch_at_startup = launch_at_startup_actual;

        if let Err(e) = config_store::commit(&config_file_path(), &config_backup_path(), &initial, &mut config) {
            logging::log_warn(&format!("OrbitDesk initialization: {e}"));
        }
        let saved = config.clone();

        // Apply configured native icon visibility only if user previously opted in
        if config.desktop.onboarding_completed && config.desktop.native_icons_hidden
            && config_store::require_visible_anchor(&config).is_ok() {
            let _ = platform.set_native_desktop_icons_hidden(true);
        }

        let _ = platform.apply_system_bar_style(&config.system_bar);
        let system_bar_capabilities = platform.get_system_bar_capabilities();

        let native_icons_hidden_actual = platform
            .is_native_desktop_icons_hidden()
            .unwrap_or(config.desktop.native_icons_hidden);
        let trash_stats = platform.query_trash_stats().unwrap_or_default();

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
                system_bar_capabilities,
                sync_summary,
            }),
        }
    }

    fn lock_inner(&self) -> MutexGuard<'_, StateInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config_snapshot(&self) -> OrbitDeskConfig {
        self.lock_inner().config.clone()
    }

    // Animation ticks need only these flags, never a clone of every anchor and item.
    pub fn render_flags(&self) -> (bool, bool, bool) {
        let guard = self.lock_inner();
        let cfg = &guard.config;
        (
            matches!(cfg.theme.active_theme_id, ThemeId::ZenPaper),
            cfg.black_hole.enabled,
            cfg.black_hole.show_drop_hud,
        )
    }

    pub fn system_bar_config(&self) -> SystemBarConfig {
        self.lock_inner().config.system_bar.clone()
    }

    pub fn performance_config(&self) -> PerformanceConfig {
        self.lock_inner().config.performance.clone()
    }

    pub fn trash_stats(&self) -> TrashStats {
        self.lock_inner().trash_stats.clone()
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

    pub fn refresh_monitors(&self) -> MonitorDescriptor {
        if let Ok(monitors) = self.platform.list_monitors() {
            let mut guard = self.lock_inner();
            guard.monitors = monitors;
        }
        self.primary_monitor()
    }

    pub fn should_restore_on_exit(&self) -> bool {
        self.lock_inner().config.desktop.restore_icons_on_exit
    }

    pub fn is_paused_by_user(&self) -> bool {
        self.lock_inner().paused_by_user
    }

    pub fn is_edit_mode(&self) -> bool {
        self.lock_inner().edit_mode
    }

    pub fn is_hibernated(&self) -> bool {
        self.lock_inner().hibernated
    }

    pub fn is_native_icons_hidden_actual(&self) -> bool {
        self.lock_inner().native_icons_hidden_actual
    }

    pub fn update_hibernated(&self, hibernated: bool) -> bool {
        let mut guard = self.lock_inner();
        if guard.hibernated == hibernated {
            return false;
        }
        guard.hibernated = hibernated;
        guard.revision += 1;
        true
    }

    /// Reload `%APPDATA%\OrbitDesk\orbitdesk.config.json` modified externally (e.g. by
    /// `orbitdesk-settings.exe`), re-applying native icon visibility, taskbar styling, and
    /// startup registry state cleanly.
    pub fn reload_config_from_disk(&self) -> Result<bool, String> {
        let mut guard = self.lock_inner();
        let path = config_file_path();
        let content = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(_) => {
                // Brief retry in case an external atomic rename or AV scan briefly locked the file
                std::thread::sleep(std::time::Duration::from_millis(15));
                std::fs::read_to_string(&path).map_err(|e| e.to_string())?
            }
        };
        let trimmed = content.trim_start_matches('\u{FEFF}');
        let mut parsed: OrbitDeskConfig =
            serde_json::from_str(trimmed).map_err(|e| e.to_string())?;

        let saved = parsed.clone();
        if config_store::require_visible_anchor(&parsed).is_err() {
            parsed.desktop.native_icons_hidden = false;
        }
        // Sort pinned items to the front on every anchor
        for anchor in &mut parsed.anchors {
            sort_items_pinned_first(&mut anchor.items);
        }

        let (prev_updated, prev_serialized, prev_hidden, prev_startup, paused) = {
            (
                guard.config.updated_at.clone(),
                serde_json::to_string(&guard.config).ok(),
                guard.native_icons_hidden_actual,
                guard.launch_at_startup_actual,
                guard.paused_by_user,
            )
        };

        // Always re-sync icon cache for any new items added by Settings
        #[cfg(windows)]
        crate::platform::windows::icons::warm_icons(
            parsed.anchors.iter()
                .flat_map(|a| &a.items)
                .filter(|i| i.icon_cache_key.is_empty())
                .map(|i| i.target_path.as_str()),
            DEFAULT_ICON_CACHE_SIZE_PX,
        );
        for anchor in &mut parsed.anchors {
            for item in &mut anchor.items {
                if item.icon_cache_key.is_empty() {
                    if let Ok(key) = self
                        .platform
                        .ensure_icon_cached(&item.target_path, DEFAULT_ICON_CACHE_SIZE_PX)
                    {
                        item.icon_cache_key = key;
                    }
                }
            }
        }

        let mut actual_hidden = prev_hidden;
        if !paused && parsed.desktop.native_icons_hidden != prev_hidden {
            if let Ok(applied) = self
                .platform
                .set_native_desktop_icons_hidden(parsed.desktop.native_icons_hidden)
            {
                actual_hidden = applied;
                parsed.desktop.native_icons_hidden = applied;
            }
        }

        let mut actual_startup = prev_startup;
        if parsed.performance.launch_at_startup != prev_startup {
            if let Ok(applied) = self
                .platform
                .set_launch_at_startup(parsed.performance.launch_at_startup)
            {
                actual_startup = applied;
                parsed.performance.launch_at_startup = applied;
            }
        }

        let _ = self.platform.apply_system_bar_style(&parsed.system_bar);
        let caps = self.platform.get_system_bar_capabilities();
        let trash_stats = self.platform.query_trash_stats().unwrap_or_default();

        let next_serialized = serde_json::to_string(&parsed).ok();
        let changed = parsed.updated_at != prev_updated || next_serialized != prev_serialized;
        guard.saved = saved;
        guard.config = parsed;
        guard.native_icons_hidden_actual = actual_hidden;
        guard.launch_at_startup_actual = actual_startup;
        guard.system_bar_capabilities = caps;
        guard.trash_stats = trash_stats;
        guard.revision += 1;
        Ok(changed)
    }

    /// Mark first-run onboarding completed WITHOUT auto-hiding native desktop icons.
    pub fn mark_onboarding_completed(&self) -> Result<bool, String> {
        let mut guard = self.lock_inner();
        if guard.config.desktop.onboarding_completed {
            return Ok(false);
        }
        guard.config.desktop.onboarding_completed = true;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Append externally dropped files/folders/shortcuts onto the nearest enabled physics anchor
    /// as strictly read-only projection references (`synced_from_desktop: false`).
    ///
    /// SAFETY INVARIANTS:
    /// - NEVER moves, copies, renames, or modifies any dropped source file on disk.
    /// - Extracts compact `64x64` icons outside the state mutex.
    /// - Deduplicates by normalized path across existing anchor items and the dropped batch.
    pub fn add_dropped_files_to_nearest_anchor(
        &self,
        paths: &[String],
        drop_css_x: f32,
        drop_css_y: f32,
        monitor_css_w: f32,
        monitor_css_h: f32,
    ) -> Result<DropAddResult, String> {
        // 1. Snapshot target anchor and existing normalized keys without holding the mutex during COM icon extraction
        let (target_anchor_id, target_anchor_name, existing_keys) = {
            let guard = self.lock_inner();
            let Some(anchor_id) = find_nearest_enabled_anchor_id(
                &guard.config.anchors,
                drop_css_x,
                drop_css_y,
                monitor_css_w,
                monitor_css_h,
            ) else {
                return Err("No enabled physics anchor available".to_string());
            };
            let anchor_name = guard
                .config
                .anchors
                .iter()
                .find(|a| a.id == anchor_id)
                .map(|a| a.name.clone())
                .unwrap_or_default();

            let mut keys = HashSet::new();
            for anchor in &guard.config.anchors {
                for item in &anchor.items {
                    keys.insert(normalize_path_key(&item.target_path));
                }
            }
            (anchor_id, anchor_name, keys)
        };

        // 2. Inspect dropped paths read-only, deduplicate, and extract 64x64 icon caches off-lock
        let (prepared_items, mut duplicate_count) = prepare_dropped_anchor_items(
            paths,
            &existing_keys,
            |path_str| {
                self.platform
                    .ensure_icon_cached(path_str, DEFAULT_ICON_CACHE_SIZE_PX)
                    .unwrap_or_default()
            },
        );

        if prepared_items.is_empty() {
            return Ok(DropAddResult {
                anchor_id: target_anchor_id,
                anchor_name: target_anchor_name,
                added_count: 0,
                duplicate_count,
            });
        }

        // 3. Re-acquire state mutex, re-verify dedup against any concurrent sync, append & save atomically
        let mut guard = self.lock_inner();
        let mut live_keys: HashSet<String> = HashSet::new();
        for anchor in &guard.config.anchors {
            for item in &anchor.items {
                live_keys.insert(normalize_path_key(&item.target_path));
            }
        }

        let target_idx = guard
            .config
            .anchors
            .iter()
            .position(|a| a.id == target_anchor_id && a.enabled)
            .or_else(|| guard.config.anchors.iter().position(|a| a.enabled))
            .ok_or_else(|| "No enabled physics anchor available".to_string())?;

        let final_anchor_id = guard.config.anchors[target_idx].id.clone();
        let final_anchor_name = guard.config.anchors[target_idx].name.clone();

        let mut added_count = 0usize;
        for item in prepared_items {
            let key = normalize_path_key(&item.target_path);
            if live_keys.insert(key) {
                guard.config.anchors[target_idx].items.push(item);
                added_count += 1;
            } else {
                duplicate_count += 1;
            }
        }

        if added_count > 0 {
            sort_items_pinned_first(&mut guard.config.anchors[target_idx].items);
            guard.config.updated_at = chrono::Utc::now().to_rfc3339();
            guard.revision += 1;
            guard.save().map_err(|e| e.to_string())?;
        }

        Ok(DropAddResult {
            anchor_id: final_anchor_id,
            anchor_name: final_anchor_name,
            added_count,
            duplicate_count,
        })
    }

    /// Run read-only incremental diff sync against real desktop folders.
    pub fn sync_desktop_now(&self) -> Result<(SyncSummary, bool), String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();
        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        let changed = summary.added_offline > 0 || summary.removed_offline > 0;
        guard.sync_summary = summary.clone();
        guard.trash_stats = self.platform.query_trash_stats().unwrap_or_default();
        if let Ok(monitors) = self.platform.list_monitors() {
            guard.monitors = monitors;
        }
        guard.revision += 1;
        if changed || guard.config.updated_at != guard.saved.updated_at {
            guard.save().map_err(|e| e.to_string())?;
        }
        Ok((summary, changed))
    }

    /// High-Density Desktop Smart Classifier (STRICTLY READ-ONLY PROJECTION — never moves any file!).
    /// Reorganizes all synced & user items (preserving `pinned` flags) into 4 balanced Rope/Branch/Orbit anchors.
    pub fn auto_classify_desktop(&self) -> Result<OrbitDeskConfig, String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();

        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        guard.sync_summary = summary;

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
        Ok(guard.config.clone())
    }

    /// Toggle `pinned` on a specific item and keep pinned items sorted to the front.
    pub fn toggle_pin_item(&self, anchor_id: &str, item_id: &str) -> Result<bool, String> {
        let mut guard = self.lock_inner();
        let mut new_pinned = false;
        let mut found = false;

        for anchor in &mut guard.config.anchors {
            if anchor.id == anchor_id {
                if let Some(item) = anchor.items.iter_mut().find(|i| i.id == item_id) {
                    item.pinned = !item.pinned;
                    new_pinned = item.pinned;
                    found = true;
                }
                if found {
                    sort_items_pinned_first(&mut anchor.items);
                }
                break;
            }
        }

        if !found {
            return Err("Item not found".to_string());
        }

        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(new_pinned)
    }

    /// Move an item from one anchor to another (preserving its `pinned` flag and metadata).
    pub fn move_item_to_anchor(
        &self,
        from_anchor_id: &str,
        item_id: &str,
        to_anchor_id: &str,
    ) -> Result<bool, String> {
        if from_anchor_id == to_anchor_id {
            return Ok(false);
        }
        let mut guard = self.lock_inner();
        let from_idx = guard
            .config
            .anchors
            .iter()
            .position(|a| a.id == from_anchor_id)
            .ok_or_else(|| "Source anchor not found".to_string())?;
        let to_idx = guard
            .config
            .anchors
            .iter()
            .position(|a| a.id == to_anchor_id)
            .ok_or_else(|| "Target anchor not found".to_string())?;

        let item_pos = guard.config.anchors[from_idx]
            .items
            .iter()
            .position(|i| i.id == item_id)
            .ok_or_else(|| "Item not found in source anchor".to_string())?;

        let item = guard.config.anchors[from_idx].items.remove(item_pos);
        guard.config.anchors[to_idx].items.push(item);
        sort_items_pinned_first(&mut guard.config.anchors[to_idx].items);

        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Add a new Rope / Branch / Orbit physical anchor at a sensible default screen location.
    pub fn add_anchor(&self, morphology: AnchorMorphology) -> Result<PhysicsAnchor, String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();
        let count = guard.config.anchors.len() + 1;
        let id = format!("anchor-{}", uuid::Uuid::new_v4());

        let anchor = match morphology {
            AnchorMorphology::Rope => PhysicsAnchor {
                id,
                name: format!("吊绳挂件 #{count}"),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Rope,
                anchor_points: vec![
                    MonitorAnchorCoord {
                        monitor_id: primary_id.clone(),
                        x_ratio: 0.22,
                        y_ratio: 0.0,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::Top,
                    },
                    MonitorAnchorCoord {
                        monitor_id: primary_id,
                        x_ratio: 0.78,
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
            },
            AnchorMorphology::Branch => PhysicsAnchor {
                id,
                name: format!("树枝挂件 #{count}"),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Branch,
                anchor_points: vec![MonitorAnchorCoord {
                    monitor_id: primary_id,
                    x_ratio: 1.0,
                    y_ratio: 0.48,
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
                items: Vec::new(),
            },
            AnchorMorphology::Orbit => PhysicsAnchor {
                id,
                name: format!("星环挂件 #{count}"),
                enabled: true,
                monitor_id: primary_id.clone(),
                morphology: AnchorMorphology::Orbit,
                anchor_points: vec![MonitorAnchorCoord {
                    monitor_id: primary_id,
                    x_ratio: 0.24,
                    y_ratio: 0.68,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::None,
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
                items: Vec::new(),
            },
        };

        guard.config.anchors.push(anchor.clone());
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(anchor)
    }

    /// Remove an anchor by ID. Any items inside it are safely migrated to the first remaining anchor
    /// so user shortcuts are never silently dropped.
    pub fn remove_anchor(&self, anchor_id: &str) -> Result<bool, String> {
        let mut guard = self.lock_inner();
        if guard.config.anchors.len() <= 1 {
            return Ok(false);
        }
        let Some(pos) = guard.config.anchors.iter().position(|a| a.id == anchor_id) else {
            return Ok(false);
        };
        let removed = guard.config.anchors.remove(pos);
        if !removed.items.is_empty() {
            if let Some(first) = guard.config.anchors.first_mut() {
                first.items.extend(removed.items);
                sort_items_pinned_first(&mut first.items);
            }
        }
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Persist dragged anchor point coordinates (from Spatial Edit Mode) atomically.
    pub fn update_anchor_point(
        &self,
        anchor_id: &str,
        point_index: usize,
        x_ratio: f64,
        y_ratio: f64,
        snap_edge: SnapEdge,
    ) -> Result<(), String> {
        let mut guard = self.lock_inner();
        let Some(anchor) = guard
            .config
            .anchors
            .iter_mut()
            .find(|a| a.id == anchor_id)
        else {
            return Ok(());
        };
        if let Some(pt) = anchor.anchor_points.get_mut(point_index) {
            pt.x_ratio = x_ratio.clamp(0.0, 1.0);
            pt.y_ratio = y_ratio.clamp(0.0, 1.0);
            pt.offset_x = 0.0;
            pt.offset_y = 0.0;
            pt.snap_edge = snap_edge;
        }
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())
    }

    /// Persist updated config produced by `DesktopScene` (e.g. Spatial Edit Mode anchor drag or add/delete).
    pub fn apply_scene_config(&self, mut new_config: OrbitDeskConfig) -> Result<(), String> {
        let mut guard = self.lock_inner();
        if guard.config.updated_at != new_config.updated_at {
            return Err("桌面布局已更新，请重试本次编辑".into());
        }
        for anchor in &mut new_config.anchors {
            sort_items_pinned_first(&mut anchor.items);
        }
        guard.config.anchors = new_config.anchors;
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())
    }

    /// Persist dragged Black Hole normalized position (`x_ratio`, `y_ratio`) atomically.
    pub fn update_black_hole_position(&self, x_ratio: f64, y_ratio: f64) -> Result<(), String> {
        let mut guard = self.lock_inner();
        guard.config.black_hole.position.x_ratio = x_ratio.clamp(0.02, 0.98);
        guard.config.black_hole.position.y_ratio = y_ratio.clamp(0.02, 0.98);
        guard.config.black_hole.position.offset_x = 0.0;
        guard.config.black_hole.position.offset_y = 0.0;
        guard.config.black_hole.position.snap_edge = SnapEdge::None;
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        guard.revision += 1;
        guard.save().map_err(|e| e.to_string())
    }

    pub fn set_edit_mode(&self, enabled: bool) -> bool {
        let mut guard = self.lock_inner();
        guard.edit_mode = enabled;
        guard.revision += 1;
        guard.edit_mode
    }

    pub fn set_native_icons_hidden(&self, hidden: bool) -> Result<bool, String> {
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
        guard.config.desktop.onboarding_completed = true;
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
        Ok(actual)
    }

    pub fn set_paused_takeover(&self, paused: bool) -> Result<bool, String> {
        let desired_icons_hidden = {
            let guard = self.lock_inner();
            if paused {
                false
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
        Ok(paused)
    }

    pub fn record_trashed_items(&self, records: Vec<TrashedItemRecord>) -> Result<TrashStats, String> {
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

        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        guard.sync_summary = summary;
        let stats = self.platform.query_trash_stats().unwrap_or_default();
        guard.trash_stats = stats.clone();
        guard.revision += 1;
        guard.sync_history().map_err(|e| e.to_string())?;
        Ok(stats)
    }

    pub fn trash_record(&self, id: Option<&str>) -> Option<TrashedItemRecord> {
        let guard = self.lock_inner();
        let records = &guard.config.black_hole.recent_trashed_history;
        match id {
            Some(id) => records.iter().find(|r| r.id == id),
            None => records.first(),
        }.cloned()
    }

    pub fn remove_restored_history_entry(&self, record_id: &str) -> Result<TrashStats, String> {
        let primary_id = self.primary_monitor().id;
        let mut guard = self.lock_inner();
        guard.config.black_hole.recent_trashed_history.retain(|r| r.id != record_id);
        guard.config.updated_at = chrono::Utc::now().to_rfc3339();
        let summary =
            reconcile_desktop_entries(self.platform.as_ref(), &mut guard.config, &primary_id);
        guard.sync_summary = summary;
        let stats = self.platform.query_trash_stats().unwrap_or_default();
        guard.trash_stats = stats.clone();
        guard.revision += 1;
        guard.sync_history().map_err(|e| e.to_string())?;
        Ok(stats)
    }

    pub fn refresh_trash_stats(&self, cleared_all: bool) -> TrashStats {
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
        stats
    }

    pub fn restore_system_state_on_exit(&self) {
        let result = if self.should_restore_on_exit() {
            self.platform.restore_all_system_state()
        } else {
            self.platform.restore_system_bar()
        };
        if let Err(e) = result {
            logging::log_error(&format!("Exit recovery incomplete: {e}"));
        }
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

    const DOC_EXTENSIONS: &[&str] = &[
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "markdown", "csv", "zip",
        "rar", "7z", "tar", "gz", "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "mp4", "mkv",
        "avi", "mov", "mp3", "wav", "flac", "rtf", "epub", "json", "yaml", "yml", "xml", "log",
    ];
    if DOC_EXTENSIONS.contains(&ext_lower.as_str()) {
        return ClassifiedBucket::Docs;
    }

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
                        logging::log_warn(&format!(
                            "Config JSON parse failed ({parse_err}); preserved corrupt file at '{}', attempting rollback from backup '{}'",
                            corrupt_path.display(),
                            backup.display()
                        ));

                        if let Ok(bak_bytes) = std::fs::read(backup) {
                            let bak_trimmed = strip_utf8_bom_bytes(&bak_bytes);
                            if let Ok(recovered) =
                                serde_json::from_slice::<OrbitDeskConfig>(bak_trimmed)
                            {
                                logging::log_warn(
                                    "Config rollback succeeded from orbitdesk.config.bak.json",
                                );
                                let _ = write_file_atomic(path, &bak_bytes);
                                return recovered;
                            }
                        }

                        logging::log_error(
                            "Config rollback failed (backup missing or invalid); falling back to safe defaults",
                        );
                        return default_config(primary_monitor_id);
                    }
                }
            }
            Err(read_err) => {
                logging::log_warn(&format!(
                    "Failed reading config '{}' ({read_err}); trying backup",
                    path.display()
                ));
            }
        }
    }

    if let Ok(bak_bytes) = std::fs::read(backup) {
        let bak_trimmed = strip_utf8_bom_bytes(&bak_bytes);
        if let Ok(cfg) = serde_json::from_slice::<OrbitDeskConfig>(bak_trimmed) {
            logging::log_warn("Recovered missing primary config from orbitdesk.config.bak.json");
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

    // Only rotate current config into `.bak.json` if it is valid OrbitDeskConfig JSON!
    if path.is_file() {
        if let Ok(existing_bytes) = std::fs::read(path) {
            let trimmed = strip_utf8_bom_bytes(&existing_bytes);
            if serde_json::from_slice::<OrbitDeskConfig>(trimmed).is_ok() {
                write_file_atomic(backup, &existing_bytes)?;
            } else {
                logging::log_warn(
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

fn point_to_segment_distance(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let ab_len_sq = abx * abx + aby * aby;
    if ab_len_sq <= 1e-6 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / ab_len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

/// Compute the CSS-pixel distance from `(drop_css_x, drop_css_y)` to an anchor's primary geometry.
fn distance_to_anchor_css(
    anchor: &PhysicsAnchor,
    drop_css_x: f32,
    drop_css_y: f32,
    monitor_css_w: f32,
    monitor_css_h: f32,
) -> f32 {
    if anchor.anchor_points.is_empty() {
        return f32::INFINITY;
    }
    let w = monitor_css_w.max(1.0);
    let h = monitor_css_h.max(1.0);
    match anchor.morphology {
        AnchorMorphology::Rope => {
            let p0 = resolve_monitor_anchor_coord(&anchor.anchor_points[0], w, h);
            if anchor.anchor_points.len() >= 2 {
                let p1 = resolve_monitor_anchor_coord(&anchor.anchor_points[1], w, h);
                let span = ((p1.x - p0.x).powi(2) + (p1.y - p0.y).powi(2)).sqrt();
                let sag = anchor.morphology_config.rope_sag.unwrap_or(0.24) as f32;
                let mid_x = (p0.x + p1.x) * 0.5;
                let mid_y = (p0.y + p1.y) * 0.5 + span * sag.clamp(0.08, 0.45) * 0.65;
                let d1 = point_to_segment_distance(drop_css_x, drop_css_y, p0.x, p0.y, mid_x, mid_y);
                let d2 = point_to_segment_distance(drop_css_x, drop_css_y, mid_x, mid_y, p1.x, p1.y);
                d1.min(d2)
            } else {
                ((drop_css_x - p0.x).powi(2) + (drop_css_y - p0.y).powi(2)).sqrt()
            }
        }
        AnchorMorphology::Branch => {
            let root = resolve_monitor_anchor_coord(&anchor.anchor_points[0], w, h);
            let angle_rad = anchor
                .morphology_config
                .branch_angle_deg
                .unwrap_or(180.0)
                .to_radians() as f32;
            let len = anchor
                .morphology_config
                .branch_length_px
                .unwrap_or(230.0) as f32;
            let tip_x = root.x + angle_rad.cos() * len;
            let tip_y = root.y + angle_rad.sin() * len;
            point_to_segment_distance(drop_css_x, drop_css_y, root.x, root.y, tip_x, tip_y)
        }
        AnchorMorphology::Orbit => {
            let center = resolve_monitor_anchor_coord(&anchor.anchor_points[0], w, h);
            let radius = anchor
                .morphology_config
                .orbit_radius_px
                .unwrap_or(92.0) as f32;
            let dist_center = ((drop_css_x - center.x).powi(2) + (drop_css_y - center.y).powi(2)).sqrt();
            (dist_center - radius).max(0.0)
        }
    }
}

/// Find the ID of the nearest enabled `PhysicsAnchor` to a monitor-local CSS drop point.
pub fn find_nearest_enabled_anchor_id(
    anchors: &[PhysicsAnchor],
    drop_css_x: f32,
    drop_css_y: f32,
    monitor_css_w: f32,
    monitor_css_h: f32,
) -> Option<String> {
    let mut best: Option<(String, f32)> = None;
    for anchor in anchors.iter().filter(|a| a.enabled) {
        let dist = distance_to_anchor_css(anchor, drop_css_x, drop_css_y, monitor_css_w, monitor_css_h);
        match &best {
            Some((_, best_dist)) if dist >= *best_dist => {}
            _ => best = Some((anchor.id.clone(), dist)),
        }
    }
    best.map(|(id, _)| id)
}

/// Read-only inspection of an externally dropped filesystem path to derive display label & source type.
fn classify_dropped_path(path: &Path) -> Option<(String, AnchorSourceType)> {
    let meta = std::fs::metadata(path).ok()?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());

    if meta.is_dir() {
        return Some((file_name, AnchorSourceType::Folder));
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&file_name)
        .to_string();

    let pair = match ext.as_str() {
        "lnk" => (stem, AnchorSourceType::Shortcut),
        "url" => (stem, AnchorSourceType::Url),
        "exe" | "appref-ms" | "bat" | "cmd" | "msi" => (stem, AnchorSourceType::App),
        _ => (file_name, AnchorSourceType::File),
    };
    Some(pair)
}

/// Prepare read-only `AnchorItem`s (`synced_from_desktop: false`) from externally dropped paths,
/// deduplicating by normalized path against `existing_keys` and within the batch.
fn prepare_dropped_anchor_items<F>(
    paths: &[String],
    existing_keys: &HashSet<String>,
    mut extract_icon_key: F,
) -> (Vec<AnchorItem>, usize)
where
    F: FnMut(&str) -> String,
{
    let mut batch_seen: HashSet<String> = existing_keys.clone();
    let mut prepared_items: Vec<AnchorItem> = Vec::new();
    let mut duplicate_count = 0usize;
    let now = chrono::Utc::now().to_rfc3339();

    for raw_path in paths {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let simplified = dunce::simplified(Path::new(trimmed)).to_path_buf();
        let path_str = simplified.to_string_lossy().to_string();
        let key = normalize_path_key(&path_str);
        if batch_seen.contains(&key) {
            duplicate_count += 1;
            continue;
        }
        let Some((label, source_type)) = classify_dropped_path(&simplified) else {
            continue;
        };
        batch_seen.insert(key);
        prepared_items.push(AnchorItem {
            id: uuid::Uuid::new_v4().to_string(),
            label,
            target_path: path_str,
            args: None,
            icon_cache_key: String::new(),
            badge_color: None,
            source_type,
            synced_from_desktop: false,
            pinned: false,
            category: None,
            added_at: now.clone(),
        });
    }

    #[cfg(all(windows, not(test)))]
    crate::platform::windows::icons::warm_icons(
        prepared_items.iter().map(|item| item.target_path.as_str()),
        DEFAULT_ICON_CACHE_SIZE_PX,
    );
    for item in &mut prepared_items {
        item.icon_cache_key = extract_icon_key(&item.target_path);
    }
    (prepared_items, duplicate_count)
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

    let mut removed_offline = 0usize;
    let mut icons_upgraded = false;

    #[cfg(windows)]
    crate::platform::windows::icons::warm_icons(
        entries.iter().map(|entry| entry.path.as_str()).chain(
            config.anchors.iter()
                .flat_map(|a| &a.items)
                .filter(|i| !i.synced_from_desktop)
                .map(|i| i.target_path.as_str()),
        ),
        DEFAULT_ICON_CACHE_SIZE_PX,
    );

    for anchor in &mut config.anchors {
        let before = anchor.items.len();
        anchor.items.retain(|item| {
            if !item.synced_from_desktop {
                return true;
            }
            live_desktop_keys.contains(&normalize_path_key(&item.target_path))
        });
        removed_offline += before.saturating_sub(anchor.items.len());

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

    let mut existing_keys: HashSet<String> = HashSet::new();
    for anchor in &config.anchors {
        for item in &anchor.items {
            existing_keys.insert(normalize_path_key(&item.target_path));
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_config_is_preserved_and_rolls_back_to_backup() {
        let unique = format!(
            "orbitdesk-cfg-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp test dir");

        let cfg_path = dir.join("orbitdesk.config.json");
        let bak_path = dir.join("orbitdesk.config.bak.json");

        // 1. Save a valid config with ZenPaper theme -> writes primary
        let mut good_cfg = default_config("primary");
        good_cfg.theme.active_theme_id = ThemeId::ZenPaper;
        save_config_to_paths(&cfg_path, &bak_path, &good_cfg).expect("initial save");

        // 2. Save a second valid config -> rotates ZenPaper into `.bak.json`
        let mut second_cfg = good_cfg.clone();
        second_cfg.theme.active_theme_id = ThemeId::BiolumCanopy;
        save_config_to_paths(&cfg_path, &bak_path, &second_cfg).expect("second save");
        assert!(bak_path.is_file());

        // 3. Corrupt primary config JSON
        std::fs::write(&cfg_path, b"{corrupt json!!!").expect("write corrupt primary");

        // 4. Attempting to save while primary is corrupt MUST NOT overwrite `.bak.json`
        let mut third_cfg = default_config("primary");
        third_cfg.theme.active_theme_id = ThemeId::CyberAurora;
        save_config_to_paths(&cfg_path, &bak_path, &third_cfg).expect("third save");
        let bak_after_corrupt: OrbitDeskConfig =
            serde_json::from_slice(&std::fs::read(&bak_path).expect("read bak"))
                .expect("backup must remain valid ZenPaper");
        assert_eq!(bak_after_corrupt.theme.active_theme_id, ThemeId::ZenPaper);

        // 5. Corrupt primary again and verify load_config_from_paths preserves `.corrupt.<ts>.json`
        //    and recovers ZenPaper from `.bak.json`!
        std::fs::write(&cfg_path, b"not valid json at all").expect("corrupt primary");
        let recovered = load_config_from_paths(&cfg_path, &bak_path, "primary");
        assert_eq!(recovered.theme.active_theme_id, ThemeId::ZenPaper);

        let has_corrupt_snapshot = std::fs::read_dir(&dir)
            .expect("read test dir")
            .flatten()
            .any(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("orbitdesk.config.corrupt.") && name.ends_with(".json")
            });
        assert!(has_corrupt_snapshot, "corrupt config snapshot should be preserved");
    }

    #[test]
    fn default_config_starts_with_onboarding_incomplete_and_native_icons_visible() {
        let cfg = default_config("primary");
        assert!(!cfg.desktop.onboarding_completed);
        assert!(!cfg.desktop.native_icons_hidden);
        assert!(cfg.desktop.restore_icons_on_exit);
    }

    #[test]
    fn find_nearest_enabled_anchor_selects_closest_enabled_morphology() {
        let rope = default_primary_rope_anchor("primary");
        let branch_disabled = PhysicsAnchor {
            id: "anchor-disabled-branch".to_string(),
            name: "Disabled Branch".to_string(),
            enabled: false,
            monitor_id: "primary".to_string(),
            morphology: AnchorMorphology::Branch,
            anchor_points: vec![MonitorAnchorCoord {
                monitor_id: "primary".to_string(),
                x_ratio: 1.0,
                y_ratio: 0.4,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::Right,
            }],
            morphology_config: MorphologyConfig {
                branch_angle_deg: Some(180.0),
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
            hover_scale: 1.4,
            compact_mode: false,
            max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
            items: Vec::new(),
        };
        let orbit = PhysicsAnchor {
            id: "anchor-bottom-orbit".to_string(),
            name: "Bottom Orbit".to_string(),
            enabled: true,
            monitor_id: "primary".to_string(),
            morphology: AnchorMorphology::Orbit,
            anchor_points: vec![MonitorAnchorCoord {
                monitor_id: "primary".to_string(),
                x_ratio: 0.15,
                y_ratio: 0.78,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::None,
            }],
            morphology_config: MorphologyConfig {
                orbit_radius_px: Some(92.0),
                ..Default::default()
            },
            physics_params: PhysicsParams {
                stiffness: 0.15,
                damping: 0.90,
                gravity: 0.0,
                sway_amplitude: 0.20,
            },
            hover_style: HoverStyle::Fisheye,
            hover_scale: 1.4,
            compact_mode: false,
            max_visible_items: DEFAULT_MAX_VISIBLE_ITEMS,
            items: Vec::new(),
        };

        let anchors = vec![rope, branch_disabled, orbit];
        // Drop near top-center -> Rope
        assert_eq!(
            find_nearest_enabled_anchor_id(&anchors, 960.0, 90.0, 1920.0, 1080.0).as_deref(),
            Some("anchor-desktop-rope")
        );
        // Drop near bottom-left -> Orbit
        assert_eq!(
            find_nearest_enabled_anchor_id(&anchors, 290.0, 840.0, 1920.0, 1080.0).as_deref(),
            Some("anchor-bottom-orbit")
        );
        // Drop near disabled right branch -> skips disabled branch, selects enabled anchor
        let picked = find_nearest_enabled_anchor_id(&anchors, 1850.0, 420.0, 1920.0, 1080.0);
        assert_ne!(picked.as_deref(), Some("anchor-disabled-branch"));
        assert!(picked.is_some());
    }

    #[test]
    fn prepare_dropped_anchor_items_is_read_only_and_deduplicates_normalized_paths() {
        let unique = format!(
            "orbitdesk-drop-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp drop test dir");

        let file_path = dir.join("Notes.txt");
        let subdir_path = dir.join("MyFolder");
        std::fs::write(&file_path, b"keep-intact").expect("write test file");
        std::fs::create_dir_all(&subdir_path).expect("create test subdir");

        let file_str = file_path.to_string_lossy().to_string();
        let file_upper_slash = file_str.replace('\\', "/").to_uppercase();
        let subdir_str = subdir_path.to_string_lossy().to_string();

        let existing = HashSet::new();
        let (items, dup_count) = prepare_dropped_anchor_items(
            &[file_str.clone(), file_upper_slash, subdir_str.clone()],
            &existing,
            |_| "icon-64".to_string(),
        );

        assert_eq!(items.len(), 2);
        assert_eq!(dup_count, 1);
        assert!(items.iter().all(|i| !i.synced_from_desktop));
        assert!(items.iter().all(|i| i.icon_cache_key == "icon-64"));
        assert_eq!(items[0].source_type, AnchorSourceType::File);
        assert_eq!(items[1].source_type, AnchorSourceType::Folder);

        // Source file must remain completely untouched in its original location
        assert_eq!(
            std::fs::read(&file_path).expect("source file still exists"),
            b"keep-intact"
        );
    }
}

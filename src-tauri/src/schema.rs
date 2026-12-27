use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

fn default_true() -> bool {
    true
}

fn default_max_visible() -> usize {
    14
}

fn default_maximized_mode() -> SystemBarStyleMode {
    SystemBarStyleMode::Native
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeId {
    #[serde(rename = "deep-space")]
    DeepSpace,
    #[serde(rename = "zen-paper")]
    ZenPaper,
    #[serde(rename = "biolum-canopy")]
    BiolumCanopy,
    #[serde(rename = "cyber-aurora")]
    CyberAurora,
}

impl ThemeId {
    pub fn from_str_id(id: &str) -> Option<Self> {
        match id {
            "deep-space" => Some(Self::DeepSpace),
            "zen-paper" => Some(Self::ZenPaper),
            "biolum-canopy" => Some(Self::BiolumCanopy),
            "cyber-aurora" => Some(Self::CyberAurora),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnchorMorphology {
    Rope,
    Branch,
    Orbit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HoverStyle {
    Fisheye,
    Fan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SystemBarStyleMode {
    Native,
    AutoHide,
    Clear,
    Acrylic,
    Mica,
    FloatingCapsule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetFps {
    Auto,
    Fixed(u32),
}

impl Serialize for TargetFps {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            TargetFps::Auto => serializer.serialize_str("auto"),
            TargetFps::Fixed(v) => serializer.serialize_u32(*v),
        }
    }
}

impl<'de> Deserialize<'de> for TargetFps {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FpsVisitor;
        impl<'de> de::Visitor<'de> for FpsVisitor {
            type Value = TargetFps;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("\"auto\" or a numeric FPS such as 60 or 90")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v.eq_ignore_ascii_case("auto") {
                    Ok(TargetFps::Auto)
                } else if let Ok(n) = v.parse::<u32>() {
                    Ok(TargetFps::Fixed(n))
                } else {
                    Err(E::custom(format!("invalid targetFps string: {v}")))
                }
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(TargetFps::Fixed(v as u32))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                if v > 0 {
                    Ok(TargetFps::Fixed(v as u32))
                } else {
                    Ok(TargetFps::Auto)
                }
            }
        }
        deserializer.deserialize_any(FpsVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InteractionMode {
    Live,
    Edit,
    Paused,
    Hibernated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapEdge {
    None,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorAnchorCoord {
    pub monitor_id: String,
    pub x_ratio: f64,
    pub y_ratio: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub snap_edge: SnapEdge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedItemRecord {
    pub id: String,
    pub original_path: String,
    pub file_name: String,
    pub is_directory: bool,
    pub size_bytes: u64,
    pub trashed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recycle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    #[serde(default)]
    pub icon_cache_key: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashStats {
    pub item_count: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashOutcome {
    pub path: String,
    pub file_name: String,
    pub success: bool,
    #[serde(default)]
    pub blocked_reason: Option<String>,
    #[serde(default)]
    pub record: Option<TrashedItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreTrashResult {
    pub restored: bool,
    pub file_name: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackHoleConfig {
    pub enabled: bool,
    pub position: MonitorAnchorCoord,
    pub radius: f64,
    pub gravity_strength: f64,
    pub show_drop_hud: bool,
    #[serde(default)]
    pub recent_trashed_history: Vec<TrashedItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicsParams {
    pub stiffness: f64,
    pub damping: f64,
    pub gravity: f64,
    pub sway_amplitude: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MorphologyConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rope_sag: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_angle_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_spread_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_length_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orbit_radius_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orbit_auto_rotate_speed: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnchorSourceType {
    App,
    Shortcut,
    File,
    Folder,
    Url,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorItem {
    pub id: String,
    pub label: String,
    pub target_path: String,
    #[serde(default)]
    pub args: Option<String>,
    pub icon_cache_key: String,
    #[serde(default)]
    pub badge_color: Option<String>,
    pub source_type: AnchorSourceType,
    pub synced_from_desktop: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub category: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicsAnchor {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub monitor_id: String,
    pub morphology: AnchorMorphology,
    pub anchor_points: Vec<MonitorAnchorCoord>,
    pub morphology_config: MorphologyConfig,
    pub physics_params: PhysicsParams,
    pub hover_style: HoverStyle,
    pub hover_scale: f64,
    #[serde(default)]
    pub compact_mode: bool,
    #[serde(default = "default_max_visible")]
    pub max_visible_items: usize,
    pub items: Vec<AnchorItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemBarConfig {
    pub enabled: bool,
    pub mode: SystemBarStyleMode,
    pub tint_color: String,
    pub opacity: f64,
    #[serde(default)]
    pub dynamic_on_maximized: bool,
    #[serde(default = "default_maximized_mode")]
    pub maximized_mode: SystemBarStyleMode,
    #[serde(default)]
    pub experimental_visual_tree_mod: bool,
    #[serde(default)]
    pub floating_capsule: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopProjectionConfig {
    pub native_icons_hidden: bool,
    pub restore_icons_on_exit: bool,
    pub onboarding_completed: bool,
    pub last_sync_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceConfig {
    pub target_fps: TargetFps,
    pub pause_on_fullscreen: bool,
    pub pause_on_battery: bool,
    pub reduce_motion: bool,
    #[serde(default)]
    pub launch_at_startup: bool,
    #[serde(default = "default_true")]
    pub compact_canvas_bounds: bool,
    #[serde(default = "default_true")]
    pub low_memory_web_view: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeConfig {
    pub active_theme_id: ThemeId,
    pub accent_override: Option<String>,
    pub glass_opacity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbitDeskConfig {
    pub schema_version: u32,
    pub updated_at: String,
    pub theme: ThemeConfig,
    pub black_hole: BlackHoleConfig,
    pub anchors: Vec<PhysicsAnchor>,
    pub system_bar: SystemBarConfig,
    pub desktop: DesktopProjectionConfig,
    pub performance: PerformanceConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorDescriptor {
    pub id: String,
    pub name: String,
    pub is_primary: bool,
    pub scale_factor: f64,
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: i32,
    pub work_height: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasViewportOrigin {
    pub x: f64,
    pub y: f64,
    pub monitor_width: f64,
    pub monitor_height: f64,
    pub is_compacted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemBarCapabilities {
    pub os_label: String,
    pub os_build: u32,
    pub supports_zero_inject_acrylic: bool,
    pub experimental_tap_available: bool,
    pub experimental_tap_active: bool,
    pub detected_conflicts: Vec<String>,
    pub degraded_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub ts: String,
    pub op_id: String,
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub action: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsSnapshot {
    pub guard_ready: bool,
    pub app_private_mb: f64,
    pub webview_total_private_mb: f64,
    pub webview_total_working_set_mb: f64,
    pub process_count: usize,
    pub canvas_physical_width: i32,
    pub canvas_physical_height: i32,
    pub is_compacted: bool,
    pub low_memory_applied: bool,
    pub is_hibernated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub added_offline: usize,
    pub removed_offline: usize,
    pub total_desktop_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSnapshot {
    pub revision: u64,
    pub platform: String,
    pub interaction_mode: InteractionMode,
    pub edit_mode: bool,
    pub paused_by_user: bool,
    pub native_icons_hidden_actual: bool,
    pub launch_at_startup_actual: bool,
    pub trash_stats: TrashStats,
    pub monitors: Vec<MonitorDescriptor>,
    pub canvas_viewport_origin: CanvasViewportOrigin,
    pub system_bar_capabilities: SystemBarCapabilities,
    pub sync_summary: SyncSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapPayload {
    pub config: OrbitDeskConfig,
    pub runtime: RuntimeSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HitShape {
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Circle {
        x: f64,
        y: f64,
        radius: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerStateEvent {
    pub hibernated: bool,
    pub reason: String,
    pub on_battery: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastEvent {
    pub level: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

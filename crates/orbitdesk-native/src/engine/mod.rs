//! OrbitDesk Pure-Rust Native Physics & Rendering Engine.

pub mod blackhole;
pub mod branch;
pub mod canvas_renderer;
pub mod fisheye;
pub mod orbit;
pub mod rope;
pub mod themes;

pub use blackhole::BlackHoleScene;
pub use branch::{BranchIconPose, BranchSegment, BranchSim};
pub use canvas_renderer::{
    DesktopScene, EditHudButton, HoverLabel, SceneAction, LAUNCH_PULSE_DURATION_SEC,
};
pub use fisheye::{
    fast_erf, step_critically_damped_spring, FisheyeConfig, FisheyeEngine,
    HOVER_INTENT_DELAY_SEC, HOVER_INTENT_MAX_SPEED_PX_S,
};
pub use orbit::{OrbitIconPose, OrbitRingTrack, OrbitSim};
pub use rope::{resolve_monitor_anchor_coord, sort_pinned_first, Point2D, RopeIconPose, RopeSim};
pub use themes::{theme_palette, ThemePalette};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{
        AnchorItem, AnchorMorphology, AnchorSourceType, BlackHoleConfig, DesktopProjectionConfig,
        HoverStyle, MonitorAnchorCoord, MorphologyConfig, OrbitDeskConfig, PerformanceConfig,
        PhysicsAnchor, PhysicsParams, SnapEdge, SystemBarConfig, SystemBarStyleMode, TargetFps,
        ThemeConfig, ThemeId, CURRENT_SCHEMA_VERSION,
    };
    use tiny_skia::PixmapMut;

    fn sample_top_rope_config(theme: ThemeId, reduce_motion: bool) -> OrbitDeskConfig {
        let items: Vec<AnchorItem> = (0..5)
            .map(|i| AnchorItem {
                id: format!("item-{i}"),
                label: format!("App {i}"),
                target_path: format!("C:\\app-{i}.exe"),
                args: None,
                icon_cache_key: String::new(),
                badge_color: None,
                source_type: AnchorSourceType::App,
                synced_from_desktop: true,
                pinned: i == 0,
                category: None,
                added_at: "2026-01-01T00:00:00Z".to_string(),
            })
            .collect();

        OrbitDeskConfig {
            schema_version: CURRENT_SCHEMA_VERSION,
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            theme: ThemeConfig {
                active_theme_id: theme,
                accent_override: None,
                glass_opacity: 0.85,
            },
            black_hole: BlackHoleConfig {
                enabled: true,
                position: MonitorAnchorCoord {
                    monitor_id: "primary".to_string(),
                    x_ratio: 0.9,
                    y_ratio: 0.85,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::None,
                },
                radius: 68.0,
                gravity_strength: 1.0,
                show_drop_hud: true,
                recent_trashed_history: Vec::new(),
            },
            anchors: vec![PhysicsAnchor {
                id: "rope-top".to_string(),
                name: "Top Rope".to_string(),
                enabled: true,
                monitor_id: "primary".to_string(),
                morphology: AnchorMorphology::Rope,
                anchor_points: vec![
                    MonitorAnchorCoord {
                        monitor_id: "primary".to_string(),
                        x_ratio: 0.15,
                        y_ratio: 0.05,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::None,
                    },
                    MonitorAnchorCoord {
                        monitor_id: "primary".to_string(),
                        x_ratio: 0.85,
                        y_ratio: 0.05,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::None,
                    },
                ],
                morphology_config: MorphologyConfig {
                    rope_sag: Some(0.14),
                    ..MorphologyConfig::default()
                },
                physics_params: PhysicsParams {
                    stiffness: 0.85,
                    damping: 0.985,
                    gravity: 980.0,
                    sway_amplitude: 0.25,
                },
                hover_style: HoverStyle::Fisheye,
                hover_scale: 1.48,
                compact_mode: false,
                max_visible_items: 14,
                items,
            }],
            system_bar: SystemBarConfig {
                enabled: false,
                mode: SystemBarStyleMode::Native,
                tint_color: "#000000".to_string(),
                opacity: 0.5,
                dynamic_on_maximized: false,
                maximized_mode: SystemBarStyleMode::Native,
                experimental_visual_tree_mod: false,
                floating_capsule: false,
            },
            desktop: DesktopProjectionConfig {
                native_icons_hidden: false,
                restore_icons_on_exit: true,
                onboarding_completed: true,
                last_sync_at: None,
            },
            performance: PerformanceConfig {
                target_fps: TargetFps::Auto,
                pause_on_fullscreen: true,
                pause_on_battery: false,
                reduce_motion,
                launch_at_startup: false,
                compact_canvas_bounds: true,
                low_memory_web_view: true,
            },
        }
    }

    #[test]
    fn hover_intent_70ms_debounce_suppresses_fast_graze_and_engages_on_dwell() {
        let cfg = sample_top_rope_config(ThemeId::DeepSpace, false);
        let mut rope = RopeSim::from_anchor(&cfg.anchors[0], 1920.0, 1080.0, false);

        // Settle initial state
        for _ in 0..120 {
            rope.step(1.0 / 60.0);
        }

        let target_ic = rope.icons[2].clone();
        let dt = 1.0 / 60.0; // 16.67ms

        // 1) Fast cursor graze (> 450 px/s, 18px per 16.67ms = 1080 px/s) across the middle icon
        //    for 100ms total -> MUST impart subtle pluck motion WITHOUT activating fisheye!
        let start_x = target_ic.x - 45.0;
        let y = target_ic.y;
        rope.set_pointer(start_x, y);
        for step in 1..=6 {
            rope.step(dt);
            rope.set_pointer(start_x + step as f32 * 18.0, y);
            assert!(
                !rope.hover_active(),
                "fast graze (>450 px/s) must NOT explode fisheye (step {step})"
            );
            assert!(
                rope.icons[2].scale < 1.02,
                "icon scale must remain calm during fast graze"
            );
        }

        // Sweep off the rope and let it settle
        rope.clear_pointer();
        for _ in 0..120 {
            rope.step(dt);
        }
        assert!(!rope.hover_active());

        // 2) Intentional dwell on middle icon:
        //    - After 50ms (< 70ms): fisheye MUST NOT be active yet
        //    - After >= 75ms: fisheye MUST engage and scale icon up
        let dwell_x = rope.icons[2].x;
        let dwell_y = rope.icons[2].y;
        rope.set_pointer(dwell_x, dwell_y);

        // 3 frames * 16.67ms = 50ms < 70ms
        for _ in 0..3 {
            rope.step(dt);
        }
        assert!(
            !rope.hover_active(),
            "hover must not activate before 70ms dwell"
        );

        // 2 more frames -> ~83.3ms >= 75ms -> fisheye engages!
        for _ in 0..2 {
            rope.step(dt);
        }
        assert!(
            rope.hover_active(),
            "hover must engage after >=75ms intentional dwell"
        );
        assert_eq!(rope.focal_index(), Some(2));

        // Step springs a bit and verify magnification
        for _ in 0..20 {
            rope.step(dt);
        }
        assert!(rope.icons[2].scale > 1.35);

        // 3) Once hover_active == true, sliding immediately to neighbor updates focal with 0ms lag
        let neighbor_x = rope.icons[3].x;
        let neighbor_y = rope.icons[3].y;
        rope.set_pointer(neighbor_x, neighbor_y);
        rope.step(dt);
        assert!(rope.hover_active());
        assert_eq!(
            rope.focal_index(),
            Some(3),
            "sliding to neighbor while active must switch immediately with 0ms lag"
        );
    }

    #[test]
    fn launch_feedback_280ms_pulse_wakes_scene_and_settles_to_zero_fps() {
        // Use reduce_motion = true so physical rope oscillation doesn't mask exact 280ms pulse lifetime,
        // and verify DesktopScene wakes for the launch pulse and returns to strict 0-FPS sleep after 280ms.
        let cfg = sample_top_rope_config(ThemeId::DeepSpace, true);
        let mut scene = DesktopScene::new(&cfg, 1920.0, 1080.0, 1.75);
        let mut rope_ref = RopeSim::from_anchor(&cfg.anchors[0], 1920.0, 1080.0, true);
        for _ in 0..120 {
            rope_ref.step(1.0 / 60.0);
        }

        let w = 640u32;
        let h = 360u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];

        // Settle scene to 0 FPS sleep
        for _ in 0..120 {
            let mut pm = PixmapMut::from_bytes(&mut buf, w, h).expect("valid pixmap buffer");
            let _ = scene.step_and_render(1.0 / 60.0, &mut pm);
        }
        assert!(scene.is_sleeping(), "scene should be sleeping before click");

        // Click directly on middle icon
        let click_x = rope_ref.icons[2].x;
        let click_y = rope_ref.icons[2].y;
        let action = scene.on_mouse_down(click_x, click_y, false);
        assert!(
            matches!(action, SceneAction::Launch { .. }),
            "clicking shortcut icon must return SceneAction::Launch"
        );
        assert_eq!(scene.active_launch_pulse_count(), 1);
        assert!(
            !scene.is_sleeping(),
            "launch pulse must wake scene immediately"
        );

        // At 150ms (< 280ms): pulse is still active and scene stays awake
        for _ in 0..9 {
            let mut pm = PixmapMut::from_bytes(&mut buf, w, h).expect("valid pixmap buffer");
            let (sleeping, _, _) = scene.step_and_render(1.0 / 60.0, &mut pm);
            assert!(!sleeping, "scene must stay awake during 280ms launch pulse");
        }
        assert_eq!(scene.active_launch_pulse_count(), 1);

        // Advance past 280ms (another 10 frames = +166ms -> 316ms total) -> pulse completes
        for _ in 0..10 {
            let mut pm = PixmapMut::from_bytes(&mut buf, w, h).expect("valid pixmap buffer");
            let _ = scene.step_and_render(1.0 / 60.0, &mut pm);
        }
        assert_eq!(
            scene.active_launch_pulse_count(),
            0,
            "launch pulse must expire cleanly after 280ms"
        );

        // Clear pointer & allow any residual rope impulse to settle -> strict 0 FPS sleep
        scene.on_pointer_leave();
        let mut final_sleeping = false;
        for _ in 0..240 {
            let mut pm = PixmapMut::from_bytes(&mut buf, w, h).expect("valid pixmap buffer");
            let (sleeping, _, _) = scene.step_and_render(1.0 / 60.0, &mut pm);
            if sleeping {
                final_sleeping = true;
                break;
            }
        }
        assert!(
            final_sleeping,
            "scene must return cleanly to strict 0 FPS after launch pulse completes"
        );
    }

    #[test]
    fn compact_bounds_tight_rect_and_none_in_edit_mode() {
        let cfg = sample_top_rope_config(ThemeId::ZenPaper, false);
        let mon_w = 1920.0_f32;
        let mon_h = 1080.0_f32;
        let mut scene = DesktopScene::new(&cfg, mon_w, mon_h, 1.75);

        let bounds = scene
            .compute_compact_bounds_css()
            .expect("live mode with enabled top rope must produce compact bounds");
        let (bx, by, bw, bh) = bounds;
        assert!(bx >= 0.0 && by >= 0.0);
        assert!(bx + bw <= mon_w + 0.01 && by + bh <= mon_h + 0.01);
        assert!(bw >= 300.0 && bh >= 180.0);

        let area_ratio = (bw * bh) / (mon_w * mon_h);
        assert!(
            area_ratio < 0.40,
            "top rope compact bounds area ratio ({area_ratio:.3}) must be < 40% of full monitor"
        );

        // Switching to edit mode must return None (host uses full rcWork)
        scene.sync_config(&cfg, mon_w, mon_h, 1.75, true);
        assert!(
            scene.compute_compact_bounds_css().is_none(),
            "edit mode must return None so host uses full work area"
        );

        // No enabled anchors in live mode must also return None
        let mut empty_cfg = cfg.clone();
        for a in &mut empty_cfg.anchors {
            a.enabled = false;
        }
        scene.sync_config(&empty_cfg, mon_w, mon_h, 1.75, false);
        assert!(scene.compute_compact_bounds_css().is_none());
    }

    #[test]
    fn step_and_render_into_dib_pixmap_mut_with_viewport_origin_and_175_dpi() {
        let cfg = sample_top_rope_config(ThemeId::ZenPaper, false);
        let mon_w = 1463.0_f32; // 2560 / 1.75
        let mon_h = 823.0_f32; // 1440 / 1.75
        let dpr = 1.75_f32;
        let mut scene = DesktopScene::new(&cfg, mon_w, mon_h, dpr);

        let (ox, oy, bw, bh) = scene
            .compute_compact_bounds_css()
            .expect("compact bounds must exist");
        scene.set_viewport_origin(ox, oy);

        let phys_w = (bw * dpr).ceil().max(1.0) as u32;
        let phys_h = (bh * dpr).ceil().max(1.0) as u32;
        let mut dib_bytes = vec![0u8; (phys_w * phys_h * 4) as usize];

        let (_sleeping, _label, buttons) = {
            let mut pm =
                PixmapMut::from_bytes(&mut dib_bytes, phys_w, phys_h).expect("valid DIB buffer");
            scene.step_and_render(1.0 / 60.0, &mut pm)
        };
        assert!(buttons.is_empty());
        assert!(
            dib_bytes.chunks_exact(4).any(|px| px[3] > 0),
            "direct-into-DIB PixmapMut rendering must draw visible premultiplied pixels"
        );

        // Verify HoverLabel coordinates are returned in window-local CSS space
        let mut rope_ref = RopeSim::from_anchor(&cfg.anchors[0], mon_w, mon_h, false);
        rope_ref.step(1.0 / 60.0);
        let local_x = rope_ref.icons[2].x - ox;
        let local_y = rope_ref.icons[2].y - oy;
        scene.on_pointer_move(local_x, local_y, false);

        let mut hover_label = None;
        for _ in 0..10 {
            let mut pm =
                PixmapMut::from_bytes(&mut dib_bytes, phys_w, phys_h).expect("valid DIB buffer");
            let (_s, hl, _b) = scene.step_and_render(1.0 / 60.0, &mut pm);
            if hl.is_some() {
                hover_label = hl;
                break;
            }
        }
        let hl = hover_label.expect("hover label must appear after >=70ms dwell");
        assert!(
            hl.x >= 0.0 && hl.x <= bw && hl.y >= 0.0 && hl.y <= bh,
            "HoverLabel ({}, {}) must be in window-local compact bounds (0..{}, 0..{})",
            hl.x,
            hl.y,
            bw,
            bh
        );
    }
}

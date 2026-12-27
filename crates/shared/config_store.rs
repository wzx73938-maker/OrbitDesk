//! Both processes commit against their own last synchronized snapshot.
use super::*;
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};

fn lock(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Keep a stable lock file because the JSON itself is atomically replaced.
    let file = OpenOptions::new().write(true).create(true).truncate(false)
        .open(path.with_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

fn merge(key: &str, base: &Value, next: &mut Value, disk: &Value) -> io::Result<()> {
    if next == base {
        *next = disk.clone();
    } else if disk != base && next != disk && !matches!(key, "updatedAt" | "lastSyncAt") {
        if let (Some(old), Some(new), Some(latest)) =
            (base.as_object(), next.as_object_mut(), disk.as_object())
        {
            for (field, value) in new {
                if let (Some(before), Some(current)) = (old.get(field), latest.get(field)) {
                    merge(field, before, value, current)?;
                }
            }
        } else if key == "recentTrashedHistory" {
            // Keep concurrent additions and honor removals in either process.
            let (Some(old), Some(new), Some(latest)) =
                (base.as_array(), next.as_array_mut(), disk.as_array()) else {
                return Err(io::Error::new(ErrorKind::InvalidData, "回收历史格式异常"));
            };
            let contains = |list: &[Value], r: &Value| list.iter().any(|v| v["id"] == r["id"]);
            new.retain(|r| !contains(old, r) || contains(latest, r));
            for r in latest {
                if !contains(old, r) && !contains(new, r) {
                    new.push(r.clone());
                }
            }
            new.sort_by(|a, b| b["trashedAt"].as_str().cmp(&a["trashedAt"].as_str()));
            new.truncate(MAX_TRASH_HISTORY);
        } else {
            return Err(io::Error::other(format!("配置冲突（{key}），已保留最新版本，请刷新后重试")));
        }
    }
    Ok(())
}

pub(super) fn commit(path: &Path, backup: &Path, base: &OrbitDeskConfig, next: &mut OrbitDeskConfig) -> io::Result<()> {
    let _lock = lock(path)?;
    match std::fs::read(path) {
        Ok(bytes) => {
            let current: OrbitDeskConfig = serde_json::from_slice(strip_utf8_bom_bytes(&bytes))?;
            let mut proposed = serde_json::to_value(&*next)?;
            if let Err(err) = merge("", &serde_json::to_value(base)?, &mut proposed, &serde_json::to_value(&current)?) {
                *next = current;
                return Err(err);
            }
            *next = serde_json::from_value(proposed)?;
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    if next.desktop.native_icons_hidden && require_visible_anchor(next).is_err() {
        if !base.desktop.native_icons_hidden {
            return Err(io::Error::other("没有可见挂件，已取消隐藏桌面图标"));
        }
        next.desktop.native_icons_hidden = false;
    }
    next.updated_at = chrono::Utc::now().to_rfc3339();
    save_config_to_paths(path, backup, next)
}

impl StateInner {
    pub(super) fn sync_history(&mut self) -> io::Result<()> {
        // A Shell action already happened. Preserve its receipt even if a simultaneous
        // layout edit conflicts with the optional desktop rescan.
        let history = self.config.black_hole.recent_trashed_history.clone();
        let old_history = self.saved.black_hole.recent_trashed_history.clone();
        match self.save() {
            Err(e) if e.kind() == ErrorKind::Other => {
                self.saved.black_hole.recent_trashed_history = old_history;
                self.config.black_hole.recent_trashed_history = history;
                self.save()
            }
            result => result,
        }
    }

    pub(super) fn save(&mut self) -> io::Result<()> {
        let result = commit(&config_file_path(), &config_backup_path(), &self.saved, &mut self.config);
        if result.is_err() {
            self.config = std::fs::read(config_file_path()).ok()
                .and_then(|data| serde_json::from_slice(strip_utf8_bom_bytes(&data)).ok())
                .unwrap_or_else(|| self.saved.clone());
        }
        self.saved = self.config.clone();
        result
    }
}

pub(super) fn load_initial(primary: &str) -> OrbitDeskConfig {
    let path = config_file_path();
    let backup = config_backup_path();
    let Ok(_lock) = lock(&path) else {
        return std::fs::read(path).ok()
            .and_then(|data| serde_json::from_slice(strip_utf8_bom_bytes(&data)).ok())
            .unwrap_or_else(|| default_config(primary));
    };
    let config = load_config_from_paths(&path, &backup, primary);
    if !path.is_file() || std::fs::read(&path).is_ok_and(|bytes|
        serde_json::from_slice::<OrbitDeskConfig>(strip_utf8_bom_bytes(&bytes)).is_err()
    ) {
        let _ = save_config_to_paths(&path, &backup, &config);
    }
    config
}

pub(super) fn require_visible_anchor(config: &OrbitDeskConfig) -> Result<(), String> {
    if config.anchors.iter().any(|a| a.enabled && !a.items.is_empty()) {
        Ok(())
    } else {
        Err("请先启用至少一个有图标的挂件，再隐藏原生桌面图标".into())
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    fn files() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("orbit-config-{}", uuid::Uuid::new_v4()));
        (dir.join("layout.json"), dir.join("layout.bak.json"))
    }

    #[test]
    fn stale_theme_write_keeps_host_layout() {
        let (path, backup) = files();
        let base = default_config("primary");
        let mut host = base.clone();
        host.anchors[0].name = "current layout".into();
        save_config_to_paths(&path, &backup, &host).unwrap();
        let mut settings = base.clone();
        settings.theme.active_theme_id = ThemeId::ZenPaper;
        commit(&path, &backup, &base, &mut settings).unwrap();
        let actual = load_config_from_paths(&path, &backup, "primary");
        assert_eq!(actual.anchors[0].name, "current layout");
        assert!(matches!(actual.theme.active_theme_id, ThemeId::ZenPaper));
    }

    #[test]
    fn conflicting_layout_never_overwrites_newer_file() {
        let (path, backup) = files();
        let base = default_config("primary");
        let mut host = base.clone();
        host.anchors[0].name = "first".into();
        save_config_to_paths(&path, &backup, &host).unwrap();
        let mut stale = base.clone();
        stale.anchors[0].name = "second".into();
        assert!(commit(&path, &backup, &base, &mut stale).is_err());
        assert_eq!(load_config_from_paths(&path, &backup, "primary").anchors[0].name, "first");
    }

    #[test]
    fn simultaneous_writers_keep_both_changes() {
        let (path, backup) = files();
        let base = default_config("primary");
        save_config_to_paths(&path, &backup, &base).unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for layout in [true, false] {
                let (path, backup, base, start) = (&path, &backup, &base, &start);
                scope.spawn(move || {
                    let mut next = base.clone();
                    if layout { next.anchors[0].name = "from host".into(); }
                    else { next.theme.active_theme_id = ThemeId::ZenPaper; }
                    start.wait();
                    commit(path, backup, base, &mut next).unwrap();
                });
            }
        });
        let actual = load_config_from_paths(&path, &backup, "primary");
        assert_eq!(actual.anchors[0].name, "from host");
        assert!(matches!(actual.theme.active_theme_id, ThemeId::ZenPaper));
    }

    #[test]
    fn stale_layout_cannot_hide_the_last_visible_entry() {
        let mut config = default_config("primary");
        assert!(require_visible_anchor(&config).is_err());
        let mut a = config.anchors[0].clone();
        a.items.push(AnchorItem {
            id: "x".into(), label: "x".into(), target_path: "test".into(), args: None,
            icon_cache_key: String::new(), badge_color: None, source_type: AnchorSourceType::File,
            synced_from_desktop: false, pinned: false, category: None, added_at: String::new(),
        });
        config.anchors = vec![a];
        assert!(require_visible_anchor(&config).is_ok());
        let (path, backup) = files();
        let mut host = config.clone();
        host.anchors[0].enabled = false;
        save_config_to_paths(&path, &backup, &host).unwrap();
        let mut stale = config.clone();
        stale.desktop.native_icons_hidden = true;
        assert!(commit(&path, &backup, &config, &mut stale).is_err());
        assert!(!load_config_from_paths(&path, &backup, "primary").desktop.native_icons_hidden);
    }

    #[test]
    fn concurrent_history_additions_and_removals_keep_distinct_versions() {
        let original = serde_json::json!([{"id":"old", "trashedAt":"1"}]);
        let mut next = serde_json::json!([{"id":"new", "trashedAt":"3"}]);
        let latest = serde_json::json!([{"id":"other", "trashedAt":"2"},{"id":"old","trashedAt":"1"}]);
        merge("recentTrashedHistory", &original, &mut next, &latest).unwrap();
        assert_eq!(next, serde_json::json!([{"id":"new", "trashedAt":"3"},{"id":"other", "trashedAt":"2"}]));
    }
}

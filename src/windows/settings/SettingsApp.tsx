import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  Activity,
  AlertTriangle,
  Check,
  Copy,
  Cpu,
  Download,
  Eye,
  EyeOff,
  File,
  Folder,
  FolderOpen,
  Gauge,
  GitBranch,
  Layers,
  Move,
  Orbit,
  Palette,
  Pause,
  Pin,
  Play,
  Plus,
  Power,
  RefreshCw,
  RotateCcw,
  Search,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  Upload,
  Wand2,
  Waves,
  X,
} from 'lucide-react';
import { useOrbitStore } from '@/store/useOrbitStore';
import { THEMES, type ThemePalette } from '@/shared/themes';
import type {
  AnchorItem,
  AnchorMorphology,
  AuditLogEntry,
  DiagnosticsSnapshot,
  OrbitDeskConfig,
  PhysicsAnchor,
  SystemBarConfig,
  SystemBarStyleMode,
  TargetFps,
  ThemeId,
} from '@/shared/schema';

type SettingsTab = 'widgets' | 'desktop' | 'taskbar' | 'appearance';

const THEME_ORDER: ThemeId[] = [
  'deep-space',
  'zen-paper',
  'biolum-canopy',
  'cyber-aurora',
];

const MORPHOLOGY_META: Record<
  AnchorMorphology,
  { label: string; short: string; desc: string }
> = {
  rope: { label: '物理吊绳', short: '吊绳', desc: '双端悬链线 + 鱼眼放大' },
  branch: { label: '侧翼树枝', short: '树枝', desc: '屏侧弹性枝干 + 叶片挂坠' },
  orbit: { label: '引力星轨', short: '星轨', desc: '倾斜椭圆轨道 + 悬停时间膨胀' },
};

const PHYSICS_PRESETS: Array<{
  id: string;
  label: string;
  desc: string;
  ropeSag: number;
  hoverScale: number;
  physics: PhysicsAnchor['physicsParams'];
}> = [
  {
    id: 'chime',
    label: '轻盈风铃',
    desc: '飘逸灵动、微风感强',
    ropeSag: 0.16,
    hoverScale: 1.68,
    physics: { stiffness: 0.82, damping: 0.96, gravity: 560, swayAmplitude: 1.65 },
  },
  {
    id: 'standard',
    label: '标准重力',
    desc: '自然悬垂、阻尼均衡',
    ropeSag: 0.22,
    hoverScale: 1.62,
    physics: { stiffness: 0.9, damping: 0.93, gravity: 980, swayAmplitude: 0.85 },
  },
  {
    id: 'grounded',
    label: '沉稳垂坠',
    desc: '快速收敛、稳重低摆',
    ropeSag: 0.3,
    hoverScale: 1.48,
    physics: { stiffness: 0.95, damping: 0.86, gravity: 1480, swayAmplitude: 0.25 },
  },
];

const TASKBAR_TINT_PRESETS = [
  { label: '深空黑', color: '#0B0E17' },
  { label: '星云靛', color: '#171C36' },
  { label: '幽林翠', color: '#0B2423' },
  { label: '极光紫', color: '#21153B' },
  { label: '宣纸白', color: '#F5F2EB' },
];

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  const idx = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / Math.pow(1024, idx);
  return `${val >= 100 || idx === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
}

function formatTimeShort(iso: string | null | undefined): string {
  if (!iso) return '尚未同步';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleTimeString('zh-CN', {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
}

function formatDateTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
}

function rgbTupleToCss([r, g, b]: [number, number, number], alpha = 1): string {
  return `rgba(${Math.round(r * 255)}, ${Math.round(g * 255)}, ${Math.round(b * 255)}, ${alpha})`;
}

function categoryBadgeText(cat?: string | null): string | null {
  switch (cat) {
    case 'dev':
      return '开发';
    case 'apps':
      return '应用';
    case 'docs':
      return '文档';
    case 'folders':
      return '目录';
    case 'creative':
      return '创作';
    case 'other':
      return '其他';
    default:
      return null;
  }
}

function MorphologyIcon({
  morphology,
  size = 14,
}: {
  morphology: AnchorMorphology;
  size?: number;
}) {
  if (morphology === 'branch') return <GitBranch size={size} />;
  if (morphology === 'orbit') return <Orbit size={size} />;
  return <Waves size={size} />;
}

interface SwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  ariaLabel: string;
  disabled?: boolean;
}

const OrbitSwitch: React.FC<SwitchProps> = ({ checked, onChange, ariaLabel, disabled }) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    aria-label={ariaLabel}
    disabled={disabled}
    onClick={() => {
      if (!disabled) onChange(!checked);
    }}
    style={{
      width: 40,
      height: 22,
      borderRadius: 9999,
      padding: 2,
      border: '1px solid',
      borderColor: checked ? 'var(--border-active)' : 'var(--border-subtle)',
      background: checked
        ? 'linear-gradient(135deg, var(--accent-primary), var(--accent-secondary))'
        : 'var(--bg-glass-primary)',
      display: 'inline-flex',
      alignItems: 'center',
      justifyContent: checked ? 'flex-end' : 'flex-start',
      cursor: disabled ? 'not-allowed' : 'pointer',
      opacity: disabled ? 0.5 : 1,
      transition: 'background 160ms ease, border-color 160ms ease',
      flexShrink: 0,
    }}
  >
    <span
      style={{
        width: 16,
        height: 16,
        borderRadius: 9999,
        background: checked ? '#0b0e17' : 'var(--text-secondary)',
        boxShadow: '0 1px 3px rgba(0, 0, 0, 0.35)',
        transition: 'transform 160ms cubic-bezier(0.22, 1, 0.36, 1)',
      }}
    />
  </button>
);

interface SliderRowProps {
  label: string;
  hint: string;
  value: number;
  displayValue: string;
  min: number;
  max: number;
  step: number;
  onChange: (value: number) => void;
}

const SliderRow: React.FC<SliderRowProps> = ({
  label,
  hint,
  value,
  displayValue,
  min,
  max,
  step,
  onChange,
}) => {
  const pct = Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100));
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
      <div
        style={{
          display: 'flex',
          alignItems: 'baseline',
          justifyContent: 'space-between',
          gap: 12,
        }}
      >
        <div>
          <span style={{ fontSize: 12.5, fontWeight: 500, color: 'var(--text-primary)' }}>
            {label}
          </span>
          <span style={{ marginLeft: 8, fontSize: 11, color: 'var(--text-muted)' }}>
            {hint}
          </span>
        </div>
        <span
          className="font-mono-tabular"
          style={{
            fontSize: 11.5,
            color: 'var(--accent-primary)',
            background: 'var(--bg-glass-primary)',
            border: '1px solid var(--border-subtle)',
            padding: '2px 7px',
            borderRadius: 6,
            flexShrink: 0,
          }}
        >
          {displayValue}
        </span>
      </div>
      <div style={{ position: 'relative', height: 18, display: 'flex', alignItems: 'center' }}>
        <div
          style={{
            position: 'absolute',
            left: 0,
            right: 0,
            height: 4,
            borderRadius: 999,
            background: 'var(--border-subtle)',
            overflow: 'hidden',
            pointerEvents: 'none',
          }}
        >
          <div
            style={{
              width: `${pct}%`,
              height: '100%',
              background: 'linear-gradient(90deg, var(--accent-primary), var(--accent-secondary))',
              borderRadius: 999,
            }}
          />
        </div>
        <input
          type="range"
          min={min}
          max={max}
          step={step}
          value={value}
          onChange={(e) => onChange(parseFloat(e.target.value))}
          className="orbit-range-input"
          style={{
            width: '100%',
            position: 'relative',
            zIndex: 1,
            margin: 0,
          }}
        />
      </div>
    </div>
  );
};

interface ThemeCardProps {
  palette: ThemePalette;
  active: boolean;
  onSelect: () => void;
}

const ThemeSwatchCard: React.FC<ThemeCardProps> = ({ palette, active, onSelect }) => {
  const inner = rgbTupleToCss(palette.bhInner, 0.95);
  const outer = rgbTupleToCss(palette.bhOuter, 0.72);
  const photon = rgbTupleToCss(palette.bhPhoton, 0.95);
  const backdrop = palette.isLight
    ? 'linear-gradient(145deg, #f7f5f0 0%, #eae5dc 100%)'
    : palette.id === 'biolum-canopy'
      ? 'linear-gradient(145deg, #061414 0%, #0b2423 100%)'
      : palette.id === 'cyber-aurora'
        ? 'linear-gradient(145deg, #0e0c1c 0%, #1d163b 100%)'
        : 'linear-gradient(145deg, #090c14 0%, #141a2b 100%)';

  return (
    <button
      type="button"
      onClick={onSelect}
      style={{
        textAlign: 'left',
        borderRadius: 12,
        padding: 12,
        border: '1px solid',
        borderColor: active ? 'var(--border-active)' : 'var(--border-subtle)',
        background: active ? 'var(--bg-glass-hover)' : 'var(--bg-glass-primary)',
        boxShadow: active
          ? 'inset 0 1px 0 0 var(--border-rim-top), 0 0 0 1px var(--border-active)'
          : 'inset 0 1px 0 0 var(--border-rim-top)',
        cursor: 'pointer',
        display: 'flex',
        flexDirection: 'column',
        gap: 10,
        transition: 'border-color 150ms ease, background 150ms ease, transform 150ms ease',
      }}
    >
      <div
        style={{
          position: 'relative',
          height: 74,
          borderRadius: 8,
          overflow: 'hidden',
          background: backdrop,
          border: '1px solid rgba(255,255,255,0.08)',
        }}
      >
        <svg
          width="100%"
          height="100%"
          viewBox="0 0 240 74"
          preserveAspectRatio="none"
          style={{ position: 'absolute', inset: 0 }}
        >
          <path
            d="M 16 14 Q 95 44 176 14"
            fill="none"
            stroke={palette.ropeStroke}
            strokeWidth="2"
            strokeLinecap="round"
          />
          <circle cx="16" cy="14" r="2.6" fill={palette.ropeHighlight} />
          <circle cx="176" cy="14" r="2.6" fill={palette.ropeHighlight} />
          <circle cx="62" cy="27" r="4.5" fill={palette.ropeHighlight} opacity="0.85" />
          <circle cx="96" cy="30" r="6" fill={palette.bhAccentHex} />
          <circle cx="132" cy="27" r="4.5" fill={palette.ropeHighlight} opacity="0.85" />
        </svg>

        <div
          style={{
            position: 'absolute',
            right: 16,
            bottom: 10,
            width: 38,
            height: 38,
            borderRadius: '50%',
            background: `radial-gradient(circle, #040507 34%, ${photon} 41%, ${inner} 54%, ${outer} 74%, transparent 100%)`,
            boxShadow: `0 0 16px ${rgbTupleToCss(palette.bhInner, 0.45)}`,
          }}
        />

        {active && (
          <div
            style={{
              position: 'absolute',
              top: 7,
              right: 7,
              width: 20,
              height: 20,
              borderRadius: 999,
              background: 'var(--accent-primary)',
              color: '#0b0e17',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
            }}
          >
            <Check size={12} strokeWidth={3} />
          </div>
        )}
      </div>

      <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
          <span style={{ fontSize: 13, fontWeight: 600, color: 'var(--text-primary)' }}>
            {palette.nameZh}
          </span>
          <span className="font-mono-tabular" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
            {palette.nameEn}
          </span>
        </div>
        <span style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>{palette.subtitle}</span>
      </div>
    </button>
  );
};

function convertAnchorMorphology(
  anchor: PhysicsAnchor,
  nextMorphology: AnchorMorphology,
): PhysicsAnchor {
  if (anchor.morphology === nextMorphology) return anchor;
  const mon = anchor.monitorId || anchor.anchorPoints[0]?.monitorId || 'primary';
  const basePt = anchor.anchorPoints[0] ?? {
    monitorId: mon,
    xRatio: 0.5,
    yRatio: 0.35,
    offsetX: 0,
    offsetY: 0,
    snapEdge: 'none' as const,
  };

  if (nextMorphology === 'rope') {
    return {
      ...anchor,
      morphology: 'rope',
      hoverStyle: 'fisheye',
      anchorPoints:
        anchor.anchorPoints.length >= 2
          ? anchor.anchorPoints
          : [
              {
                monitorId: mon,
                xRatio: 0.14,
                yRatio: Math.min(0.45, Math.max(0.05, basePt.yRatio)),
                offsetX: 0,
                offsetY: 0,
                snapEdge: 'top',
              },
              {
                monitorId: mon,
                xRatio: 0.86,
                yRatio: Math.min(0.45, Math.max(0.05, basePt.yRatio)),
                offsetX: 0,
                offsetY: 0,
                snapEdge: 'top',
              },
            ],
      morphologyConfig: {
        ...anchor.morphologyConfig,
        ropeSag: anchor.morphologyConfig.ropeSag ?? 0.22,
      },
    };
  }

  if (nextMorphology === 'branch') {
    const onLeft = basePt.xRatio <= 0.5;
    return {
      ...anchor,
      morphology: 'branch',
      hoverStyle: 'fan',
      anchorPoints: [
        {
          monitorId: mon,
          xRatio: onLeft ? 0.0 : 1.0,
          yRatio: Math.min(0.78, Math.max(0.18, basePt.yRatio)),
          offsetX: 0,
          offsetY: 0,
          snapEdge: onLeft ? 'left' : 'right',
        },
      ],
      morphologyConfig: {
        ...anchor.morphologyConfig,
        branchAngleDeg: onLeft ? -14 : -166,
        branchSpreadDeg: anchor.morphologyConfig.branchSpreadDeg ?? 58,
        branchLengthPx: anchor.morphologyConfig.branchLengthPx ?? 300,
      },
    };
  }

  // Orbit
  return {
    ...anchor,
    morphology: 'orbit',
    hoverStyle: 'fisheye',
    anchorPoints: [
      {
        monitorId: mon,
        xRatio: Math.min(0.84, Math.max(0.18, basePt.xRatio || 0.72)),
        yRatio: Math.min(0.76, Math.max(0.24, basePt.yRatio || 0.48)),
        offsetX: 0,
        offsetY: 0,
        snapEdge: 'none',
      },
    ],
    morphologyConfig: {
      ...anchor.morphologyConfig,
      orbitRadiusPx: anchor.morphologyConfig.orbitRadiusPx ?? 148,
      orbitAutoRotateSpeed: anchor.morphologyConfig.orbitAutoRotateSpeed ?? 0.28,
    },
  };
}

export const SettingsApp: React.FC = () => {
  const {
    config,
    runtime,
    toasts,
    powerState,
    initialized,
    syncing,
    classifying,
    bootstrap,
    setTheme,
    setNativeIconsHidden,
    setPausedTakeover,
    setEditMode,
    syncDesktopNow,
    autoClassifyDesktop,
    restoreLastTrashed,
    openTrashFolder,
    emptyTrash,
    setLaunchAtStartup,
    applySystemBarConfig,
    restoreSystemBar,
    getSecurityAuditLog,
    exportConfigJson,
    importConfigJson,
    resetConfigToDefaults,
    getDiagnostics,
    updateConfigLocal,
    updateConfig,
    addAnchor,
    removeAnchor,
    duplicateAnchor,
    togglePinItem,
    moveItemToAnchor,
    requestGracefulExit,
    pushToast,
    dismissToast,
  } = useOrbitStore();

  const [activeTab, setActiveTab] = useState<SettingsTab>('widgets');
  const [selectedAnchorId, setSelectedAnchorId] = useState<string | null>(null);
  const [itemQuery, setItemQuery] = useState('');
  const [confirmEmpty, setConfirmEmpty] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const [restoringId, setRestoringId] = useState<string | null>(null);

  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [auditLoading, setAuditLoading] = useState(false);
  const [diagnostics, setDiagnostics] = useState<DiagnosticsSnapshot | null>(null);
  const [diagLoading, setDiagLoading] = useState(false);
  const [launchingHost, setLaunchingHost] = useState(false);

  const saveTimerRef = useRef<number | null>(null);
  const emptyTimerRef = useRef<number | null>(null);
  const resetTimerRef = useRef<number | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    void bootstrap();
    return () => {
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      if (emptyTimerRef.current !== null) window.clearTimeout(emptyTimerRef.current);
      if (resetTimerRef.current !== null) window.clearTimeout(resetTimerRef.current);
    };
  }, [bootstrap]);

  // Pressing Escape cancels open 2-step destructive confirmations cleanly
  useEffect(() => {
    if (!confirmEmpty && !confirmReset) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setConfirmEmpty(false);
        setConfirmReset(false);
        if (emptyTimerRef.current !== null) {
          window.clearTimeout(emptyTimerRef.current);
          emptyTimerRef.current = null;
        }
        if (resetTimerRef.current !== null) {
          window.clearTimeout(resetTimerRef.current);
          resetTimerRef.current = null;
        }
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [confirmEmpty, confirmReset]);

  // Keep selectedAnchorId valid when anchors change
  const selectedAnchor = useMemo(() => {
    if (!config || config.anchors.length === 0) return null;
    if (selectedAnchorId) {
      const found = config.anchors.find((a) => a.id === selectedAnchorId);
      if (found) return found;
    }
    return config.anchors[0];
  }, [config, selectedAnchorId]);

  useEffect(() => {
    if (selectedAnchor && selectedAnchor.id !== selectedAnchorId) {
      setSelectedAnchorId(selectedAnchor.id);
    }
  }, [selectedAnchor, selectedAnchorId]);

  const loadAuditLog = useCallback(async () => {
    setAuditLoading(true);
    try {
      const entries = await getSecurityAuditLog(30);
      setAuditLogs(entries);
    } finally {
      setAuditLoading(false);
    }
  }, [getSecurityAuditLog]);

  const loadDiagnostics = useCallback(async () => {
    setDiagLoading(true);
    try {
      const snap = await getDiagnostics();
      setDiagnostics(snap);
    } finally {
      setDiagLoading(false);
    }
  }, [getDiagnostics]);

  const handleLaunchNativeHost = useCallback(async () => {
    setLaunchingHost(true);
    try {
      await invoke<boolean>('launch_native_host');
      window.setTimeout(() => {
        void loadDiagnostics();
      }, 900);
    } catch (err) {
      pushToast({
        level: 'error',
        title: '启动桌面引力场失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setLaunchingHost(false);
    }
  }, [loadDiagnostics, pushToast]);

  useEffect(() => {
    if (!initialized) return;
    if (activeTab === 'desktop') void loadAuditLog();
    if (activeTab !== 'desktop' && activeTab !== 'appearance') return;
    void loadDiagnostics();
    const refresh = () => { if (!document.hidden) void loadDiagnostics(); };
    const interval = window.setInterval(refresh, 5000);
    window.addEventListener('focus', refresh);
    return () => {
      window.clearInterval(interval);
      window.removeEventListener('focus', refresh);
    };
  }, [initialized, activeTab, loadAuditLog, loadDiagnostics]);

  const scheduleConfigSave = (next: OrbitDeskConfig) => {
    updateConfigLocal(next);
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
    }
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void updateConfig(next);
    }, 110);
  };

  const updateSelectedAnchor = (
    mutator: (anchor: PhysicsAnchor) => PhysicsAnchor,
    immediate = false,
  ) => {
    if (!config || !selectedAnchor) return;
    const nextConfig: OrbitDeskConfig = {
      ...config,
      anchors: config.anchors.map((a) => (a.id === selectedAnchor.id ? mutator(a) : a)),
    };
    if (immediate) {
      void updateConfig(nextConfig);
    } else {
      scheduleConfigSave(nextConfig);
    }
  };

  const updateSystemBar = (patch: Partial<SystemBarConfig>) => {
    if (!config) return;
    const next: SystemBarConfig = {
      ...config.systemBar,
      ...patch,
    };
    void applySystemBarConfig(next);
  };

  const handleAddAnchor = async (morphology: AnchorMorphology) => {
    const newId = await addAnchor(morphology);
    if (newId) setSelectedAnchorId(newId);
  };

  const handleDuplicateAnchor = async (anchorId: string) => {
    const newId = await duplicateAnchor(anchorId);
    if (newId) setSelectedAnchorId(newId);
  };

  const handleEmptyTrashClick = async () => {
    if (!confirmEmpty) {
      setConfirmEmpty(true);
      if (emptyTimerRef.current !== null) window.clearTimeout(emptyTimerRef.current);
      emptyTimerRef.current = window.setTimeout(() => setConfirmEmpty(false), 3600);
      return;
    }
    setConfirmEmpty(false);
    if (emptyTimerRef.current !== null) window.clearTimeout(emptyTimerRef.current);
    await emptyTrash();
  };

  const handleResetDefaultsClick = async () => {
    if (!confirmReset) {
      setConfirmReset(true);
      if (resetTimerRef.current !== null) window.clearTimeout(resetTimerRef.current);
      resetTimerRef.current = window.setTimeout(() => setConfirmReset(false), 4000);
      return;
    }
    setConfirmReset(false);
    if (resetTimerRef.current !== null) window.clearTimeout(resetTimerRef.current);
    await resetConfigToDefaults();
  };

  const handleExportJson = async () => {
    const json = await exportConfigJson();
    if (!json) return;
    try {
      const blob = new Blob([json], { type: 'application/json;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      const stamp = new Date().toISOString().slice(0, 10).replace(/-/g, '');
      a.href = url;
      a.download = `orbitdesk-config-${stamp}.json`;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
      if (navigator.clipboard?.writeText) {
        void navigator.clipboard.writeText(json).catch(() => {});
      }
      pushToast({
        level: 'info',
        title: '配置 JSON 已导出',
        detail: '已下载备份文件并同步复制到剪贴板',
      });
    } catch (err) {
      pushToast({
        level: 'error',
        title: '保存导出文件失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleImportFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    try {
      const text = await file.text();
      await importConfigJson(text);
    } catch (err) {
      pushToast({
        level: 'error',
        title: '读取配置文件失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleRestoreItem = async (id: string) => {
    setRestoringId(id);
    try {
      await restoreLastTrashed(id);
    } finally {
      setRestoringId(null);
    }
  };

  const filteredItems = useMemo<AnchorItem[]>(() => {
    if (!selectedAnchor) return [];
    const q = itemQuery.trim().toLowerCase();
    const list = q
      ? selectedAnchor.items.filter(
          (i) =>
            i.label.toLowerCase().includes(q) ||
            i.targetPath.toLowerCase().includes(q) ||
            (i.category ?? '').toLowerCase().includes(q),
        )
      : selectedAnchor.items;
    return [...list].sort((a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)));
  }, [selectedAnchor, itemQuery]);

  if (!initialized || !config || !runtime) {
    return (
      <div
        style={{
          width: '100%',
          height: '100%',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          background: 'var(--bg-glass-elevated)',
          color: 'var(--text-secondary)',
          fontSize: 13,
          gap: 10,
        }}
      >
        <Orbit size={16} className="orbit-spin" />
        <span>正在连接 OrbitDesk 引力核心…</span>
      </div>
    );
  }

  const activePalette = THEMES[config.theme.activeThemeId] ?? THEMES['deep-space'];
  const nativeHidden = runtime.nativeIconsHiddenActual;
  const hasAnchor = config.anchors.some(a => a.enabled && a.items.length > 0);
  const canHide = diagnostics?.guardReady && hasAnchor && !runtime.pausedByUser;
  const isPaused = runtime.pausedByUser;
  const totalProjectedItems = config.anchors.reduce((acc, a) => acc + a.items.length, 0);
  const totalDesktopItems = runtime.syncSummary.totalDesktopItems || totalProjectedItems;
  const barCaps = runtime.systemBarCapabilities;
  const barCfg = config.systemBar;

  return (
    <div
      style={{
        width: '100%',
        height: '100%',
        display: 'flex',
        position: 'relative',
        overflow: 'hidden',
        background: activePalette.isLight ? '#f3f0e9' : '#090c14',
        color: 'var(--text-primary)',
      }}
    >
      {/* Subtle Gravitational Ambient Glow */}
      <div
        aria-hidden
        style={{
          position: 'absolute',
          inset: 0,
          pointerEvents: 'none',
          background: `radial-gradient(620px circle at 18% 0%, ${rgbTupleToCss(activePalette.bhInner, activePalette.isLight ? 0.08 : 0.12)}, transparent 58%), radial-gradient(520px circle at 92% 100%, ${rgbTupleToCss(activePalette.bhOuter, activePalette.isLight ? 0.07 : 0.14)}, transparent 60%)`,
        }}
      />

      <style>{`
        .orbit-range-input {
          -webkit-appearance: none;
          appearance: none;
          background: transparent;
          cursor: pointer;
          height: 18px;
        }
        .orbit-range-input::-webkit-slider-thumb {
          -webkit-appearance: none;
          width: 14px;
          height: 14px;
          border-radius: 999px;
          background: var(--text-primary);
          border: 2px solid var(--accent-primary);
          box-shadow: 0 2px 8px rgba(0, 0, 0, 0.45);
          transition: transform 120ms ease;
        }
        .orbit-range-input::-webkit-slider-thumb:hover {
          transform: scale(1.16);
        }
        .orbit-scroll::-webkit-scrollbar {
          width: 6px;
        }
        .orbit-scroll::-webkit-scrollbar-track {
          background: transparent;
        }
        .orbit-scroll::-webkit-scrollbar-thumb {
          background: var(--border-subtle);
          border-radius: 999px;
        }
        .orbit-input {
          background: var(--bg-glass-primary);
          border: 1px solid var(--border-subtle);
          border-radius: 8px;
          color: var(--text-primary);
          padding: 6px 10px;
          font-size: 12.5px;
          outline: none;
          transition: border-color 140ms ease;
        }
        .orbit-input:focus {
          border-color: var(--border-active);
        }
        @keyframes orbitSpin {
          from { transform: rotate(0deg); }
          to { transform: rotate(360deg); }
        }
        .orbit-spin {
          animation: orbitSpin 1.1s linear infinite;
        }
      `}</style>

      {/* Hidden JSON Import File Input */}
      <input
        ref={fileInputRef}
        type="file"
        accept=".json,application/json"
        style={{ display: 'none' }}
        onChange={(e) => void handleImportFileChange(e)}
      />

      {/* Left Sidebar Rail */}
      <aside
        style={{
          width: 222,
          flexShrink: 0,
          display: 'flex',
          flexDirection: 'column',
          justifyContent: 'space-between',
          padding: '20px 14px 16px',
          borderRight: '1px solid var(--border-subtle)',
          background: 'var(--bg-glass-primary)',
          position: 'relative',
          zIndex: 1,
        }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
          {/* Brand Emblem */}
          <div style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '0 6px' }}>
            <div
              style={{
                width: 30,
                height: 30,
                borderRadius: 9,
                background: `radial-gradient(circle, #05070c 36%, ${rgbTupleToCss(activePalette.bhPhoton, 0.95)} 44%, ${rgbTupleToCss(activePalette.bhInner, 0.9)} 65%, transparent 100%)`,
                border: '1px solid var(--border-subtle)',
                boxShadow: 'inset 0 1px 0 0 var(--border-rim-top)',
              }}
            />
            <div>
              <div style={{ fontSize: 14, fontWeight: 700, letterSpacing: '-0.02em' }}>
                OrbitDesk
              </div>
              <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                物理桌面空间控制中心
              </div>
            </div>
          </div>

          {/* Live State Status Pill */}
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 7,
              padding: '7px 10px',
              borderRadius: 9,
              background: 'var(--bg-glass-elevated)',
              border: '1px solid var(--border-subtle)',
              fontSize: 11.5,
              color: 'var(--text-secondary)',
            }}
          >
            <span
              style={{
                width: 7,
                height: 7,
                borderRadius: 999,
                background: isPaused
                  ? 'var(--accent-primary)'
                  : runtime.editMode
                    ? 'var(--accent-secondary)'
                    : powerState.hibernated
                      ? 'var(--accent-cool)'
                      : 'var(--success)',
                boxShadow: isPaused
                  ? '0 0 8px var(--accent-primary)'
                  : '0 0 8px var(--success)',
                flexShrink: 0,
              }}
            />
            <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {isPaused
                ? '已暂停接管 · 原生桌面'
                : runtime.editMode
                  ? '空间编辑模式运行中'
                  : powerState.hibernated
                    ? `节能休眠 · ${powerState.reason}`
                    : `实时投影 · ${config.anchors.filter((a) => a.enabled).length} 个挂件`}
            </span>
          </div>

          {/* 4-Tab Nav */}
          <nav style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            {(
              [
                { id: 'widgets', label: '挂件空间', icon: Orbit },
                { id: 'desktop', label: '桌面与安全', icon: ShieldCheck },
                { id: 'taskbar', label: '任务栏美化', icon: Layers },
                { id: 'appearance', label: '主题与性能', icon: Palette },
              ] as const
            ).map(({ id, label, icon: Icon }) => {
              const active = activeTab === id;
              return (
                <button
                  key={id}
                  type="button"
                  onClick={() => setActiveTab(id)}
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 10,
                    padding: '9px 11px',
                    borderRadius: 9,
                    border: '1px solid',
                    borderColor: active ? 'var(--border-active)' : 'transparent',
                    background: active ? 'var(--bg-glass-hover)' : 'transparent',
                    color: active ? 'var(--text-primary)' : 'var(--text-secondary)',
                    fontSize: 13,
                    fontWeight: active ? 600 : 500,
                    cursor: 'pointer',
                    textAlign: 'left',
                    boxShadow: active ? 'inset 0 1px 0 0 var(--border-rim-top)' : 'none',
                    transition: 'background 130ms ease, border-color 130ms ease, color 130ms ease',
                  }}
                >
                  <Icon
                    size={15}
                    style={{ color: active ? 'var(--accent-primary)' : 'var(--text-muted)' }}
                  />
                  <span>{label}</span>
                </button>
              );
            })}
          </nav>
        </div>

        {/* Sidebar Footer */}
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div
            style={{
              padding: '9px 10px',
              borderRadius: 9,
              border: '1px solid var(--border-subtle)',
              background: 'var(--bg-glass-elevated)',
              display: 'flex',
              flexDirection: 'column',
              gap: 5,
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11.5 }}>
              <span style={{ color: 'var(--text-muted)' }}>系统回收站</span>
              <span className="font-mono-tabular" style={{ color: 'var(--text-primary)' }}>
                {runtime.trashStats.itemCount} 项 · {formatBytes(runtime.trashStats.totalBytes)}
              </span>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11 }}>
              <span style={{ color: 'var(--text-muted)' }}>空间编辑</span>
              <span className="font-mono-tabular" style={{ color: 'var(--accent-cool)' }}>
                Alt+Shift+E
              </span>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11 }}>
              <span style={{ color: 'var(--text-muted)' }}>紧急显露</span>
              <span className="font-mono-tabular" style={{ color: 'var(--accent-primary)' }}>
                Ctrl+Alt+Shift+D
              </span>
            </div>
          </div>

          <button
            type="button"
            className="orbit-btn"
            onClick={() => void requestGracefulExit()}
            style={{
              width: '100%',
              justifyContent: 'center',
              color: 'var(--danger)',
              borderColor: 'rgba(239, 68, 68, 0.28)',
            }}
          >
            <Power size={13} />
            <span>安全退出并还原桌面</span>
          </button>
        </div>
      </aside>

      {/* Main Scrollable Content Area */}
      <main
        className="orbit-scroll"
        style={{
          flex: 1,
          height: '100%',
          overflowY: 'auto',
          padding: '22px 26px 28px',
          position: 'relative',
          zIndex: 1,
          display: 'flex',
          flexDirection: 'column',
          gap: 16,
        }}
      >
        {/* ==================== TAB 1: WIDGETS & SMART LAYOUT ==================== */}
        {activeTab === 'widgets' && (
          <>
            <header style={{ display: 'flex', alignItems: 'flex-end', justifyContent: 'space-between', gap: 12 }}>
              <div>
                <h1 style={{ fontSize: 18, fontWeight: 700, letterSpacing: '-0.02em' }}>
                  挂件空间与智能编排
                </h1>
                <p style={{ fontSize: 12.5, color: 'var(--text-secondary)', marginTop: 3 }}>
                  自由组合吊绳、树枝与星轨形态，调节物理手感与紧凑收纳，轻松掌控高密度桌面。
                </p>
              </div>
              <button
                type="button"
                className={runtime.editMode ? 'orbit-btn orbit-btn-primary' : 'orbit-btn'}
                onClick={() => void setEditMode(!runtime.editMode)}
                style={{ flexShrink: 0 }}
              >
                <Move size={13.5} />
                <span>
                  {runtime.editMode ? '退出空间编辑模式' : '进入空间编辑模式 (Alt+Shift+E)'}
                </span>
              </button>
            </header>

            {/* Highlight Card: High-Density Smart Auto-Classification */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                borderColor: 'var(--border-active)',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 16,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'flex-start', gap: 12 }}>
                <div
                  style={{
                    width: 38,
                    height: 38,
                    borderRadius: 11,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    background: 'rgba(245, 166, 35, 0.16)',
                    color: 'var(--accent-primary)',
                    flexShrink: 0,
                  }}
                >
                  <Wand2 size={18} />
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <span style={{ fontSize: 14, fontWeight: 600 }}>高密度桌面一键智能分类</span>
                    <span
                      className="font-mono-tabular"
                      style={{
                        fontSize: 10.5,
                        padding: '2px 7px',
                        borderRadius: 999,
                        border: '1px solid var(--border-subtle)',
                        color: 'var(--success)',
                      }}
                    >
                      只读投影 · 原文件零搬移
                    </span>
                  </div>
                  <p style={{ fontSize: 12, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
                    自动识别当前 {totalDesktopItems} 项桌面应用、文档与文件夹，一键自动分流至 吊绳 / 树枝 / 星轨，绝不改动本地文件位置。
                  </p>
                </div>
              </div>

              <button
                type="button"
                className="orbit-btn orbit-btn-primary"
                disabled={classifying}
                onClick={() => void autoClassifyDesktop()}
                style={{ flexShrink: 0, whiteSpace: 'nowrap' }}
              >
                <Sparkles size={14} className={classifying ? 'orbit-spin' : undefined} />
                <span>{classifying ? '智能分流中…' : '一键智能分类'}</span>
              </button>
            </section>

            {/* Multi-Anchor Manager */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  flexWrap: 'wrap',
                  gap: 10,
                }}
              >
                <div>
                  <div style={{ fontSize: 13.5, fontWeight: 600 }}>
                    多挂件管理 ({config.anchors.length})
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', marginTop: 1 }}>
                    点击任意挂件编辑参数；删除挂件仅移除视觉投影，桌面文件 100% 安全。
                  </div>
                </div>
                <div style={{ display: 'flex', gap: 6 }}>
                  {(['rope', 'branch', 'orbit'] as AnchorMorphology[]).map((m) => (
                    <button
                      key={m}
                      type="button"
                      className="orbit-btn"
                      onClick={() => void handleAddAnchor(m)}
                      style={{ padding: '5px 10px', fontSize: 11.5 }}
                    >
                      <Plus size={12} />
                      <span>新建{MORPHOLOGY_META[m].short}</span>
                    </button>
                  ))}
                </div>
              </div>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                {config.anchors.map((anchor) => {
                  const isSelected = selectedAnchor?.id === anchor.id;
                  return (
                    <div
                      key={anchor.id}
                      onClick={() => setSelectedAnchorId(anchor.id)}
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 10,
                        padding: '9px 11px',
                        borderRadius: 10,
                        border: '1px solid',
                        borderColor: isSelected ? 'var(--border-active)' : 'var(--border-subtle)',
                        background: isSelected
                          ? 'var(--bg-glass-hover)'
                          : 'var(--bg-glass-primary)',
                        cursor: 'pointer',
                        transition: 'border-color 140ms ease, background 140ms ease',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0 }}>
                        <div
                          style={{
                            width: 28,
                            height: 28,
                            borderRadius: 8,
                            background: 'var(--bg-glass-elevated)',
                            border: '1px solid var(--border-subtle)',
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'center',
                            color: isSelected ? 'var(--accent-primary)' : 'var(--text-secondary)',
                            flexShrink: 0,
                          }}
                        >
                          <MorphologyIcon morphology={anchor.morphology} size={14} />
                        </div>
                        <div style={{ minWidth: 0 }}>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
                            <span
                              style={{
                                fontSize: 13,
                                fontWeight: 600,
                                whiteSpace: 'nowrap',
                                overflow: 'hidden',
                                textOverflow: 'ellipsis',
                              }}
                            >
                              {anchor.name}
                            </span>
                            <span
                              style={{
                                fontSize: 10.5,
                                padding: '1px 6px',
                                borderRadius: 999,
                                background: 'var(--bg-glass-elevated)',
                                border: '1px solid var(--border-subtle)',
                                color: 'var(--accent-primary)',
                                flexShrink: 0,
                              }}
                            >
                              {MORPHOLOGY_META[anchor.morphology].short}
                            </span>
                            {anchor.compactMode && (
                              <span
                                style={{
                                  fontSize: 10,
                                  padding: '1px 6px',
                                  borderRadius: 999,
                                  background: 'var(--bg-glass-elevated)',
                                  border: '1px solid var(--border-subtle)',
                                  color: 'var(--accent-cool)',
                                  flexShrink: 0,
                                }}
                              >
                                紧凑收纳
                              </span>
                            )}
                          </div>
                          <div
                            className="font-mono-tabular"
                            style={{ fontSize: 11, color: 'var(--text-muted)', marginTop: 1 }}
                          >
                            {anchor.items.length} 项快捷方式 · 上限 {anchor.maxVisibleItems ?? 14}
                          </div>
                        </div>
                      </div>

                      <div
                        style={{ display: 'flex', alignItems: 'center', gap: 7, flexShrink: 0 }}
                        onClick={(e) => e.stopPropagation()}
                      >
                        <OrbitSwitch
                          checked={anchor.enabled}
                          ariaLabel={`启用或隐藏 ${anchor.name}`}
                          onChange={(enabled) =>
                            void updateConfig({
                              ...config,
                              anchors: config.anchors.map((a) =>
                                a.id === anchor.id ? { ...a, enabled } : a,
                              ),
                            })
                          }
                        />
                        <button
                          type="button"
                          className="orbit-btn"
                          title="复制挂件"
                          onClick={() => void handleDuplicateAnchor(anchor.id)}
                          style={{ padding: '5px 7px' }}
                        >
                          <Copy size={12.5} />
                        </button>
                        <button
                          type="button"
                          className="orbit-btn"
                          title="删除挂件（不触碰真实文件）"
                          onClick={() => void removeAnchor(anchor.id)}
                          style={{
                            padding: '5px 7px',
                            color: 'var(--danger)',
                            borderColor: 'rgba(239, 68, 68, 0.25)',
                          }}
                        >
                          <Trash2 size={12.5} />
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            </section>

            {/* Selected Anchor Detailed Editor */}
            {selectedAnchor && (
              <section
                className="orbit-glass"
                style={{
                  borderRadius: 14,
                  padding: 16,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 15,
                }}
              >
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                    flexWrap: 'wrap',
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10, flex: 1, minWidth: 200 }}>
                    <span style={{ fontSize: 12.5, color: 'var(--text-secondary)', flexShrink: 0 }}>
                      挂件名称
                    </span>
                    <input
                      type="text"
                      className="orbit-input"
                      value={selectedAnchor.name}
                      onChange={(e) =>
                        updateSelectedAnchor((a) => ({ ...a, name: e.target.value }))
                      }
                      style={{ flex: 1, maxWidth: 240 }}
                    />
                  </div>

                  {/* Morphology Switcher */}
                  <div
                    style={{
                      display: 'inline-flex',
                      gap: 4,
                      padding: 3,
                      borderRadius: 9,
                      background: 'var(--bg-glass-primary)',
                      border: '1px solid var(--border-subtle)',
                    }}
                  >
                    {(['rope', 'branch', 'orbit'] as AnchorMorphology[]).map((m) => {
                      const active = selectedAnchor.morphology === m;
                      return (
                        <button
                          key={m}
                          type="button"
                          onClick={() =>
                            updateSelectedAnchor((a) => convertAnchorMorphology(a, m), true)
                          }
                          style={{
                            display: 'inline-flex',
                            alignItems: 'center',
                            gap: 5,
                            padding: '5px 10px',
                            borderRadius: 6,
                            border: 'none',
                            cursor: 'pointer',
                            fontSize: 11.5,
                            fontWeight: active ? 600 : 500,
                            background: active ? 'var(--accent-primary)' : 'transparent',
                            color: active ? '#0b0e17' : 'var(--text-secondary)',
                          }}
                        >
                          <MorphologyIcon morphology={m} size={12.5} />
                          <span>{MORPHOLOGY_META[m].short}</span>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Compact Mode Toggle */}
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <div>
                    <div style={{ fontSize: 13, fontWeight: 500 }}>
                      紧凑收纳 · 悬停零点击展开 (Compact Mode)
                    </div>
                    <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', marginTop: 2 }}>
                      静置时折叠为极简微胶囊/花苞/核心，鼠标滑过瞬间丝滑展开全部图标。
                    </div>
                  </div>
                  <OrbitSwitch
                    checked={Boolean(selectedAnchor.compactMode)}
                    ariaLabel="紧凑收纳悬停展开"
                    onChange={(compactMode) =>
                      updateSelectedAnchor((a) => ({ ...a, compactMode }), true)
                    }
                  />
                </div>

                {/* 3 Physics Feel Presets */}
                <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                  <div style={{ fontSize: 12.5, fontWeight: 600 }}>物理手感预设</div>
                  <div
                    style={{
                      display: 'grid',
                      gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
                      gap: 8,
                    }}
                  >
                    {PHYSICS_PRESETS.map((preset) => {
                      const isMatch =
                        Math.abs(selectedAnchor.physicsParams.gravity - preset.physics.gravity) <
                          30 &&
                        Math.abs(selectedAnchor.physicsParams.damping - preset.physics.damping) <
                          0.02;
                      return (
                        <button
                          key={preset.id}
                          type="button"
                          onClick={() =>
                            updateSelectedAnchor(
                              (a) => ({
                                ...a,
                                hoverScale: preset.hoverScale,
                                morphologyConfig: {
                                  ...a.morphologyConfig,
                                  ropeSag: preset.ropeSag,
                                },
                                physicsParams: { ...preset.physics },
                              }),
                              true,
                            )
                          }
                          style={{
                            textAlign: 'left',
                            padding: '9px 11px',
                            borderRadius: 9,
                            border: '1px solid',
                            borderColor: isMatch
                              ? 'var(--border-active)'
                              : 'var(--border-subtle)',
                            background: isMatch
                              ? 'var(--bg-glass-hover)'
                              : 'var(--bg-glass-primary)',
                            cursor: 'pointer',
                          }}
                        >
                          <div
                            style={{
                              fontSize: 12.5,
                              fontWeight: 600,
                              color: isMatch ? 'var(--accent-primary)' : 'var(--text-primary)',
                            }}
                          >
                            {preset.label}
                          </div>
                          <div style={{ fontSize: 11, color: 'var(--text-muted)', marginTop: 2 }}>
                            {preset.desc}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Morphology-Specific Sliders */}
                {selectedAnchor.morphology === 'rope' && (
                  <SliderRow
                    label="垂坠弧度 (Rope Sag)"
                    hint="悬链线自然下垂比例"
                    value={selectedAnchor.morphologyConfig.ropeSag ?? 0.22}
                    displayValue={`${Math.round((selectedAnchor.morphologyConfig.ropeSag ?? 0.22) * 100)}%`}
                    min={0.05}
                    max={0.48}
                    step={0.01}
                    onChange={(ropeSag) =>
                      updateSelectedAnchor((a) => ({
                        ...a,
                        morphologyConfig: { ...a.morphologyConfig, ropeSag },
                      }))
                    }
                  />
                )}

                {selectedAnchor.morphology === 'branch' && (
                  <>
                    <SliderRow
                      label="枝干长度 (Branch Length)"
                      hint="主干向桌面伸展的像素长度"
                      value={selectedAnchor.morphologyConfig.branchLengthPx ?? 300}
                      displayValue={`${Math.round(selectedAnchor.morphologyConfig.branchLengthPx ?? 300)} px`}
                      min={180}
                      max={520}
                      step={10}
                      onChange={(branchLengthPx) =>
                        updateSelectedAnchor((a) => ({
                          ...a,
                          morphologyConfig: { ...a.morphologyConfig, branchLengthPx },
                        }))
                      }
                    />
                    <SliderRow
                      label="伸展角度 (Branch Angle)"
                      hint="枝干从根部指向的方向角"
                      value={selectedAnchor.morphologyConfig.branchAngleDeg ?? -14}
                      displayValue={`${Math.round(selectedAnchor.morphologyConfig.branchAngleDeg ?? -14)}°`}
                      min={-180}
                      max={180}
                      step={2}
                      onChange={(branchAngleDeg) =>
                        updateSelectedAnchor((a) => ({
                          ...a,
                          morphologyConfig: { ...a.morphologyConfig, branchAngleDeg },
                        }))
                      }
                    />
                    <SliderRow
                      label="分叉张角 (Branch Spread)"
                      hint="左右子枝丫展开幅度"
                      value={selectedAnchor.morphologyConfig.branchSpreadDeg ?? 58}
                      displayValue={`${Math.round(selectedAnchor.morphologyConfig.branchSpreadDeg ?? 58)}°`}
                      min={24}
                      max={110}
                      step={2}
                      onChange={(branchSpreadDeg) =>
                        updateSelectedAnchor((a) => ({
                          ...a,
                          morphologyConfig: { ...a.morphologyConfig, branchSpreadDeg },
                        }))
                      }
                    />
                  </>
                )}

                {selectedAnchor.morphology === 'orbit' && (
                  <>
                    <SliderRow
                      label="星轨半径 (Orbit Radius)"
                      hint="椭圆长半轴基准半径"
                      value={selectedAnchor.morphologyConfig.orbitRadiusPx ?? 148}
                      displayValue={`${Math.round(selectedAnchor.morphologyConfig.orbitRadiusPx ?? 148)} px`}
                      min={95}
                      max={260}
                      step={4}
                      onChange={(orbitRadiusPx) =>
                        updateSelectedAnchor((a) => ({
                          ...a,
                          morphologyConfig: { ...a.morphologyConfig, orbitRadiusPx },
                        }))
                      }
                    />
                    <SliderRow
                      label="公转角速度 (Auto Rotate Speed)"
                      hint="图标沿星轨慢速巡航速率"
                      value={selectedAnchor.morphologyConfig.orbitAutoRotateSpeed ?? 0.28}
                      displayValue={`${(selectedAnchor.morphologyConfig.orbitAutoRotateSpeed ?? 0.28).toFixed(2)} rad/s`}
                      min={0}
                      max={1.2}
                      step={0.02}
                      onChange={(orbitAutoRotateSpeed) =>
                        updateSelectedAnchor((a) => ({
                          ...a,
                          morphologyConfig: { ...a.morphologyConfig, orbitAutoRotateSpeed },
                        }))
                      }
                    />
                  </>
                )}

                {/* Shared Physics Sliders */}
                <div
                  style={{
                    display: 'grid',
                    gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
                    gap: '12px 18px',
                  }}
                >
                  <SliderRow
                    label="引力加速度"
                    hint="摆动回复速度"
                    value={selectedAnchor.physicsParams.gravity}
                    displayValue={`${Math.round(selectedAnchor.physicsParams.gravity)}`}
                    min={200}
                    max={1800}
                    step={20}
                    onChange={(gravity) =>
                      updateSelectedAnchor((a) => ({
                        ...a,
                        physicsParams: { ...a.physicsParams, gravity },
                      }))
                    }
                  />
                  <SliderRow
                    label="运动阻尼"
                    hint="越高越丝滑"
                    value={selectedAnchor.physicsParams.damping}
                    displayValue={selectedAnchor.physicsParams.damping.toFixed(2)}
                    min={0.8}
                    max={0.99}
                    step={0.01}
                    onChange={(damping) =>
                      updateSelectedAnchor((a) => ({
                        ...a,
                        physicsParams: { ...a.physicsParams, damping },
                      }))
                    }
                  />
                  <SliderRow
                    label="环境微风摆动"
                    hint="静置微弱呼吸"
                    value={selectedAnchor.physicsParams.swayAmplitude}
                    displayValue={selectedAnchor.physicsParams.swayAmplitude.toFixed(2)}
                    min={0}
                    max={3}
                    step={0.05}
                    onChange={(swayAmplitude) =>
                      updateSelectedAnchor((a) => ({
                        ...a,
                        physicsParams: { ...a.physicsParams, swayAmplitude },
                      }))
                    }
                  />
                  <SliderRow
                    label="悬停放大倍率"
                    hint="光标聚焦倍率"
                    value={selectedAnchor.hoverScale}
                    displayValue={`${selectedAnchor.hoverScale.toFixed(2)}×`}
                    min={1.2}
                    max={2.0}
                    step={0.05}
                    onChange={(hoverScale) =>
                      updateSelectedAnchor((a) => ({ ...a, hoverScale }))
                    }
                  />
                </div>

                <SliderRow
                  label="单页显示上限 (Max Visible Items)"
                  hint="超过数量时自动启用优雅分页胶囊"
                  value={selectedAnchor.maxVisibleItems ?? 14}
                  displayValue={`${selectedAnchor.maxVisibleItems ?? 14} 项`}
                  min={6}
                  max={22}
                  step={1}
                  onChange={(maxVisibleItems) =>
                    updateSelectedAnchor((a) => ({ ...a, maxVisibleItems }))
                  }
                />

                {/* Shortcut Grouping, Pinning & Cross-Anchor Move List */}
                <div className="orbit-menu-divider" style={{ margin: '2px 0' }} />
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 10,
                    }}
                  >
                    <div>
                      <div style={{ fontSize: 13, fontWeight: 600 }}>
                        快捷方式分组管理 ({selectedAnchor.items.length})
                      </div>
                      <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                        支持置顶常用图标至首屏前端，或跨挂件自由调整投影归属。
                      </div>
                    </div>
                    <div style={{ position: 'relative', width: 210 }}>
                      <Search
                        size={13}
                        style={{
                          position: 'absolute',
                          left: 9,
                          top: '50%',
                          transform: 'translateY(-50%)',
                          color: 'var(--text-muted)',
                          pointerEvents: 'none',
                        }}
                      />
                      <input
                        type="text"
                        className="orbit-input"
                        placeholder="搜索名称 / 分类…"
                        value={itemQuery}
                        onChange={(e) => setItemQuery(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Escape' && itemQuery) {
                            e.stopPropagation();
                            setItemQuery('');
                          }
                        }}
                        style={{
                          width: '100%',
                          paddingLeft: 28,
                          paddingRight: itemQuery ? 28 : 10,
                          fontSize: 12,
                        }}
                      />
                      {itemQuery && (
                        <button
                          type="button"
                          aria-label="清空搜索"
                          title="清空搜索 (Esc)"
                          onClick={() => setItemQuery('')}
                          style={{
                            position: 'absolute',
                            right: 6,
                            top: '50%',
                            transform: 'translateY(-50%)',
                            width: 18,
                            height: 18,
                            borderRadius: 999,
                            border: 'none',
                            background: 'var(--bg-glass-hover)',
                            color: 'var(--text-secondary)',
                            display: 'inline-flex',
                            alignItems: 'center',
                            justifyContent: 'center',
                            cursor: 'pointer',
                            padding: 0,
                          }}
                        >
                          <X size={11} />
                        </button>
                      )}
                    </div>
                  </div>

                  {filteredItems.length === 0 ? (
                    <div
                      style={{
                        padding: '16px 12px',
                        borderRadius: 10,
                        border: '1px dashed var(--border-subtle)',
                        textAlign: 'center',
                        fontSize: 12,
                        color: 'var(--text-muted)',
                      }}
                    >
                      {selectedAnchor.items.length === 0
                        ? '当前挂件暂无投影项目 · 点击上方「一键智能分类」或从其他挂件移入'
                        : '未找到匹配的快捷方式'}
                    </div>
                  ) : (
                    <div
                      className="orbit-scroll"
                      style={{
                        maxHeight: 260,
                        overflowY: 'auto',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 5,
                        paddingRight: 2,
                      }}
                    >
                      {filteredItems.map((item) => {
                        const catText = categoryBadgeText(item.category);
                        return (
                          <div
                            key={item.id}
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              justifyContent: 'space-between',
                              gap: 8,
                              padding: '7px 10px',
                              borderRadius: 9,
                              background: 'var(--bg-glass-primary)',
                              border: '1px solid',
                              borderColor: item.pinned
                                ? 'var(--border-active)'
                                : 'var(--border-subtle)',
                            }}
                          >
                            <div
                              style={{
                                display: 'flex',
                                alignItems: 'center',
                                gap: 8,
                                minWidth: 0,
                                flex: 1,
                              }}
                            >
                              <span
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: 999,
                                  background: item.pinned
                                    ? 'var(--accent-primary)'
                                    : 'var(--border-subtle)',
                                  boxShadow: item.pinned
                                    ? '0 0 7px var(--accent-primary)'
                                    : 'none',
                                  flexShrink: 0,
                                }}
                              />
                              <span
                                style={{
                                  fontSize: 12.5,
                                  fontWeight: item.pinned ? 600 : 500,
                                  whiteSpace: 'nowrap',
                                  overflow: 'hidden',
                                  textOverflow: 'ellipsis',
                                }}
                                title={item.targetPath}
                              >
                                {item.label}
                              </span>
                              {catText && (
                                <span
                                  style={{
                                    fontSize: 10,
                                    padding: '1px 5px',
                                    borderRadius: 5,
                                    background: 'var(--bg-glass-elevated)',
                                    color: 'var(--text-muted)',
                                    flexShrink: 0,
                                  }}
                                >
                                  {catText}
                                </span>
                              )}
                            </div>

                            <div
                              style={{
                                display: 'flex',
                                alignItems: 'center',
                                gap: 6,
                                flexShrink: 0,
                              }}
                            >
                              <button
                                type="button"
                                className="orbit-btn"
                                title={item.pinned ? '取消置顶' : '置顶至前端'}
                                onClick={() => void togglePinItem(selectedAnchor.id, item.id)}
                                style={{
                                  padding: '4px 8px',
                                  fontSize: 11,
                                  color: item.pinned
                                    ? 'var(--accent-primary)'
                                    : 'var(--text-secondary)',
                                  borderColor: item.pinned
                                    ? 'var(--border-active)'
                                    : 'var(--border-subtle)',
                                }}
                              >
                                <Pin size={11.5} />
                                <span>{item.pinned ? '已置顶' : '置顶'}</span>
                              </button>

                              {config.anchors.length > 1 && (
                                <select
                                  aria-label={`移动 ${item.label} 到其他挂件`}
                                  value={selectedAnchor.id}
                                  onChange={(e) => {
                                    const nextId = e.target.value;
                                    if (nextId && nextId !== selectedAnchor.id) {
                                      void moveItemToAnchor(selectedAnchor.id, nextId, item.id);
                                    }
                                  }}
                                  className="orbit-input"
                                  style={{
                                    padding: '4px 7px',
                                    fontSize: 11,
                                    maxWidth: 126,
                                    cursor: 'pointer',
                                  }}
                                >
                                  {config.anchors.map((opt) => (
                                    <option
                                      key={opt.id}
                                      value={opt.id}
                                      style={{ background: '#101523', color: '#f4f6fa' }}
                                    >
                                      {opt.id === selectedAnchor.id
                                        ? `当前: ${opt.name}`
                                        : `移至 → ${opt.name}`}
                                    </option>
                                  ))}
                                </select>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </section>
            )}
          </>
        )}

        {/* ==================== TAB 2: DESKTOP & SAFETY ==================== */}
        {activeTab === 'desktop' && (
          <>
            <header style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <h1 style={{ fontSize: 18, fontWeight: 700, letterSpacing: '-0.02em' }}>
                桌面与安全
              </h1>
              <p style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                只读映射系统桌面快捷方式，绝不移动用户真实文件；支持开机自启、回收站审计与配置备份。
              </p>
            </header>

            {/* Prominent Native Desktop Icons Safety Banner */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                borderColor: nativeHidden ? 'var(--border-active)' : 'var(--border-subtle)',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 16,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'flex-start', gap: 12 }}>
                <div
                  style={{
                    width: 36,
                    height: 36,
                    borderRadius: 10,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    background: nativeHidden
                      ? 'rgba(245, 166, 35, 0.14)'
                      : 'rgba(52, 211, 153, 0.14)',
                    color: nativeHidden ? 'var(--accent-primary)' : 'var(--success)',
                    flexShrink: 0,
                  }}
                >
                  {nativeHidden ? <EyeOff size={18} /> : <Eye size={18} />}
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <span style={{ fontSize: 14, fontWeight: 600 }}>
                      {nativeHidden
                        ? '原生桌面图标已隐藏 · 纯净引力场'
                        : '原生桌面图标可见 · 共存模式'}
                    </span>
                    <span
                      style={{
                        fontSize: 10.5,
                        padding: '2px 7px',
                        borderRadius: 999,
                        border: '1px solid var(--border-subtle)',
                        color: nativeHidden ? 'var(--accent-primary)' : 'var(--success)',
                      }}
                    >
                      {nativeHidden ? '纯净接管' : '零侵入'}
                    </span>
                  </div>
                  <p style={{ fontSize: 12, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
                    {nativeHidden
                      ? '仅切换 Windows 桌面图标可见性，所有文件原地保存在真实 Desktop 目录中。'
                      : !diagnostics?.guardReady ? '请先启动主程序，等待本次会话的守护进程就绪。'
                      : !hasAnchor ? '请先启用至少一个包含图标的挂件。'
                      : runtime.pausedByUser ? '请先恢复桌面接管。'
                      : '物理挂件与原生图标同时显示。'}
                  </p>
                </div>
              </div>

              <button
                type="button"
                className={nativeHidden ? 'orbit-btn orbit-btn-primary' : 'orbit-btn'}
                disabled={!nativeHidden && !canHide}
                onClick={() => void setNativeIconsHidden(!nativeHidden)}
                style={{ flexShrink: 0, whiteSpace: 'nowrap' }}
              >
                {nativeHidden ? <Eye size={14} /> : <EyeOff size={14} />}
                <span>{nativeHidden ? '恢复原生桌面图标' : '隐藏原生桌面图标'}</span>
              </button>
            </section>

            {/* Startup & Safety Guardrails */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 13,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 14 }}>
                <div>
                  <div style={{ fontSize: 13.5, fontWeight: 600 }}>开机自动启动 (Launch at Startup)</div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                    登录 Windows 时自动静默恢复您的引力桌面空间（写入当前用户 HKCU 启动项）。
                  </div>
                </div>
                <OrbitSwitch
                  checked={runtime.launchAtStartupActual}
                  ariaLabel="开机自动启动"
                  onChange={(next) => void setLaunchAtStartup(next)}
                />
              </div>

              <div className="orbit-menu-divider" style={{ margin: '1px 0' }} />

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 14 }}>
                <div>
                  <div style={{ fontSize: 13.5, fontWeight: 600 }}>退出时自动恢复原生图标</div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                    推荐开启：软件退出、崩溃保护或系统注销前均自动还原原生桌面图标显示。
                  </div>
                </div>
                <OrbitSwitch
                  checked={config.desktop.restoreIconsOnExit}
                  ariaLabel="退出时自动恢复原生图标"
                  onChange={(next) =>
                    void updateConfig({
                      ...config,
                      desktop: { ...config.desktop, restoreIconsOnExit: next },
                    })
                  }
                />
              </div>

              <div className="orbit-menu-divider" style={{ margin: '1px 0' }} />

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 14 }}>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <span style={{ fontSize: 13.5, fontWeight: 600 }}>Boss Key 紧急显露桌面</span>
                    <div style={{ display: 'inline-flex', gap: 4 }}>
                      {['Ctrl', 'Alt', 'Shift', 'D'].map((key) => (
                        <kbd
                          key={key}
                          className="font-mono-tabular"
                          style={{
                            fontSize: 10.5,
                            padding: '1px 6px',
                            borderRadius: 5,
                            background: 'var(--bg-glass-primary)',
                            border: '1px solid var(--border-subtle)',
                            color: 'var(--accent-primary)',
                          }}
                        >
                          {key}
                        </kbd>
                      ))}
                    </div>
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                    立即暂停接管、隐藏全部引力画布并完全显露原生 Windows 桌面。
                  </div>
                </div>

                <button
                  type="button"
                  className="orbit-btn"
                  onClick={() => void setPausedTakeover(!isPaused)}
                  style={{ flexShrink: 0 }}
                >
                  {isPaused ? <Play size={13} /> : <Pause size={13} />}
                  <span>{isPaused ? '恢复引力场接管' : '暂停接管 · 显露原生'}</span>
                </button>
              </div>
            </section>

            {/* Real-Time Desktop Sync Card */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ fontSize: 13.5, fontWeight: 600 }}>真实桌面实时同步</div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                    自动监听系统桌面文件增删改，图标以只读缓存方式实时投影。
                  </div>
                </div>
                <button
                  type="button"
                  className="orbit-btn"
                  disabled={syncing}
                  onClick={() => void syncDesktopNow()}
                  style={{ flexShrink: 0 }}
                >
                  <RefreshCw size={13} className={syncing ? 'orbit-spin' : undefined} />
                  <span>{syncing ? '同步中…' : '立即同步真实桌面'}</span>
                </button>
              </div>

              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
                  gap: 10,
                }}
              >
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>当前投影项目</div>
                  <div className="font-mono-tabular" style={{ fontSize: 18, fontWeight: 700, marginTop: 3 }}>
                    {totalDesktopItems}
                    <span style={{ fontSize: 11, fontWeight: 400, color: 'var(--text-muted)', marginLeft: 4 }}>
                      项
                    </span>
                  </div>
                </div>
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>离线增量对账</div>
                  <div className="font-mono-tabular" style={{ fontSize: 15, fontWeight: 600, marginTop: 5 }}>
                    <span style={{ color: 'var(--success)' }}>+{runtime.syncSummary.addedOffline}</span>
                    <span style={{ color: 'var(--text-muted)', margin: '0 6px' }}>/</span>
                    <span style={{ color: 'var(--text-secondary)' }}>-{runtime.syncSummary.removedOffline}</span>
                  </div>
                </div>
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>最近同步时间</div>
                  <div className="font-mono-tabular" style={{ fontSize: 14, fontWeight: 600, marginTop: 6 }}>
                    {formatTimeShort(config.desktop.lastSyncAt)}
                  </div>
                </div>
              </div>
            </section>

            {/* Black Hole Recycle Bin & White Hole Restore */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <span style={{ fontSize: 13.5, fontWeight: 600 }}>黑洞回收站 · 白洞还原</span>
                    <span
                      className="font-mono-tabular"
                      style={{
                        fontSize: 11,
                        padding: '2px 7px',
                        borderRadius: 999,
                        background: 'var(--bg-glass-primary)',
                        border: '1px solid var(--border-subtle)',
                        color: 'var(--accent-primary)',
                      }}
                    >
                      {runtime.trashStats.itemCount} 项 · {formatBytes(runtime.trashStats.totalBytes)}
                    </span>
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                    {confirmEmpty ? '将永久清空所有驱动器的系统回收站，包括其他应用删除的文件。此操作无法撤销。' : '仅自动还原身份已核实的项目。旧记录请在系统回收站中核对。'}
                  </div>
                </div>

                <div style={{ display: 'flex', gap: 8, flexShrink: 0 }}>
                  <button
                    type="button"
                    className="orbit-btn"
                    onClick={() => void openTrashFolder()}
                    style={{ fontSize: 12, padding: '6px 10px' }}
                  >
                    <FolderOpen size={13} />
                    <span>打开回收站</span>
                  </button>
                  <button
                    type="button"
                    className="orbit-btn"
                    onClick={() => void handleEmptyTrashClick()}
                    style={{
                      fontSize: 12,
                      padding: '6px 10px',
                      color: 'var(--danger)',
                      borderColor: confirmEmpty ? 'var(--danger)' : 'rgba(239, 68, 68, 0.28)',
                      background: confirmEmpty
                        ? 'rgba(239, 68, 68, 0.16)'
                        : 'var(--bg-glass-primary)',
                    }}
                  >
                    <Trash2 size={13} />
                    <span>{confirmEmpty ? '确认永久清空全部' : '清空系统回收站'}</span>
                  </button>
                </div>
              </div>

              {config.blackHole.recentTrashedHistory.length === 0 ? (
                <div
                  style={{
                    padding: '14px 12px',
                    borderRadius: 10,
                    border: '1px dashed var(--border-subtle)',
                    textAlign: 'center',
                    fontSize: 12,
                    color: 'var(--text-muted)',
                  }}
                >
                  暂无经由引力黑洞移入回收站的近期记录
                </div>
              ) : (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {config.blackHole.recentTrashedHistory.slice(0, 6).map((rec) => (
                    <div
                      key={rec.id}
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 10,
                        padding: '7px 10px',
                        borderRadius: 9,
                        background: 'var(--bg-glass-primary)',
                        border: '1px solid var(--border-subtle)',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
                        <div
                          style={{
                            width: 24,
                            height: 24,
                            borderRadius: 6,
                            background: 'var(--bg-glass-elevated)',
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'center',
                            color: 'var(--accent-primary)',
                            flexShrink: 0,
                          }}
                        >
                          {rec.isDirectory ? <Folder size={12.5} /> : <File size={12.5} />}
                        </div>
                        <div style={{ minWidth: 0 }}>
                          <div
                            style={{
                              fontSize: 12.5,
                              fontWeight: 500,
                              whiteSpace: 'nowrap',
                              overflow: 'hidden',
                              textOverflow: 'ellipsis',
                            }}
                          >
                            {rec.fileName}
                          </div>
                          <div
                            className="font-mono-tabular"
                            style={{
                              fontSize: 10.5,
                              color: 'var(--text-muted)',
                              whiteSpace: 'nowrap',
                              overflow: 'hidden',
                              textOverflow: 'ellipsis',
                            }}
                            title={rec.originalPath}
                          >
                            {formatBytes(rec.sizeBytes)} · {formatTimeShort(rec.trashedAt)}
                          </div>
                        </div>
                      </div>

                      <button
                        type="button"
                        className="orbit-btn"
                        disabled={restoringId !== null}
                        onClick={() => void (rec.recycleId && rec.fileId ? handleRestoreItem(rec.id) : openTrashFolder())}
                        style={{ fontSize: 11.5, padding: '4px 9px', flexShrink: 0 }}
                      >
                        <Sparkles size={11.5} style={{ color: 'var(--accent-primary)' }} />
                        <span>{restoringId === rec.id ? '还原中…' : rec.recycleId && rec.fileId ? '白洞还原' : '到回收站查看'}</span>
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </section>

            {/* Security Recycle Audit Log Viewer */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 11,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <ShieldAlert size={15} style={{ color: 'var(--accent-primary)' }} />
                  <div>
                    <div style={{ fontSize: 13.5, fontWeight: 600 }}>安全回收站审计日志</div>
                    <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                      记录最近 30 条黑洞回收与安全策略拦截事件，操作全程可追溯。
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="orbit-btn"
                  disabled={auditLoading}
                  onClick={() => void loadAuditLog()}
                  style={{ fontSize: 11.5, padding: '5px 10px' }}
                >
                  <RefreshCw size={12} className={auditLoading ? 'orbit-spin' : undefined} />
                  <span>刷新日志</span>
                </button>
              </div>

              {auditLogs.length === 0 ? (
                <div
                  style={{
                    padding: '14px 12px',
                    borderRadius: 9,
                    border: '1px dashed var(--border-subtle)',
                    textAlign: 'center',
                    fontSize: 12,
                    color: 'var(--text-muted)',
                  }}
                >
                  {auditLoading ? '正在加载安全审计日志…' : '暂无回收站安全审计记录'}
                </div>
              ) : (
                <div
                  className="orbit-scroll"
                  style={{
                    maxHeight: 200,
                    overflowY: 'auto',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 5,
                  }}
                >
                  {auditLogs.map((entry, idx) => {
                    const isBlocked = entry.action.startsWith('BLOCKED');
                    const isRecycled = entry.action === 'RECYCLED';
                    return (
                      <div
                        key={`${entry.opId}-${idx}`}
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          justifyContent: 'space-between',
                          gap: 10,
                          padding: '6px 10px',
                          borderRadius: 8,
                          background: 'var(--bg-glass-primary)',
                          border: '1px solid var(--border-subtle)',
                          fontSize: 11.5,
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
                          <span
                            className="font-mono-tabular"
                            style={{ color: 'var(--text-muted)', fontSize: 10.5, flexShrink: 0 }}
                          >
                            {formatDateTime(entry.ts)}
                          </span>
                          <span
                            style={{
                              fontWeight: 500,
                              whiteSpace: 'nowrap',
                              overflow: 'hidden',
                              textOverflow: 'ellipsis',
                            }}
                            title={entry.detail ? `${entry.path} · ${entry.detail}` : entry.path}
                          >
                            {entry.fileName || entry.path}
                          </span>
                        </div>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexShrink: 0 }}>
                          {entry.sizeBytes > 0 && (
                            <span
                              className="font-mono-tabular"
                              style={{ fontSize: 10.5, color: 'var(--text-muted)' }}
                            >
                              {formatBytes(entry.sizeBytes)}
                            </span>
                          )}
                          <span
                            className="font-mono-tabular"
                            style={{
                              fontSize: 10,
                              fontWeight: 600,
                              padding: '2px 7px',
                              borderRadius: 999,
                              background: isBlocked
                                ? 'rgba(239, 68, 68, 0.16)'
                                : isRecycled
                                  ? 'rgba(52, 211, 153, 0.15)'
                                  : 'rgba(100, 181, 246, 0.14)',
                              color: isBlocked
                                ? 'var(--danger)'
                                : isRecycled
                                  ? 'var(--success)'
                                  : 'var(--accent-cool)',
                            }}
                          >
                            {entry.action}
                          </span>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </section>

            {/* Config Backup & Restore */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                flexWrap: 'wrap',
                gap: 12,
              }}
            >
              <div>
                <div style={{ fontSize: 13.5, fontWeight: 600 }}>配置备份与恢复</div>
                <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                  导出或迁移您的全部挂件坐标、物理参数与主题偏好，或一键恢复出厂设置。
                </div>
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="orbit-btn"
                  onClick={() => void handleExportJson()}
                  style={{ fontSize: 12, padding: '6px 11px' }}
                >
                  <Download size={13} />
                  <span>导出配置 JSON</span>
                </button>
                <button
                  type="button"
                  className="orbit-btn"
                  onClick={() => fileInputRef.current?.click()}
                  style={{ fontSize: 12, padding: '6px 11px' }}
                >
                  <Upload size={13} />
                  <span>导入配置 JSON</span>
                </button>
                <button
                  type="button"
                  className="orbit-btn"
                  onClick={() => void handleResetDefaultsClick()}
                  style={{
                    fontSize: 12,
                    padding: '6px 11px',
                    color: 'var(--danger)',
                    borderColor: confirmReset ? 'var(--danger)' : 'rgba(239, 68, 68, 0.28)',
                    background: confirmReset
                      ? 'rgba(239, 68, 68, 0.16)'
                      : 'var(--bg-glass-primary)',
                  }}
                >
                  <RotateCcw size={13} />
                  <span>{confirmReset ? '再次点击确认重置' : '恢复默认配置'}</span>
                </button>
              </div>
            </section>
          </>
        )}

        {/* ==================== TAB 3: TASKBAR / SYSTEM BAR ==================== */}
        {activeTab === 'taskbar' && (
          <>
            <header
              style={{
                display: 'flex',
                alignItems: 'flex-end',
                justifyContent: 'space-between',
                gap: 12,
              }}
            >
              <div>
                <h1 style={{ fontSize: 18, fontWeight: 700, letterSpacing: '-0.02em' }}>
                  任务栏美化 (System Bar)
                </h1>
                <p style={{ fontSize: 12.5, color: 'var(--text-secondary)', marginTop: 3 }}>
                  默认采用 Tier 1 零注入原生控制策略；进阶视觉树透明模块仅按需手动开启且支持秒级回退。
                </p>
              </div>
              <button
                type="button"
                className="orbit-btn"
                onClick={() => void restoreSystemBar()}
                style={{
                  flexShrink: 0,
                  borderColor: 'var(--border-active)',
                  color: 'var(--accent-primary)',
                }}
              >
                <RotateCcw size={13} />
                <span>一键恢复系统默认任务栏</span>
              </button>
            </header>

            {/* Tier 1: Zero-Injection Safe Mode */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 14,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <span style={{ fontSize: 14, fontWeight: 600 }}>
                      Tier 1 · 零注入安全模式（默认）
                    </span>
                    <span
                      style={{
                        fontSize: 10.5,
                        padding: '2px 7px',
                        borderRadius: 999,
                        background: 'rgba(52, 211, 153, 0.14)',
                        color: 'var(--success)',
                        fontWeight: 600,
                      }}
                    >
                      100% 安全 · 零 DLL 注入
                    </span>
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 3 }}>
                    仅调用官方 Windows Shell API，完全兼容系统更新且不触碰 Explorer 进程内存。
                  </div>
                </div>
                <OrbitSwitch
                  checked={barCfg.enabled}
                  ariaLabel="启用任务栏管理"
                  onChange={(enabled) => updateSystemBar({ enabled })}
                />
              </div>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                <div style={{ fontSize: 12.5, fontWeight: 500 }}>桌面空闲时任务栏模式</div>
                <div
                  style={{
                    display: 'grid',
                    gridTemplateColumns: barCaps.supportsZeroInjectAcrylic
                      ? 'repeat(4, minmax(0, 1fr))'
                      : 'repeat(2, minmax(0, 1fr))',
                    gap: 8,
                  }}
                >
                  {(
                    [
                      { id: 'native' as SystemBarStyleMode, label: '原生 Native', sub: '保持系统默认外观' },
                      {
                        id: 'auto-hide' as SystemBarStyleMode,
                        label: '智能自动隐藏',
                        sub: '释放 100% 底部画布',
                      },
                      ...(barCaps.supportsZeroInjectAcrylic
                        ? [
                            {
                              id: 'clear' as SystemBarStyleMode,
                              label: '透明 Clear (Win10)',
                              sub: '零注入原生透明',
                            },
                            {
                              id: 'acrylic' as SystemBarStyleMode,
                              label: '磨砂 Acrylic (Win10)',
                              sub: '零注入毛玻璃',
                            },
                          ]
                        : []),
                    ]
                  ).map((opt) => {
                    const active = barCfg.mode === opt.id && !barCfg.experimentalVisualTreeMod;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        disabled={!barCfg.enabled}
                        onClick={() =>
                          updateSystemBar({
                            enabled: true,
                            mode: opt.id,
                            experimentalVisualTreeMod: false,
                          })
                        }
                        style={{
                          textAlign: 'left',
                          padding: '10px 12px',
                          borderRadius: 10,
                          border: '1px solid',
                          borderColor: active ? 'var(--border-active)' : 'var(--border-subtle)',
                          background: active
                            ? 'var(--bg-glass-hover)'
                            : 'var(--bg-glass-primary)',
                          opacity: barCfg.enabled ? 1 : 0.55,
                          cursor: barCfg.enabled ? 'pointer' : 'not-allowed',
                        }}
                      >
                        <div
                          style={{
                            fontSize: 12.5,
                            fontWeight: 600,
                            color: active ? 'var(--accent-primary)' : 'var(--text-primary)',
                          }}
                        >
                          {opt.label}
                        </div>
                        <div style={{ fontSize: 11, color: 'var(--text-muted)', marginTop: 2 }}>
                          {opt.sub}
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="orbit-menu-divider" style={{ margin: '1px 0' }} />

              {/* Dynamic on Maximized Window */}
              <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                  <div>
                    <div style={{ fontSize: 13, fontWeight: 500 }}>窗口最大化动态联动</div>
                    <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', marginTop: 2 }}>
                      当任意应用窗口最大化时自动切换任务栏形态，回到桌面时恢复。
                    </div>
                  </div>
                  <OrbitSwitch
                    checked={Boolean(barCfg.dynamicOnMaximized)}
                    disabled={!barCfg.enabled}
                    ariaLabel="窗口最大化动态联动"
                    onChange={(dynamicOnMaximized) => updateSystemBar({ dynamicOnMaximized })}
                  />
                </div>

                {barCfg.dynamicOnMaximized && barCfg.enabled && (
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                    <span style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                      窗口最大化时任务栏风格
                    </span>
                    <div
                      style={{
                        display: 'inline-flex',
                        gap: 4,
                        padding: 3,
                        borderRadius: 9,
                        background: 'var(--bg-glass-primary)',
                        border: '1px solid var(--border-subtle)',
                      }}
                    >
                      {(
                        [
                          { id: 'native' as SystemBarStyleMode, label: '原生显示' },
                          { id: 'auto-hide' as SystemBarStyleMode, label: '保持自动隐藏' },
                        ]
                      ).map((opt) => {
                        const sel = (barCfg.maximizedMode ?? 'native') === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            onClick={() => updateSystemBar({ maximizedMode: opt.id })}
                            style={{
                              padding: '4px 10px',
                              borderRadius: 6,
                              border: 'none',
                              cursor: 'pointer',
                              fontSize: 11.5,
                              fontWeight: sel ? 600 : 500,
                              background: sel ? 'var(--accent-primary)' : 'transparent',
                              color: sel ? '#0b0e17' : 'var(--text-secondary)',
                            }}
                          >
                            {opt.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            </section>

            {/* Tier 2: Experimental Visual Tree Module (OrbitDeskTAP.dll) */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                borderColor: barCfg.experimentalVisualTreeMod
                  ? 'rgba(245, 166, 35, 0.55)'
                  : 'var(--border-subtle)',
                display: 'flex',
                flexDirection: 'column',
                gap: 13,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <span style={{ fontSize: 14, fontWeight: 600 }}>
                      Tier 2 · 实验性视觉树模块 (OrbitDeskTAP.dll)
                    </span>
                    <span
                      style={{
                        fontSize: 10.5,
                        padding: '2px 8px',
                        borderRadius: 999,
                        background: 'rgba(245, 166, 35, 0.16)',
                        border: '1px solid rgba(245, 166, 35, 0.42)',
                        color: '#f5a623',
                        fontWeight: 600,
                      }}
                    >
                      实验性功能 · 默认关闭
                    </span>
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 3 }}>
                    在 Windows 11 上通过 XAML 视觉树实现全透明 / 亚克力 / 云母 / 悬浮胶囊效果；检测冲突或系统不兼容时自动安全降级至 Tier 1。
                  </div>
                </div>
                <OrbitSwitch
                  checked={barCfg.experimentalVisualTreeMod}
                  ariaLabel="开启实验性视觉树模块"
                  onChange={(experimentalVisualTreeMod) =>
                    updateSystemBar({
                      enabled: true,
                      experimentalVisualTreeMod,
                      mode: experimentalVisualTreeMod
                        ? barCfg.mode === 'native' || barCfg.mode === 'auto-hide'
                          ? 'acrylic'
                          : barCfg.mode
                        : 'native',
                    })
                  }
                />
              </div>

              {/* OS Build & Conflict Diagnostics Grid */}
              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
                  gap: 8,
                }}
              >
                <div
                  style={{
                    padding: '9px 11px',
                    borderRadius: 9,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>当前系统版本</div>
                  <div className="font-mono-tabular" style={{ fontSize: 12, fontWeight: 600, marginTop: 3 }}>
                    {barCaps.osLabel}
                  </div>
                  <div className="font-mono-tabular" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                    Build {barCaps.osBuild}
                  </div>
                </div>

                <div
                  style={{
                    padding: '9px 11px',
                    borderRadius: 9,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>TAP 模块状态</div>
                  <div
                    style={{
                      fontSize: 12,
                      fontWeight: 600,
                      marginTop: 3,
                      color: barCaps.experimentalTapActive
                        ? 'var(--success)'
                        : barCaps.experimentalTapAvailable
                          ? 'var(--accent-cool)'
                          : 'var(--text-secondary)',
                    }}
                  >
                    {barCaps.experimentalTapActive
                      ? '运行中 (已注入)'
                      : barCaps.experimentalTapAvailable
                        ? '就绪 · 待手动开启'
                        : '未安装 / 自动降级'}
                  </div>
                  <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                    {barCaps.supportsZeroInjectAcrylic ? '支持零注入磨砂' : 'Win11 XAML 任务栏'}
                  </div>
                </div>

                <div
                  style={{
                    padding: '9px 11px',
                    borderRadius: 9,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid',
                    borderColor:
                      barCaps.detectedConflicts.length > 0
                        ? 'rgba(239, 68, 68, 0.45)'
                        : 'var(--border-subtle)',
                  }}
                >
                  <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>冲突软件检测</div>
                  <div
                    style={{
                      fontSize: 12,
                      fontWeight: 600,
                      marginTop: 3,
                      color:
                        barCaps.detectedConflicts.length > 0
                          ? 'var(--danger)'
                          : 'var(--success)',
                    }}
                  >
                    {barCaps.detectedConflicts.length > 0
                      ? `发现 ${barCaps.detectedConflicts.length} 项冲突`
                      : '无已知冲突'}
                  </div>
                  <div
                    style={{
                      fontSize: 10.5,
                      color: 'var(--text-muted)',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {barCaps.detectedConflicts.length > 0
                      ? barCaps.detectedConflicts.join(', ')
                      : 'TranslucentTB / Windhawk 未运行'}
                  </div>
                </div>
              </div>

              {/* Conflict Warning Banner */}
              {barCaps.detectedConflicts.length > 0 && (
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'flex-start',
                    gap: 9,
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'rgba(239, 68, 68, 0.12)',
                    border: '1px solid rgba(239, 68, 68, 0.35)',
                    fontSize: 12,
                    color: 'var(--danger)',
                  }}
                >
                  <AlertTriangle size={15} style={{ flexShrink: 0, marginTop: 1 }} />
                  <div>
                    检测到冲突的任务栏美化工具：{barCaps.detectedConflicts.join('、')}。为防止 Explorer 崩溃，建议保持 Tier 2 关闭或先退出冲突工具。
                  </div>
                </div>
              )}

              {/* Degraded Reason Notice */}
              {barCaps.degradedReason && (
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'flex-start',
                    gap: 9,
                    padding: '9px 12px',
                    borderRadius: 10,
                    background: 'rgba(245, 166, 35, 0.12)',
                    border: '1px solid rgba(245, 166, 35, 0.35)',
                    fontSize: 12,
                    color: '#f5a623',
                  }}
                >
                  <AlertTriangle size={14} style={{ flexShrink: 0, marginTop: 2 }} />
                  <div>自动安全降级说明：{barCaps.degradedReason}</div>
                </div>
              )}

              {/* Tier 2 Style & Tint Controls */}
              <div
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 12,
                  opacity: barCfg.experimentalVisualTreeMod ? 1 : 0.52,
                  pointerEvents: barCfg.experimentalVisualTreeMod ? 'auto' : 'none',
                }}
              >
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, minmax(0, 1fr))', gap: 8 }}>
                  {(
                    [
                      { id: 'clear' as SystemBarStyleMode, label: '全透明 Clear' },
                      { id: 'acrylic' as SystemBarStyleMode, label: '亚克力 Acrylic' },
                      { id: 'mica' as SystemBarStyleMode, label: '云母 Mica' },
                      { id: 'floating-capsule' as SystemBarStyleMode, label: '悬浮胶囊' },
                    ]
                  ).map((opt) => {
                    const active = barCfg.mode === opt.id;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        onClick={() =>
                          updateSystemBar({
                            mode: opt.id,
                            floatingCapsule: opt.id === 'floating-capsule',
                          })
                        }
                        style={{
                          padding: '8px 10px',
                          borderRadius: 9,
                          border: '1px solid',
                          borderColor: active ? 'var(--border-active)' : 'var(--border-subtle)',
                          background: active
                            ? 'var(--bg-glass-hover)'
                            : 'var(--bg-glass-primary)',
                          color: active ? 'var(--accent-primary)' : 'var(--text-primary)',
                          fontSize: 12,
                          fontWeight: active ? 600 : 500,
                          cursor: 'pointer',
                        }}
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>

                {/* Tint Color & Opacity */}
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                    flexWrap: 'wrap',
                  }}
                >
                  <span style={{ fontSize: 12.5, fontWeight: 500 }}>色调叠加 (Tint Color)</span>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
                    {TASKBAR_TINT_PRESETS.map((p) => (
                      <button
                        key={p.color}
                        type="button"
                        title={p.label}
                        onClick={() => updateSystemBar({ tintColor: p.color })}
                        style={{
                          width: 22,
                          height: 22,
                          borderRadius: 999,
                          background: p.color,
                          border: '2px solid',
                          borderColor:
                            barCfg.tintColor.toLowerCase() === p.color.toLowerCase()
                              ? 'var(--accent-primary)'
                              : 'var(--border-subtle)',
                          cursor: 'pointer',
                        }}
                      />
                    ))}
                    <input
                      type="color"
                      aria-label="自定义任务栏色调"
                      value={barCfg.tintColor}
                      onChange={(e) => updateSystemBar({ tintColor: e.target.value })}
                      style={{
                        width: 26,
                        height: 24,
                        border: 'none',
                        background: 'transparent',
                        cursor: 'pointer',
                      }}
                    />
                    <span className="font-mono-tabular" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                      {barCfg.tintColor.toUpperCase()}
                    </span>
                  </div>
                </div>

                <SliderRow
                  label="不透明度 (Opacity)"
                  hint="调节任务栏玻璃着色强度"
                  value={barCfg.opacity}
                  displayValue={`${Math.round(barCfg.opacity * 100)}%`}
                  min={0}
                  max={1}
                  step={0.02}
                  onChange={(opacity) => updateSystemBar({ opacity })}
                />
              </div>
            </section>
          </>
        )}

        {/* ==================== TAB 4: APPEARANCE & POWER ==================== */}
        {activeTab === 'appearance' && (
          <>
            <header style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10, flexWrap: 'wrap' }}>
                <h1 style={{ fontSize: 18, fontWeight: 700, letterSpacing: '-0.02em' }}>
                  主题与性能
                </h1>
                <span
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 6,
                    fontSize: 11.5,
                    fontWeight: 600,
                    padding: '4px 10px',
                    borderRadius: 999,
                    background: 'rgba(52, 211, 153, 0.14)',
                    border: '1px solid rgba(52, 211, 153, 0.38)',
                    color: 'var(--success)',
                  }}
                >
                  <Sparkles size={12} />
                  <span>纯 Rust 原生桌面引擎（关闭本窗口后 0 WebView2 常驻）</span>
                </span>
              </div>
              <p style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                切换视觉主题将通过原子配置实时同步至纯 Rust 原生桌面引擎；本控制中心按需启动，关闭窗口即彻底释放全部 WebView2 进程。
              </p>
            </header>

            {/* 4 Interactive Theme Swatch Cards */}
            <section
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
                gap: 12,
              }}
            >
              {THEME_ORDER.map((id) => (
                <ThemeSwatchCard
                  key={id}
                  palette={THEMES[id]}
                  active={config.theme.activeThemeId === id}
                  onSelect={() => void setTheme(id)}
                />
              ))}
            </section>

            {/* Performance & Memory Optimization */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 13,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <Gauge size={15} style={{ color: 'var(--accent-primary)' }} />
                  <span style={{ fontSize: 13.5, fontWeight: 600 }}>原生引擎帧率与节能策略</span>
                </div>
                <div
                  style={{
                    display: 'inline-flex',
                    gap: 4,
                    padding: 3,
                    borderRadius: 9,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  {(['auto', 60, 90] as TargetFps[]).map((fps) => {
                    const selected = config.performance.targetFps === fps;
                    return (
                      <button
                        key={String(fps)}
                        type="button"
                        onClick={() =>
                          void updateConfig({
                            ...config,
                            performance: { ...config.performance, targetFps: fps },
                          })
                        }
                        className="font-mono-tabular"
                        style={{
                          padding: '4px 10px',
                          borderRadius: 6,
                          border: 'none',
                          cursor: 'pointer',
                          fontSize: 11.5,
                          fontWeight: selected ? 600 : 500,
                          background: selected ? 'var(--accent-primary)' : 'transparent',
                          color: selected ? '#0b0e17' : 'var(--text-secondary)',
                        }}
                      >
                        {fps === 'auto' ? 'Auto' : `${fps} FPS`}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="orbit-menu-divider" style={{ margin: '1px 0' }} />

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>
                    紧凑画布包围盒动态收缩 (Compact Canvas Bounds)
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                    实时模式下仅按挂件区域提交原生合成像素，进一步降低多屏与高分屏内存占用。
                  </div>
                </div>
                <OrbitSwitch
                  checked={config.performance.compactCanvasBounds ?? true}
                  ariaLabel="紧凑画布包围盒动态收缩"
                  onChange={(compactCanvasBounds) =>
                    void updateConfig({
                      ...config,
                      performance: { ...config.performance, compactCanvasBounds },
                    })
                  }
                />
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>
                    控制中心 WebView2 低内存模式 (Low Memory Target)
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                    仅对当前按需打开的控制中心窗口启用 WebView2 Low 内存目标；桌面常驻引擎本身 0 WebView2。
                  </div>
                </div>
                <OrbitSwitch
                  checked={config.performance.lowMemoryWebView ?? true}
                  ariaLabel="控制中心 WebView2 低内存模式"
                  onChange={(lowMemoryWebView) =>
                    void updateConfig({
                      ...config,
                      performance: { ...config.performance, lowMemoryWebView },
                    })
                  }
                />
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>
                    全屏应用自动零开销休眠
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                    运行游戏或全屏视频时自动暂停原生桌面渲染循环，保持 0% GPU 与接近 0% CPU 占用。
                  </div>
                </div>
                <OrbitSwitch
                  checked={config.performance.pauseOnFullscreen}
                  ariaLabel="全屏应用自动零开销休眠"
                  onChange={(pauseOnFullscreen) =>
                    void updateConfig({
                      ...config,
                      performance: { ...config.performance, pauseOnFullscreen },
                    })
                  }
                />
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>电池模式节能降帧</div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                    笔记本脱离外接电源时降低背景物理循环频率。
                  </div>
                </div>
                <OrbitSwitch
                  checked={config.performance.pauseOnBattery}
                  ariaLabel="电池模式节能降帧"
                  onChange={(pauseOnBattery) =>
                    void updateConfig({
                      ...config,
                      performance: { ...config.performance, pauseOnBattery },
                    })
                  }
                />
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>减弱动态效果 (Reduce Motion)</div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                    关闭微风摇摆与连续轨道自转，保持极简静态专注体验。
                  </div>
                </div>
                <OrbitSwitch
                  checked={config.performance.reduceMotion}
                  ariaLabel="减弱动态效果"
                  onChange={(reduceMotion) =>
                    void updateConfig({
                      ...config,
                      performance: { ...config.performance, reduceMotion },
                    })
                  }
                />
              </div>
            </section>

            {/* System Health Checkup Card */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <ShieldCheck size={15} style={{ color: 'var(--success)' }} />
                  <div>
                    <div style={{ fontSize: 13.5, fontWeight: 600 }}>系统健康体检</div>
                    <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                      查看桌面主程序和本次会话的守护状态。回收条件会在操作时逐项检查。
                    </div>
                  </div>
                </div>
                <span
                  style={{
                    fontSize: 11,
                    fontWeight: 600,
                    padding: '3px 9px',
                    borderRadius: 999,
                    background:
                      diagnostics?.guardReady
                        ? 'rgba(52, 211, 153, 0.14)'
                        : 'rgba(245, 166, 35, 0.14)',
                    border: '1px solid',
                    borderColor:
                      diagnostics?.guardReady
                        ? 'rgba(52, 211, 153, 0.35)'
                        : 'rgba(245, 166, 35, 0.42)',
                    color:
                      diagnostics?.guardReady
                        ? 'var(--success)'
                        : 'var(--accent-primary)',
                    flexShrink: 0,
                  }}
                >
                  {diagnostics?.guardReady ? '本次会话已守护' : diagnostics ? '守护未就绪' : '状态未知'}
                </span>
              </div>

              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
                  gap: 10,
                }}
              >
                {/* 1. Pure-Rust Native Host */}
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid',
                    borderColor:
                      diagnostics && diagnostics.appPrivateMb > 0
                        ? 'rgba(52, 211, 153, 0.32)'
                        : 'rgba(245, 166, 35, 0.42)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11.5, color: 'var(--text-muted)' }}>
                      <Cpu size={12.5} />
                      <span>纯 Rust 桌面宿主</span>
                    </div>
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: 999,
                        background:
                          diagnostics && diagnostics.appPrivateMb > 0
                            ? 'var(--success)'
                            : 'var(--accent-primary)',
                        boxShadow:
                          diagnostics && diagnostics.appPrivateMb > 0
                            ? '0 0 8px var(--success)'
                            : '0 0 8px var(--accent-primary)',
                      }}
                    />
                  </div>
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <span
                      className="font-mono-tabular"
                      style={{
                        fontSize: 12.5,
                        fontWeight: 600,
                        color:
                          diagnostics && diagnostics.appPrivateMb > 0
                            ? 'var(--success)'
                            : 'var(--accent-primary)',
                      }}
                    >
                      {diagnostics && diagnostics.appPrivateMb > 0
                        ? `运行中 · ${diagnostics.appPrivateMb.toFixed(2)} MB`
                        : '未运行'}
                    </span>
                    {(!diagnostics || diagnostics.appPrivateMb <= 0) && (
                      <button
                        type="button"
                        className="orbit-btn orbit-btn-primary"
                        disabled={launchingHost}
                        title="启动桌面引力场 (orbitdesk.exe)"
                        onClick={() => void handleLaunchNativeHost()}
                        style={{ padding: '3px 9px', fontSize: 11, flexShrink: 0 }}
                      >
                        <Play size={10.5} />
                        <span>{launchingHost ? '启动中…' : '立即启动'}</span>
                      </button>
                    )}
                  </div>
                </div>

                {/* 2. Recycle checks */}
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid rgba(52, 211, 153, 0.25)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11.5, color: 'var(--text-muted)' }}>
                      <ShieldCheck size={12.5} />
                      <span>系统回收站</span>
                    </div>
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: 999,
                        background: 'var(--text-secondary)',
                        boxShadow: 'none',
                      }}
                    />
                  </div>
                  <div style={{ fontSize: 12.5, fontWeight: 600, color: 'var(--text-secondary)' }}>
                    回收时逐项验证
                  </div>
                </div>

                {/* 3. Anti-Crash Watchdog */}
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid rgba(100, 181, 246, 0.28)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11.5, color: 'var(--text-muted)' }}>
                      <ShieldAlert size={12.5} />
                      <span>防崩溃看门狗</span>
                    </div>
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: 999,
                        background: diagnostics?.guardReady ? 'var(--success)' : 'var(--text-muted)',
                        boxShadow: 'none',
                      }}
                    />
                  </div>
                  <div
                    className="font-mono-tabular"
                    style={{ fontSize: 12.5, fontWeight: 600, color: diagnostics?.guardReady ? 'var(--success)' : 'var(--text-secondary)' }}
                  >
                    {diagnostics?.guardReady ? '守护进程已连接' : diagnostics ? '未检测到有效守护' : '暂时无法确认'}
                  </div>
                </div>

                {/* 4. Cross-Platform Contract & OS */}
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 10,
                    background: 'var(--bg-glass-primary)',
                    border: '1px solid var(--border-subtle)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11.5, color: 'var(--text-muted)' }}>
                      <Layers size={12.5} />
                      <span>跨平台契约与系统</span>
                    </div>
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: 999,
                        background: 'var(--success)',
                      }}
                    />
                  </div>
                  <div
                    className="font-mono-tabular"
                    style={{
                      fontSize: 12,
                      fontWeight: 600,
                      color: 'var(--text-primary)',
                      whiteSpace: 'nowrap',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                    }}
                    title={`${barCaps.osLabel} Build ${barCaps.osBuild} · 100% 零注入默认`}
                  >
                    {barCaps.osBuild >= 22000 ? 'Win11' : barCaps.osLabel || 'Win11'} Build{' '}
                    {barCaps.osBuild || '—'} · 100% 零注入默认
                  </div>
                </div>
              </div>
            </section>

            {/* Live Resource Diagnostics Card */}
            <section
              className="orbit-glass"
              style={{
                borderRadius: 14,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <Activity size={15} style={{ color: 'var(--accent-cool)' }} />
                  <div>
                    <div style={{ fontSize: 13.5, fontWeight: 600 }}>实时资源诊断</div>
                    <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                      独立采样纯 Rust 桌面宿主 (orbitdesk.exe) 私有内存与本控制中心临时 WebView2 占用（关闭本窗口后 WebView2 归零）。
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="orbit-btn"
                  disabled={diagLoading}
                  onClick={() => void loadDiagnostics()}
                  style={{ fontSize: 11.5, padding: '5px 10px' }}
                >
                  <RefreshCw size={12} className={diagLoading ? 'orbit-spin' : undefined} />
                  <span>{diagLoading ? '采集中…' : '刷新诊断'}</span>
                </button>
              </div>

              {diagnostics ? (
                <>
                  <div
                    style={{
                      display: 'grid',
                      gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
                      gap: 10,
                    }}
                  >
                    <div
                      style={{
                        padding: '10px 12px',
                        borderRadius: 10,
                        background: 'var(--bg-glass-primary)',
                        border: '1px solid',
                        borderColor:
                          diagnostics.appPrivateMb > 0
                            ? 'rgba(52, 211, 153, 0.35)'
                            : 'var(--border-subtle)',
                      }}
                    >
                      <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        纯 Rust 桌面宿主 (orbitdesk.exe)
                      </div>
                      <div
                        className="font-mono-tabular"
                        style={{
                          fontSize: 17,
                          fontWeight: 700,
                          marginTop: 4,
                          color: diagnostics.appPrivateMb > 0 ? 'var(--success)' : 'var(--text-muted)',
                        }}
                      >
                        {diagnostics.appPrivateMb > 0 ? (
                          <>
                            {diagnostics.appPrivateMb.toFixed(1)}
                            <span
                              style={{
                                fontSize: 11,
                                fontWeight: 400,
                                color: 'var(--text-muted)',
                                marginLeft: 4,
                              }}
                            >
                              MB Private
                            </span>
                          </>
                        ) : (
                          <span style={{ fontSize: 14 }}>宿主未运行</span>
                        )}
                      </div>
                    </div>

                    <div
                      style={{
                        padding: '10px 12px',
                        borderRadius: 10,
                        background: 'var(--bg-glass-primary)',
                        border: '1px solid var(--border-subtle)',
                      }}
                    >
                      <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        控制中心临时 WebView2 ({diagnostics.processCount} 进程)
                      </div>
                      <div className="font-mono-tabular" style={{ fontSize: 15, fontWeight: 700, marginTop: 5 }}>
                        <span style={{ color: 'var(--accent-primary)' }}>
                          {diagnostics.webviewTotalPrivateMb.toFixed(1)}
                        </span>
                        <span style={{ color: 'var(--text-muted)', margin: '0 4px' }}>/</span>
                        <span>{diagnostics.webviewTotalWorkingSetMb.toFixed(1)} MB</span>
                      </div>
                    </div>

                    <div
                      style={{
                        padding: '10px 12px',
                        borderRadius: 10,
                        background: 'var(--bg-glass-primary)',
                        border: '1px solid var(--border-subtle)',
                      }}
                    >
                      <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>主工作区物理分辨率</div>
                      <div className="font-mono-tabular" style={{ fontSize: 15, fontWeight: 700, marginTop: 5 }}>
                        {diagnostics.canvasPhysicalWidth} × {diagnostics.canvasPhysicalHeight}
                      </div>
                    </div>
                  </div>

                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <span
                      style={{
                        fontSize: 11,
                        padding: '3px 9px',
                        borderRadius: 999,
                        border: '1px solid rgba(52, 211, 153, 0.35)',
                        background: 'rgba(52, 211, 153, 0.14)',
                        color: 'var(--success)',
                        fontWeight: 500,
                      }}
                    >
                      纯 Rust 原生桌面引擎 · 0 WebView2 常驻
                    </span>
                    <span
                      style={{
                        fontSize: 11,
                        padding: '3px 9px',
                        borderRadius: 999,
                        border: '1px solid var(--border-subtle)',
                        background: diagnostics.lowMemoryApplied
                          ? 'rgba(100, 181, 246, 0.14)'
                          : 'var(--bg-glass-primary)',
                        color: diagnostics.lowMemoryApplied
                          ? 'var(--accent-cool)'
                          : 'var(--text-secondary)',
                      }}
                    >
                      {diagnostics.lowMemoryApplied ? '控制中心 Low 内存目标已生效' : '控制中心标准内存目标'}
                    </span>
                    <span
                      style={{
                        fontSize: 11,
                        padding: '3px 9px',
                        borderRadius: 999,
                        border: '1px solid var(--border-subtle)',
                        background:
                          diagnostics.appPrivateMb > 0
                            ? 'rgba(52, 211, 153, 0.12)'
                            : 'rgba(245, 166, 35, 0.14)',
                        color:
                          diagnostics.appPrivateMb > 0
                            ? 'var(--success)'
                            : 'var(--accent-primary)',
                      }}
                    >
                      {diagnostics.appPrivateMb > 0
                        ? 'orbitdesk.exe 原生宿主在线'
                        : '仅控制中心独立运行'}
                    </span>
                  </div>
                </>
              ) : (
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  点击右上角「刷新诊断」获取当前实时资源占用。
                </div>
              )}
            </section>
          </>
        )}
      </main>

      {/* Bottom-right Toast Stack */}
      {toasts.length > 0 && (
        <div
          style={{
            position: 'fixed',
            right: 18,
            bottom: 16,
            zIndex: 50,
            display: 'flex',
            flexDirection: 'column',
            gap: 8,
            maxWidth: 320,
          }}
        >
          {toasts.map((toast) => (
            <button
              key={toast.id}
              type="button"
              onClick={() => dismissToast(toast.id)}
              className="orbit-glass orbit-animate-in"
              style={{
                borderRadius: 10,
                padding: '9px 12px',
                textAlign: 'left',
                cursor: 'pointer',
                borderColor:
                  toast.level === 'error'
                    ? 'rgba(239, 68, 68, 0.5)'
                    : toast.level === 'warn'
                      ? 'var(--border-active)'
                      : 'var(--border-subtle)',
              }}
            >
              <div style={{ fontSize: 12, fontWeight: 600 }}>{toast.title}</div>
              {toast.detail && (
                <div style={{ fontSize: 11, color: 'var(--text-secondary)', marginTop: 2 }}>
                  {toast.detail}
                </div>
              )}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};

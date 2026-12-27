import React, { useEffect, useLayoutEffect, useState } from 'react';
import {
  AppWindow,
  ChevronRight,
  ExternalLink,
  FileText,
  Folder,
  Globe,
  Link2,
  Move,
  Pin,
  PinOff,
  Send,
} from 'lucide-react';
import type {
  AnchorItem,
  CanvasViewportOrigin,
  PhysicsAnchor,
} from '@/shared/schema';
import type { ViewportOrigin } from '@/engine';

export interface ItemMenuState {
  anchorId: string;
  item: AnchorItem;
  x: number;
  y: number;
}

export function toEngineViewportOrigin(
  origin?: CanvasViewportOrigin | null,
): ViewportOrigin | undefined {
  if (!origin) return undefined;
  return {
    x: origin.x,
    y: origin.y,
    monitorWidth: origin.monitorWidth,
    monitorHeight: origin.monitorHeight,
  };
}

export function sortPinnedFirst(items: AnchorItem[]): AnchorItem[] {
  let hasPinned = false;
  for (let i = 0; i < items.length; i++) {
    if (items[i].pinned) {
      hasPinned = true;
      break;
    }
  }
  if (!hasPinned) return items;
  const pinned: AnchorItem[] = [];
  const rest: AnchorItem[] = [];
  for (const item of items) {
    if (item.pinned) pinned.push(item);
    else rest.push(item);
  }
  return [...pinned, ...rest];
}

export function sourceTypeLabel(sourceType: AnchorItem['sourceType']): string {
  switch (sourceType) {
    case 'app':
      return '应用';
    case 'shortcut':
      return '快捷方式';
    case 'folder':
      return '文件夹';
    case 'url':
      return '链接';
    default:
      return '文件';
  }
}

export const FallbackGlyph: React.FC<{
  sourceType: AnchorItem['sourceType'];
  size?: number;
}> = ({ sourceType, size = 22 }) => {
  const props = { size, strokeWidth: 1.75 };
  switch (sourceType) {
    case 'folder':
      return <Folder {...props} style={{ color: 'var(--accent-primary)' }} />;
    case 'app':
      return <AppWindow {...props} style={{ color: 'var(--accent-cool)' }} />;
    case 'url':
      return <Globe {...props} style={{ color: 'var(--accent-cool)' }} />;
    case 'shortcut':
      return <Link2 {...props} style={{ color: 'var(--text-primary)' }} />;
    default:
      return <FileText {...props} style={{ color: 'var(--text-primary)' }} />;
  }
};

export const PinnedDot: React.FC = () => (
  <span
    aria-hidden
    title="已置顶"
    style={{
      position: 'absolute',
      top: 3,
      right: 3,
      width: 6,
      height: 6,
      borderRadius: 999,
      background: '#f5a623',
      boxShadow: '0 0 8px rgba(245, 166, 35, 0.95)',
      pointerEvents: 'none',
    }}
  />
);

interface AnchorItemContextMenuProps {
  menu: ItemMenuState;
  anchors: PhysicsAnchor[];
  viewportWidth: number;
  viewportHeight: number;
  menuRef: React.RefObject<HTMLDivElement | null>;
  onClose: () => void;
  onLaunch: (item: AnchorItem) => void;
  onTogglePin: (anchorId: string, itemId: string) => void;
  onMoveToAnchor: (fromAnchorId: string, toAnchorId: string, itemId: string) => void;
  onEnterEditMode: () => void;
}

export const AnchorItemContextMenu: React.FC<AnchorItemContextMenuProps> = ({
  menu,
  anchors,
  viewportWidth,
  viewportHeight,
  menuRef,
  onClose,
  onLaunch,
  onTogglePin,
  onMoveToAnchor,
  onEnterEditMode,
}) => {
  const [showMoveList, setShowMoveList] = useState(false);
  const [pos, setPos] = useState({ x: menu.x, y: menu.y });

  const otherAnchors = anchors.filter((a) => a.id !== menu.anchorId);

  useEffect(() => {
    setPos({ x: menu.x, y: menu.y });
    setShowMoveList(false);
  }, [menu.x, menu.y, menu.item.id, menu.anchorId]);

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const nx = Math.max(8, Math.min(pos.x, viewportWidth - Math.ceil(rect.width) - 8));
    const ny = Math.max(8, Math.min(pos.y, viewportHeight - Math.ceil(rect.height) - 8));
    if (nx !== pos.x || ny !== pos.y) {
      setPos({ x: nx, y: ny });
    }
  }, [pos.x, pos.y, showMoveList, viewportWidth, viewportHeight, menuRef]);

  useEffect(() => {
    const onPointerDown = (e: PointerEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    const onBlur = () => onClose();
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('blur', onBlur);
    };
  }, [menuRef, onClose]);

  return (
    <div
      ref={menuRef}
      className="orbit-glass orbit-animate-in"
      onContextMenu={(e) => e.preventDefault()}
      style={{
        position: 'fixed',
        left: pos.x,
        top: pos.y,
        width: 212,
        borderRadius: 12,
        padding: 6,
        zIndex: 80,
        pointerEvents: 'auto',
        backdropFilter: 'blur(18px)',
        WebkitBackdropFilter: 'blur(18px)',
      }}
    >
      <div
        style={{
          padding: '4px 9px 6px',
          borderBottom: '1px solid var(--border-subtle)',
          marginBottom: 4,
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 6,
        }}
      >
        <span
          style={{
            fontSize: 11.5,
            fontWeight: 600,
            color: 'var(--text-primary)',
            whiteSpace: 'nowrap',
            overflow: 'hidden',
            textOverflow: 'ellipsis',
          }}
        >
          {menu.item.label}
        </span>
        <span
          style={{
            fontSize: 10,
            color: 'var(--accent-primary)',
            flexShrink: 0,
          }}
        >
          {sourceTypeLabel(menu.item.sourceType)}
        </span>
      </div>

      <button
        type="button"
        className="orbit-menu-item"
        onClick={() => {
          onLaunch(menu.item);
          onClose();
        }}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <ExternalLink size={13} style={{ color: 'var(--accent-primary)' }} />
          <span>打开</span>
        </span>
      </button>

      <button
        type="button"
        className="orbit-menu-item"
        onClick={() => {
          onTogglePin(menu.anchorId, menu.item.id);
          onClose();
        }}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          {menu.item.pinned ? (
            <PinOff size={13} style={{ color: 'var(--text-secondary)' }} />
          ) : (
            <Pin size={13} style={{ color: '#f5a623' }} />
          )}
          <span>{menu.item.pinned ? '取消置顶' : '置顶至前端'}</span>
        </span>
      </button>

      {otherAnchors.length > 0 && (
        <div>
          <button
            type="button"
            className="orbit-menu-item"
            onClick={() => setShowMoveList((v) => !v)}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <Send size={13} style={{ color: 'var(--accent-cool)' }} />
              <span>移至其他挂件</span>
            </span>
            <ChevronRight
              size={13}
              style={{
                color: 'var(--text-muted)',
                transform: showMoveList ? 'rotate(90deg)' : 'none',
                transition: 'transform 130ms ease',
              }}
            />
          </button>

          {showMoveList && (
            <div
              style={{
                margin: '3px 0 4px 12px',
                paddingLeft: 6,
                borderLeft: '1px solid var(--border-subtle)',
                display: 'flex',
                flexDirection: 'column',
                gap: 2,
              }}
            >
              {otherAnchors.map((target) => (
                <button
                  key={target.id}
                  type="button"
                  className="orbit-menu-item"
                  onClick={() => {
                    onMoveToAnchor(menu.anchorId, target.id, menu.item.id);
                    onClose();
                  }}
                  style={{ padding: '5px 8px', fontSize: 12 }}
                >
                  <span
                    style={{
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {target.name}
                  </span>
                  <span
                    className="font-mono-tabular"
                    style={{ fontSize: 10, color: 'var(--text-muted)' }}
                  >
                    {target.items.length}
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="orbit-menu-divider" />

      <button
        type="button"
        className="orbit-menu-item"
        onClick={() => {
          onEnterEditMode();
          onClose();
        }}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <Move size={13} style={{ color: 'var(--text-secondary)' }} />
          <span>空间编辑模式</span>
        </span>
      </button>
    </div>
  );
};

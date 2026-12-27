import React from 'react';
import { FolderLock, ShieldCheck, Undo2, Sparkles, Eye } from 'lucide-react';

interface OnboardingCardProps {
  cardRef: React.RefObject<HTMLDivElement | null>;
  busy?: boolean;
  onChoose: (hideNativeIcons: boolean) => void;
}

const REASSURANCE_ITEMS = [
  {
    icon: FolderLock,
    title: '只读投影 · 零文件搬移',
    desc: '所有快捷方式原地留在系统桌面，实时双向同步',
  },
  {
    icon: ShieldCheck,
    title: '安全回收站 · 绝不物理删除',
    desc: '黑洞仅调用系统回收站，右键随时“白洞还原”',
  },
  {
    icon: Undo2,
    title: '随时一键退回原样',
    desc: '按 Ctrl+Alt+Shift+D 或退出软件立即还原原生桌面',
  },
] as const;

export const OnboardingCard: React.FC<OnboardingCardProps> = ({
  cardRef,
  busy = false,
  onChoose,
}) => {
  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        display: 'flex',
        alignItems: 'flex-start',
        justifyContent: 'center',
        paddingTop: '14vh',
        pointerEvents: 'none',
        zIndex: 40,
      }}
    >
      <div
        ref={cardRef}
        className="orbit-glass orbit-animate-in"
        style={{
          width: 486,
          maxWidth: 'calc(100vw - 40px)',
          borderRadius: 18,
          padding: '22px 24px 20px',
          pointerEvents: 'auto',
          display: 'flex',
          flexDirection: 'column',
          gap: 16,
          backdropFilter: 'blur(20px)',
          WebkitBackdropFilter: 'blur(20px)',
        }}
      >
        {/* Header */}
        <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
          <div
            style={{
              width: 38,
              height: 38,
              borderRadius: 11,
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              background:
                'radial-gradient(circle, #05070c 34%, rgba(255, 244, 224, 0.92) 44%, var(--accent-primary) 64%, transparent 100%)',
              border: '1px solid var(--border-subtle)',
              boxShadow: 'inset 0 1px 0 0 var(--border-rim-top)',
              flexShrink: 0,
            }}
          />
          <div>
            <h2
              style={{
                fontSize: 16.5,
                fontWeight: 700,
                letterSpacing: '-0.02em',
                color: 'var(--text-primary)',
              }}
            >
              欢迎来到 OrbitDesk · 桌面引力场
            </h2>
            <p style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
              原生零侵入交互体验 · 选择您偏好的桌面呈现方式
            </p>
          </div>
        </div>

        {/* 3 Reassurance Badges */}
        <div style={{ display: 'flex', flexDirection: 'column', gap: 9 }}>
          {REASSURANCE_ITEMS.map(({ icon: Icon, title, desc }) => (
            <div
              key={title}
              style={{
                display: 'flex',
                alignItems: 'flex-start',
                gap: 11,
                padding: '10px 12px',
                borderRadius: 11,
                background: 'var(--bg-glass-primary)',
                border: '1px solid var(--border-subtle)',
              }}
            >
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
                  color: 'var(--accent-primary)',
                  flexShrink: 0,
                  marginTop: 1,
                }}
              >
                <Icon size={14} />
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                <div style={{ fontSize: 12.5, fontWeight: 600, color: 'var(--text-primary)' }}>
                  {title}
                </div>
                <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', lineHeight: 1.45 }}>
                  {desc}
                </div>
              </div>
            </div>
          ))}
        </div>

        {/* Action Buttons */}
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'flex-end',
            gap: 10,
            paddingTop: 2,
          }}
        >
          <button
            type="button"
            className="orbit-btn"
            disabled={busy}
            onClick={() => onChoose(false)}
            style={{ padding: '9px 14px' }}
          >
            <Eye size={13.5} />
            <span>先保持原生图标共存</span>
          </button>
          <button
            type="button"
            className="orbit-btn orbit-btn-primary"
            disabled={busy}
            onClick={() => onChoose(true)}
            style={{ padding: '9px 15px' }}
          >
            <Sparkles size={13.5} />
            <span>隐藏原生图标，开启纯净引力场</span>
          </button>
        </div>
      </div>
    </div>
  );
};

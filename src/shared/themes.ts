import type { ThemeId } from './schema';

export interface ThemePalette {
  id: ThemeId;
  nameZh: string;
  nameEn: string;
  subtitle: string;
  isLight: boolean;
  ropeStroke: string;
  ropeHighlight: string;
  ropeGlow: string;
  /** Linear RGB [0..1] for Black Hole WebGL2 shader */
  bhInner: [number, number, number];
  bhOuter: [number, number, number];
  bhPhoton: [number, number, number];
  bhAccentHex: string;
}

export const THEMES: Record<ThemeId, ThemePalette> = {
  'deep-space': {
    id: 'deep-space',
    nameZh: '暗黑星际 · 视界',
    nameEn: 'Deep Space',
    subtitle: '黑曜石玻璃与炽金吸积盘',
    isLight: false,
    ropeStroke: 'rgba(235, 240, 255, 0.36)',
    ropeHighlight: 'rgba(245, 166, 35, 0.85)',
    ropeGlow: 'rgba(245, 166, 35, 0.32)',
    bhInner: [0.98, 0.66, 0.16],
    bhOuter: [0.78, 0.24, 0.11],
    bhPhoton: [1.0, 0.95, 0.86],
    bhAccentHex: '#F5A623',
  },
  'zen-paper': {
    id: 'zen-paper',
    nameZh: '留白极简 · 宣纸',
    nameEn: 'Zen Paper',
    subtitle: '雪花石膏磨砂与松烟水墨',
    isLight: true,
    ropeStroke: 'rgba(39, 39, 42, 0.52)',
    ropeHighlight: 'rgba(185, 74, 62, 0.78)',
    ropeGlow: 'rgba(24, 24, 27, 0.16)',
    bhInner: [0.72, 0.29, 0.24],
    bhOuter: [0.24, 0.24, 0.27],
    bhPhoton: [0.96, 0.92, 0.88],
    bhAccentHex: '#B94A3E',
  },
  'biolum-canopy': {
    id: 'biolum-canopy',
    nameZh: '幽林微光 · 树冠',
    nameEn: 'Bioluminescent Canopy',
    subtitle: '深翠林冠与生物荧光微尘',
    isLight: false,
    ropeStroke: 'rgba(110, 231, 183, 0.45)',
    ropeHighlight: 'rgba(163, 230, 53, 0.88)',
    ropeGlow: 'rgba(45, 212, 191, 0.34)',
    bhInner: [0.18, 0.83, 0.75],
    bhOuter: [0.06, 0.42, 0.40],
    bhPhoton: [0.85, 1.0, 0.95],
    bhAccentHex: '#2DD4BF',
  },
  'cyber-aurora': {
    id: 'cyber-aurora',
    nameZh: '极光玻璃 · 棱镜',
    nameEn: 'Cyber Aurora',
    subtitle: '虹彩玻璃与光谱引力色散',
    isLight: false,
    ropeStroke: 'rgba(196, 181, 253, 0.44)',
    ropeHighlight: 'rgba(56, 189, 248, 0.90)',
    ropeGlow: 'rgba(232, 121, 249, 0.35)',
    bhInner: [0.22, 0.74, 0.97],
    bhOuter: [0.72, 0.28, 0.92],
    bhPhoton: [0.94, 0.98, 1.0],
    bhAccentHex: '#38BDF8',
  },
};

export function applyThemeToDocument(themeId: ThemeId): void {
  document.documentElement.setAttribute('data-theme', themeId);
}

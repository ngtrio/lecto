import type { HighlightColor, ReaderFont, ReaderTheme } from './types';

export interface ReaderThemeTokens {
  id: ReaderTheme;
  label: string;
  bg: string;
  surface: string;
  elevated: string;
  subtle: string;
  hairline: string;
  hairlineStrong: string;
  ink: string;
  tr: string;
  muted: string;
  accent: string;
  accentSoft: string;
  accentContrast: string;
  isDark: boolean;
}

export const READER_THEMES: Record<ReaderTheme, ReaderThemeTokens> = {
  paper: {
    id: 'paper',
    label: '棉白',
    bg: '#F7F5F0',
    surface: '#FDFCFA',
    elevated: 'rgba(253, 252, 250, 0.95)',
    subtle: '#EFECE4',
    hairline: 'rgba(24, 23, 21, 0.09)',
    hairlineStrong: 'rgba(24, 23, 21, 0.19)',
    ink: '#191815',
    tr: '#5B564E',
    muted: '#8D877D',
    accent: '#A65E24',
    accentSoft: 'rgba(166, 94, 36, 0.11)',
    accentContrast: '#FDFCFA',
    isDark: false,
  },
  sepia: {
    id: 'sepia',
    label: '古宣',
    bg: '#EFE6D5',
    surface: '#F6EFE1',
    elevated: 'rgba(246, 239, 225, 0.96)',
    subtle: '#E2D6BF',
    hairline: 'rgba(46, 35, 22, 0.12)',
    hairlineStrong: 'rgba(46, 35, 22, 0.24)',
    ink: '#261E15',
    tr: '#635644',
    muted: '#8E7E67',
    accent: '#8B3A22',
    accentSoft: 'rgba(139, 58, 34, 0.11)',
    accentContrast: '#F6EFE1',
    isDark: false,
  },
  sage: {
    id: 'sage',
    label: '苔青',
    bg: '#EAEFE9',
    surface: '#F4F7F3',
    elevated: 'rgba(244, 247, 243, 0.96)',
    subtle: '#DCE5DB',
    hairline: 'rgba(22, 38, 28, 0.10)',
    hairlineStrong: 'rgba(22, 38, 28, 0.21)',
    ink: '#17231C',
    tr: '#4A5D50',
    muted: '#738879',
    accent: '#285943',
    accentSoft: 'rgba(40, 89, 67, 0.11)',
    accentContrast: '#F4F7F3',
    isDark: false,
  },
  night: {
    id: 'night',
    label: '墨夜',
    bg: '#0D0D0C',
    surface: '#151513',
    elevated: 'rgba(21, 21, 19, 0.94)',
    subtle: '#1E1D1A',
    hairline: 'rgba(238, 232, 220, 0.10)',
    hairlineStrong: 'rgba(238, 232, 220, 0.20)',
    ink: '#E9E3D7',
    tr: '#A39A8B',
    muted: '#6E675C',
    accent: '#D99B52',
    accentSoft: 'rgba(217, 155, 82, 0.16)',
    accentContrast: '#0D0D0C',
    isDark: true,
  },
};

export const READER_THEME_LIST: ReaderThemeTokens[] = [
  READER_THEMES.paper,
  READER_THEMES.sepia,
  READER_THEMES.sage,
  READER_THEMES.night,
];

export interface ReaderFontPair {
  id: ReaderFont;
  label: string;
  display: string;
  orig: string;
  tr: string;
  soloZh: string;
  mono: string;
}

export const READER_FONT_PAIRS: Record<ReaderFont, ReaderFontPair> = {
  serif: {
    id: 'serif',
    label: '古籍衬线',
    display: '"Cormorant Garamond", "Newsreader", "Iowan Old Style", Georgia, "Noto Serif SC", "Songti SC", serif',
    orig: '"Newsreader", "Iowan Old Style", "New York", "Charter", Georgia, "Noto Serif SC", "Songti SC", serif',
    tr: '"Noto Serif SC", "Songti SC", "Source Han Serif SC", "STSong", Georgia, serif',
    soloZh: '"Noto Serif SC", "Songti SC", "Source Han Serif SC", "STSong", serif',
    mono: '"JetBrains Mono", ui-monospace, "SFMono-Regular", Menlo, monospace',
  },
  sans: {
    id: 'sans',
    label: '刊物混排',
    display: '"Cormorant Garamond", "Newsreader", Georgia, "PingFang SC", serif',
    orig: '"Newsreader", "Iowan Old Style", Georgia, "PingFang SC", serif',
    tr: '"PingFang SC", "Hiragino Sans GB", "Noto Sans SC", "Microsoft YaHei", -apple-system, sans-serif',
    soloZh: '"PingFang SC", "Hiragino Sans GB", "Noto Sans SC", "Microsoft YaHei", sans-serif',
    mono: '"JetBrains Mono", ui-monospace, "SFMono-Regular", Menlo, monospace',
  },
  kai: {
    id: 'kai',
    label: '温润楷韵',
    display: '"Cormorant Garamond", Baskerville, "LXGW WenKai", "Kaiti SC", serif',
    orig: '"Newsreader", Baskerville, "Iowan Old Style", Georgia, "LXGW WenKai", "Kaiti SC", serif',
    tr: '"LXGW WenKai", "Kaiti SC", "STKaiti", "Noto Serif SC", serif',
    soloZh: '"LXGW WenKai", "Kaiti SC", "STKaiti", "Noto Serif SC", serif',
    mono: '"JetBrains Mono", ui-monospace, "SFMono-Regular", Menlo, monospace',
  },
};

export const HIGHLIGHT_COLORS: Record<
  HighlightColor,
  { light: string; dark: string; bar: string; dot: string; label: string }
> = {
  yellow: { light: 'rgba(250, 214, 110, 0.44)', dark: 'rgba(230, 185, 65, 0.30)', bar: '#C8921F', dot: '#E2B447', label: '暖黄' },
  green:  { light: 'rgba(154, 218, 175, 0.42)', dark: 'rgba(92, 176, 122, 0.30)', bar: '#368C5A', dot: '#53A874', label: '青绿' },
  blue:   { light: 'rgba(154, 198, 245, 0.42)', dark: 'rgba(94, 152, 224, 0.30)', bar: '#3E75BA', dot: '#5B94D8', label: '雾蓝' },
  pink:   { light: 'rgba(242, 174, 196, 0.42)', dark: 'rgba(214, 118, 152, 0.30)', bar: '#C0547A', dot: '#D87293', label: '浅莓' },
  purple: { light: 'rgba(198, 176, 244, 0.42)', dark: 'rgba(156, 128, 220, 0.30)', bar: '#7D5BBF', dot: '#9878D4', label: '藕紫' },
};

export const HIGHLIGHT_COLOR_KEYS = Object.keys(HIGHLIGHT_COLORS) as HighlightColor[];

/**
 * Theme + font tokens as `--r-*` custom properties. Set on the reader page container
 * (inherited by the engine root); highlight/accent vars are also mirrored onto `:root`
 * by the engine so `::highlight()` rules can resolve them.
 */
export function readerThemeVars(theme: ReaderTheme, font: ReaderFont): Record<string, string> {
  const t = READER_THEMES[theme];
  const f = READER_FONT_PAIRS[font];
  const vars: Record<string, string> = {
    '--r-canvas': t.bg,
    '--r-surface': t.surface,
    '--r-elevated': t.elevated,
    '--r-subtle': t.subtle,
    '--r-hairline': t.hairline,
    '--r-hairline-strong': t.hairlineStrong,
    '--r-ink': t.ink,
    '--r-tr': t.tr,
    '--r-muted': t.muted,
    '--r-accent': t.accent,
    '--r-accent-soft': t.accentSoft,
    '--r-accent-contrast': t.accentContrast,
    '--r-font-display': f.display,
    '--r-font-orig': f.orig,
    '--r-font-tr': f.tr,
    '--r-font-solo-zh': f.soloZh,
    '--r-font-mono': f.mono,
    // Harmonize shared app components (HighlightsList, GlossaryEditor, MarkdownExportModal) inside reader
    '--bg-canvas': t.bg,
    '--bg-surface': t.surface,
    '--bg-subtle': t.subtle,
    '--border-hairline': t.hairline,
    '--border-strong': t.hairlineStrong,
    '--ink-primary': t.ink,
    '--ink-secondary': t.tr,
    '--ink-muted': t.muted,
    '--accent': t.accent,
    '--accent-soft': t.accentSoft,
    '--btn-ink': t.accent,
    '--btn-ink-text': t.accentContrast,
  };
  for (const key of HIGHLIGHT_COLOR_KEYS) {
    vars[`--r-hl-${key}`] = t.isDark ? HIGHLIGHT_COLORS[key].dark : HIGHLIGHT_COLORS[key].light;
  }
  return vars;
}

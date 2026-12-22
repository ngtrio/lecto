import type { HighlightColor, ReaderFont, ReaderTheme } from './types';

export interface ReaderThemeMeta {
  id: ReaderTheme;
  label: string;
  bg: string;
  ink: string;
  muted: string;
  hairlineStrong: string;
  isDark: boolean;
}

/** Theme swatch metadata; full `--r-*` color & font tokens live in `reader.css`. */
export const READER_THEMES: Record<ReaderTheme, ReaderThemeMeta> = {
  paper: { id: 'paper', label: '棉白', bg: '#F7F5F0', ink: '#191815', muted: '#8D877D', hairlineStrong: 'rgba(24, 23, 21, 0.19)', isDark: false },
  sepia: { id: 'sepia', label: '古宣', bg: '#EFE6D5', ink: '#261E15', muted: '#8E7E67', hairlineStrong: 'rgba(46, 35, 22, 0.24)', isDark: false },
  sage:  { id: 'sage',  label: '苔青', bg: '#EAEFE9', ink: '#17231C', muted: '#738879', hairlineStrong: 'rgba(22, 38, 28, 0.21)', isDark: false },
  night: { id: 'night', label: '墨夜', bg: '#0D0D0C', ink: '#E9E3D7', muted: '#6E675C', hairlineStrong: 'rgba(238, 232, 220, 0.20)', isDark: true },
};

export const READER_THEME_LIST: ReaderThemeMeta[] = Object.values(READER_THEMES);

export const READER_FONT_PAIRS: Record<ReaderFont, { id: ReaderFont; label: string }> = {
  serif: { id: 'serif', label: '古籍衬线' },
  sans:  { id: 'sans',  label: '刊物混排' },
  kai:   { id: 'kai',   label: '温润楷韵' },
};

export const HIGHLIGHT_COLORS: Record<HighlightColor, { bar: string; dot: string; label: string }> = {
  yellow: { bar: '#C8921F', dot: '#E2B447', label: '暖黄' },
  green:  { bar: '#368C5A', dot: '#53A874', label: '青绿' },
  blue:   { bar: '#3E75BA', dot: '#5B94D8', label: '雾蓝' },
  pink:   { bar: '#C0547A', dot: '#D87293', label: '浅莓' },
  purple: { bar: '#7D5BBF', dot: '#9878D4', label: '藕紫' },
};

export const HIGHLIGHT_COLOR_KEYS = Object.keys(HIGHLIGHT_COLORS) as HighlightColor[];

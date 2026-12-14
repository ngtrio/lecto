import { matchTranslatedBlocks } from './blockExtractor';
import { LECTO_BLOCK_ATTR, LECTO_TR_ATTR } from './cfiFilter';
import type {
  BilingualMode,
  ExtractedBlock,
  ReaderFont,
  ReaderTheme,
  TranslatedBlockInput,
  TypographyPrefs,
} from './types';

export interface ReaderThemeTokens {
  bg: string;
  chrome: string;
  surface: string;
  subtle: string;
  border: string;
  ink: string;
  tr: string;
  muted: string;
  accent: string;
  accentSoft: string;
  isDark: boolean;
}

export const READER_THEMES: Record<ReaderTheme, ReaderThemeTokens> = {
  paper: {
    bg: '#FAF8F4',
    chrome: 'rgba(250, 248, 244, 0.93)',
    surface: '#FFFFFF',
    subtle: '#EFEAE0',
    border: '#E5DEC9',
    ink: '#211E1A',
    tr: '#645E55',
    muted: '#989082',
    accent: '#A65D37',
    accentSoft: '#F4E7DE',
    isDark: false,
  },
  sepia: {
    bg: '#F3EBD8',
    chrome: 'rgba(243, 235, 216, 0.94)',
    surface: '#FAF3E3',
    subtle: '#E8DEC7',
    border: '#DDD0B5',
    ink: '#2F271E',
    tr: '#6E6150',
    muted: '#93846D',
    accent: '#9A542F',
    accentSoft: '#EBDBC6',
    isDark: false,
  },
  sage: {
    bg: '#EDF2EC',
    chrome: 'rgba(237, 242, 236, 0.94)',
    surface: '#F7FAF6',
    subtle: '#E0E9DF',
    border: '#CFE0CE',
    ink: '#1E2822',
    tr: '#536359',
    muted: '#7C9083',
    accent: '#366C4E',
    accentSoft: '#D7E9DE',
    isDark: false,
  },
  night: {
    bg: '#161513',
    chrome: 'rgba(22, 21, 19, 0.94)',
    surface: '#22201C',
    subtle: '#2C2924',
    border: '#322E28',
    ink: '#DDD7CC',
    tr: '#968E82',
    muted: '#6C655B',
    accent: '#D48A5E',
    accentSoft: '#33251D',
    isDark: true,
  },
};

export const READER_FONT_STACKS: Record<ReaderFont, string> = {
  serif: '"Newsreader", "Literata", Georgia, "Songti SC", "STSong", "Noto Serif SC", serif',
  sans: '"Inter", "Source Sans 3", -apple-system, "PingFang SC", "Noto Sans SC", sans-serif',
  kai: '"Iowan Old Style", Baskerville, "LXGW WenKai", "Kaiti SC", "STKaiti", serif',
};

export const HIGHLIGHT_COLORS: Record<
  string,
  { light: string; dark: string; bar: string; dot: string; label: string }
> = {
  yellow: {
    light: 'rgba(250, 214, 110, 0.45)',
    dark: 'rgba(230, 185, 65, 0.30)',
    bar: '#D9A126',
    dot: '#E8BC4E',
    label: '暖黄',
  },
  green: {
    light: 'rgba(154, 218, 175, 0.44)',
    dark: 'rgba(92, 176, 122, 0.30)',
    bar: '#3F9A64',
    dot: '#59AE7A',
    label: '青绿',
  },
  blue: {
    light: 'rgba(154, 198, 245, 0.44)',
    dark: 'rgba(94, 152, 224, 0.30)',
    bar: '#4A83C8',
    dot: '#639CE0',
    label: '雾蓝',
  },
  pink: {
    light: 'rgba(242, 174, 196, 0.44)',
    dark: 'rgba(214, 118, 152, 0.30)',
    bar: '#C96085',
    dot: '#DB7999',
    label: '浅莓',
  },
  purple: {
    light: 'rgba(198, 176, 244, 0.44)',
    dark: 'rgba(156, 128, 220, 0.30)',
    bar: '#8865C9',
    dot: '#9D7ED9',
    label: '藕紫',
  },
};

const CHILD_MOUNT_TAGS = new Set([
  'li',
  'td',
  'th',
  'dt',
  'dd',
  'figcaption',
  'blockquote',
]);

const boundMaskDocs = new WeakSet<Document>();

export function buildReaderStylesheet(prefs: TypographyPrefs): string {
  const t = READER_THEMES[prefs.theme] ?? READER_THEMES.paper;
  const fontStack = READER_FONT_STACKS[prefs.font] ?? READER_FONT_STACKS.serif;
  const trScale = prefs.bilingualFontScale ?? 0.91;
  const trOpacity = prefs.bilingualOpacity ?? 0.88;

  return `
:root {
  --lecto-bg: ${t.bg};
  --lecto-surface: ${t.surface};
  --lecto-subtle: ${t.subtle};
  --lecto-border: ${t.border};
  --lecto-ink: ${t.ink};
  --lecto-tr: ${t.tr};
  --lecto-muted: ${t.muted};
  --lecto-accent: ${t.accent};
  --lecto-font-size: ${prefs.fontSize}px;
  --lecto-lh: ${prefs.lineHeight};
  --lecto-tr-scale: ${trScale};
  --lecto-tr-opacity: ${trOpacity};
  color-scheme: ${t.isDark ? 'dark' : 'light'};
}

html, body {
  background-color: var(--lecto-bg) !important;
  color: var(--lecto-ink) !important;
  font-family: ${fontStack} !important;
  font-size: ${prefs.fontSize}px !important;
  line-height: ${prefs.lineHeight} !important;
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
}

body p, body li, body blockquote, body dd, body dt, body figcaption {
  color: inherit;
  line-height: inherit;
}

a {
  color: var(--lecto-accent);
}

img, svg {
  max-width: 100%;
}

/* Hide EPUB 3 print-edition pagebreak anchors visually while preserving DOM nodes for CFI/navigation */
body [role~="doc-pagebreak"] {
  display: none !important;
}
body [*|type~="pagebreak"] {
  display: none !important;
}
body [epub\\:type~="pagebreak"] {
  display: none !important;
}

/* ================================================================
   Isolated Non-Destructive Bilingual Layer (<lecto-tr>)
   Pure CSS 4-mode state machine driven by html[data-lecto-mode]
   ================================================================ */
lecto-tr[${LECTO_TR_ATTR}="1"] {
  display: none;
  clear: both !important;
  user-select: none !important;
  -webkit-user-select: none !important;
  -moz-user-select: none !important;
  box-sizing: border-box;
  font-family: ${fontStack};
  font-weight: 400;
  font-style: normal;
  text-indent: 0 !important;
  text-align: start;
  break-inside: avoid;
}

lecto-tr[${LECTO_TR_ATTR}="1"] * {
  user-select: none !important;
  -webkit-user-select: none !important;
}

/* Mode 1: original */
html[data-lecto-mode="original"] lecto-tr[${LECTO_TR_ATTR}="1"],
html:not([data-lecto-mode]) lecto-tr[${LECTO_TR_ATTR}="1"] {
  display: none !important;
}

/* Mode 2: dual */
html[data-lecto-mode="dual"] lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"],
html[data-lecto-mode="dual"] lecto-tr[${LECTO_TR_ATTR}="1"][data-loading="1"] {
  display: block !important;
  font-size: calc(var(--lecto-font-size) * var(--lecto-tr-scale)) !important;
  line-height: 1.68 !important;
  color: var(--lecto-tr) !important;
  opacity: var(--lecto-tr-opacity);
  margin: 0.32em 0 1.05em 0 !important;
  padding: 0 0 0 11px !important;
  border-left: 2px solid var(--lecto-border) !important;
}

/* Mode 3: mask (blur until tapped, or global mask reveal) */
html[data-lecto-mode="mask"] lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"],
html[data-lecto-mode="mask"] lecto-tr[${LECTO_TR_ATTR}="1"][data-loading="1"] {
  display: block !important;
  position: relative;
  font-size: calc(var(--lecto-font-size) * var(--lecto-tr-scale)) !important;
  line-height: 1.68 !important;
  color: var(--lecto-tr) !important;
  margin: 0.32em 0 1.05em 0 !important;
  padding: 6px 11px !important;
  border-radius: 6px;
  background: var(--lecto-subtle);
  cursor: pointer;
  transition: background 0.16s ease, border-color 0.16s ease;
}

html[data-lecto-mode="mask"]:not([data-lecto-mask-all="1"]) lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"]:not([data-revealed="1"]) .lecto-tr-inner {
  display: block;
  filter: blur(5.5px);
  opacity: 0.56;
  transition: filter 0.16s ease, opacity 0.16s ease;
}

html[data-lecto-mode="mask"]:not([data-lecto-mask-all="1"]) lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"]:not([data-revealed="1"]):hover .lecto-tr-inner {
  filter: blur(4px);
  opacity: 0.72;
}

html[data-lecto-mode="mask"]:not([data-lecto-mask-all="1"]) lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"]:not([data-revealed="1"])::after {
  content: "轻点揭晓译文";
  position: absolute;
  right: 9px;
  top: 50%;
  transform: translateY(-50%);
  font-family: "Inter", -apple-system, "PingFang SC", sans-serif;
  font-size: 11px;
  line-height: 1.3;
  color: var(--lecto-muted);
  background: var(--lecto-surface);
  border: 1px solid var(--lecto-border);
  border-radius: 99px;
  padding: 2px 7px;
  opacity: 0.9;
  pointer-events: none;
}

html[data-lecto-mode="mask"] lecto-tr[${LECTO_TR_ATTR}="1"][data-revealed="1"],
html[data-lecto-mode="mask"][data-lecto-mask-all="1"] lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"] {
  background: transparent;
  padding: 0 0 0 11px !important;
  border-radius: 0;
  border-left: 2px solid var(--lecto-accent) !important;
}

html[data-lecto-mode="mask"] lecto-tr[${LECTO_TR_ATTR}="1"][data-revealed="1"] .lecto-tr-inner,
html[data-lecto-mode="mask"][data-lecto-mask-all="1"] lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"] .lecto-tr-inner {
  filter: none;
  opacity: 1;
}

/* Mode 4: translated (hide original text cleanly, elevate translation to primary ink) */
html[data-lecto-mode="translated"] [${LECTO_BLOCK_ATTR}][data-lecto-mount="sibling"][data-lecto-has-tr="1"],
html[data-lecto-mode="translated"] [${LECTO_BLOCK_ATTR}][data-lecto-mount="sibling"][data-lecto-loading="1"] {
  display: none !important;
}

html[data-lecto-mode="translated"] [${LECTO_BLOCK_ATTR}][data-lecto-mount="child"][data-lecto-has-tr="1"],
html[data-lecto-mode="translated"] [${LECTO_BLOCK_ATTR}][data-lecto-mount="child"][data-lecto-loading="1"] {
  font-size: 0 !important;
  line-height: 0 !important;
  color: transparent !important;
}

html[data-lecto-mode="translated"] [${LECTO_BLOCK_ATTR}][data-lecto-mount="child"][data-lecto-has-tr="1"] > :not(lecto-tr),
html[data-lecto-mode="translated"] [${LECTO_BLOCK_ATTR}][data-lecto-mount="child"][data-lecto-loading="1"] > :not(lecto-tr) {
  display: none !important;
}

html[data-lecto-mode="translated"] lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"],
html[data-lecto-mode="translated"] lecto-tr[${LECTO_TR_ATTR}="1"][data-loading="1"] {
  display: block !important;
  font-size: var(--lecto-font-size) !important;
  line-height: var(--lecto-lh) !important;
  color: var(--lecto-ink) !important;
  opacity: 1 !important;
  margin: 0 0 0.9em 0 !important;
  padding: 0 !important;
  border-left: none !important;
  background: transparent !important;
}

html[data-lecto-mode="translated"] lecto-tr[${LECTO_TR_ATTR}="1"][data-lecto-tag="h1"] {
  font-size: calc(var(--lecto-font-size) * 1.5) !important;
  line-height: 1.3 !important;
  font-weight: 600 !important;
  margin: 0.8em 0 0.7em 0 !important;
}
html[data-lecto-mode="translated"] lecto-tr[${LECTO_TR_ATTR}="1"][data-lecto-tag="h2"] {
  font-size: calc(var(--lecto-font-size) * 1.3) !important;
  line-height: 1.35 !important;
  font-weight: 600 !important;
  margin: 0.7em 0 0.6em 0 !important;
}
html[data-lecto-mode="translated"] lecto-tr[${LECTO_TR_ATTR}="1"][data-lecto-tag="h3"],
html[data-lecto-mode="translated"] lecto-tr[${LECTO_TR_ATTR}="1"][data-lecto-tag="h4"] {
  font-size: calc(var(--lecto-font-size) * 1.15) !important;
  line-height: 1.4 !important;
  font-weight: 600 !important;
}

/* Shimmer loading skeleton for SSE streaming */
.lecto-tr-skeleton {
  display: none;
  flex-direction: column;
  gap: 7px;
  padding: 4px 0;
}
lecto-tr[${LECTO_TR_ATTR}="1"][data-loading="1"]:not([data-has-text="1"]) .lecto-tr-skeleton {
  display: flex;
}
.lecto-shimmer-bar {
  height: 11px;
  border-radius: 5px;
  background: linear-gradient(90deg, var(--lecto-subtle) 25%, var(--lecto-border) 50%, var(--lecto-subtle) 75%);
  background-size: 200% 100%;
  animation: lectoShimmer 1.4s infinite linear;
}
@keyframes lectoShimmer {
  0% { background-position: 200% 0; }
  100% { background-position: -200% 0; }
}
@keyframes lectoFadeIn {
  from { opacity: 0; transform: translateY(2px); }
  to { opacity: 1; transform: translateY(0); }
}
lecto-tr[${LECTO_TR_ATTR}="1"][data-just-arrived="1"] .lecto-tr-inner {
  animation: lectoFadeIn 180ms ease-out;
}
`;
}

export function setDocumentBilingualMode(doc: Document, mode: BilingualMode): void {
  doc.documentElement.setAttribute('data-lecto-mode', mode);
}

export function setDocumentMaskRevealAll(doc: Document, revealAll: boolean): void {
  doc.documentElement.setAttribute('data-lecto-mask-all', revealAll ? '1' : '0');
}

function createPlaceholderNode(doc: Document, blockIndex: number, tag: string): HTMLElement {
  const tr = doc.createElement('lecto-tr');
  tr.setAttribute(LECTO_TR_ATTR, '1');
  tr.setAttribute('data-block-index', String(blockIndex));
  tr.setAttribute('data-lecto-tag', tag);
  tr.setAttribute('data-revealed', '0');
  tr.setAttribute('data-has-text', '0');
  tr.setAttribute('data-loading', '0');

  const inner = doc.createElement('span');
  inner.className = 'lecto-tr-inner';
  tr.appendChild(inner);

  const skeleton = doc.createElement('span');
  skeleton.className = 'lecto-tr-skeleton';
  skeleton.setAttribute('aria-hidden', 'true');
  const bar1 = doc.createElement('span');
  bar1.className = 'lecto-shimmer-bar';
  bar1.style.width = '92%';
  const bar2 = doc.createElement('span');
  bar2.className = 'lecto-shimmer-bar';
  bar2.style.width = '66%';
  skeleton.appendChild(bar1);
  skeleton.appendChild(bar2);
  tr.appendChild(skeleton);

  return tr;
}

/**
 * Mounts non-destructive `<lecto-tr data-lecto-tr="1" data-block-index="...">` nodes
 * paired 1:1 with extracted blocks without mutating a single original text node.
 */
export function mountBilingualPlaceholders(
  doc: Document,
  blocks: ExtractedBlock[],
  onMaskToggle?: () => void,
): void {
  for (const blk of blocks) {
    const el = blk.element;
    const tag = (el.localName || el.tagName).toLowerCase();
    const mountMode = CHILD_MOUNT_TAGS.has(tag) ? 'child' : 'sibling';

    el.setAttribute(LECTO_BLOCK_ATTR, String(blk.blockIndex));
    el.setAttribute('data-lecto-mount', mountMode);

    const existing = doc.querySelector(
      `lecto-tr[${LECTO_TR_ATTR}="1"][data-block-index="${blk.blockIndex}"]`,
    );
    if (existing) continue;

    const tr = createPlaceholderNode(doc, blk.blockIndex, tag);
    if (mountMode === 'child') {
      el.appendChild(tr);
    } else {
      el.insertAdjacentElement('afterend', tr);
    }
  }

  if (!boundMaskDocs.has(doc)) {
    boundMaskDocs.add(doc);
    doc.addEventListener(
      'click',
      (e) => {
        const target = e.target as Element | null;
        const tr = target?.closest?.(`lecto-tr[${LECTO_TR_ATTR}="1"]`) as HTMLElement | null;
        if (!tr) return;
        const mode = doc.documentElement.getAttribute('data-lecto-mode');
        if (mode !== 'mask') return;
        if (tr.getAttribute('data-has-text') !== '1') return;

        e.preventDefault();
        e.stopPropagation();

        // If global reveal is on, clicking a block still toggles its individual state cleanly
        const cur = tr.getAttribute('data-revealed') === '1';
        tr.setAttribute('data-revealed', cur ? '0' : '1');
        onMaskToggle?.();
      },
      true,
    );
  }
}

export function setChapterSkeletonLoading(
  doc: Document,
  blocks: ExtractedBlock[],
  loading: boolean,
): void {
  for (const blk of blocks) {
    const tr = doc.querySelector(
      `lecto-tr[${LECTO_TR_ATTR}="1"][data-block-index="${blk.blockIndex}"]`,
    );
    if (!tr) continue;
    const hasText = tr.getAttribute('data-has-text') === '1';
    const showLoading = loading && !hasText;
    tr.setAttribute('data-loading', showLoading ? '1' : '0');
    blk.element.setAttribute('data-lecto-loading', showLoading ? '1' : '0');
  }
}

export function clearChapterTranslationsInDoc(doc: Document, blocks: ExtractedBlock[]): void {
  for (const blk of blocks) {
    blk.element.setAttribute('data-lecto-has-tr', '0');
    blk.element.setAttribute('data-lecto-loading', '0');
    const tr = doc.querySelector(
      `lecto-tr[${LECTO_TR_ATTR}="1"][data-block-index="${blk.blockIndex}"]`,
    );
    if (!tr) continue;
    const inner = tr.querySelector('.lecto-tr-inner');
    if (inner) inner.textContent = '';
    tr.setAttribute('data-has-text', '0');
    tr.setAttribute('data-loading', '0');
    tr.setAttribute('data-revealed', '0');
    tr.removeAttribute('data-just-arrived');
  }
}

export function applyTranslationsToDocument(
  doc: Document,
  blocks: ExtractedBlock[],
  translated: TranslatedBlockInput[],
  animate = true,
): number {
  const matched = matchTranslatedBlocks(blocks, translated);
  let appliedCount = 0;

  for (const [blockIndex, tb] of matched.entries()) {
    const blk = blocks[blockIndex];
    const tr = doc.querySelector(
      `lecto-tr[${LECTO_TR_ATTR}="1"][data-block-index="${blockIndex}"]`,
    );
    if (!blk || !tr) continue;

    const inner = tr.querySelector('.lecto-tr-inner');
    const text = tb.translated_text ?? '';
    if (!text.trim()) continue;

    const alreadyHadText = tr.getAttribute('data-has-text') === '1';
    const prevText = inner?.textContent ?? '';
    if (alreadyHadText && prevText === text) {
      appliedCount += 1;
      continue;
    }

    if (inner) {
      inner.textContent = text;
    } else {
      tr.textContent = text;
    }
    tr.setAttribute('data-has-text', '1');
    tr.setAttribute('data-loading', '0');
    blk.element.setAttribute('data-lecto-has-tr', '1');
    blk.element.setAttribute('data-lecto-loading', '0');

    if (animate && !alreadyHadText) {
      tr.setAttribute('data-just-arrived', '1');
    }
    appliedCount += 1;
  }

  return appliedCount;
}

import DOMPurify from 'dompurify';
import type { BookManifestDto, ChapterContentDto, TranslatedBlockDto } from '@/lib/api/client';
import {
  extractSelectionContext, findContainingBlockElement, isInsideTranslation,
  LECTO_BLOCK_ATTR, LECTO_TR_ATTR, LECTO_UI_ATTR,
  parseBlockIndexFromAnchor, resolveAnchorToRange, serializeRangeAnchor,
} from './anchors';
import { HIGHLIGHT_COLOR_KEYS, HIGHLIGHT_COLORS } from './themes';
import {
  normalizeRelHref, type BilingualMode, type FootnoteClickEvent, type HighlightColor,
  type ImageClickEvent, type ReaderHighlight, type ReaderLocator, type ReaderMargin,
  type TextSelectionEvent, type ViewportRect,
} from './types';

export const MARGIN_MAX_WIDTH: Record<ReaderMargin, string> = { narrow: '740px', medium: '640px', wide: '560px' };

const SANITIZE_CONFIG = {
  USE_PROFILES: { html: true, svg: true, mathMl: true },
  FORBID_TAGS: ['style', 'form', 'input', 'button', 'textarea', 'select', 'option'],
  FORBID_ATTR: ['style'],
  ADD_ATTR: ['target'],
};

/** Sanitizes server-rendered bilingual EPUB HTML/SVG/MathML via DOMPurify's built-in profiles. */
export const sanitizeChapterHtml = (html: string): string => DOMPurify.sanitize(html, SANITIZE_CONFIG);

export interface ChapterDomIndex { blocks: Map<number, HTMLElement>; unitPrefix: number[]; totalUnits: number }
export interface BlockSnapshot { el: HTMLElement; topOffset: number }
export interface ActiveHighlightEntry { id: string; range: Range }
export interface NavScrollTarget { fragment?: string | null; anchor?: string | null; progression?: number; highlight?: ReaderHighlight | null }

const EMPTY_RECT: ViewportRect = { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
const hasHighlightApi = () => typeof CSS !== 'undefined' && 'highlights' in CSS && typeof Highlight !== 'undefined';
const mkEl = <K extends keyof HTMLElementTagNameMap>(tag: K, props: Partial<HTMLElementTagNameMap[K]>) =>
  Object.assign(document.createElement(tag), props);

/** Visual wrapper representing a block: `.lecto-pair`, `.lecto-child-pair`, or table cell. */
export const pairHost = (el: HTMLElement): HTMLElement => el.closest<HTMLElement>('[data-lecto-pair], [data-lecto-mount="cell"]') ?? el;
export const toViewportRect = (r: DOMRect): ViewportRect => ({ left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height });
const rangeRect = (range: Range): ViewportRect => (typeof range.getBoundingClientRect === 'function' ? toViewportRect(range.getBoundingClientRect()) : EMPTY_RECT);
export const countRenderedTranslations = (articleEl: HTMLElement): number => articleEl.querySelectorAll(`.lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"]`).length;

const blockForHighlight = (blocks: Map<number, HTMLElement>, hl: ReaderHighlight) => {
  const idx = hl.block_index ?? parseBlockIndexFromAnchor(hl.anchor);
  return idx !== null ? blocks.get(idx) : undefined;
};

export function buildSpineIndex(manifest: BookManifestDto | undefined) {
  const byHref = new Map<string, number>();
  const prefixWeights: number[] = [];
  let running = 0;
  manifest?.spine.forEach((item, i) => {
    byHref.set(normalizeRelHref(item.href), i);
    prefixWeights.push(running);
    running += item.weight;
  });
  const resolveHref = (raw: string | null | undefined): string | null => {
    if (!raw || !manifest) return null;
    const norm = normalizeRelHref(raw);
    const direct = byHref.get(norm);
    if (direct !== undefined) return manifest.spine[direct].href;
    return manifest.spine.find((s) => {
      const sn = normalizeRelHref(s.href);
      return sn.endsWith(`/${norm}`) || norm.endsWith(`/${sn}`);
    })?.href ?? null;
  };
  return { prefixWeights, resolveHref };
}

export function indexChapterDom(articleEl: HTMLElement, chapterBlocks: { block_index: number; unit_count: number }[]): ChapterDomIndex {
  const blocks = new Map<number, HTMLElement>();
  for (const el of articleEl.querySelectorAll<HTMLElement>(`[${LECTO_BLOCK_ATTR}]`)) {
    const idx = Number.parseInt(el.getAttribute(LECTO_BLOCK_ATTR) ?? '', 10);
    if (!Number.isNaN(idx)) blocks.set(idx, el);
  }
  const unitPrefix: number[] = [];
  let totalUnits = 0;
  for (const b of chapterBlocks) {
    totalUnits += b.unit_count;
    unitPrefix[b.block_index] = totalUnits;
  }
  return { blocks, unitPrefix, totalUnits };
}

/** Patches live translation blocks into server-wrapped `.lecto-tr` slots with source-hash verification. */
export function applyTranslationsToDom(articleEl: HTMLElement, blocks: Map<number, HTMLElement>, items: TranslatedBlockDto[], animate: boolean): boolean {
  const byIdx = new Map(items.map((b) => [b.block_index, b]));
  let changed = false;
  for (const tr of articleEl.querySelectorAll<HTMLElement>(`.lecto-tr[${LECTO_TR_ATTR}="1"]`)) {
    const idx = Number.parseInt(tr.getAttribute('data-block-index') ?? '', 10);
    const item = byIdx.get(idx);
    const text = item?.translated_text.trim();
    if (!item || !text || item.source_hash !== blocks.get(idx)?.getAttribute('data-lecto-hash')) continue;
    const hadText = tr.getAttribute('data-has-text') === '1';
    if (hadText && tr.textContent === text) continue;
    tr.textContent = text;
    tr.setAttribute('data-has-text', '1');
    if (animate && !hadText) tr.setAttribute('data-just-arrived', '1');
    tr.closest('[data-lecto-has-tr]')?.setAttribute('data-lecto-has-tr', '1');
    changed = true;
  }
  return changed;
}

export function captureVisibleBlockSnapshot(scrollerEl: HTMLElement, blocks: Map<number, HTMLElement>): BlockSnapshot | null {
  const vpTop = scrollerEl.getBoundingClientRect().top + 56;
  for (const el of blocks.values()) {
    const rect = el.getBoundingClientRect();
    const host = pairHost(el);
    if ((rect.height === 0 && rect.width === 0 ? host.getBoundingClientRect() : rect).bottom >= vpTop) {
      return { el: host, topOffset: host.getBoundingClientRect().top };
    }
  }
  return null;
}

export function restoreVisibleBlockSnapshot(scrollerEl: HTMLElement, snap: BlockSnapshot | null): void {
  if (!snap?.el.isConnected) return;
  const delta = snap.el.getBoundingClientRect().top - snap.topOffset;
  if (Math.abs(delta) > 0.5) scrollerEl.scrollTop += delta;
}

export function scrollToProgression(scrollerEl: HTMLElement, progression: number): void {
  const clamped = Math.max(0, Math.min(1, progression));
  scrollerEl.scrollTop = Math.round(clamped * Math.max(0, scrollerEl.scrollHeight - scrollerEl.clientHeight));
}

export function scrollToNavTarget(scrollerEl: HTMLElement, articleEl: HTMLElement, blocks: Map<number, HTMLElement>, nav?: NavScrollTarget | null): void {
  const scRect = scrollerEl.getBoundingClientRect();
  const toRange = (r: Range) => {
    const box = rangeRect(r);
    if (box.width || box.height) scrollerEl.scrollTop += box.top - scRect.top - scRect.height * 0.32;
  };
  const toEl = (el: HTMLElement) => { scrollerEl.scrollTop += el.getBoundingClientRect().top - scRect.top - 72; };
  const toAnchor = (anchor: string) => {
    const r = resolveAnchorToRange(articleEl, anchor);
    if (r) return toRange(r);
    const idx = parseBlockIndexFromAnchor(anchor);
    const el = idx !== null ? blocks.get(idx) : undefined;
    if (el) toEl(pairHost(el));
  };

  if (nav?.highlight) {
    const hl = nav.highlight;
    const r = resolveAnchorToRange(articleEl, hl.anchor, {
      quotedText: hl.quoted_text, prefixContext: hl.prefix_context, suffixContext: hl.suffix_context, blockIndex: hl.block_index,
    });
    if (r) toRange(r);
    else toAnchor(hl.anchor);
  } else if (nav?.fragment) {
    const el = articleEl.querySelector<HTMLElement>(`[id="${CSS.escape(nav.fragment)}"]`) ?? document.getElementById(nav.fragment);
    if (el) toEl(el);
  } else if (nav?.anchor) {
    toAnchor(nav.anchor);
  } else if (nav?.progression && nav.progression > 0) {
    scrollToProgression(scrollerEl, nav.progression);
  } else {
    scrollerEl.scrollTop = 0;
  }
}

export function computeLocator(
  scrollerEl: HTMLElement, articleEl: HTMLElement, chapter: ChapterContentDto,
  manifest: BookManifestDto, spinePrefixWeights: number[], domIndex: ChapterDomIndex,
): ReaderLocator {
  const scRect = scrollerEl.getBoundingClientRect();
  const maxScroll = Math.max(0, scrollerEl.scrollHeight - scrollerEl.clientHeight);
  const progression = maxScroll <= 4 ? 1 : Math.max(0, Math.min(1, scrollerEl.scrollTop / maxScroll));
  const curWeight = Math.max(1, manifest.spine[chapter.section_index]?.weight ?? 1);
  const totalProgression = Math.max(0, Math.min(1, ((spinePrefixWeights[chapter.section_index] ?? 0) + curWeight * progression) / Math.max(1, manifest.total_weight)));

  let firstVisibleIdx: number | null = null;
  let lastVisibleIdx = -1;
  for (const [idx, el] of domIndex.blocks.entries()) {
    const r = pairHost(el).getBoundingClientRect();
    if (firstVisibleIdx === null && r.height > 0 && r.bottom >= scRect.top + 60) firstVisibleIdx = idx;
    if (r.top <= scRect.bottom) lastVisibleIdx = idx;
    else if (firstVisibleIdx !== null) break;
  }

  let printPage: string | null = null;
  for (const m of articleEl.querySelectorAll<HTMLElement>('[data-lecto-pagebreak]')) {
    const label = m.getAttribute('data-lecto-pagebreak')?.trim();
    if (!label) continue;
    if (m.getBoundingClientRect().top <= scRect.bottom - 24) printPage = label;
    else break;
  }

  const totalUnits = domIndex.totalUnits;
  const readUnits = progression >= 0.99 ? totalUnits : (domIndex.unitPrefix[lastVisibleIdx] ?? Math.round(progression * totalUnits));
  const remaining = totalUnits > 0 ? Math.max(0, totalUnits - readUnits) : 0;
  return {
    anchor: firstVisibleIdx !== null ? `b:${firstVisibleIdx}` : '',
    spineHref: normalizeRelHref(chapter.spine_href),
    chapterTitle: chapter.title,
    sectionIndex: chapter.section_index,
    sectionCount: chapter.section_count,
    progression,
    totalProgression,
    printPage,
    printPageTotal: manifest.print_page_total ?? null,
    chapterTotalCount: totalUnits,
    chapterCountUnit: chapter.unit,
    chapterMinutesLeft: totalUnits === 0 ? null : remaining === 0 ? 0 : Math.max(1, Math.ceil(remaining / (chapter.unit === '字' ? 380 : 220))),
  };
}

export function clearNativeHighlights(): void {
  if (!hasHighlightApi()) return;
  for (const c of HIGHLIGHT_COLOR_KEYS) CSS.highlights.delete(`lecto-hl-${c}`);
  CSS.highlights.delete('lecto-hl-noted');
  CSS.highlights.delete('lecto-hl-flash');
}

export function renderChapterHighlights(
  articleEl: HTMLElement, spineHref: string, highlights: ReaderHighlight[], bilingualMode: BilingualMode,
  blocks: Map<number, HTMLElement>, flashingId: string | null,
  onHighlightClick: (evt: { highlightId: string; rect: ViewportRect }) => void,
): ActiveHighlightEntry[] {
  const entries: ActiveHighlightEntry[] = [];
  clearNativeHighlights();
  articleEl.querySelectorAll(`.lecto-inline-notes[${LECTO_UI_ATTR}="1"]`).forEach((n) => n.remove());

  const byColor = new Map<HighlightColor, Range[]>();
  const noted: Range[] = [];
  const notesByHost = new Map<HTMLElement, ReaderHighlight[]>();
  const push = <K, V>(map: Map<K, V[]>, key: K, val: V) => {
    const list = map.get(key);
    if (list) list.push(val);
    else map.set(key, [val]);
  };

  for (const hl of highlights) {
    if (normalizeRelHref(hl.spine_href) !== spineHref) continue;
    const range = bilingualMode === 'translated' ? null : resolveAnchorToRange(articleEl, hl.anchor, {
      quotedText: hl.quoted_text, prefixContext: hl.prefix_context, suffixContext: hl.suffix_context, blockIndex: hl.block_index,
    });
    const note = hl.note?.trim();
    if (range && !range.collapsed) {
      entries.push({ id: hl.id, range });
      if (hl.id === flashingId && hasHighlightApi()) CSS.highlights.set('lecto-hl-flash', new Highlight(range));
      push(byColor, hl.color, range);
      if (note) noted.push(range);
    }
    if (note) {
      const blkEl = blockForHighlight(blocks, hl) ?? (range ? findContainingBlockElement(range.startContainer) : null);
      if (blkEl) push(notesByHost, pairHost(blkEl), hl);
    }
  }

  if (hasHighlightApi()) {
    for (const [c, ranges] of byColor) CSS.highlights.set(`lecto-hl-${c}`, new Highlight(...ranges));
    if (noted.length) CSS.highlights.set('lecto-hl-noted', new Highlight(...noted));
  }

  for (const [host, items] of notesByHost) {
    const box = mkEl('div', { className: 'lecto-inline-notes' });
    box.setAttribute(LECTO_UI_ATTR, '1');
    for (const hl of items) {
      const btn = mkEl('button', { type: 'button', className: 'lecto-inline-note-item', title: '点击编辑批注' });
      btn.style.setProperty('--r-note-bar', HIGHLIGHT_COLORS[hl.color].bar);
      btn.append(
        mkEl('span', { className: 'lecto-inline-note-tag', textContent: '笔记' }),
        mkEl('span', { className: 'lecto-inline-note-text', textContent: (hl.note ?? '').trim() }),
      );
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        onHighlightClick({ highlightId: hl.id, rect: toViewportRect(btn.getBoundingClientRect()) });
      });
      box.appendChild(btn);
    }
    host.appendChild(box);
  }
  return entries;
}

export function computeHighlightRatios(
  scrollerEl: HTMLElement, spineHref: string, highlights: ReaderHighlight[],
  entries: ActiveHighlightEntry[], blocks: Map<number, HTMLElement>,
): Array<{ id: string; ratio: number }> {
  const scRect = scrollerEl.getBoundingClientRect();
  const maxScroll = Math.max(0, scrollerEl.scrollHeight - scrollerEl.clientHeight);
  const totalH = Math.max(1, scrollerEl.scrollHeight);
  const out: Array<{ id: string; ratio: number }> = [];
  const push = (id: string, r: ViewportRect) => {
    if (!r.height && !r.width) return;
    const docY = r.top - scRect.top + scrollerEl.scrollTop;
    const target = Math.max(0, Math.min(maxScroll, docY - scRect.height * 0.32));
    out.push({ id, ratio: maxScroll > 4 ? target / maxScroll : Math.max(0, Math.min(1, docY / totalH)) });
  };
  const seen = new Set<string>();
  for (const e of entries) {
    push(e.id, rangeRect(e.range));
    seen.add(e.id);
  }
  for (const hl of highlights) {
    if (seen.has(hl.id) || normalizeRelHref(hl.spine_href) !== spineHref) continue;
    const blkEl = blockForHighlight(blocks, hl);
    if (blkEl) push(hl.id, toViewportRect(pairHost(blkEl).getBoundingClientRect()));
  }
  return out;
}

export function readArticleSelection(articleEl: HTMLElement, spineHref: string, chapterTitle: string, lastKey: string): { key: string; event: TextSelectionEvent } | null {
  const sel = window.getSelection();
  if (!sel || !sel.rangeCount || sel.isCollapsed) return null;
  const range = sel.getRangeAt(0);
  if (!articleEl.contains(range.startContainer) || !articleEl.contains(range.endContainer)) return null;
  if (isInsideTranslation(range.startContainer) || isInsideTranslation(range.endContainer)) return null;
  const raw = range.toString().trim();
  if (!raw) return null;
  const { anchor, blockIndex } = serializeRangeAnchor(articleEl, range);
  const ctx = extractSelectionContext(articleEl, range);
  const quotedText = ctx.quotedText || raw;
  const key = `${anchor}|${quotedText}`;
  if (key === lastKey) return null;
  return { key, event: { ...ctx, spineHref, chapterTitle, anchor, blockIndex, quotedText, rect: rangeRect(range) } };
}

/** Unified delegated click dispatcher for footnotes, internal links, images, highlights, mist veil & canvas taps. */
export function dispatchArticleClick(
  e: { target: EventTarget | null; clientX: number; clientY: number; preventDefault: () => void; stopPropagation: () => void },
  ctx: {
    articleEl: HTMLElement; footnotes: Record<string, string>; entries: ActiveHighlightEntry[];
    pointerDownPos: { x: number; y: number } | null; isTouch: boolean; veilActive: boolean;
    onFootnoteClick: (evt: FootnoteClickEvent) => void; onInternalLink: (href: string) => void;
    onImageClick: (evt: ImageClickEvent) => void; onHighlightClick: (evt: { highlightId: string; rect: ViewportRect }) => void;
    onTapZone: (info: { toggledVeil: boolean }) => void;
  },
): void {
  const target = e.target as HTMLElement | null;
  if (!target) return;
  if (ctx.pointerDownPos && (Math.abs(e.clientX - ctx.pointerDownPos.x) > 8 || Math.abs(e.clientY - ctx.pointerDownPos.y) > 8)) return;
  const sel = window.getSelection();
  if (sel && !sel.isCollapsed && sel.toString().trim().length > 0) return;

  const noteRef = target.closest<HTMLAnchorElement>('a[data-lecto-noteref]');
  if (noteRef) {
    e.preventDefault();
    e.stopPropagation();
    const id = noteRef.getAttribute('data-lecto-noteref') ?? '';
    const html = ctx.footnotes[id] || (id && ctx.articleEl.querySelector(`[id="${CSS.escape(id)}"]`)?.innerHTML);
    if (html) return ctx.onFootnoteClick({ id, html, rect: toViewportRect(noteRef.getBoundingClientRect()) });
  }

  const internalLink = target.closest<HTMLAnchorElement>('a[data-lecto-href]');
  if (internalLink) {
    e.preventDefault();
    e.stopPropagation();
    const href = internalLink.getAttribute('data-lecto-href');
    if (href) ctx.onInternalLink(href);
    return;
  }

  if (target.closest('a[href], button')) return;

  const img = target.closest<HTMLImageElement>('img');
  if (img?.src) {
    e.stopPropagation();
    return ctx.onImageClick({ src: img.src, alt: img.alt || '' });
  }

  const pad = ctx.isTouch ? 8 : 3;
  for (const entry of ctx.entries) {
    const rects = typeof entry.range.getClientRects === 'function' ? Array.from(entry.range.getClientRects()) : [];
    for (const r of rects) {
      if (r.width > 0 && r.height > 0 && e.clientX >= r.left - pad && e.clientX <= r.right + pad && e.clientY >= r.top - pad && e.clientY <= r.bottom + pad) {
        e.stopPropagation();
        return ctx.onHighlightClick({ highlightId: entry.id, rect: rangeRect(entry.range) });
      }
    }
  }

  let toggledVeil = false;
  if (ctx.veilActive && target.closest(`.lecto-tr[${LECTO_TR_ATTR}="1"][data-has-text="1"]`)) {
    const pair = target.closest<HTMLElement>('.lecto-pair, .lecto-child-pair, [data-lecto-mount="cell"]');
    if (pair) {
      pair.setAttribute('data-unveiled', pair.getAttribute('data-unveiled') === '1' ? '0' : '1');
      toggledVeil = true;
    }
  }
  ctx.onTapZone({ toggledVeil });
}

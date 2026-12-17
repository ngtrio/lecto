import { api, type BookManifestDto, type ChapterContentDto, type ManifestSpineItemDto, type TranslatedBlockDto } from '@/lib/api/client';
import {
  extractSelectionContext,
  findContainingBlockElement,
  isInsideTranslation,
  LECTO_BLOCK_ATTR,
  LECTO_TR_ATTR,
  LECTO_UI_ATTR,
  parseBlockIndexFromAnchor,
  resolveAnchorToRange,
  serializeRangeAnchor,
} from './anchors';
import { HIGHLIGHT_COLOR_KEYS, HIGHLIGHT_COLORS, readerThemeVars } from './themes';
import {
  normalizeRelHref,
  type BilingualMode,
  type HighlightColor,
  type ReaderCallbacks,
  type ReaderHighlight,
  type ReaderMargin,
  type TocItem,
  type TypographyPrefs,
  type ViewportRect,
} from './types';
import './reader.css';

const CHILD_PAIR_TAGS = new Set(['li', 'dt', 'dd', 'figcaption']);
const CELL_TAGS = new Set(['td', 'th']);
const MAX_CACHED_CHAPTERS = 6;
const MARGIN_MAX_WIDTH: Record<ReaderMargin, string> = { narrow: '740px', medium: '640px', wide: '560px' };
/** Theme vars that `::highlight()` rules need to resolve from `:root`. */
const ROOT_MIRRORED_VAR = /^--r-(hl-|accent$|accent-soft$)/;

const hasHighlightApi = () =>
  typeof CSS !== 'undefined' && 'highlights' in CSS && typeof Highlight !== 'undefined';

function toViewportRect(rect: DOMRect): ViewportRect {
  return {
    left: rect.left,
    top: rect.top,
    right: rect.right,
    bottom: rect.bottom,
    width: rect.width,
    height: rect.height,
  };
}

function pushTo<K, V>(map: Map<K, V[]>, key: K, value: V): void {
  const list = map.get(key);
  if (list) list.push(value);
  else map.set(key, [value]);
}

/** The element that visually represents a block: its bilingual pair wrapper when mounted. */
function pairHost(el: HTMLElement): HTMLElement {
  return el.closest<HTMLElement>('[data-lecto-pair]') ?? el;
}

export interface InitialOpenTarget {
  spineHref?: string | null;
  anchor?: string | null;
  progression?: number;
}

export interface ReadingAssists {
  veil: boolean;
  spotlight: boolean;
  showInlineNotes: boolean;
}

export interface ReaderInitOptions {
  typography: TypographyPrefs;
  assists: ReadingAssists;
  mode: BilingualMode;
}

interface ActiveHighlightEntry {
  id: string;
  range: Range;
}

/**
 * Self-built scroll-first DOM EPUB reader engine.
 * - Consumes server-sanitized chapters via `/manifest`, `/chapters/content`, `/assets/*`.
 * - Zero iframe, zero EPUB CFI, single-source `data-lecto-block` alignment.
 * - Supports interlinear scroll & desktop side-by-side parallel bilingual layouts,
 *   paged-scroll stepping, CSS Custom Highlight API, footnotes & image lightbox.
 */
export class LectoReaderEngine {
  private container: HTMLElement;
  private callbacks: ReaderCallbacks;
  private destroyed = false;

  private rootEl: HTMLDivElement;
  private scrollerEl: HTMLDivElement;
  private stageEl: HTMLDivElement;
  private headerSlotEl: HTMLDivElement;
  private articleEl: HTMLElement;
  private footerSlotEl: HTMLDivElement;

  private bookId = '';
  private manifest: BookManifestDto | null = null;
  private spineIndexByHref = new Map<string, number>();
  private spinePrefixWeights: number[] = [];
  private chapterCache = new Map<string, ChapterContentDto>();

  private activeChapter: ChapterContentDto | null = null;
  private activeSpineHref = '';
  private activeBlockElements = new Map<number, HTMLElement>();
  private activeBlockUnitPrefix: number[] = [];
  private activeChapterUnits = 0;

  private typography: TypographyPrefs;
  private bilingualMode: BilingualMode;
  private assists: ReadingAssists;
  private chapterTranslations = new Map<string, Map<number, TranslatedBlockDto>>();
  private highlights: ReaderHighlight[] = [];
  private activeHighlightEntries: ActiveHighlightEntry[] = [];
  private flashingHighlightId: string | null = null;
  private flashTimer: number | null = null;

  private loadSeq = 0;
  private scrollRaf: number | null = null;
  private selectionTimer: number | null = null;
  private prefetchTimer: number | null = null;
  private lastSelectionKey = '';
  private pointerDownPos: { x: number; y: number } | null = null;
  private lastPointerType = 'mouse';
  private lastScrollTop = 0;

  constructor(container: HTMLElement, init: ReaderInitOptions, callbacks: ReaderCallbacks) {
    this.container = container;
    this.callbacks = callbacks;
    this.typography = init.typography;
    this.assists = init.assists;
    this.bilingualMode = init.mode;

    const div = (className: string) => {
      const el = document.createElement('div');
      el.className = className;
      return el;
    };
    this.rootEl = div('lecto-reader-root');
    this.scrollerEl = div('lecto-reader-scroller');
    this.stageEl = div('lecto-reader-stage');
    this.headerSlotEl = div('lecto-chapter-header-slot');
    this.articleEl = document.createElement('article');
    this.articleEl.className = 'lecto-reader-article';
    this.footerSlotEl = div('lecto-chapter-footer-slot');

    this.stageEl.append(this.headerSlotEl, this.articleEl, this.footerSlotEl);
    this.scrollerEl.appendChild(this.stageEl);
    this.rootEl.appendChild(this.scrollerEl);
    this.container.replaceChildren(this.rootEl);

    this.bindEvents();
    this.applyTypographyStyles();
    this.syncRootAttributes();
  }

  getHeaderSlot(): HTMLDivElement {
    return this.headerSlotEl;
  }

  getFooterSlot(): HTMLDivElement {
    return this.footerSlotEl;
  }

  setReadingAssists(assists: ReadingAssists): void {
    if (this.destroyed) return;
    this.assists = assists;
    this.syncRootAttributes();
  }

  scrollToChapterRatio(ratio: number): void {
    if (this.destroyed || !this.activeChapter) return;
    this.scrollToProgression(ratio);
    this.emitRelocate();
  }

  /** Computes exact [0..1] scroll-target ratios on the active chapter for Vernier ruler highlight markers. */
  getChapterHighlightPositions(): Array<{ id: string; ratio: number }> {
    if (this.destroyed || !this.activeChapter) return [];
    const sc = this.scrollerEl;
    const scRect = sc.getBoundingClientRect();
    const maxScroll = Math.max(0, sc.scrollHeight - sc.clientHeight);
    const totalH = Math.max(1, sc.scrollHeight);

    const out: Array<{ id: string; ratio: number }> = [];
    const push = (id: string, r: DOMRect) => {
      if (r.height === 0 && r.width === 0) return;
      const docY = r.top - scRect.top + sc.scrollTop;
      const targetScroll = Math.max(0, Math.min(maxScroll, docY - scRect.height * 0.32));
      out.push({ id, ratio: maxScroll > 4 ? targetScroll / maxScroll : Math.max(0, Math.min(1, docY / totalH)) });
    };

    const seen = new Set<string>();
    for (const entry of this.activeHighlightEntries) {
      push(entry.id, entry.range.getBoundingClientRect());
      seen.add(entry.id);
    }

    // Highlights without a rendered range (e.g. translated-only mode) are placed at their block
    for (const hl of this.highlights) {
      if (seen.has(hl.id) || normalizeRelHref(hl.spine_href) !== this.activeSpineHref) continue;
      const blkIdx = hl.block_index ?? parseBlockIndexFromAnchor(hl.anchor);
      const blkEl = blkIdx === null ? undefined : this.activeBlockElements.get(blkIdx);
      if (blkEl) push(hl.id, pairHost(blkEl).getBoundingClientRect());
    }

    return out;
  }

  async open(bookId: string, initialTarget: InitialOpenTarget): Promise<{ toc: TocItem[]; spine: ManifestSpineItemDto[] }> {
    this.bookId = bookId;
    const manifest = await api.getBookManifest(bookId);
    if (this.destroyed) return { toc: [], spine: [] };
    this.manifest = manifest;

    this.spineIndexByHref.clear();
    this.spinePrefixWeights = [];
    let runningWeight = 0;
    manifest.spine.forEach((item, i) => {
      this.spineIndexByHref.set(normalizeRelHref(item.href), i);
      this.spinePrefixWeights.push(runningWeight);
      runningWeight += item.weight;
    });

    if (manifest.spine.length === 0) {
      throw new Error('该电子书没有可阅读章节');
    }

    const [baseHref, hash] = (initialTarget.spineHref?.trim() || '').split('#');
    await this.loadChapter(this.resolveSpineHref(baseHref) ?? manifest.spine[0].href, {
      fragment: hash || null,
      anchor: initialTarget.anchor || null,
      progression: initialTarget.progression ?? 0,
    });

    return { toc: manifest.toc, spine: manifest.spine };
  }

  setTypography(prefs: TypographyPrefs): void {
    if (this.destroyed) return;
    const prev = this.typography;
    this.typography = prefs;
    const layoutChanged =
      prev.layout !== prefs.layout ||
      prev.fontSize !== prefs.fontSize ||
      prev.lineHeight !== prefs.lineHeight ||
      prev.margin !== prefs.margin ||
      prev.font !== prefs.font;

    const snap = layoutChanged ? this.captureVisibleBlockSnapshot() : null;
    this.applyTypographyStyles();
    this.syncRootAttributes();
    if (snap) this.restoreVisibleBlockSnapshot(snap);
    this.emitRelocate();
  }

  setBilingualMode(mode: BilingualMode): void {
    if (this.destroyed || this.bilingualMode === mode) return;
    const snap = this.captureVisibleBlockSnapshot();
    this.bilingualMode = mode;
    this.syncRootAttributes();
    if (snap) this.restoreVisibleBlockSnapshot(snap);
    this.renderHighlightsForActiveChapter();
    this.emitRelocate();
  }

  applyChapterTranslations(spineHref: string, blocks: TranslatedBlockDto[]): void {
    if (this.destroyed) return;
    const normHref = normalizeRelHref(spineHref);
    let map = this.chapterTranslations.get(normHref);
    if (!map) {
      map = new Map();
      this.chapterTranslations.set(normHref, map);
    }
    for (const blk of blocks) map.set(blk.block_index, blk);

    if (normHref === this.activeSpineHref) {
      const snap = this.captureVisibleBlockSnapshot();
      this.applyTranslationsToDom(map, true);
      if (snap) this.restoreVisibleBlockSnapshot(snap);
    }
  }

  setHighlights(highlights: ReaderHighlight[]): void {
    this.highlights = highlights;
    if (!this.destroyed && this.activeChapter) this.renderHighlightsForActiveChapter();
  }

  /** Paged scroll forward (~88% viewport height); seamlessly advances to next chapter at bottom. */
  async next(): Promise<void> {
    if (this.destroyed || !this.activeChapter) return;
    const sc = this.scrollerEl;
    if (sc.scrollHeight - sc.clientHeight - sc.scrollTop <= 16) {
      await this.nextChapter();
      return;
    }
    const step = Math.max(160, Math.round(sc.clientHeight * 0.88));
    sc.scrollTo({ top: Math.min(sc.scrollHeight - sc.clientHeight, sc.scrollTop + step), behavior: 'smooth' });
  }

  /** Paged scroll backward (~88% viewport height); seamlessly steps to bottom of previous chapter at top. */
  async prev(): Promise<void> {
    if (this.destroyed || !this.activeChapter) return;
    const sc = this.scrollerEl;
    if (sc.scrollTop <= 16) {
      await this.prevChapter(true);
      return;
    }
    const step = Math.max(160, Math.round(sc.clientHeight * 0.88));
    sc.scrollTo({ top: Math.max(0, sc.scrollTop - step), behavior: 'smooth' });
  }

  async nextChapter(): Promise<void> {
    if (this.destroyed || !this.activeChapter?.next_href) return;
    await this.loadChapter(this.activeChapter.next_href, { progression: 0 });
  }

  async prevChapter(landAtBottom = false): Promise<void> {
    if (this.destroyed || !this.activeChapter?.prev_href) return;
    await this.loadChapter(this.activeChapter.prev_href, { progression: landAtBottom ? 1 : 0 });
  }

  /** Navigates to a `chapter.xhtml#frag` href (TOC / internal links) or a saved reading position. */
  async goTo(target: string | { spineHref: string; anchor: string | null; progression: number }): Promise<void> {
    if (this.destroyed || !this.manifest) return;

    if (typeof target === 'object') {
      const resolved = this.resolveSpineHref(target.spineHref);
      if (!resolved) return;
      if (normalizeRelHref(resolved) === this.activeSpineHref) {
        if (target.anchor) this.scrollToAnchor(target.anchor);
        else this.scrollToProgression(target.progression);
        this.emitRelocate();
      } else {
        await this.loadChapter(resolved, { anchor: target.anchor, progression: target.progression });
      }
      return;
    }

    const [pathPart, hash] = target.trim().split('#');
    const resolved = this.resolveSpineHref(pathPart);
    if (!resolved) return;
    if (normalizeRelHref(resolved) === this.activeSpineHref) {
      if (hash) this.scrollToFragment(hash);
      else {
        this.scrollerEl.scrollTop = 0;
        this.syncScrollTracking();
      }
      this.emitRelocate();
    } else {
      await this.loadChapter(resolved, { fragment: hash || null, progression: 0 });
    }
  }

  async goToHighlight(hl: ReaderHighlight): Promise<void> {
    if (this.destroyed) return;
    const normHref = normalizeRelHref(hl.spine_href);
    if (normHref !== this.activeSpineHref) {
      const resolved = this.resolveSpineHref(normHref);
      if (!resolved) return;
      await this.loadChapter(resolved, { anchor: hl.anchor, progression: 0 });
    }
    if (this.destroyed) return;

    const range = this.resolveHighlightRange(hl);
    if (range) this.scrollRangeIntoCenter(range);
    else this.scrollToAnchor(hl.anchor);

    this.flashingHighlightId = hl.id;
    this.renderHighlightsForActiveChapter();
    if (this.flashTimer !== null) window.clearTimeout(this.flashTimer);
    this.flashTimer = window.setTimeout(() => {
      this.flashingHighlightId = null;
      this.flashTimer = null;
      if (!this.destroyed) this.renderHighlightsForActiveChapter();
    }, 1600);
    this.emitRelocate();
  }

  clearSelection(): void {
    this.lastSelectionKey = '';
    window.getSelection()?.removeAllRanges();
  }

  destroy(): void {
    this.destroyed = true;
    if (this.scrollRaf !== null) cancelAnimationFrame(this.scrollRaf);
    if (this.selectionTimer !== null) window.clearTimeout(this.selectionTimer);
    if (this.prefetchTimer !== null) window.clearTimeout(this.prefetchTimer);
    if (this.flashTimer !== null) window.clearTimeout(this.flashTimer);
    this.unbindEvents();
    this.clearNativeHighlights();
    this.container.replaceChildren();
  }

  // ==========================================================================
  // Chapter Loading, Caching & DOM Mounting
  // ==========================================================================

  private resolveSpineHref(raw: string | null | undefined): string | null {
    if (!raw || !this.manifest) return null;
    const norm = normalizeRelHref(raw);
    const directIdx = this.spineIndexByHref.get(norm);
    if (directIdx !== undefined) return this.manifest.spine[directIdx].href;
    const suffixMatch = this.manifest.spine.find((s) => {
      const sn = normalizeRelHref(s.href);
      return sn.endsWith(`/${norm}`) || norm.endsWith(`/${sn}`);
    });
    return suffixMatch?.href ?? null;
  }

  private async fetchChapterCached(href: string): Promise<ChapterContentDto> {
    const norm = normalizeRelHref(href);
    const cached = this.chapterCache.get(norm);
    if (cached) return cached;
    const loaded = await api.getChapterContent(this.bookId, norm);
    this.chapterCache.set(norm, loaded);
    if (this.chapterCache.size > MAX_CACHED_CHAPTERS) {
      const oldestKey = this.chapterCache.keys().next().value;
      if (oldestKey && oldestKey !== this.activeSpineHref) this.chapterCache.delete(oldestKey);
    }
    return loaded;
  }

  private async loadChapter(
    href: string,
    position: { fragment?: string | null; anchor?: string | null; progression?: number },
  ): Promise<void> {
    const seq = ++this.loadSeq;
    const chapter = await this.fetchChapterCached(href);
    if (this.destroyed || seq !== this.loadSeq) return;

    this.activeChapter = chapter;
    this.activeSpineHref = normalizeRelHref(chapter.spine_href);
    this.clearSelection();

    // Mount sanitized HTML and attach non-destructive bilingual wrappers
    this.articleEl.innerHTML = chapter.html;
    this.mountBilingualWrappers();
    this.indexUnitStats(chapter);

    // Apply any already-known translations before positioning so scroll height is accurate
    const cachedTr = this.chapterTranslations.get(this.activeSpineHref);
    if (cachedTr?.size) this.applyTranslationsToDom(cachedTr, false);

    if (position.fragment) this.scrollToFragment(position.fragment);
    else if (position.anchor) this.scrollToAnchor(position.anchor);
    else if (position.progression && position.progression > 0) this.scrollToProgression(position.progression);
    else this.scrollerEl.scrollTop = 0;
    this.syncScrollTracking();

    this.renderHighlightsForActiveChapter();
    this.callbacks.onChapterLoad?.({ spineHref: this.activeSpineHref, blockCount: chapter.blocks.length });
    this.emitRelocate();
    this.scheduleNextChapterPrefetch(chapter.next_href ?? null);
  }

  private scheduleNextChapterPrefetch(nextHref: string | null): void {
    if (this.prefetchTimer !== null) window.clearTimeout(this.prefetchTimer);
    if (!nextHref) return;
    const norm = normalizeRelHref(nextHref);
    if (this.chapterCache.has(norm)) return;
    this.prefetchTimer = window.setTimeout(() => {
      this.prefetchTimer = null;
      if (!this.destroyed && !this.chapterCache.has(norm)) {
        void this.fetchChapterCached(norm).catch(() => {});
      }
    }, 350);
  }

  private mountBilingualWrappers(): void {
    this.activeBlockElements.clear();
    for (const el of Array.from(this.articleEl.querySelectorAll<HTMLElement>(`[${LECTO_BLOCK_ATTR}]`))) {
      const idx = Number.parseInt(el.getAttribute(LECTO_BLOCK_ATTR) ?? '', 10);
      if (Number.isNaN(idx)) continue;
      this.activeBlockElements.set(idx, el);

      const tag = el.getAttribute('data-lecto-tag') ?? '';
      const tr = document.createElement('div');
      tr.className = 'lecto-tr';
      tr.setAttribute(LECTO_TR_ATTR, '1');
      tr.setAttribute('data-block-index', String(idx));
      tr.setAttribute('data-lecto-tag', tag);
      tr.setAttribute('data-has-text', '0');

      const origWrap = document.createElement('div');
      origWrap.className = 'lecto-orig';
      const makePair = (className: string) => {
        const pair = document.createElement('div');
        pair.className = className;
        pair.setAttribute('data-lecto-pair', String(idx));
        pair.setAttribute('data-lecto-has-tr', '0');
        return pair;
      };

      if (CELL_TAGS.has(tag)) {
        // Inside table cells: keep cell structure intact, stack original + translation vertically
        origWrap.append(...Array.from(el.childNodes));
        el.setAttribute('data-lecto-mount', 'cell');
        el.setAttribute('data-lecto-has-tr', '0');
        el.append(origWrap, tr);
      } else if (CHILD_PAIR_TAGS.has(tag)) {
        // Inside lists/captions/dl: wrap inner nodes in a child grid pair so parallel mode aligns cleanly
        origWrap.append(...Array.from(el.childNodes));
        const pair = makePair('lecto-child-pair');
        pair.append(origWrap, tr);
        el.appendChild(pair);
      } else {
        // Standard paragraph/heading/blockquote block: wrap in top-level `.lecto-pair`
        const pair = makePair('lecto-pair');
        pair.setAttribute('data-lecto-tag', tag);
        el.before(pair);
        origWrap.appendChild(el);
        pair.append(origWrap, tr);
      }
    }
  }

  private applyTranslationsToDom(map: Map<number, TranslatedBlockDto>, animate: boolean): void {
    const trNodes = this.articleEl.querySelectorAll<HTMLElement>(`.lecto-tr[${LECTO_TR_ATTR}="1"]`);
    for (const tr of Array.from(trNodes)) {
      const idx = Number.parseInt(tr.getAttribute('data-block-index') ?? '', 10);
      const item = map.get(idx);
      const text = item?.translated_text.trim();
      if (!item || !text) continue;
      // Skip stale translations whose source text no longer matches the rendered block
      if (item.source_hash !== this.activeBlockElements.get(idx)?.getAttribute('data-lecto-hash')) continue;

      const hadText = tr.getAttribute('data-has-text') === '1';
      if (hadText && tr.textContent === text) continue;

      tr.textContent = text;
      tr.setAttribute('data-has-text', '1');
      if (animate && !hadText) tr.setAttribute('data-just-arrived', '1');
      tr.closest('[data-lecto-has-tr]')?.setAttribute('data-lecto-has-tr', '1');
    }
  }

  // ==========================================================================
  // Scroll Positioning, Zero-Jump Anchor Snapshots & Progress Metrics
  // ==========================================================================

  private captureVisibleBlockSnapshot(): { el: HTMLElement; topOffset: number } | null {
    const vpTop = this.scrollerEl.getBoundingClientRect().top + 56;
    for (const el of this.activeBlockElements.values()) {
      const rect = el.getBoundingClientRect();
      // In translated mode `.lecto-orig` is hidden; measure its pair wrapper instead
      const hidden = rect.height === 0 && rect.width === 0;
      const host = pairHost(el);
      if ((hidden ? host.getBoundingClientRect() : rect).bottom >= vpTop) {
        return { el: host, topOffset: host.getBoundingClientRect().top };
      }
    }
    return null;
  }

  private syncScrollTracking(): void {
    this.lastScrollTop = this.scrollerEl.scrollTop;
  }

  private restoreVisibleBlockSnapshot(snap: { el: HTMLElement; topOffset: number }): void {
    if (!snap.el.isConnected) return;
    const delta = snap.el.getBoundingClientRect().top - snap.topOffset;
    if (Math.abs(delta) > 0.5) {
      this.scrollerEl.scrollTop += delta;
      this.syncScrollTracking();
    }
  }

  private scrollToProgression(progression: number): void {
    const clamped = Math.max(0, Math.min(1, progression));
    const maxScroll = Math.max(0, this.scrollerEl.scrollHeight - this.scrollerEl.clientHeight);
    this.scrollerEl.scrollTop = Math.round(clamped * maxScroll);
    this.syncScrollTracking();
  }

  private scrollElementToTop(target: HTMLElement): void {
    this.scrollerEl.scrollTop += target.getBoundingClientRect().top - this.scrollerEl.getBoundingClientRect().top - 72;
    this.syncScrollTracking();
  }

  private scrollToFragment(id: string): void {
    const target = this.articleEl.querySelector<HTMLElement>(`[id="${CSS.escape(id)}"]`) ?? document.getElementById(id);
    if (target) this.scrollElementToTop(target);
  }

  private scrollToAnchor(anchor: string): void {
    const range = resolveAnchorToRange(this.articleEl, anchor);
    if (range) {
      this.scrollRangeIntoCenter(range);
      return;
    }
    const blkIdx = parseBlockIndexFromAnchor(anchor);
    const el = blkIdx === null ? undefined : this.activeBlockElements.get(blkIdx);
    if (el) this.scrollElementToTop(pairHost(el));
  }

  private scrollRangeIntoCenter(range: Range): void {
    const rect = range.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) return;
    const scRect = this.scrollerEl.getBoundingClientRect();
    this.scrollerEl.scrollTop += rect.top - scRect.top - scRect.height * 0.32;
    this.syncScrollTracking();
  }

  private indexUnitStats(chapter: ChapterContentDto): void {
    this.activeBlockUnitPrefix = [];
    let sum = 0;
    for (const b of chapter.blocks) {
      sum += b.unit_count;
      this.activeBlockUnitPrefix[b.block_index] = sum;
    }
    this.activeChapterUnits = sum;
  }

  private findFirstVisibleBlockIndex(): number | null {
    const vpTop = this.scrollerEl.getBoundingClientRect().top + 60;
    for (const [idx, el] of this.activeBlockElements.entries()) {
      const r = pairHost(el).getBoundingClientRect();
      if (r.height > 0 && r.bottom >= vpTop) return idx;
    }
    return null;
  }

  private findCurrentPrintPage(): string | null {
    const vpBottom = this.scrollerEl.getBoundingClientRect().bottom - 24;
    let current: string | null = null;
    for (const m of Array.from(this.articleEl.querySelectorAll<HTMLElement>('[data-lecto-pagebreak]'))) {
      const label = m.getAttribute('data-lecto-pagebreak')?.trim();
      if (!label) continue;
      if (m.getBoundingClientRect().top <= vpBottom) current = label;
      else break;
    }
    return current;
  }

  /** Units read up to the bottom of the viewport, using per-block prefix sums where possible. */
  private estimateReadUnits(progression: number): number {
    const total = this.activeChapterUnits;
    if (progression >= 0.99) return total;
    const vpBottom = this.scrollerEl.getBoundingClientRect().bottom;
    let lastVisibleIdx = -1;
    for (const [idx, el] of this.activeBlockElements.entries()) {
      if (pairHost(el).getBoundingClientRect().top <= vpBottom) lastVisibleIdx = idx;
      else break;
    }
    return this.activeBlockUnitPrefix[lastVisibleIdx] ?? Math.round(progression * total);
  }

  private emitRelocate(): void {
    if (this.destroyed || !this.activeChapter || !this.manifest) return;
    const ch = this.activeChapter;
    const sc = this.scrollerEl;
    const maxScroll = Math.max(0, sc.scrollHeight - sc.clientHeight);
    const progression = maxScroll <= 4 ? 1 : Math.max(0, Math.min(1, sc.scrollTop / maxScroll));

    const totalWeight = Math.max(1, this.manifest.total_weight);
    const prefixWeight = this.spinePrefixWeights[ch.section_index] ?? 0;
    const curWeight = Math.max(1, this.manifest.spine[ch.section_index]?.weight ?? 1);
    const totalProgression = Math.max(0, Math.min(1, (prefixWeight + curWeight * progression) / totalWeight));

    const firstVisibleIdx = this.findFirstVisibleBlockIndex();
    const totalUnits = this.activeChapterUnits;
    const remaining = totalUnits > 0 ? Math.max(0, totalUnits - this.estimateReadUnits(progression)) : 0;
    const chapterMinutesLeft =
      totalUnits === 0 ? null : remaining === 0 ? 0 : Math.max(1, Math.ceil(remaining / (ch.unit === '字' ? 380 : 220)));

    this.callbacks.onRelocate?.({
      anchor: firstVisibleIdx !== null ? `b:${firstVisibleIdx}` : '',
      spineHref: this.activeSpineHref,
      chapterTitle: ch.title,
      sectionIndex: ch.section_index,
      sectionCount: ch.section_count,
      progression,
      totalProgression,
      printPage: this.findCurrentPrintPage(),
      printPageTotal: this.manifest.print_page_total ?? null,
      chapterTotalCount: totalUnits,
      chapterCountUnit: ch.unit,
      chapterMinutesLeft,
    });
  }

  // ==========================================================================
  // Highlights Rendering (CSS Custom Highlight API) & In-Text Notes
  // ==========================================================================

  private resolveHighlightRange(hl: ReaderHighlight): Range | null {
    return resolveAnchorToRange(this.articleEl, hl.anchor, {
      quotedText: hl.quoted_text,
      prefixContext: hl.prefix_context,
      suffixContext: hl.suffix_context,
      blockIndex: hl.block_index,
    });
  }

  private clearNativeHighlights(): void {
    if (!hasHighlightApi()) return;
    for (const c of HIGHLIGHT_COLOR_KEYS) CSS.highlights.delete(`lecto-hl-${c}`);
    CSS.highlights.delete('lecto-hl-noted');
    CSS.highlights.delete('lecto-hl-flash');
  }

  private renderHighlightsForActiveChapter(): void {
    this.activeHighlightEntries = [];
    this.clearNativeHighlights();
    for (const node of Array.from(this.articleEl.querySelectorAll(`.lecto-inline-notes[${LECTO_UI_ATTR}="1"]`))) {
      node.remove();
    }
    if (!this.activeChapter) return;

    const byColor = new Map<HighlightColor, Range[]>();
    const notedRanges: Range[] = [];
    const notesByHost = new Map<HTMLElement, ReaderHighlight[]>();

    for (const hl of this.highlights) {
      if (normalizeRelHref(hl.spine_href) !== this.activeSpineHref) continue;
      const range = this.bilingualMode === 'translated' ? null : this.resolveHighlightRange(hl);
      const note = hl.note?.trim();

      if (range && !range.collapsed) {
        this.activeHighlightEntries.push({ id: hl.id, range });
        if (hl.id === this.flashingHighlightId && hasHighlightApi()) CSS.highlights.set('lecto-hl-flash', new Highlight(range));
        pushTo(byColor, hl.color, range);
        if (note) notedRanges.push(range);
      }

      // Collect in-text note callouts beneath the highlight's paragraph pair
      if (note) {
        const blkIdx = hl.block_index ?? parseBlockIndexFromAnchor(hl.anchor);
        const blkEl =
          (blkIdx !== null ? this.activeBlockElements.get(blkIdx) : undefined) ??
          (range ? findContainingBlockElement(range.startContainer) : null);
        if (blkEl) pushTo(notesByHost, pairHost(blkEl), hl);
      }
    }

    if (hasHighlightApi()) {
      for (const [c, ranges] of byColor) CSS.highlights.set(`lecto-hl-${c}`, new Highlight(...ranges));
      if (notedRanges.length) CSS.highlights.set('lecto-hl-noted', new Highlight(...notedRanges));
    }

    for (const [host, items] of notesByHost) host.appendChild(this.buildInlineNotes(items));
  }

  private buildInlineNotes(items: ReaderHighlight[]): HTMLDivElement {
    const box = document.createElement('div');
    box.className = 'lecto-inline-notes';
    box.setAttribute(LECTO_UI_ATTR, '1');
    for (const hl of items) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'lecto-inline-note-item';
      btn.style.setProperty('--r-note-bar', HIGHLIGHT_COLORS[hl.color].bar);
      btn.title = '点击编辑批注';

      const tag = document.createElement('span');
      tag.className = 'lecto-inline-note-tag';
      tag.textContent = '笔记';
      const text = document.createElement('span');
      text.className = 'lecto-inline-note-text';
      text.textContent = (hl.note ?? '').trim();
      btn.append(tag, text);

      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        this.callbacks.onHighlightClick?.({ highlightId: hl.id, rect: toViewportRect(btn.getBoundingClientRect()) });
      });
      box.appendChild(btn);
    }
    return box;
  }

  private hitTestHighlight(clientX: number, clientY: number): { id: string; rect: ViewportRect } | null {
    const pad = this.lastPointerType === 'touch' ? 8 : 3;
    for (const entry of this.activeHighlightEntries) {
      for (const r of Array.from(entry.range.getClientRects())) {
        if (
          r.width > 0 &&
          r.height > 0 &&
          clientX >= r.left - pad &&
          clientX <= r.right + pad &&
          clientY >= r.top - pad &&
          clientY <= r.bottom + pad
        ) {
          return { id: entry.id, rect: toViewportRect(entry.range.getBoundingClientRect()) };
        }
      }
    }
    return null;
  }

  // ==========================================================================
  // DOM Styling & Event Listeners
  // ==========================================================================

  private applyTypographyStyles(): void {
    const t = this.typography;
    const style = this.rootEl.style;
    style.setProperty('--r-font-size', `${t.fontSize}px`);
    style.setProperty('--r-lh', String(t.lineHeight));
    style.setProperty('--r-max-w', MARGIN_MAX_WIDTH[t.margin]);
    style.setProperty('--r-tr-scale', String(t.bilingualFontScale));
    style.setProperty('--r-tr-opacity', String(t.bilingualOpacity));
    for (const [k, v] of Object.entries(readerThemeVars(t.theme, t.font))) {
      if (ROOT_MIRRORED_VAR.test(k)) document.documentElement.style.setProperty(k, v);
    }
  }

  private syncRootAttributes(): void {
    this.rootEl.setAttribute('data-mode', this.bilingualMode);
    this.rootEl.setAttribute('data-layout', this.typography.layout);
    this.rootEl.setAttribute('data-margin', this.typography.margin);
    this.rootEl.setAttribute('data-veil', this.assists.veil ? '1' : '0');
    this.rootEl.setAttribute('data-spotlight', this.assists.spotlight ? '1' : '0');
    this.rootEl.setAttribute('data-show-notes', this.assists.showInlineNotes ? '1' : '0');
  }

  private handleScroll = (): void => {
    if (this.destroyed || this.scrollRaf !== null) return;
    this.scrollRaf = requestAnimationFrame(() => {
      this.scrollRaf = null;
      if (this.destroyed) return;
      const sc = this.scrollerEl;
      const scrollTop = sc.scrollTop;
      const maxScroll = Math.max(0, sc.scrollHeight - sc.clientHeight);
      const deltaY = scrollTop - this.lastScrollTop;
      this.lastScrollTop = scrollTop;
      this.callbacks.onScroll?.({ scrollTop, maxScroll, deltaY });
      this.emitRelocate();
    });
  };

  private scheduleSelectionCheck = (delayMs: number): void => {
    if (this.selectionTimer !== null) window.clearTimeout(this.selectionTimer);
    this.selectionTimer = window.setTimeout(() => {
      this.selectionTimer = null;
      this.emitCurrentSelection();
    }, delayMs);
  };

  private emitCurrentSelection(): void {
    if (this.destroyed || !this.activeChapter) return;
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) {
      this.lastSelectionKey = '';
      return;
    }
    const range = sel.getRangeAt(0);
    if (!this.articleEl.contains(range.startContainer) || !this.articleEl.contains(range.endContainer)) return;
    if (isInsideTranslation(range.startContainer) || isInsideTranslation(range.endContainer)) return;

    const raw = range.toString().trim();
    if (!raw) return;

    const { anchor, blockIndex } = serializeRangeAnchor(this.articleEl, range);
    const ctx = extractSelectionContext(this.articleEl, range);
    const quotedText = ctx.quotedText || raw;
    const key = `${anchor}|${quotedText}`;
    if (key === this.lastSelectionKey) return;
    this.lastSelectionKey = key;

    this.callbacks.onTextSelect?.({
      spineHref: this.activeSpineHref,
      chapterTitle: this.activeChapter.title,
      anchor,
      blockIndex,
      quotedText,
      prefixContext: ctx.prefixContext,
      suffixContext: ctx.suffixContext,
      sentenceContext: ctx.sentenceContext,
      rect: toViewportRect(range.getBoundingClientRect()),
    });
  }

  private handlePointerDown = (e: PointerEvent): void => {
    this.pointerDownPos = { x: e.clientX, y: e.clientY };
    this.lastPointerType = e.pointerType || 'mouse';
  };

  private handlePointerUp = (e: PointerEvent): void => {
    this.scheduleSelectionCheck(e.pointerType === 'touch' ? 240 : 60);
  };

  private handleSelectionChange = (): void => {
    this.scheduleSelectionCheck(220);
  };

  private handleClick = (e: MouseEvent): void => {
    if (this.destroyed) return;
    const target = e.target as HTMLElement | null;
    if (!target) return;

    // Ignore click if user dragged to select text
    if (this.pointerDownPos) {
      const dx = Math.abs(e.clientX - this.pointerDownPos.x);
      const dy = Math.abs(e.clientY - this.pointerDownPos.y);
      if (dx > 8 || dy > 8) return;
    }
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed && sel.toString().trim().length > 0) return;

    // 1. Footnote reference link -> in-place bubble
    const noteRef = target.closest<HTMLAnchorElement>('a[data-lecto-noteref]');
    if (noteRef) {
      e.preventDefault();
      e.stopPropagation();
      const noteId = noteRef.getAttribute('data-lecto-noteref') ?? '';
      // Footnotes the server did not collect (bare `noteref` links) are read from the chapter DOM
      const noteHtml =
        this.activeChapter?.footnotes[noteId] ||
        (noteId && this.articleEl.querySelector(`[id="${CSS.escape(noteId)}"]`)?.innerHTML);
      if (noteHtml) {
        this.callbacks.onFootnoteClick?.({
          id: noteId,
          html: noteHtml,
          rect: toViewportRect(noteRef.getBoundingClientRect()),
        });
        return;
      }
    }

    // 2. Internal EPUB link -> navigate within reader
    const internalLink = target.closest<HTMLAnchorElement>('a[data-lecto-href]');
    if (internalLink) {
      e.preventDefault();
      e.stopPropagation();
      const href = internalLink.getAttribute('data-lecto-href');
      if (href) {
        this.callbacks.onInternalJump?.();
        void this.goTo(href);
      }
      return;
    }

    // 3. External link or chapter-end button -> let native action proceed
    if (target.closest('a[href], button')) return;

    // 4. Image click -> lightbox zoom
    const img = target.closest<HTMLImageElement>('img');
    if (img && img.src) {
      e.stopPropagation();
      this.callbacks.onImageClick?.({ src: img.src, alt: img.alt || '' });
      return;
    }

    // 5. Highlight hit test
    const hit = this.hitTestHighlight(e.clientX, e.clientY);
    if (hit) {
      e.stopPropagation();
      this.callbacks.onHighlightClick?.({ highlightId: hit.id, rect: hit.rect });
      return;
    }

    // 6. Tap-to-unveil translation when Mist Veil is active (only when tapping the translation itself
    //    so tapping original text / canvas remains available to toggle mobile chrome)
    let toggledVeil = false;
    if (this.assists.veil && this.bilingualMode === 'dual' && target.closest('.lecto-tr[data-has-text="1"]')) {
      const pair = target.closest<HTMLElement>('.lecto-pair, .lecto-child-pair');
      if (pair) {
        pair.setAttribute('data-unveiled', pair.getAttribute('data-unveiled') === '1' ? '0' : '1');
        toggledVeil = true;
      }
    }

    // 7. Plain canvas tap -> dismiss active overlays / toggle mobile chrome
    this.callbacks.onTapZone?.({ toggledVeil });
  };

  private bindEvents(): void {
    this.scrollerEl.addEventListener('scroll', this.handleScroll, { passive: true });
    this.scrollerEl.addEventListener('pointerdown', this.handlePointerDown, { passive: true });
    this.scrollerEl.addEventListener('pointerup', this.handlePointerUp, { passive: true });
    this.scrollerEl.addEventListener('click', this.handleClick);
    document.addEventListener('selectionchange', this.handleSelectionChange);
  }

  private unbindEvents(): void {
    this.scrollerEl.removeEventListener('scroll', this.handleScroll);
    this.scrollerEl.removeEventListener('pointerdown', this.handlePointerDown);
    this.scrollerEl.removeEventListener('pointerup', this.handlePointerUp);
    this.scrollerEl.removeEventListener('click', this.handleClick);
    document.removeEventListener('selectionchange', this.handleSelectionChange);
  }
}

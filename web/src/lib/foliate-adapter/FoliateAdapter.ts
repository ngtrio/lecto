import '../../../vendor/foliate-js/view.js';
import * as CFI from '../../../vendor/foliate-js/epubcfi.js';
import type {
  FoliateBook,
  FoliateContentEntry,
  FoliateTocItem,
  View as FoliateViewElement,
} from '../../../vendor/foliate-js/view.js';
import {
  applyTranslationsToDocument,
  buildReaderStylesheet,
  HIGHLIGHT_COLORS,
  mountBilingualPlaceholders,
  READER_THEMES,
  setDocumentBilingualMode,
} from './bilingualLayer';
import { countReadableUnits, extractBlocksFromDocument } from './blockExtractor';
import {
  extractTextQuoteContext,
  filteredCfiToRange,
  findContainingBlockIndex,
  isInsideLectoTr,
  LECTO_BLOCK_ATTR,
  LECTO_TR_ATTR,
  rangeToFilteredCfi,
  resolveHighlightRange,
} from './cfiFilter';
import type {
  AdapterCallbacks,
  AdapterHighlight,
  AdapterTocItem,
  BilingualMode,
  ExtractedBlock,
  TranslatedBlockInput,
  TypographyPrefs,
  ViewportRect,
} from './types';

const SVG_NS = 'http://www.w3.org/2000/svg';

/** Mirrors Rust `normalize_rel_href` so `spine_href` matches backend 100%. */
export function normalizeRelHref(raw: string): string {
  let decoded = (raw.split('#')[0] ?? raw).trim();
  try { decoded = decodeURIComponent(decoded); } catch { /* keep raw */ }
  const stack: string[] = [];
  for (const seg of decoded.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') stack.pop();
    else stack.push(seg);
  }
  return stack.join('/');
}

function normalizePrintPageLabel(raw: string | undefined | null): string | null {
  const cleaned = raw?.trim().replace(/^(?:page|p\.?)\s*/i, '').trim();
  return cleaned || null;
}

function drawSemanticHighlight(rects: DOMRectList | DOMRect[], options: Record<string, unknown> = {}): SVGElement {
  const palette = HIGHLIGHT_COLORS[String(options.color ?? 'yellow')] ?? HIGHLIGHT_COLORS.yellow;
  const g = document.createElementNS(SVG_NS, 'g');
  g.setAttribute('fill', options.isDark ? palette.dark : palette.light);
  if (options.flash) {
    g.setAttribute('stroke', palette.bar);
    g.setAttribute('stroke-width', '2');
  }
  for (const rect of Array.from(rects)) {
    if (rect.width <= 0 || rect.height <= 0) continue;
    const el = document.createElementNS(SVG_NS, 'rect');
    el.setAttribute('x', String(rect.left));
    el.setAttribute('y', String(rect.top));
    el.setAttribute('width', String(rect.width));
    el.setAttribute('height', String(rect.height));
    el.setAttribute('rx', '2.5');
    g.appendChild(el);
  }
  return g;
}

const DEFAULT_TYPOGRAPHY: TypographyPrefs = {
  theme: 'paper', font: 'serif', fontSize: 18, lineHeight: 1.75,
  layout: 'single', margin: 'medium', bilingualFontScale: 0.91, bilingualOpacity: 0.88,
};

/** Encapsulates `<foliate-view>`, iframe DOM, non-destructive `<lecto-tr>`, CFI filtering & SVG highlights. */
export class FoliateAdapter {
  private container: HTMLElement;
  private callbacks: AdapterCallbacks;
  private view: FoliateViewElement | null = null;
  private destroyed = false;

  private typography: TypographyPrefs = { ...DEFAULT_TYPOGRAPHY };
  private bilingualMode: BilingualMode = 'original';

  private sectionIndexToSpineHref: string[] = [];
  private spineHrefToSectionIndex = new Map<string, number>();
  private foliateIdToSpineHref = new Map<string, string>();
  private sectionTitles = new Map<string, string>();
  private printPageTotal: string | null = null;

  private activeSectionIndex = -1;
  private activeSpineHref = '';
  private activeDoc: Document | null = null;
  private activeBlocks: ExtractedBlock[] = [];
  private activeUnitStats = { total: 0, unit: '词' as '词' | '字', perBlock: [] as number[], prefix: [] as number[] };

  private chapterTranslations = new Map<string, Map<number, TranslatedBlockInput>>();
  private highlights: AdapterHighlight[] = [];
  private renderedHighlightIds = new Set<string>();
  private flashingHighlightId: string | null = null;
  private flashTimer: number | null = null;

  private boundDocs = new WeakSet<Document>();
  private resizeObserver: ResizeObserver | null = null;
  private selectionTimer: number | null = null;
  private lastSelectionKey = '';

  constructor(container: HTMLElement, callbacks: AdapterCallbacks = {}) {
    this.container = container;
    this.callbacks = callbacks;
    this.resizeObserver = new ResizeObserver(() => {
      if (!this.destroyed && this.view?.renderer) this.applyLayoutAttributes();
    });
    this.resizeObserver.observe(container);
  }

  async open(
    bookSource: string | Blob | Promise<Blob>,
    initialTarget?: string | null,
    initialMode?: BilingualMode,
    initialPrefs?: Partial<TypographyPrefs>,
  ): Promise<{ toc: AdapterTocItem[]; spineHrefs: string[] }> {
    if (this.destroyed) return { toc: [], spineHrefs: [] };
    if (initialMode) this.bilingualMode = initialMode;
    if (initialPrefs) this.typography = { ...this.typography, ...initialPrefs };

    let blob: Blob;
    try {
      if (typeof bookSource === 'string') {
        const res = await fetch(bookSource, { credentials: 'include' });
        if (!res.ok) throw new Error(`加载电子书文件失败 (${res.status})`);
        blob = await res.blob();
      } else {
        blob = await bookSource;
      }
    } catch (err) {
      if (this.destroyed) return { toc: [], spineHrefs: [] };
      throw err;
    }
    if (this.destroyed) return { toc: [], spineHrefs: [] };

    const view = document.createElement('foliate-view') as FoliateViewElement;
    view.style.cssText = 'display:block;width:100%;height:100%';
    this.container.replaceChildren(view);
    this.view = view;

    await view.open(new File([blob], 'book.epub', { type: blob.type || 'application/epub+zip' }));
    if (this.destroyed) { view.close(); return { toc: [], spineHrefs: [] }; }

    this.buildHrefMaps(view.book);
    const toc = this.buildNormalizedToc(view.book.toc ?? []);
    this.patchViewCfiFiltering(view);
    this.bindViewEvents(view);
    this.applyLayoutAttributes();
    view.renderer?.setStyles?.(buildReaderStylesheet(this.typography));

    let navigated = false;
    if (initialTarget) {
      try { navigated = await this.goTo(initialTarget); } catch { navigated = false; }
    }
    if (!navigated && !this.destroyed) await view.init({ showTextStart: true });

    return { toc, spineHrefs: [...this.sectionIndexToSpineHref] };
  }

  private buildHrefMaps(book: FoliateBook): void {
    this.sectionIndexToSpineHref = [];
    this.spineHrefToSectionIndex.clear();
    this.foliateIdToSpineHref.clear();
    this.sectionTitles.clear();

    const opfRawHrefById = new Map<string, string>();
    for (const item of Array.from(book.resources?.opf?.getElementsByTagName('item') ?? [])) {
      const id = item.getAttribute('id');
      const href = item.getAttribute('href');
      if (id && href) opfRawHrefById.set(id, normalizeRelHref(href));
    }

    const spineList = book.resources?.spine ?? [];
    for (let i = 0; i < book.sections.length; i++) {
      const sec = book.sections[i];
      const foliateNorm = normalizeRelHref(sec.id);
      const idref = spineList[i]?.idref;
      const opfHref = (idref && opfRawHrefById.get(idref)) || foliateNorm;
      this.sectionIndexToSpineHref[i] = opfHref;
      this.spineHrefToSectionIndex.set(opfHref, i);
      this.foliateIdToSpineHref.set(sec.id, opfHref);
      this.foliateIdToSpineHref.set(foliateNorm, opfHref);
    }

    const pageList = (book as unknown as { pageList?: FoliateTocItem[] }).pageList;
    this.printPageTotal = null;
    if (Array.isArray(pageList)) {
      for (let i = pageList.length - 1; i >= 0; i--) {
        const cleaned = normalizePrintPageLabel(pageList[i]?.label);
        if (cleaned) { this.printPageTotal = cleaned; break; }
      }
    }
  }

  private toOpfSpineHref(href: string): string {
    const base = normalizeRelHref(href);
    const mapped = this.foliateIdToSpineHref.get(href.split('#')[0] ?? href) ?? this.foliateIdToSpineHref.get(base);
    if (mapped) return mapped;
    if (this.spineHrefToSectionIndex.has(base)) return base;
    for (const opfHref of this.sectionIndexToSpineHref) {
      if (base.endsWith('/' + opfHref) || opfHref.endsWith('/' + base)) return opfHref;
    }
    return base;
  }

  private toFoliateTargetHref(target: string): string {
    const [rawPath, hash] = target.split('#');
    const normPath = normalizeRelHref(rawPath);
    const idx = this.spineHrefToSectionIndex.get(normPath);
    const direct = idx !== undefined ? this.view?.book.sections[idx]?.id : undefined;
    if (direct) return hash ? `${direct}#${hash}` : direct;
    const match = this.view?.book.sections.find((s) => {
      const n = normalizeRelHref(s.id);
      return n === normPath || n.endsWith('/' + normPath);
    });
    return match ? (hash ? `${match.id}#${hash}` : match.id) : target;
  }

  /** Single-pass TOC normalization that also populates `sectionTitles`. */
  private buildNormalizedToc(items: FoliateTocItem[]): AdapterTocItem[] {
    return items.map((item) => {
      const rawHref = item.href ?? '';
      const [, hash] = rawHref.split('#');
      const opfBase = rawHref ? this.toOpfSpineHref(rawHref) : '';
      const label = (item.label ?? '').trim();
      if (opfBase && label && !this.sectionTitles.has(opfBase)) {
        this.sectionTitles.set(opfBase, label);
      }
      return {
        title: label || 'Untitled',
        href: opfBase ? (hash ? `${opfBase}#${hash}` : opfBase) : '',
        children: item.subitems?.length ? this.buildNormalizedToc(item.subitems) : [],
      };
    });
  }

  /** Patches `view.getCFI` & `view.resolveCFI` to always filter out `<lecto-tr>` across all 3 modes. */
  private patchViewCfiFiltering(view: FoliateViewElement): void {
    const origResolveCFI = view.resolveCFI.bind(view);
    view.getCFI = (index: number, range?: Range): string => {
      const baseCFI = view.book?.sections?.[index]?.cfi ?? CFI.fake.fromIndex(index);
      if (!range) return baseCFI;
      const doc = range.startContainer?.ownerDocument;
      return doc ? rangeToFilteredCfi(doc, baseCFI, range) : CFI.joinIndir(baseCFI, CFI.fromRange(range));
    };
    view.resolveCFI = (cfi: string) => {
      const resolved = origResolveCFI(cfi);
      return {
        index: resolved.index,
        anchor: (doc: Document) => filteredCfiToRange(doc, cfi) ?? resolved.anchor(doc),
      };
    };
  }

  private bindViewEvents(view: FoliateViewElement): void {
    view.addEventListener('load', ((e: CustomEvent<{ doc: Document; index: number }>) => {
      if (!this.destroyed) this.handleSectionLoad(e.detail.doc, e.detail.index);
    }) as EventListener);

    view.addEventListener('create-overlay', ((e: CustomEvent<{ index: number }>) => {
      if (!this.destroyed && e.detail.index === this.activeSectionIndex) {
        this.renderHighlightsForActiveSection();
      }
    }) as EventListener);

    view.addEventListener('show-annotation', ((e: CustomEvent<{ value: string; range?: Range }>) => {
      if (this.destroyed) return;
      const rect = e.detail.range ? this.rangeToHostViewportRect(e.detail.range) : this.fallbackCenterRect();
      this.callbacks.onHighlightClick?.({ highlightId: e.detail.value, rect });
    }) as EventListener);

    view.addEventListener('relocate', ((
      e: CustomEvent<{
        fraction?: number;
        section?: { current: number; total: number };
        tocItem?: { label?: string };
        pageItem?: { label?: string };
        location?: { current?: number; total?: number };
        time?: { section?: number };
        cfi?: string;
        range?: Range;
      }>,
    ) => {
      if (this.destroyed) return;
      const d = e.detail;
      const sectionIndex = d.section?.current ?? this.activeSectionIndex;
      const sectionCount = d.section?.total ?? Math.max(1, this.sectionIndexToSpineHref.length);
      const spineHref = this.sectionIndexToSpineHref[sectionIndex] ?? this.activeSpineHref ?? '';
      const chapterTitle = d.tocItem?.label?.trim() || this.sectionTitles.get(spineHref) || `Section ${sectionIndex + 1}`;

      let cfi = d.cfi ?? '';
      if (this.bilingualMode === 'translated' && this.activeDoc) {
        cfi = this.findFirstVisibleAnchor(this.activeDoc, 'translated')?.cfi ?? cfi;
      }

      const totalProgression = Math.max(0, Math.min(1, d.fraction ?? 0));
      const { progression, chapterPage, chapterPages } = this.computeSectionMetrics();
      const { total: chapterTotalCount, unit: chapterCountUnit } = this.activeUnitStats;
      const chapterReadCount = this.computeChapterReadCount(d.range, progression, chapterPage, chapterPages);
      const chapterMinutesLeft = this.computeChapterMinutesLeft(chapterReadCount, chapterTotalCount, chapterCountUnit, d.time?.section);
      const locationTotal = typeof d.location?.total === 'number' && d.location.total > 0 ? d.location.total : null;
      const locationCurrent =
        locationTotal !== null && typeof d.location?.current === 'number'
          ? Math.max(1, Math.min(locationTotal, d.location.current + 1))
          : null;

      this.callbacks.onRelocate?.({
        cfi, spineHref, chapterTitle, sectionIndex, sectionCount, progression, totalProgression,
        chapterPage, chapterPages, printPage: normalizePrintPageLabel(d.pageItem?.label),
        printPageTotal: this.printPageTotal, chapterReadCount, chapterTotalCount, chapterCountUnit,
        chapterMinutesLeft, locationCurrent, locationTotal,
      });
    }) as EventListener);
  }

  private computeSectionMetrics() {
    const r = this.view?.renderer as unknown as {
      page?: number; pages?: number; start?: number; size?: number; viewSize?: number; scrolled?: boolean;
    } | null;
    if (!r) return { progression: 0, chapterPage: null, chapterPages: null };
    if (r.scrolled) {
      const viewSize = r.viewSize ?? 0;
      const vp = r.size ?? 0;
      const progression = viewSize <= 0 || viewSize <= vp + 8 ? 1 : Math.max(0, Math.min(1, (r.start ?? 0) / Math.max(1, viewSize - vp)));
      return { progression, chapterPage: null, chapterPages: null };
    }
    const pages = r.pages ?? 0;
    if (pages > 2) {
      const chapterPages = Math.max(1, pages - 2);
      const chapterPage = Math.max(1, Math.min(chapterPages, r.page ?? 1));
      const progression = chapterPages <= 1 ? 1 : Math.max(0, Math.min(1, (chapterPage - 1) / (chapterPages - 1)));
      return { progression, chapterPage, chapterPages };
    }
    return { progression: 0, chapterPage: null, chapterPages: null };
  }

  private computeChapterReadCount(range: Range | undefined, progression: number, chapterPage: number | null, chapterPages: number | null): number {
    const { total, perBlock, prefix } = this.activeUnitStats;
    if (total <= 0) return 0;
    if ((chapterPage !== null && chapterPages !== null && chapterPage >= chapterPages) || progression >= 0.99) return total;

    if (range && this.activeBlocks.length > 0) {
      try {
        let last = -1;
        for (let i = 0; i < this.activeBlocks.length; i++) {
          const el = this.activeBlocks[i].element;
          if (!el.isConnected) continue;
          if (range.comparePoint(el, 0) <= 0) last = i;
          else break;
        }
        if (last >= 0) {
          const prevSum = last > 0 ? prefix[last - 1] : 0;
          let ratio = 1;
          if (this.activeBlocks[last].element.contains(range.endContainer)) {
            ratio = range.endContainer.nodeType === 3
              ? Math.max(0.15, Math.min(1, range.endOffset / Math.max(1, this.activeBlocks[last].text.length)))
              : 0.6;
          }
          return Math.max(0, Math.min(total, Math.round(prevSum + (perBlock[last] ?? 0) * ratio)));
        }
      } catch { /* transitioning doc */ }
    }
    return Math.max(0, Math.min(total, Math.round(progression * total)));
  }

  private computeChapterMinutesLeft(readCount: number, totalCount: number, unit: '词' | '字', sectionMins?: number): number | null {
    if (totalCount > 0) {
      const remaining = Math.max(0, totalCount - readCount);
      return remaining === 0 ? 0 : Math.max(1, Math.ceil(remaining / (unit === '字' ? 380 : 220)));
    }
    return typeof sectionMins === 'number' && Number.isFinite(sectionMins) ? Math.max(0, Math.ceil(sectionMins)) : null;
  }

  private handleSectionLoad(doc: Document, index: number): void {
    const spineHref = this.sectionIndexToSpineHref[index] ?? '';
    this.activeSectionIndex = index;
    this.activeSpineHref = spineHref;
    this.activeDoc = doc;
    this.lastSelectionKey = '';

    setDocumentBilingualMode(doc, this.bilingualMode);
    const blocks = extractBlocksFromDocument(doc);
    this.activeBlocks = blocks;
    this.activeUnitStats = countReadableUnits(blocks.map((b) => b.text));
    mountBilingualPlaceholders(doc, blocks);

    const cached = this.chapterTranslations.get(spineHref);
    if (cached?.size) applyTranslationsToDocument(doc, blocks, Array.from(cached.values()), false);

    this.bindDocumentEvents(doc, index, spineHref);
    requestAnimationFrame(() => {
      if (!this.destroyed && this.activeDoc === doc) this.renderHighlightsForActiveSection();
    });
    this.callbacks.onChapterLoad?.(spineHref, { spineHref, blockCount: blocks.length });
  }

  private bindDocumentEvents(doc: Document, sectionIndex: number, spineHref: string): void {
    if (this.boundDocs.has(doc)) return;
    this.boundDocs.add(doc);

    const scheduleSelectionEmit = (delayMs: number) => {
      if (this.selectionTimer !== null) window.clearTimeout(this.selectionTimer);
      this.selectionTimer = window.setTimeout(() => {
        this.selectionTimer = null;
        if (this.destroyed || this.activeDoc !== doc || !this.view) return;
        const sel = doc.defaultView?.getSelection();
        if (!sel || sel.rangeCount === 0 || sel.isCollapsed) {
          this.lastSelectionKey = '';
          return;
        }
        const range = sel.getRangeAt(0);
        if (isInsideLectoTr(range.startContainer) || isInsideLectoTr(range.endContainer)) return;
        const rawText = range.toString().trim();
        if (!rawText) return;

        const baseCfi = this.view.book.sections[sectionIndex]?.cfi ?? CFI.fake.fromIndex(sectionIndex);
        const cfi = rangeToFilteredCfi(doc, baseCfi, range);
        const quoteCtx = extractTextQuoteContext(doc, range);
        const quotedText = quoteCtx.quotedText || rawText;
        const key = `${cfi}|${quotedText}`;
        if (key === this.lastSelectionKey) return;
        this.lastSelectionKey = key;

        this.callbacks.onTextSelect?.({
          spineHref,
          chapterTitle: this.sectionTitles.get(spineHref) || `Section ${sectionIndex + 1}`,
          cfi,
          blockIndex: findContainingBlockIndex(range.startContainer),
          quotedText,
          prefixContext: quoteCtx.prefixContext,
          suffixContext: quoteCtx.suffixContext,
          sentenceContext: quoteCtx.sentenceContext,
          rect: this.rangeToHostViewportRect(range),
        });
      }, delayMs);
    };

    doc.addEventListener('mouseup', () => scheduleSelectionEmit(12));
    doc.addEventListener('selectionchange', () => scheduleSelectionEmit(220));

    doc.addEventListener('click', (e: MouseEvent) => {
      if (this.destroyed) return;
      if ((e.target as Element | null)?.closest?.('a[href]')) return;
      const content = this.getActiveContentEntry();
      if (content?.overlayer?.hitTest({ x: e.clientX, y: e.clientY })[0]) return;
      const sel = doc.defaultView?.getSelection();
      if (sel && !sel.isCollapsed && sel.toString().trim().length > 0) return;

      const containerRect = this.container.getBoundingClientRect();
      const frameRect = this.getActiveFrameRect();
      const hostX = frameRect ? frameRect.left + e.clientX : e.clientX;
      const relX = containerRect.width > 0 ? (hostX - containerRect.left) / containerRect.width : 0.5;
      const edge = window.innerWidth < 768 ? 0.3 : 0.24;
      this.callbacks.onTapZone?.(relX < edge ? 'left' : relX > 1 - edge ? 'right' : 'center');
    });

    doc.addEventListener('keydown', (e: KeyboardEvent) => {
      if (!this.destroyed) this.callbacks.onKeyDown?.(e);
    });
  }

  private getActiveContentEntry(): FoliateContentEntry | null {
    const contents = this.view?.renderer?.getContents?.();
    if (!contents?.length) return null;
    return contents.find((c) => c.index === this.activeSectionIndex) ?? contents[0] ?? null;
  }

  private getActiveFrameRect(): DOMRect | null {
    const entry = this.getActiveContentEntry();
    const frame = entry?.frame ?? (entry?.doc?.defaultView?.frameElement as HTMLElement | null);
    return frame ? frame.getBoundingClientRect() : null;
  }

  private rangeToHostViewportRect(range: Range): ViewportRect {
    const raw = Array.from(range.getClientRects()).find((r) => r.width > 0 && r.height > 0) ?? range.getBoundingClientRect();
    const origin = this.getActiveFrameRect() ?? this.container.getBoundingClientRect();
    const left = origin.left + raw.left;
    const top = origin.top + raw.top;
    return { left, top, right: left + raw.width, bottom: top + raw.height, width: raw.width, height: raw.height };
  }

  private fallbackCenterRect(): ViewportRect {
    const r = this.container.getBoundingClientRect();
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height / 2;
    return { left: cx, top: cy, right: cx, bottom: cy, width: 0, height: 0 };
  }

  private applyLayoutAttributes(): void {
    const renderer = this.view?.renderer;
    if (!renderer) return;
    const setAttr = (name: string, val: string) => {
      if (renderer.getAttribute(name) !== val) renderer.setAttribute(name, val);
    };
    const { layout, margin } = this.typography;
    const w = this.container.clientWidth || window.innerWidth;
    const twoCol = layout === 'two-col' && w >= 1120;
    const inlineSizes = { narrow: '780px', medium: '680px', wide: '580px' };
    const gaps = { narrow: '4%', medium: '7%', wide: '11%' };

    setAttr('flow', layout === 'scroll' ? 'scrolled' : 'paginated');
    setAttr('max-column-count', twoCol ? '2' : '1');
    setAttr('max-inline-size', twoCol ? '600px' : inlineSizes[margin] ?? '680px');
    setAttr('gap', w < 768 ? '5%' : gaps[margin] ?? '7%');
    setAttr('margin', w < 768 ? '28px' : '48px');
  }

  private findFirstVisibleAnchor(doc: Document, mode: BilingualMode): { blockIndex: number; cfi: string } | null {
    if (!this.view) return null;
    const cRect = this.container.getBoundingClientRect();
    const fRect = this.getActiveFrameRect();
    if (!fRect) return null;

    const baseCfi = this.view.book.sections[this.activeSectionIndex]?.cfi ?? CFI.fake.fromIndex(this.activeSectionIndex);
    const selector = mode === 'translated' ? `lecto-tr[${LECTO_TR_ATTR}="1"]` : `[${LECTO_BLOCK_ATTR}]`;
    let bestEl: Element | null = null;
    let bestScore = Infinity;

    for (const el of Array.from(doc.querySelectorAll(selector))) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) continue;
      const left = fRect.left + r.left;
      const right = fRect.left + r.right;
      const top = fRect.top + r.top;
      const bottom = fRect.top + r.bottom;
      if (right <= cRect.left + 4 || left >= cRect.right - 4 || bottom <= cRect.top + 4 || top >= cRect.bottom - 4) continue;
      const score = Math.floor(Math.max(0, left - cRect.left) / 280) * 10000 + Math.max(0, top - cRect.top);
      if (score < bestScore) { bestScore = score; bestEl = el; }
    }
    if (!bestEl) return null;

    const attr = mode === 'translated' ? bestEl.getAttribute('data-block-index') : bestEl.getAttribute(LECTO_BLOCK_ATTR);
    const blockIndex = attr !== null ? Number.parseInt(attr, 10) : NaN;
    const origEl = Number.isNaN(blockIndex) ? null : doc.querySelector(`[${LECTO_BLOCK_ATTR}="${blockIndex}"]`);
    if (!origEl) return null;

    const range = doc.createRange();
    range.setStart(origEl, 0);
    range.collapse(true);
    return { blockIndex, cfi: rangeToFilteredCfi(doc, baseCfi, range) };
  }

  async setBilingualMode(mode: BilingualMode): Promise<void> {
    if (this.destroyed) return;
    const prevMode = this.bilingualMode;
    this.bilingualMode = mode;
    const doc = this.activeDoc;
    if (!doc || !this.view) return;

    const anchor = this.findFirstVisibleAnchor(doc, prevMode);
    setDocumentBilingualMode(doc, mode);
    this.view.renderer?.render?.();
    await new Promise<void>((r) => requestAnimationFrame(() => r()));
    if (this.destroyed || this.activeDoc !== doc) return;

    if (anchor && this.view.renderer?.scrollToAnchor) {
      let target: Range | Element | null = null;
      if (mode === 'translated') {
        const trEl = doc.querySelector(`lecto-tr[${LECTO_TR_ATTR}="1"][data-block-index="${anchor.blockIndex}"]`);
        const trRect = trEl?.getBoundingClientRect();
        target = trEl && trRect && (trRect.width > 0 || trRect.height > 0)
          ? trEl
          : doc.querySelector(`[${LECTO_BLOCK_ATTR}="${anchor.blockIndex}"]`);
      } else {
        target = filteredCfiToRange(doc, anchor.cfi) ?? doc.querySelector(`[${LECTO_BLOCK_ATTR}="${anchor.blockIndex}"]`);
      }
      if (target) await this.view.renderer.scrollToAnchor(target);
    }
    this.redrawOverlayer();
  }

  setTypography(prefs: TypographyPrefs): void {
    const layoutChanged = prefs.layout !== this.typography.layout || prefs.margin !== this.typography.margin;
    const themeChanged = prefs.theme !== this.typography.theme;
    this.typography = { ...prefs };
    if (!this.view?.renderer) return;
    if (layoutChanged) this.applyLayoutAttributes();
    this.view.renderer.setStyles?.(buildReaderStylesheet(this.typography));
    if (themeChanged) this.renderHighlightsForActiveSection();
    else requestAnimationFrame(() => this.redrawOverlayer());
  }

  applyChapterTranslations(spineHref: string, blocks: TranslatedBlockInput[]): void {
    const norm = this.toOpfSpineHref(spineHref);
    let map = this.chapterTranslations.get(norm);
    if (!map) { map = new Map(); this.chapterTranslations.set(norm, map); }
    for (const blk of blocks) map.set(blk.block_index, blk);

    if (this.activeDoc && this.activeSpineHref === norm) {
      applyTranslationsToDocument(this.activeDoc, this.activeBlocks, blocks, true);
      requestAnimationFrame(() => this.redrawOverlayer());
    }
  }

  setHighlights(list: AdapterHighlight[]): void {
    this.highlights = list;
    this.renderHighlightsForActiveSection();
  }

  flashHighlight(highlightId: string): void {
    this.flashingHighlightId = highlightId;
    this.renderHighlightsForActiveSection();
    if (this.flashTimer !== null) window.clearTimeout(this.flashTimer);
    this.flashTimer = window.setTimeout(() => {
      this.flashingHighlightId = null;
      this.renderHighlightsForActiveSection();
    }, 1600);
  }

  private renderHighlightsForActiveSection(): void {
    const entry = this.getActiveContentEntry();
    const doc = entry?.doc;
    const overlayer = entry?.overlayer;
    if (!doc || !overlayer) return;

    for (const oldId of this.renderedHighlightIds) overlayer.remove(oldId);
    this.renderedHighlightIds.clear();

    const isDark = READER_THEMES[this.typography.theme]?.isDark ?? false;
    for (const hl of this.highlights) {
      if (this.toOpfSpineHref(hl.spine_href) !== this.activeSpineHref) continue;
      const range = resolveHighlightRange(doc, hl);
      if (!range || range.collapsed) continue;
      try {
        overlayer.add(hl.id, range, drawSemanticHighlight, {
          color: hl.color, isDark, flash: hl.id === this.flashingHighlightId,
        });
        this.renderedHighlightIds.add(hl.id);
      } catch { /* ignore detached range */ }
    }
  }

  private redrawOverlayer(): void {
    this.getActiveContentEntry()?.overlayer?.redraw();
  }

  async goTo(target: string | number | { fraction: number }): Promise<boolean> {
    if (this.destroyed || !this.view) return false;
    if (typeof target === 'object' && 'fraction' in target) {
      await this.view.goToFraction(Math.max(0, Math.min(1, target.fraction)));
      return true;
    }
    const resolved = await this.view.goTo(
      typeof target === 'string' && !CFI.isCFI.test(target) ? this.toFoliateTargetHref(target) : target,
    );
    return Boolean(resolved);
  }

  async goToHighlight(hl: AdapterHighlight): Promise<void> {
    if (this.destroyed || !this.view) return;
    let resolved: unknown = null;
    try { resolved = await this.view.goTo(hl.cfi); } catch { resolved = null; }
    if (!resolved) {
      await this.goTo(this.toOpfSpineHref(hl.spine_href));
      const fallback = this.activeDoc ? resolveHighlightRange(this.activeDoc, hl) : null;
      if (fallback && this.view.renderer?.scrollToAnchor) await this.view.renderer.scrollToAnchor(fallback);
    }
    this.flashHighlight(hl.id);
  }

  async next(): Promise<void> { if (!this.destroyed && this.view) await this.view.next(); }
  async prev(): Promise<void> { if (!this.destroyed && this.view) await this.view.prev(); }

  async nextChapter(): Promise<void> {
    if (this.destroyed || !this.view) return;
    if (this.view.renderer?.nextSection) await this.view.renderer.nextSection();
    else if (this.activeSectionIndex + 1 < this.sectionIndexToSpineHref.length) await this.view.goTo(this.activeSectionIndex + 1);
  }

  async prevChapter(): Promise<void> {
    if (this.destroyed || !this.view) return;
    if (this.view.renderer?.prevSection) await this.view.renderer.prevSection();
    else if (this.activeSectionIndex > 0) await this.view.goTo(this.activeSectionIndex - 1);
  }

  clearSelection(): void {
    this.lastSelectionKey = '';
    try { this.view?.deselect(); } catch { /* ignore */ }
    this.callbacks.onTextSelect?.(null);
  }

  destroy(): void {
    this.destroyed = true;
    if (this.selectionTimer !== null) { window.clearTimeout(this.selectionTimer); this.selectionTimer = null; }
    if (this.flashTimer !== null) { window.clearTimeout(this.flashTimer); this.flashTimer = null; }
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
    if (this.view) {
      try { this.view.close(); this.view.book?.destroy?.(); } catch { /* ignore */ }
      this.view.remove();
      this.view = null;
    }
    this.activeDoc = null;
    this.activeBlocks = [];
  }
}

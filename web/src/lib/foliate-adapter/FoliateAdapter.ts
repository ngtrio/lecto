import '../../../vendor/foliate-js/view.js';
import * as CFI from '../../../vendor/foliate-js/epubcfi.js';
import type { Overlayer } from '../../../vendor/foliate-js/overlayer.js';
import type {
  FoliateBook,
  FoliateContentEntry,
  FoliateTocItem,
  View as FoliateViewElement,
} from '../../../vendor/foliate-js/view.js';
import {
  applyTranslationsToDocument,
  buildReaderStylesheet,
  clearChapterTranslationsInDoc,
  HIGHLIGHT_COLORS,
  mountBilingualPlaceholders,
  READER_THEMES,
  setChapterSkeletonLoading,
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
  AdapterLocator,
  AdapterTocItem,
  BilingualMode,
  ExtractedBlock,
  TranslatedBlockInput,
  TypographyPrefs,
  ViewportRect,
} from './types';

const SVG_NS = 'http://www.w3.org/2000/svg';

function normalizePathSegments(path: string): string {
  const stack: string[] = [];
  for (const seg of path.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') stack.pop();
    else stack.push(seg);
  }
  return stack.join('/');
}

/**
 * Mirrors Rust `backend/src/epub/mod.rs::normalize_rel_href` so `spine_href`
 * values emitted by FoliateAdapter match backend `chapter_translations` and
 * `highlights` 100% identically even when the OPF lives inside `OEBPS/`.
 */
export function normalizeRelHref(raw: string): string {
  const stripped = raw.split('#')[0] ?? raw;
  let decoded = stripped.trim();
  try {
    decoded = decodeURIComponent(decoded);
  } catch {
    // Keep raw string if malformed percent-encoding
  }
  return normalizePathSegments(decoded);
}

function normalizePrintPageLabel(raw: string | undefined | null): string | null {
  if (!raw) return null;
  const cleaned = raw.trim().replace(/^(?:page|p\.?)\s*/i, '').trim();
  return cleaned || null;
}

function drawSemanticHighlight(
  rects: DOMRectList | DOMRect[],
  options: Record<string, unknown> = {},
): SVGElement {
  const colorKey = String(options.color ?? 'yellow');
  const isDark = Boolean(options.isDark);
  const flash = Boolean(options.flash);
  const palette = HIGHLIGHT_COLORS[colorKey] ?? HIGHLIGHT_COLORS.yellow;

  const g = document.createElementNS(SVG_NS, 'g');
  g.setAttribute('fill', isDark ? palette.dark : palette.light);
  if (flash) {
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
  theme: 'paper',
  font: 'serif',
  fontSize: 18,
  lineHeight: 1.75,
  layout: 'single',
  margin: 'medium',
  bilingualFontScale: 0.91,
  bilingualOpacity: 0.88,
};

/**
 * Deep module encapsulating `<foliate-view>`, iframe DOM, non-destructive `<lecto-tr>`
 * bilingual mounting, CFI filtering, SVG overlayer highlights, and host-coordinate
 * selection/tap/keyboard bridging. Business components never touch iframe DOM.
 */
export class FoliateAdapter {
  private container: HTMLElement;
  private callbacks: AdapterCallbacks;
  private view: FoliateViewElement | null = null;
  private destroyed = false;

  private typography: TypographyPrefs = { ...DEFAULT_TYPOGRAPHY };
  private bilingualMode: BilingualMode = 'original';

  // Bidirectional OPF-relative spineHref <-> section index maps
  private sectionIndexToSpineHref: string[] = [];
  private spineHrefToSectionIndex = new Map<string, number>();
  private foliateIdToSpineHref = new Map<string, string>();
  private sectionTitles = new Map<string, string>();
  private printPageTotal: string | null = null;

  // Currently loaded section state
  private activeSectionIndex = -1;
  private activeSpineHref = '';
  private activeDoc: Document | null = null;
  private activeBlocks: ExtractedBlock[] = [];
  private activeChapterUnitPerBlock: number[] = [];
  private activeChapterUnitPrefix: number[] = [];
  private activeChapterTotalUnits = 0;
  private activeChapterUnitLabel: '词' | '字' = '词';
  private lastLocator: AdapterLocator | null = null;

  // Cached chapter translations & loading flags keyed by normalized OPF-relative spineHref
  private chapterTranslations = new Map<string, Map<number, TranslatedBlockInput>>();
  private loadingChapters = new Set<string>();

  // Highlights for the current book
  private highlights: AdapterHighlight[] = [];
  private renderedHighlightIds = new Set<string>();
  private flashingHighlightId: string | null = null;
  private flashTimer: number | null = null;

  private boundDocs = new WeakSet<Document>();
  private resizeObserver: ResizeObserver | null = null;
  private selectionDebounceTimer: number | null = null;

  constructor(container: HTMLElement, callbacks: AdapterCallbacks = {}) {
    this.container = container;
    this.callbacks = callbacks;

    this.resizeObserver = new ResizeObserver(() => {
      if (!this.destroyed && this.view?.renderer) {
        this.applyLayoutAttributes();
      }
    });
    this.resizeObserver.observe(container);
  }

  async open(
    bookSource: string | Blob | Promise<Blob>,
    initialTarget?: string | null,
    initialMode?: BilingualMode,
    initialPrefs?: Partial<TypographyPrefs>,
  ): Promise<{ toc: AdapterTocItem[]; spineHrefs: string[] }> {
    if (this.destroyed) {
      return { toc: [], spineHrefs: [] };
    }
    if (initialMode) this.bilingualMode = initialMode;
    if (initialPrefs) {
      this.typography = { ...this.typography, ...initialPrefs };
    }

    let blob: Blob;
    try {
      if (typeof bookSource === 'string') {
        // Fetch EPUB with credentials so HttpOnly session cookie is always sent
        const res = await fetch(bookSource, { credentials: 'include' });
        if (!res.ok) {
          throw new Error(`加载电子书文件失败 (${res.status})`);
        }
        blob = await res.blob();
      } else {
        blob = await bookSource;
      }
    } catch (err) {
      if (this.destroyed) {
        return { toc: [], spineHrefs: [] };
      }
      throw err;
    }
    if (this.destroyed) {
      return { toc: [], spineHrefs: [] };
    }
    const file = new File([blob], 'book.epub', {
      type: blob.type || 'application/epub+zip',
    });

    const view = document.createElement('foliate-view') as FoliateViewElement;
    view.style.display = 'block';
    view.style.width = '100%';
    view.style.height = '100%';
    this.container.replaceChildren(view);
    this.view = view;

    await view.open(file);
    if (this.destroyed) {
      view.close();
      return { toc: [], spineHrefs: [] };
    }

    this.buildHrefMaps(view.book);
    this.patchViewCfiFiltering(view);
    this.bindViewEvents(view);
    this.applyLayoutAttributes();
    view.renderer?.setStyles?.(buildReaderStylesheet(this.typography));

    const toc = this.buildNormalizedToc(view.book.toc ?? []);

    // Navigate to initial target (CFI or OPF-relative href) or book start
    let navigated = false;
    if (initialTarget) {
      try {
        navigated = await this.goTo(initialTarget);
      } catch {
        navigated = false;
      }
    }
    if (!navigated && !this.destroyed) {
      await view.init({ showTextStart: true });
    }

    return {
      toc,
      spineHrefs: [...this.sectionIndexToSpineHref],
    };
  }

  private buildHrefMaps(book: FoliateBook): void {
    this.sectionIndexToSpineHref = [];
    this.spineHrefToSectionIndex.clear();
    this.foliateIdToSpineHref.clear();
    this.sectionTitles.clear();

    // Extract raw OPF-relative manifest hrefs directly from OPF XML
    const opfRawHrefById = new Map<string, string>();
    const opf = book.resources?.opf;
    if (opf) {
      const items = opf.getElementsByTagName('item');
      for (const item of Array.from(items)) {
        const id = item.getAttribute('id');
        const rawHref = item.getAttribute('href');
        if (id && rawHref) {
          opfRawHrefById.set(id, normalizeRelHref(rawHref));
        }
      }
    }

    const spineList = book.resources?.spine ?? [];
    for (let i = 0; i < book.sections.length; i++) {
      const section = book.sections[i];
      const foliateNorm = normalizeRelHref(section.id);
      const idref = spineList[i]?.idref;
      const opfHref = (idref && opfRawHrefById.get(idref)) || foliateNorm;

      this.sectionIndexToSpineHref[i] = opfHref;
      this.spineHrefToSectionIndex.set(opfHref, i);
      this.foliateIdToSpineHref.set(section.id, opfHref);
      this.foliateIdToSpineHref.set(foliateNorm, opfHref);
    }

    // Collect TOC titles keyed by normalized OPF-relative href
    const walkToc = (items: FoliateTocItem[]) => {
      for (const item of items) {
        if (item.href) {
          const base = this.toOpfSpineHref(item.href);
          if (base && !this.sectionTitles.has(base)) {
            this.sectionTitles.set(base, item.label.trim());
          }
        }
        if (item.subitems?.length) walkToc(item.subitems);
      }
    };
    if (book.toc) walkToc(book.toc);

    // Capture last print-edition page label if EPUB 3 `page-list` is present
    const pageList = (book as unknown as { pageList?: FoliateTocItem[] }).pageList;
    this.printPageTotal = null;
    if (Array.isArray(pageList) && pageList.length > 0) {
      for (let i = pageList.length - 1; i >= 0; i--) {
        const cleaned = normalizePrintPageLabel(pageList[i]?.label);
        if (cleaned) {
          this.printPageTotal = cleaned;
          break;
        }
      }
    }
  }

  private toOpfSpineHref(href: string): string {
    const base = normalizeRelHref(href);
    const mapped = this.foliateIdToSpineHref.get(href.split('#')[0] ?? href) ??
      this.foliateIdToSpineHref.get(base);
    if (mapped) return mapped;
    if (this.spineHrefToSectionIndex.has(base)) return base;
    // Suffix match fallback (e.g., OEBPS/text/ch01.xhtml -> text/ch01.xhtml)
    for (const opfHref of this.sectionIndexToSpineHref) {
      if (base.endsWith('/' + opfHref) || opfHref.endsWith('/' + base)) {
        return opfHref;
      }
    }
    return base;
  }

  private toFoliateTargetHref(target: string): string {
    const [rawPath, hash] = target.split('#');
    const normPath = normalizeRelHref(rawPath);
    const idx = this.spineHrefToSectionIndex.get(normPath);
    if (idx !== undefined && this.view?.book.sections[idx]) {
      const foliateId = this.view.book.sections[idx].id;
      return hash ? `${foliateId}#${hash}` : foliateId;
    }
    // Suffix match fallback
    if (this.view?.book.sections) {
      for (const sec of this.view.book.sections) {
        const secNorm = normalizeRelHref(sec.id);
        if (secNorm === normPath || secNorm.endsWith('/' + normPath)) {
          return hash ? `${sec.id}#${hash}` : sec.id;
        }
      }
    }
    return target;
  }

  private buildNormalizedToc(items: FoliateTocItem[]): AdapterTocItem[] {
    return items.map((item) => {
      const rawHref = item.href ?? '';
      const [, hash] = rawHref.split('#');
      const opfBase = rawHref ? this.toOpfSpineHref(rawHref) : '';
      return {
        title: (item.label ?? '').trim() || 'Untitled',
        href: opfBase ? (hash ? `${opfBase}#${hash}` : opfBase) : '',
        children: item.subitems?.length ? this.buildNormalizedToc(item.subitems) : [],
      };
    });
  }

  /**
   * Patches `view.getCFI` and `view.resolveCFI` to ALWAYS apply `lectoCfiFilter`
   * so all `<lecto-tr data-lecto-tr="1">` nodes are invisible to CFI generation
   * and restoration across all 4 bilingual modes.
   */
  private patchViewCfiFiltering(view: FoliateViewElement): void {
    const origResolveCFI = view.resolveCFI.bind(view);

    view.getCFI = (index: number, range?: Range): string => {
      const section = view.book?.sections?.[index];
      const baseCFI = section?.cfi ?? CFI.fake.fromIndex(index);
      if (!range) return baseCFI;
      const doc = range.startContainer?.ownerDocument;
      if (!doc) return CFI.joinIndir(baseCFI, CFI.fromRange(range));
      return rangeToFilteredCfi(doc, baseCFI, range);
    };

    view.resolveCFI = (cfi: string) => {
      const resolved = origResolveCFI(cfi);
      const origAnchor = resolved.anchor;
      return {
        index: resolved.index,
        anchor: (doc: Document) => filteredCfiToRange(doc, cfi) ?? origAnchor(doc),
      };
    };
  }

  private bindViewEvents(view: FoliateViewElement): void {
    view.addEventListener('load', ((e: CustomEvent<{ doc: Document; index: number }>) => {
      if (this.destroyed) return;
      const { doc, index } = e.detail;
      this.handleSectionLoad(doc, index);
    }) as EventListener);

    view.addEventListener('create-overlay', ((e: CustomEvent<{ index: number }>) => {
      if (this.destroyed) return;
      if (e.detail.index === this.activeSectionIndex) {
        this.renderHighlightsForActiveSection();
      }
    }) as EventListener);

    view.addEventListener('show-annotation', ((
      e: CustomEvent<{ value: string; index: number; range?: Range }>,
    ) => {
      if (this.destroyed) return;
      const { value, range } = e.detail;
      const rect = range ? this.rangeToHostViewportRect(range) : this.fallbackCenterRect();
      this.callbacks.onHighlightClick?.({ highlightId: value, rect });
    }) as EventListener);

    view.addEventListener('relocate', ((
      e: CustomEvent<{
        fraction?: number;
        section?: { current: number; total: number };
        tocItem?: { label?: string; href?: string };
        pageItem?: { label?: string; href?: string };
        location?: { current?: number; next?: number; total?: number };
        time?: { section?: number; total?: number };
        cfi?: string;
        range?: Range;
      }>,
    ) => {
      if (this.destroyed) return;
      const detail = e.detail;
      const sectionIndex = detail.section?.current ?? this.activeSectionIndex;
      const sectionCount =
        detail.section?.total ?? Math.max(1, this.sectionIndexToSpineHref.length);
      const spineHref =
        this.sectionIndexToSpineHref[sectionIndex] ?? this.activeSpineHref ?? '';
      const chapterTitle =
        detail.tocItem?.label?.trim() ||
        this.sectionTitles.get(spineHref) ||
        `Section ${sectionIndex + 1}`;

      // In translated mode, make sure CFI always points to the paired original block
      let cfi = detail.cfi ?? '';
      if (this.bilingualMode === 'translated' && this.activeDoc) {
        const anchor = this.findFirstVisibleAnchor(this.activeDoc, 'translated');
        if (anchor?.cfi) cfi = anchor.cfi;
      }

      const totalProgression = Math.max(0, Math.min(1, detail.fraction ?? 0));
      const { progression, chapterPage, chapterPages } = this.computeSectionMetrics();
      const printPage = normalizePrintPageLabel(detail.pageItem?.label);
      const chapterTotalCount = this.activeChapterTotalUnits;
      const chapterCountUnit = this.activeChapterUnitLabel;
      const chapterReadCount = this.computeChapterReadCount(
        detail.range,
        progression,
        chapterPage,
        chapterPages,
      );
      const chapterMinutesLeft = this.computeChapterMinutesLeft(
        chapterReadCount,
        chapterTotalCount,
        chapterCountUnit,
        detail.time?.section,
      );
      const locTotal =
        typeof detail.location?.total === 'number' && detail.location.total > 0
          ? detail.location.total
          : null;
      const locCurrent =
        locTotal !== null && typeof detail.location?.current === 'number'
          ? Math.max(1, Math.min(locTotal, detail.location.current + 1))
          : null;

      const locator: AdapterLocator = {
        cfi,
        spineHref,
        chapterTitle,
        sectionIndex,
        sectionCount,
        progression,
        totalProgression,
        chapterPage,
        chapterPages,
        printPage,
        printPageTotal: this.printPageTotal,
        chapterReadCount,
        chapterTotalCount,
        chapterCountUnit,
        chapterMinutesLeft,
        locationCurrent: locCurrent,
        locationTotal: locTotal,
      };
      this.lastLocator = locator;
      this.callbacks.onRelocate?.(locator);
    }) as EventListener);
  }

  private computeSectionMetrics(): {
    progression: number;
    chapterPage: number | null;
    chapterPages: number | null;
  } {
    const renderer = this.view?.renderer as unknown as {
      page?: number;
      pages?: number;
      start?: number;
      size?: number;
      viewSize?: number;
      scrolled?: boolean;
    } | null;
    if (!renderer) {
      return { progression: 0, chapterPage: null, chapterPages: null };
    }
    if (renderer.scrolled) {
      const viewSize = renderer.viewSize ?? 0;
      const viewportSize = renderer.size ?? 0;
      if (viewSize <= 0 || viewSize <= viewportSize + 8) {
        return { progression: 1, chapterPage: null, chapterPages: null };
      }
      const maxScroll = Math.max(1, viewSize - viewportSize);
      const progression = Math.max(0, Math.min(1, (renderer.start ?? 0) / maxScroll));
      return { progression, chapterPage: null, chapterPages: null };
    }
    const pages = renderer.pages ?? 0;
    if (pages > 2) {
      const chapterPages = Math.max(1, pages - 2);
      const chapterPage = Math.max(1, Math.min(chapterPages, renderer.page ?? 1));
      const progression =
        chapterPages <= 1 ? 1 : Math.max(0, Math.min(1, (chapterPage - 1) / (chapterPages - 1)));
      return { progression, chapterPage, chapterPages };
    }
    return { progression: 0, chapterPage: null, chapterPages: null };
  }

  private computeChapterReadCount(
    range: Range | undefined,
    progression: number,
    chapterPage: number | null,
    chapterPages: number | null,
  ): number {
    const total = this.activeChapterTotalUnits;
    if (total <= 0) return 0;
    if (
      (chapterPage !== null && chapterPages !== null && chapterPage >= chapterPages) ||
      progression >= 0.99
    ) {
      return total;
    }

    if (range && this.activeBlocks.length > 0) {
      try {
        let lastStarted = -1;
        for (let i = 0; i < this.activeBlocks.length; i++) {
          const el = this.activeBlocks[i].element;
          if (!el.isConnected) continue;
          // comparePoint(el, 0) <= 0 means element starts before or inside visible range
          if (range.comparePoint(el, 0) <= 0) {
            lastStarted = i;
          } else {
            break;
          }
        }
        if (lastStarted >= 0) {
          const prevSum = lastStarted > 0 ? this.activeChapterUnitPrefix[lastStarted - 1] : 0;
          const blkUnits = this.activeChapterUnitPerBlock[lastStarted] ?? 0;
          const blkEl = this.activeBlocks[lastStarted].element;
          // If the visible range ends inside this block, interpolate within it; else count full block
          let blkRatio = 1;
          if (blkEl.contains(range.endContainer)) {
            const fullLen = Math.max(1, this.activeBlocks[lastStarted].text.length);
            if (range.endContainer.nodeType === 3) {
              blkRatio = Math.max(0.15, Math.min(1, range.endOffset / fullLen));
            } else {
              blkRatio = 0.6;
            }
          }
          return Math.max(0, Math.min(total, Math.round(prevSum + blkUnits * blkRatio)));
        }
      } catch {
        // Fall through to progression estimate if range belongs to a transitioning document
      }
    }

    return Math.max(0, Math.min(total, Math.round(progression * total)));
  }

  private computeChapterMinutesLeft(
    readCount: number,
    totalCount: number,
    unit: '词' | '字',
    foliateSectionMinutes: number | undefined,
  ): number | null {
    if (totalCount > 0) {
      const remaining = Math.max(0, totalCount - readCount);
      if (remaining === 0) return 0;
      const unitsPerMin = unit === '字' ? 380 : 220;
      return Math.max(1, Math.ceil(remaining / unitsPerMin));
    }
    if (typeof foliateSectionMinutes === 'number' && Number.isFinite(foliateSectionMinutes)) {
      return Math.max(0, Math.ceil(foliateSectionMinutes));
    }
    return null;
  }

  private handleSectionLoad(doc: Document, index: number): void {
    const spineHref = this.sectionIndexToSpineHref[index] ?? '';
    this.activeSectionIndex = index;
    this.activeSpineHref = spineHref;
    this.activeDoc = doc;

    // 1. Apply bilingual CSS mode attributes immediately
    setDocumentBilingualMode(doc, this.bilingualMode);

    // 2. Deterministically extract TranslatableBlocks (100% aligned with Rust backend)
    const blocks = extractBlocksFromDocument(doc);
    this.activeBlocks = blocks;
    const unitStats = countReadableUnits(blocks.map((b) => b.text));
    this.activeChapterUnitPerBlock = unitStats.perBlock;
    this.activeChapterUnitPrefix = unitStats.prefix;
    this.activeChapterTotalUnits = unitStats.total;
    this.activeChapterUnitLabel = unitStats.unit;

    // 3. Mount non-destructive <lecto-tr data-lecto-tr="1"> placeholders
    mountBilingualPlaceholders(doc, blocks);

    // 4. Re-apply cached chapter translations if already fetched
    const cachedMap = this.chapterTranslations.get(spineHref);
    if (cachedMap && cachedMap.size > 0) {
      applyTranslationsToDocument(doc, blocks, Array.from(cachedMap.values()), false);
    }
    if (this.loadingChapters.has(spineHref)) {
      setChapterSkeletonLoading(doc, blocks, true);
    }

    // 5. Bind iframe interactions (text selection, tap zones, keyboard forwarding)
    this.bindDocumentEvents(doc, index, spineHref);

    // 6. Render highlights for this chapter (overlayer may attach right after load)
    requestAnimationFrame(() => {
      if (!this.destroyed && this.activeDoc === doc) {
        this.renderHighlightsForActiveSection();
      }
    });

    const chapterTitle =
      this.sectionTitles.get(spineHref) || `Section ${index + 1}`;

    this.callbacks.onChapterLoad?.(spineHref, {
      spineHref,
      sectionIndex: index,
      chapterTitle,
      blockCount: blocks.length,
      blocks: blocks.map((b) => ({
        block_index: b.blockIndex,
        source_hash: b.sourceHash,
        text: b.text,
      })),
    });
  }

  private bindDocumentEvents(doc: Document, sectionIndex: number, spineHref: string): void {
    if (this.boundDocs.has(doc)) return;
    this.boundDocs.add(doc);

    const emitCurrentSelection = () => {
      if (this.destroyed || this.activeDoc !== doc || !this.view) return;
      const sel = doc.defaultView?.getSelection();
      if (!sel || sel.rangeCount === 0 || sel.isCollapsed) {
        return;
      }
      const range = sel.getRangeAt(0);
      if (
        isInsideLectoTr(range.startContainer) ||
        isInsideLectoTr(range.endContainer)
      ) {
        return;
      }

      const rawText = range.toString().trim();
      if (!rawText) return;

      const baseCfi =
        this.view.book.sections[sectionIndex]?.cfi ?? CFI.fake.fromIndex(sectionIndex);
      const cfi = rangeToFilteredCfi(doc, baseCfi, range);
      const blockIndex = findContainingBlockIndex(range.startContainer);
      const quoteCtx = extractTextQuoteContext(doc, range);
      const rect = this.rangeToHostViewportRect(range);
      const chapterTitle =
        this.sectionTitles.get(spineHref) || `Section ${sectionIndex + 1}`;

      this.callbacks.onTextSelect?.({
        spineHref,
        chapterTitle,
        cfi,
        blockIndex,
        quotedText: quoteCtx.quotedText || rawText,
        prefixContext: quoteCtx.prefixContext,
        suffixContext: quoteCtx.suffixContext,
        sentenceContext: quoteCtx.sentenceContext,
        rect,
      });
    };

    // Desktop mouseup selection
    doc.addEventListener('mouseup', () => {
      window.setTimeout(emitCurrentSelection, 10);
    });

    // Mobile touch selection & handle adjustment
    doc.addEventListener('selectionchange', () => {
      if (this.selectionDebounceTimer !== null) {
        window.clearTimeout(this.selectionDebounceTimer);
      }
      this.selectionDebounceTimer = window.setTimeout(() => {
        const sel = doc.defaultView?.getSelection();
        if (!sel || sel.rangeCount === 0 || sel.isCollapsed) {
          return;
        }
        emitCurrentSelection();
      }, 220);
    });

    // Tap zones (left / center / right) ignoring links, highlights, and text selection
    doc.addEventListener('click', (e: MouseEvent) => {
      if (this.destroyed) return;
      const target = e.target as Element | null;
      if (target?.closest?.('a[href]')) return;

      // Check if clicking an existing highlight in overlayer
      const content = this.getActiveContentEntry();
      if (content?.overlayer) {
        const [hitKey] = content.overlayer.hitTest({ x: e.clientX, y: e.clientY });
        if (hitKey) return;
      }

      // If user just finished dragging a text selection, do not treat as tap
      const sel = doc.defaultView?.getSelection();
      if (sel && !sel.isCollapsed && sel.toString().trim().length > 0) {
        return;
      }

      // Map iframe click X to host container ratio
      const containerRect = this.container.getBoundingClientRect();
      const frameRect = this.getActiveFrameRect();
      const hostX = frameRect ? frameRect.left + e.clientX : e.clientX;
      const relX =
        containerRect.width > 0
          ? (hostX - containerRect.left) / containerRect.width
          : 0.5;
      const isMobile = window.innerWidth < 768;
      const edgeThreshold = isMobile ? 0.3 : 0.24;

      if (relX < edgeThreshold) {
        this.callbacks.onTapZone?.('left');
      } else if (relX > 1 - edgeThreshold) {
        this.callbacks.onTapZone?.('right');
      } else {
        this.callbacks.onTapZone?.('center');
      }
    });

    // Forward keyboard shortcuts from inside iframe to host handler
    doc.addEventListener('keydown', (e: KeyboardEvent) => {
      if (this.destroyed) return;
      this.callbacks.onKeyDown?.(e);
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
    const rects = range.getClientRects();
    const rawRect =
      Array.from(rects).find((r) => r.width > 0 && r.height > 0) ??
      range.getBoundingClientRect();
    const frameRect = this.getActiveFrameRect();
    const offsetX = frameRect ? frameRect.left : this.container.getBoundingClientRect().left;
    const offsetY = frameRect ? frameRect.top : this.container.getBoundingClientRect().top;

    const left = offsetX + rawRect.left;
    const top = offsetY + rawRect.top;
    const width = rawRect.width;
    const height = rawRect.height;

    return {
      left,
      top,
      right: left + width,
      bottom: top + height,
      width,
      height,
    };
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

    const setAttrIfChanged = (name: string, value: string) => {
      if (renderer.getAttribute(name) !== value) {
        renderer.setAttribute(name, value);
      }
    };

    const { layout, margin } = this.typography;
    const containerWidth = this.container.clientWidth || window.innerWidth;

    const isScrolled = layout === 'scroll';
    setAttrIfChanged('flow', isScrolled ? 'scrolled' : 'paginated');

    const allowTwoCol = layout === 'two-col' && containerWidth >= 1120;
    setAttrIfChanged('max-column-count', allowTwoCol ? '2' : '1');

    const inlineSizeMap: Record<TypographyPrefs['margin'], string> = {
      narrow: '780px',
      medium: '680px',
      wide: '580px',
    };
    const inlineSize = allowTwoCol ? '600px' : inlineSizeMap[margin] ?? '680px';
    setAttrIfChanged('max-inline-size', inlineSize);

    const gapMap: Record<TypographyPrefs['margin'], string> = {
      narrow: '4%',
      medium: '7%',
      wide: '11%',
    };
    setAttrIfChanged('gap', containerWidth < 768 ? '5%' : gapMap[margin] ?? '7%');
    setAttrIfChanged('margin', containerWidth < 768 ? '28px' : '48px');
  }

  /**
   * Finds the first visible original block (or paired `<lecto-tr>` in translated mode)
   * inside the current host viewport so mode switching can anchor back with zero jump.
   */
  private findFirstVisibleAnchor(
    doc: Document,
    currentMode: BilingualMode,
  ): { blockIndex: number; cfi: string } | null {
    if (!this.view) return null;
    const containerRect = this.container.getBoundingClientRect();
    const frameRect = this.getActiveFrameRect();
    if (!frameRect) return null;

    const baseCfi =
      this.view.book.sections[this.activeSectionIndex]?.cfi ??
      CFI.fake.fromIndex(this.activeSectionIndex);

    const selector =
      currentMode === 'translated'
        ? `lecto-tr[${LECTO_TR_ATTR}="1"]`
        : `[${LECTO_BLOCK_ATTR}]`;
    const nodes = Array.from(doc.querySelectorAll(selector));

    let bestEl: Element | null = null;
    let bestScore = Infinity;

    for (const el of nodes) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) continue;
      const hostLeft = frameRect.left + r.left;
      const hostRight = frameRect.left + r.right;
      const hostTop = frameRect.top + r.top;
      const hostBottom = frameRect.top + r.bottom;

      const horizVisible =
        hostRight > containerRect.left + 4 && hostLeft < containerRect.right - 4;
      const vertVisible =
        hostBottom > containerRect.top + 4 && hostTop < containerRect.bottom - 4;
      if (!horizVisible || !vertVisible) continue;

      // Prefer leftmost visible column, then topmost block
      const colBucket = Math.floor(Math.max(0, hostLeft - containerRect.left) / 280);
      const score = colBucket * 10000 + Math.max(0, hostTop - containerRect.top);
      if (score < bestScore) {
        bestScore = score;
        bestEl = el;
      }
    }

    if (!bestEl) return null;
    const attrVal =
      currentMode === 'translated'
        ? bestEl.getAttribute('data-block-index')
        : bestEl.getAttribute(LECTO_BLOCK_ATTR);
    const blockIndex = attrVal !== null ? Number.parseInt(attrVal, 10) : NaN;
    if (Number.isNaN(blockIndex)) return null;

    const origEl = doc.querySelector(`[${LECTO_BLOCK_ATTR}="${blockIndex}"]`);
    if (!origEl) return null;

    const range = doc.createRange();
    range.setStart(origEl, 0);
    range.collapse(true);
    const cfi = rangeToFilteredCfi(doc, baseCfi, range);
    return { blockIndex, cfi };
  }

  async setBilingualMode(mode: BilingualMode): Promise<void> {
    if (this.destroyed) return;
    const prevMode = this.bilingualMode;
    this.bilingualMode = mode;

    const doc = this.activeDoc;
    if (!doc || !this.view) return;

    // 1. Lock onto first visible original CFI / block BEFORE toggling CSS mode
    const anchor = this.findFirstVisibleAnchor(doc, prevMode);

    // 2. Apply pure CSS attribute switch
    setDocumentBilingualMode(doc, mode);

    // 3. Re-layout paginator / scroll height
    this.view.renderer?.render?.();
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    if (this.destroyed || this.activeDoc !== doc) return;

    // 4. Anchor back to the exact locked position so there is zero jump
    if (anchor && this.view.renderer?.scrollToAnchor) {
      let target: Range | Element | null = null;
      if (mode === 'translated') {
        const trEl = doc.querySelector(
          `lecto-tr[${LECTO_TR_ATTR}="1"][data-block-index="${anchor.blockIndex}"]`,
        );
        const origEl = doc.querySelector(`[${LECTO_BLOCK_ATTR}="${anchor.blockIndex}"]`);
        const trRect = trEl?.getBoundingClientRect();
        target = trEl && trRect && (trRect.width > 0 || trRect.height > 0) ? trEl : origEl;
      } else {
        target =
          filteredCfiToRange(doc, anchor.cfi) ??
          doc.querySelector(`[${LECTO_BLOCK_ATTR}="${anchor.blockIndex}"]`);
      }

      if (target) {
        await this.view.renderer.scrollToAnchor(target);
      }
    }

    // 5. Redraw highlights after re-pagination
    this.redrawOverlayer();
  }

  setTypography(prefs: TypographyPrefs): void {
    const layoutChanged =
      prefs.layout !== this.typography.layout || prefs.margin !== this.typography.margin;
    const themeChanged = prefs.theme !== this.typography.theme;
    this.typography = { ...prefs };

    if (!this.view?.renderer) return;
    if (layoutChanged) {
      this.applyLayoutAttributes();
    }
    this.view.renderer.setStyles?.(buildReaderStylesheet(this.typography));
    if (themeChanged) {
      this.renderHighlightsForActiveSection();
    } else {
      requestAnimationFrame(() => this.redrawOverlayer());
    }
  }

  setChapterTranslating(spineHref: string, loading: boolean, forceClear = false): void {
    const norm = this.toOpfSpineHref(spineHref);
    if (forceClear) {
      this.chapterTranslations.delete(norm);
    }
    if (loading) {
      this.loadingChapters.add(norm);
    } else {
      this.loadingChapters.delete(norm);
    }

    if (this.activeDoc && this.activeSpineHref === norm) {
      if (forceClear) {
        clearChapterTranslationsInDoc(this.activeDoc, this.activeBlocks);
      }
      setChapterSkeletonLoading(this.activeDoc, this.activeBlocks, loading);
      this.redrawOverlayer();
    }
  }

  applyChapterTranslations(spineHref: string, blocks: TranslatedBlockInput[]): void {
    const norm = this.toOpfSpineHref(spineHref);
    let map = this.chapterTranslations.get(norm);
    if (!map) {
      map = new Map<number, TranslatedBlockInput>();
      this.chapterTranslations.set(norm, map);
    }
    for (const blk of blocks) {
      map.set(blk.block_index, blk);
    }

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
    if (this.flashTimer !== null) {
      window.clearTimeout(this.flashTimer);
    }
    this.flashTimer = window.setTimeout(() => {
      this.flashingHighlightId = null;
      this.renderHighlightsForActiveSection();
    }, 1600);
  }

  private renderHighlightsForActiveSection(): void {
    const entry = this.getActiveContentEntry();
    const doc = entry?.doc;
    const overlayer: Overlayer | undefined = entry?.overlayer;
    if (!doc || !overlayer) return;

    // Clear previous highlights
    for (const oldId of this.renderedHighlightIds) {
      overlayer.remove(oldId);
    }
    this.renderedHighlightIds.clear();

    const isDark = READER_THEMES[this.typography.theme]?.isDark ?? false;
    const chapterHighlights = this.highlights.filter(
      (h) => this.toOpfSpineHref(h.spine_href) === this.activeSpineHref,
    );

    for (const hl of chapterHighlights) {
      const range = resolveHighlightRange(doc, hl);
      if (!range || range.collapsed) continue;
      try {
        overlayer.add(hl.id, range, drawSemanticHighlight, {
          color: hl.color,
          isDark,
          flash: hl.id === this.flashingHighlightId,
        });
        this.renderedHighlightIds.add(hl.id);
      } catch {
        // Ignore unrenderable detached range
      }
    }
  }

  private redrawOverlayer(): void {
    const entry = this.getActiveContentEntry();
    entry?.overlayer?.redraw();
  }

  async goTo(target: string | number | { fraction: number }): Promise<boolean> {
    if (this.destroyed || !this.view) return false;
    if (typeof target === 'number') {
      const resolved = await this.view.goTo(target);
      return Boolean(resolved);
    }
    if (typeof target === 'object' && 'fraction' in target) {
      await this.view.goToFraction(Math.max(0, Math.min(1, target.fraction)));
      return true;
    }
    if (CFI.isCFI.test(target)) {
      const resolved = await this.view.goTo(target);
      return Boolean(resolved);
    }
    const mapped = this.toFoliateTargetHref(target);
    const resolved = await this.view.goTo(mapped);
    return Boolean(resolved);
  }

  async goToHighlight(hl: AdapterHighlight): Promise<void> {
    if (this.destroyed || !this.view) return;
    const targetHref = this.toOpfSpineHref(hl.spine_href);
    let resolved: unknown = null;
    try {
      resolved = await this.view.goTo(hl.cfi);
    } catch {
      resolved = null;
    }
    if (!resolved) {
      await this.goTo(targetHref);
      const doc = this.activeDoc;
      if (doc) {
        const fallbackRange = resolveHighlightRange(doc, hl);
        if (fallbackRange && this.view.renderer?.scrollToAnchor) {
          await this.view.renderer.scrollToAnchor(fallbackRange);
        }
      }
    }
    this.flashHighlight(hl.id);
  }

  async next(): Promise<void> {
    if (this.destroyed || !this.view) return;
    await this.view.next();
  }

  async prev(): Promise<void> {
    if (this.destroyed || !this.view) return;
    await this.view.prev();
  }

  async nextChapter(): Promise<void> {
    if (this.destroyed || !this.view) return;
    if (this.view.renderer?.nextSection) {
      await this.view.renderer.nextSection();
    } else if (this.activeSectionIndex + 1 < this.sectionIndexToSpineHref.length) {
      await this.view.goTo(this.activeSectionIndex + 1);
    }
  }

  async prevChapter(): Promise<void> {
    if (this.destroyed || !this.view) return;
    if (this.view.renderer?.prevSection) {
      await this.view.renderer.prevSection();
    } else if (this.activeSectionIndex > 0) {
      await this.view.goTo(this.activeSectionIndex - 1);
    }
  }

  clearSelection(): void {
    try {
      this.view?.deselect();
    } catch {
      // ignore
    }
    this.callbacks.onTextSelect?.(null);
  }

  getCurrentLocator(): AdapterLocator | null {
    return this.lastLocator;
  }

  getSpineHrefs(): string[] {
    return [...this.sectionIndexToSpineHref];
  }

  destroy(): void {
    this.destroyed = true;
    if (this.selectionDebounceTimer !== null) {
      window.clearTimeout(this.selectionDebounceTimer);
      this.selectionDebounceTimer = null;
    }
    if (this.flashTimer !== null) {
      window.clearTimeout(this.flashTimer);
      this.flashTimer = null;
    }
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
    if (this.view) {
      try {
        this.view.close();
        this.view.book?.destroy?.();
      } catch {
        // ignore teardown errors
      }
      this.view.remove();
      this.view = null;
    }
    this.activeDoc = null;
    this.activeBlocks = [];
  }
}

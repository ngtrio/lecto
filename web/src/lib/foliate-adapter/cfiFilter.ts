import * as CFI from '../../../vendor/foliate-js/epubcfi.js';
import { isHiddenOrPagebreakElement, normalizeWhitespace } from './blockExtractor';

export const LECTO_TR_ATTR = 'data-lecto-tr';
export const LECTO_BLOCK_ATTR = 'data-lecto-block';

const FILTER_ACCEPT = typeof NodeFilter !== 'undefined' ? NodeFilter.FILTER_ACCEPT : 1;
const FILTER_REJECT = typeof NodeFilter !== 'undefined' ? NodeFilter.FILTER_REJECT : 2;

export function isLectoTrElement(node: Node | null): boolean {
  if (!node || node.nodeType !== 1) return false;
  const el = node as Element;
  return (
    el.getAttribute(LECTO_TR_ATTR) === '1' ||
    (el.localName || el.tagName).toLowerCase() === 'lecto-tr'
  );
}

/**
 * Native NodeFilter passed to foliate-js `epubcfi.fromRange` and `epubcfi.toRange`.
 * Completely hides all injected `<lecto-tr data-lecto-tr="1">` nodes from child indexing
 * so CFIs calculated in dual/mask/translated modes are 100% identical to original-only DOM.
 */
export function lectoCfiFilter(node: Node): number {
  return isLectoTrElement(node) ? FILTER_REJECT : FILTER_ACCEPT;
}

export function findLectoTrAncestor(node: Node | null): Element | null {
  let cur: Node | null = node;
  while (cur) {
    if (isLectoTrElement(cur)) return cur as Element;
    cur = cur.parentNode;
  }
  return null;
}

export function isInsideLectoTr(node: Node | null): boolean {
  return findLectoTrAncestor(node) !== null;
}

export function findContainingBlockIndex(node: Node | null): number | null {
  let cur: Node | null = node;
  while (cur) {
    if (cur.nodeType === 1) {
      const el = cur as Element;
      const attr = el.getAttribute(LECTO_BLOCK_ATTR);
      if (attr !== null) {
        const parsed = Number.parseInt(attr, 10);
        if (!Number.isNaN(parsed)) return parsed;
      }
      const trIdx = el.getAttribute('data-block-index');
      if (isLectoTrElement(el) && trIdx !== null) {
        const parsed = Number.parseInt(trIdx, 10);
        if (!Number.isNaN(parsed)) return parsed;
      }
    }
    cur = cur.parentNode;
  }
  return null;
}

/**
 * Ensures a Range lies entirely within original EPUB DOM nodes (never inside `<lecto-tr>`).
 * If a viewport-computed Range starts or ends inside `<lecto-tr>`, snaps that boundary
 * back to the paired original `[data-lecto-block]` element.
 */
export function sanitizeRangeForOriginalDom(doc: Document, range: Range): Range | null {
  const startTr = findLectoTrAncestor(range.startContainer);
  const endTr = findLectoTrAncestor(range.endContainer);
  if (!startTr && !endTr) return range;

  const clean = doc.createRange();

  if (startTr) {
    const idx = startTr.getAttribute('data-block-index');
    const origBlock = idx !== null ? doc.querySelector(`[${LECTO_BLOCK_ATTR}="${idx}"]`) : null;
    if (origBlock) {
      clean.setStart(origBlock, 0);
      if (endTr === startTr || range.collapsed) {
        clean.collapse(true);
        return clean;
      }
    } else if (startTr.previousSibling) {
      clean.setStartAfter(startTr.previousSibling);
    } else if (startTr.parentNode) {
      clean.setStart(startTr.parentNode, 0);
    } else {
      return null;
    }
  } else {
    clean.setStart(range.startContainer, range.startOffset);
  }

  if (endTr) {
    const idx = endTr.getAttribute('data-block-index');
    const origBlock = idx !== null ? doc.querySelector(`[${LECTO_BLOCK_ATTR}="${idx}"]`) : null;
    if (origBlock) {
      clean.setEnd(origBlock, origBlock.childNodes.length);
    } else {
      clean.collapse(true);
    }
  } else {
    clean.setEnd(range.endContainer, range.endOffset);
  }

  return clean;
}

/**
 * Computes a full EPUB CFI (spine base + local path) from a DOM Range while ignoring all
 * `<lecto-tr data-lecto-tr="1">` nodes.
 */
export function rangeToFilteredCfi(doc: Document, baseCfi: string, range: Range): string {
  const clean = sanitizeRangeForOriginalDom(doc, range);
  if (!clean) return baseCfi;
  const localCfi = CFI.fromRange(clean, lectoCfiFilter);
  return CFI.joinIndir(baseCfi, localCfi);
}

/**
 * Resolves a full EPUB CFI (containing a `!` indirection after the OPF spine step)
 * back into a DOM Range inside `doc`, ignoring all `<lecto-tr data-lecto-tr="1">` nodes.
 */
export function filteredCfiToRange(doc: Document, fullCfi: string): Range | null {
  try {
    const parsed = CFI.parse(fullCfi) as
      | { parent?: unknown[]; start?: unknown[]; end?: unknown[] }
      | unknown[];
    const container = Array.isArray(parsed) ? parsed : parsed?.parent;
    if (!container || container.length < 2) return null;
    // Strip the OPF spine step before `!`, leaving only the local document path
    container.shift();
    const range = CFI.toRange(doc, parsed, lectoCfiFilter);
    return range;
  } catch {
    return null;
  }
}

interface TextSegment {
  node: Text;
  start: number;
  end: number;
}

function collectOriginalTextIndex(root: Node): { fullText: string; segments: TextSegment[] } {
  const segments: TextSegment[] = [];
  let offset = 0;
  let fullText = '';

  const walk = (node: Node): void => {
    if (node.nodeType === 1) {
      const el = node as Element;
      const tag = (el.localName || el.tagName).toLowerCase();
      if (
        tag === 'script' ||
        tag === 'style' ||
        isLectoTrElement(el) ||
        isHiddenOrPagebreakElement(el)
      ) {
        return;
      }
      for (let child = el.firstChild; child; child = child.nextSibling) {
        walk(child);
      }
    } else if (node.nodeType === 3) {
      const textNode = node as Text;
      const val = textNode.nodeValue ?? '';
      if (val.length > 0) {
        segments.push({ node: textNode, start: offset, end: offset + val.length });
        fullText += val;
        offset += val.length;
      }
    }
  };

  walk(root);
  return { fullText, segments };
}

function findOffsetInSegments(
  segments: TextSegment[],
  targetNode: Node,
  targetOffset: number,
  isEnd: boolean,
): number | null {
  if (targetNode.nodeType === 3) {
    const seg = segments.find((s) => s.node === targetNode);
    if (seg) return seg.start + Math.min(targetOffset, seg.end - seg.start);
  }
  // Boundary on an element node: resolve via childNodes
  if (targetNode.nodeType === 1) {
    const children = targetNode.childNodes;
    const pivot = children[targetOffset] ?? children[Math.max(0, targetOffset - 1)];
    if (pivot) {
      const firstSeg = segments.find((s) => pivot.contains(s.node) || s.node === pivot);
      if (firstSeg) {
        return isEnd && targetOffset >= children.length ? firstSeg.end : firstSeg.start;
      }
    }
  }
  return null;
}

export interface TextQuoteContext {
  quotedText: string;
  prefixContext: string;
  suffixContext: string;
  sentenceContext: string;
}

/**
 * Extracts W3C TextQuoteSelector (`quotedText`, `prefixContext`, `suffixContext`)
 * and surrounding sentence/block context for AI lookup, strictly excluding `<lecto-tr>`.
 */
export function extractTextQuoteContext(doc: Document, range: Range): TextQuoteContext {
  const root = doc.body ?? doc.documentElement;
  const { fullText, segments } = collectOriginalTextIndex(root);
  const startGlobal = findOffsetInSegments(segments, range.startContainer, range.startOffset, false);
  const endGlobal = findOffsetInSegments(segments, range.endContainer, range.endOffset, true);

  let quotedText = '';
  let prefixContext = '';
  let suffixContext = '';

  if (startGlobal !== null && endGlobal !== null && endGlobal >= startGlobal) {
    quotedText = fullText.slice(startGlobal, endGlobal);
    prefixContext = fullText.slice(Math.max(0, startGlobal - 32), startGlobal);
    suffixContext = fullText.slice(endGlobal, Math.min(fullText.length, endGlobal + 32));
  } else {
    quotedText = range.toString();
  }

  // Extract containing block sentence context for AI lookup
  let sentenceContext = '';
  const blockIndex = findContainingBlockIndex(range.startContainer);
  if (blockIndex !== null) {
    const blockEl = doc.querySelector(`[${LECTO_BLOCK_ATTR}="${blockIndex}"]`);
    if (blockEl) {
      const { fullText: blockText } = collectOriginalTextIndex(blockEl);
      sentenceContext = normalizeWhitespace(blockText);
    }
  }
  if (!sentenceContext && startGlobal !== null && endGlobal !== null) {
    const ctxStart = Math.max(0, startGlobal - 160);
    const ctxEnd = Math.min(fullText.length, endGlobal + 160);
    sentenceContext = normalizeWhitespace(fullText.slice(ctxStart, ctxEnd));
  }
  if (sentenceContext.length > 500) {
    const qPos = sentenceContext.indexOf(normalizeWhitespace(quotedText));
    if (qPos >= 0) {
      const sliceStart = Math.max(0, qPos - 180);
      const sliceEnd = Math.min(sentenceContext.length, qPos + quotedText.length + 180);
      sentenceContext = sentenceContext.slice(sliceStart, sliceEnd);
    } else {
      sentenceContext = sentenceContext.slice(0, 500);
    }
  }

  return {
    quotedText: quotedText.trim(),
    prefixContext,
    suffixContext,
    sentenceContext: sentenceContext || quotedText.trim(),
  };
}

function buildRangeFromOffsets(
  doc: Document,
  segments: TextSegment[],
  startOffset: number,
  endOffset: number,
): Range | null {
  let startSeg: TextSegment | null = null;
  let endSeg: TextSegment | null = null;
  for (const seg of segments) {
    if (!startSeg && startOffset >= seg.start && startOffset <= seg.end) {
      startSeg = seg;
    }
    if (endOffset >= seg.start && endOffset <= seg.end) {
      endSeg = seg;
      break;
    }
  }
  if (!startSeg || !endSeg) return null;
  const range = doc.createRange();
  range.setStart(startSeg.node, startOffset - startSeg.start);
  range.setEnd(endSeg.node, endOffset - endSeg.start);
  return range;
}

function scoreMatch(
  fullText: string,
  pos: number,
  len: number,
  prefix: string,
  suffix: string,
): number {
  let score = 0;
  if (prefix) {
    const actualPrefix = fullText.slice(Math.max(0, pos - prefix.length), pos);
    const minL = Math.min(actualPrefix.length, prefix.length);
    for (let i = 1; i <= minL; i++) {
      if (actualPrefix[actualPrefix.length - i] === prefix[prefix.length - i]) score += 1;
      else break;
    }
  }
  if (suffix) {
    const actualSuffix = fullText.slice(pos + len, pos + len + suffix.length);
    const minL = Math.min(actualSuffix.length, suffix.length);
    for (let i = 0; i < minL; i++) {
      if (actualSuffix[i] === suffix[i]) score += 1;
      else break;
    }
  }
  return score;
}

function searchInSubtree(
  doc: Document,
  root: Node,
  quotedText: string,
  prefixContext: string,
  suffixContext: string,
): Range | null {
  if (!quotedText) return null;
  const { fullText, segments } = collectOriginalTextIndex(root);
  if (!fullText) return null;

  const positions: number[] = [];
  let searchFrom = 0;
  while (searchFrom <= fullText.length) {
    const idx = fullText.indexOf(quotedText, searchFrom);
    if (idx === -1) break;
    positions.push(idx);
    searchFrom = idx + 1;
  }

  if (positions.length === 0) {
    // Normalized whitespace fallback (handles line-break differences inside quoted_text)
    const normQuote = normalizeWhitespace(quotedText);
    if (!normQuote) return null;
    // Build a collapsed-whitespace index mapping back to fullText offsets
    const normChars: string[] = [];
    const origOffsets: number[] = [];
    let inSpace = false;
    for (let i = 0; i < fullText.length; i++) {
      const ch = fullText[i];
      if (/\p{White_Space}/u.test(ch)) {
        if (!inSpace && normChars.length > 0) {
          normChars.push(' ');
          origOffsets.push(i);
          inSpace = true;
        }
      } else {
        normChars.push(ch);
        origOffsets.push(i);
        inSpace = false;
      }
    }
    const normFull = normChars.join('');
    const idx = normFull.indexOf(normQuote);
    if (idx === -1) return null;
    const rawStart = origOffsets[idx];
    const lastNormIdx = idx + normQuote.length - 1;
    const rawEnd = (origOffsets[lastNormIdx] ?? rawStart) + 1;
    return buildRangeFromOffsets(doc, segments, rawStart, rawEnd);
  }

  let bestPos = positions[0];
  let bestScore = -1;
  for (const pos of positions) {
    const s = scoreMatch(fullText, pos, quotedText.length, prefixContext, suffixContext);
    if (s > bestScore) {
      bestScore = s;
      bestPos = pos;
    }
  }

  return buildRangeFromOffsets(doc, segments, bestPos, bestPos + quotedText.length);
}

/**
 * W3C TextQuoteSelector fallback anchor when CFI resolution fails or drifts.
 */
export function anchorByTextQuoteSelector(
  doc: Document,
  selector: {
    quoted_text: string;
    prefix_context?: string;
    suffix_context?: string;
    block_index?: number | null;
  },
): Range | null {
  const prefix = selector.prefix_context ?? '';
  const suffix = selector.suffix_context ?? '';

  if (selector.block_index != null) {
    const blockEl = doc.querySelector(`[${LECTO_BLOCK_ATTR}="${selector.block_index}"]`);
    if (blockEl) {
      const range = searchInSubtree(doc, blockEl, selector.quoted_text, prefix, suffix);
      if (range) return range;
    }
  }

  const root = doc.body ?? doc.documentElement;
  return root ? searchInSubtree(doc, root, selector.quoted_text, prefix, suffix) : null;
}

/**
 * Primary highlight resolver: tries filtered CFI first, verifies quoted text alignment,
 * and seamlessly falls back to TextQuoteSelector re-anchoring if CFI fails or drifts.
 */
export function resolveHighlightRange(
  doc: Document,
  highlight: {
    cfi: string;
    quoted_text: string;
    prefix_context?: string;
    suffix_context?: string;
    block_index?: number | null;
  },
): Range | null {
  const cfiRange = filteredCfiToRange(doc, highlight.cfi);
  if (cfiRange && !cfiRange.collapsed) {
    const restoredNorm = normalizeWhitespace(cfiRange.toString());
    const expectedNorm = normalizeWhitespace(highlight.quoted_text);
    if (!expectedNorm || restoredNorm === expectedNorm || restoredNorm.includes(expectedNorm)) {
      return cfiRange;
    }
  }
  return anchorByTextQuoteSelector(doc, highlight) ?? cfiRange;
}

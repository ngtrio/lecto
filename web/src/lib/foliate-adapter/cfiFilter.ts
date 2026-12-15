import * as CFI from '../../../vendor/foliate-js/epubcfi.js';
import { isHiddenOrPagebreakElement, normalizeWhitespace } from './blockExtractor';

export const LECTO_TR_ATTR = 'data-lecto-tr';
export const LECTO_BLOCK_ATTR = 'data-lecto-block';

const FILTER_ACCEPT = typeof NodeFilter !== 'undefined' ? NodeFilter.FILTER_ACCEPT : 1;
const FILTER_REJECT = typeof NodeFilter !== 'undefined' ? NodeFilter.FILTER_REJECT : 2;

export function isLectoTrElement(node: Node | null): boolean {
  if (!node || node.nodeType !== 1) return false;
  const el = node as Element;
  return el.getAttribute(LECTO_TR_ATTR) === '1' || (el.localName || el.tagName).toLowerCase() === 'lecto-tr';
}

export const lectoCfiFilter = (node: Node): number =>
  isLectoTrElement(node) ? FILTER_REJECT : FILTER_ACCEPT;

const asElement = (node: Node | null): Element | null =>
  !node ? null : node.nodeType === 1 ? (node as Element) : node.parentElement;

export const findLectoTrAncestor = (node: Node | null): Element | null =>
  asElement(node)?.closest(`lecto-tr,[${LECTO_TR_ATTR}="1"]`) ?? null;

export const isInsideLectoTr = (node: Node | null): boolean => findLectoTrAncestor(node) !== null;

export function findContainingBlockIndex(node: Node | null): number | null {
  const hit = asElement(node)?.closest(
    `[${LECTO_BLOCK_ATTR}],lecto-tr[data-block-index],[${LECTO_TR_ATTR}="1"][data-block-index]`,
  );
  if (!hit) return null;
  const raw = hit.getAttribute(LECTO_BLOCK_ATTR) ?? hit.getAttribute('data-block-index');
  const parsed = raw !== null ? Number.parseInt(raw, 10) : NaN;
  return Number.isNaN(parsed) ? null : parsed;
}

const findOriginalBlock = (doc: Document, trEl: Element): Element | null => {
  const idx = trEl.getAttribute('data-block-index');
  return idx !== null ? doc.querySelector(`[${LECTO_BLOCK_ATTR}="${idx}"]`) : null;
};

/** Snaps any Range boundary inside `<lecto-tr>` back to its paired original block. */
export function sanitizeRangeForOriginalDom(doc: Document, range: Range): Range | null {
  const startTr = findLectoTrAncestor(range.startContainer);
  const endTr = findLectoTrAncestor(range.endContainer);
  if (!startTr && !endTr) return range;

  const clean = doc.createRange();
  if (startTr) {
    const origBlock = findOriginalBlock(doc, startTr);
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
    const origBlock = findOriginalBlock(doc, endTr);
    if (origBlock) clean.setEnd(origBlock, origBlock.childNodes.length);
    else clean.collapse(true);
  } else {
    clean.setEnd(range.endContainer, range.endOffset);
  }
  return clean;
}

export function rangeToFilteredCfi(doc: Document, baseCfi: string, range: Range): string {
  const clean = sanitizeRangeForOriginalDom(doc, range);
  if (!clean) return baseCfi;
  return CFI.joinIndir(baseCfi, CFI.fromRange(clean, lectoCfiFilter));
}

export function filteredCfiToRange(doc: Document, fullCfi: string): Range | null {
  try {
    const parsed = CFI.parse(fullCfi) as { parent?: unknown[] } | unknown[];
    const container = Array.isArray(parsed) ? parsed : parsed?.parent;
    if (!container || container.length < 2) return null;
    container.shift();
    return CFI.toRange(doc, parsed, lectoCfiFilter);
  } catch {
    return null;
  }
}

interface TextSegment { node: Text; start: number; end: number; }

function collectOriginalTextIndex(root: Node): { fullText: string; segments: TextSegment[] } {
  const segments: TextSegment[] = [];
  const chunks: string[] = [];
  let offset = 0;

  const walk = (node: Node): void => {
    if (node.nodeType === 1) {
      const el = node as Element;
      const tag = (el.localName || el.tagName).toLowerCase();
      if (tag === 'script' || tag === 'style' || isLectoTrElement(el) || isHiddenOrPagebreakElement(el)) return;
      for (let child = el.firstChild; child; child = child.nextSibling) walk(child);
    } else if (node.nodeType === 3) {
      const val = node.nodeValue ?? '';
      if (val.length > 0) {
        segments.push({ node: node as Text, start: offset, end: offset + val.length });
        chunks.push(val);
        offset += val.length;
      }
    }
  };
  walk(root);
  return { fullText: chunks.join(''), segments };
}

function findOffsetInSegments(segments: TextSegment[], targetNode: Node, targetOffset: number, isEnd: boolean): number | null {
  if (targetNode.nodeType === 3) {
    const seg = segments.find((s) => s.node === targetNode);
    if (seg) return seg.start + Math.min(targetOffset, seg.end - seg.start);
  }
  if (targetNode.nodeType === 1) {
    const children = targetNode.childNodes;
    const pivot = children[targetOffset] ?? children[Math.max(0, targetOffset - 1)];
    if (pivot) {
      const seg = segments.find((s) => pivot.contains(s.node) || s.node === pivot);
      if (seg) return isEnd && targetOffset >= children.length ? seg.end : seg.start;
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

  let sentenceContext = '';
  const blockIndex = findContainingBlockIndex(range.startContainer);
  const blockEl = blockIndex !== null ? doc.querySelector(`[${LECTO_BLOCK_ATTR}="${blockIndex}"]`) : null;
  if (blockEl) {
    sentenceContext = normalizeWhitespace(collectOriginalTextIndex(blockEl).fullText);
  } else if (startGlobal !== null && endGlobal !== null) {
    sentenceContext = normalizeWhitespace(fullText.slice(Math.max(0, startGlobal - 160), Math.min(fullText.length, endGlobal + 160)));
  }
  if (sentenceContext.length > 500) {
    const qPos = sentenceContext.indexOf(normalizeWhitespace(quotedText));
    sentenceContext = qPos >= 0
      ? sentenceContext.slice(Math.max(0, qPos - 180), Math.min(sentenceContext.length, qPos + quotedText.length + 180))
      : sentenceContext.slice(0, 500);
  }

  const trimmed = quotedText.trim();
  return { quotedText: trimmed, prefixContext, suffixContext, sentenceContext: sentenceContext || trimmed };
}

function buildRangeFromOffsets(doc: Document, segments: TextSegment[], startOffset: number, endOffset: number): Range | null {
  const startSeg = segments.find((s) => startOffset >= s.start && startOffset <= s.end);
  const endSeg = segments.find((s) => endOffset >= s.start && endOffset <= s.end);
  if (!startSeg || !endSeg) return null;
  const range = doc.createRange();
  range.setStart(startSeg.node, startOffset - startSeg.start);
  range.setEnd(endSeg.node, endOffset - endSeg.start);
  return range;
}

function scoreMatch(fullText: string, pos: number, len: number, prefix: string, suffix: string): number {
  let score = 0;
  for (let i = 1; i <= Math.min(pos, prefix.length); i++) {
    if (fullText[pos - i] === prefix[prefix.length - i]) score += 1;
    else break;
  }
  const end = pos + len;
  for (let i = 0; i < Math.min(fullText.length - end, suffix.length); i++) {
    if (fullText[end + i] === suffix[i]) score += 1;
    else break;
  }
  return score;
}

function searchInSubtree(doc: Document, root: Node, quotedText: string, prefix: string, suffix: string): Range | null {
  if (!quotedText) return null;
  const { fullText, segments } = collectOriginalTextIndex(root);
  if (!fullText) return null;

  const positions: number[] = [];
  for (let from = 0; from <= fullText.length; ) {
    const idx = fullText.indexOf(quotedText, from);
    if (idx === -1) break;
    positions.push(idx);
    from = idx + 1;
  }

  if (positions.length === 0) {
    const normQuote = normalizeWhitespace(quotedText);
    if (!normQuote) return null;
    const normChars: string[] = [];
    const origOffsets: number[] = [];
    let inSpace = false;
    for (let i = 0; i < fullText.length; i++) {
      const ch = fullText[i];
      if (/\p{White_Space}/u.test(ch)) {
        if (!inSpace && normChars.length > 0) { normChars.push(' '); origOffsets.push(i); inSpace = true; }
      } else {
        normChars.push(ch); origOffsets.push(i); inSpace = false;
      }
    }
    const idx = normChars.join('').indexOf(normQuote);
    if (idx === -1) return null;
    const rawStart = origOffsets[idx];
    return buildRangeFromOffsets(doc, segments, rawStart, (origOffsets[idx + normQuote.length - 1] ?? rawStart) + 1);
  }

  let bestPos = positions[0];
  let bestScore = -1;
  for (const pos of positions) {
    const s = scoreMatch(fullText, pos, quotedText.length, prefix, suffix);
    if (s > bestScore) { bestScore = s; bestPos = pos; }
  }
  return buildRangeFromOffsets(doc, segments, bestPos, bestPos + quotedText.length);
}

export function anchorByTextQuoteSelector(
  doc: Document,
  selector: { quoted_text: string; prefix_context?: string; suffix_context?: string; block_index?: number | null },
): Range | null {
  const prefix = selector.prefix_context ?? '';
  const suffix = selector.suffix_context ?? '';
  if (selector.block_index != null) {
    const blockEl = doc.querySelector(`[${LECTO_BLOCK_ATTR}="${selector.block_index}"]`);
    const range = blockEl ? searchInSubtree(doc, blockEl, selector.quoted_text, prefix, suffix) : null;
    if (range) return range;
  }
  const root = doc.body ?? doc.documentElement;
  return root ? searchInSubtree(doc, root, selector.quoted_text, prefix, suffix) : null;
}

export function resolveHighlightRange(
  doc: Document,
  highlight: { cfi: string; quoted_text: string; prefix_context?: string; suffix_context?: string; block_index?: number | null },
): Range | null {
  const cfiRange = filteredCfiToRange(doc, highlight.cfi);
  if (cfiRange && !cfiRange.collapsed) {
    const restored = normalizeWhitespace(cfiRange.toString());
    const expected = normalizeWhitespace(highlight.quoted_text);
    if (!expected || restored === expected || restored.includes(expected)) return cfiRange;
  }
  return anchorByTextQuoteSelector(doc, highlight) ?? cfiRange;
}

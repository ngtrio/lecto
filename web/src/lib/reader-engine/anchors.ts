/**
 * Clean block-offset anchor serialization, TextQuoteSelector verification,
 * and selection context extraction for the self-built DOM reader.
 *
 * Anchor formats:
 * - Reading position: `b:{blockIndex}`
 * - Block highlight:  `b:{startBlock}:{startOffset}-b:{endBlock}:{endOffset}`
 * - Non-block range:  `t:{startOffset}-{endOffset}`
 */

export const LECTO_BLOCK_ATTR = 'data-lecto-block';
export const LECTO_TR_ATTR = 'data-lecto-tr';
export const LECTO_UI_ATTR = 'data-lecto-ui';

const BLOCK_RANGE_RE = /^b:(\d+):(\d+)-b:(\d+):(\d+)$/;
const BLOCK_POS_RE = /^b:(\d+)$/;
const TEXT_RANGE_RE = /^t:(\d+)-(\d+)$/;

function normalizeWhitespace(s: string): string {
  return s.replace(/\s+/g, ' ').trim();
}

export function isInsideTranslation(node: Node | null): boolean {
  let cur: Node | null = node;
  while (cur) {
    if (cur.nodeType === 1) {
      const el = cur as Element;
      if (el.hasAttribute(LECTO_TR_ATTR) || el.hasAttribute(LECTO_UI_ATTR)) return true;
    }
    cur = cur.parentNode;
  }
  return false;
}

export function findContainingBlockElement(node: Node | null): HTMLElement | null {
  let cur: Node | null = node;
  while (cur) {
    if (cur.nodeType === 1 && (cur as Element).hasAttribute(LECTO_BLOCK_ATTR)) {
      return cur as HTMLElement;
    }
    cur = cur.parentNode;
  }
  return null;
}

function getBlockIndex(el: Element | null): number | null {
  if (!el) return null;
  const raw = el.getAttribute(LECTO_BLOCK_ATTR);
  if (raw === null) return null;
  const n = Number.parseInt(raw, 10);
  return Number.isNaN(n) ? null : n;
}

export function parseBlockIndexFromAnchor(anchor: string | null | undefined): number | null {
  if (!anchor) return null;
  const m1 = BLOCK_RANGE_RE.exec(anchor.trim());
  if (m1) return Number.parseInt(m1[1], 10);
  const m2 = BLOCK_POS_RE.exec(anchor.trim());
  if (m2) return Number.parseInt(m2[1], 10);
  return null;
}

interface TextSegment {
  node: Text;
  start: number;
  end: number;
}

function collectOriginalTextSegments(root: Node): { segments: TextSegment[]; fullText: string } {
  const segments: TextSegment[] = [];
  let offset = 0;
  let fullText = '';
  const doc = root.ownerDocument ?? document;
  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      return isInsideTranslation(node) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
    },
  });
  let cur = walker.nextNode();
  while (cur) {
    const text = cur as Text;
    const val = text.nodeValue ?? '';
    if (val.length > 0) {
      segments.push({ node: text, start: offset, end: offset + val.length });
      fullText += val;
      offset += val.length;
    }
    cur = walker.nextNode();
  }
  return { segments, fullText };
}

function boundaryOffsetInRoot(root: Node, container: Node, offset: number): number | null {
  if (!root.contains(container)) return null;
  const doc = root.ownerDocument ?? document;
  try {
    const probe = doc.createRange();
    probe.setStart(root, 0);
    probe.setEnd(container, offset);
    // Measure length excluding any `.lecto-tr` nodes inside `probe`
    const { segments } = collectOriginalTextSegments(root);
    let total = 0;
    for (const seg of segments) {
      const cmpStart = probe.comparePoint(seg.node, 0);
      if (cmpStart > 0) break;
      const cmpEnd = probe.comparePoint(seg.node, seg.node.length);
      if (cmpEnd <= 0) {
        total += seg.node.length;
      } else if (container === seg.node) {
        total += offset;
        break;
      } else {
        // container is an ancestor element splitting inside this segment's tree position
        const sub = doc.createRange();
        sub.setStart(seg.node, 0);
        sub.setEnd(container, offset);
        total += Math.min(seg.node.length, sub.toString().length);
        break;
      }
    }
    return total;
  } catch {
    return null;
  }
}

function offsetToDomPoint(segments: TextSegment[], targetOffset: number, preferEnd: boolean): { node: Text; offset: number } | null {
  if (segments.length === 0) return null;
  const clamped = Math.max(0, Math.min(targetOffset, segments[segments.length - 1].end));
  for (const seg of segments) {
    if (preferEnd ? clamped <= seg.end : clamped < seg.end) {
      return { node: seg.node, offset: Math.max(0, clamped - seg.start) };
    }
  }
  const last = segments[segments.length - 1];
  return { node: last.node, offset: last.node.length };
}

/** Builds a Range from original-text offsets (translation nodes excluded) within start/end segment lists. */
function rangeFromOffsets(startSegs: TextSegment[], startOffset: number, endSegs: TextSegment[], endOffset: number): Range | null {
  const startPt = offsetToDomPoint(startSegs, startOffset, false);
  const endPt = offsetToDomPoint(endSegs, endOffset, true);
  if (!startPt || !endPt) return null;
  const range = startPt.node.ownerDocument.createRange();
  range.setStart(startPt.node, startPt.offset);
  range.setEnd(endPt.node, endPt.offset);
  return range;
}

export function serializeRangeAnchor(articleEl: HTMLElement, range: Range): { anchor: string; blockIndex: number | null } {
  const startBlockEl = findContainingBlockElement(range.startContainer);
  const endBlockEl = findContainingBlockElement(range.endContainer);
  const startIdx = getBlockIndex(startBlockEl);
  const endIdx = getBlockIndex(endBlockEl);

  if (startBlockEl && endBlockEl && startIdx !== null && endIdx !== null) {
    const startOff = boundaryOffsetInRoot(startBlockEl, range.startContainer, range.startOffset);
    const endOff = boundaryOffsetInRoot(endBlockEl, range.endContainer, range.endOffset);
    if (startOff !== null && endOff !== null && (endIdx > startIdx || endOff > startOff)) {
      return { anchor: `b:${startIdx}:${startOff}-b:${endIdx}:${endOff}`, blockIndex: startIdx };
    }
  }

  const startOff = boundaryOffsetInRoot(articleEl, range.startContainer, range.startOffset) ?? 0;
  const endOff = boundaryOffsetInRoot(articleEl, range.endContainer, range.endOffset) ?? startOff;
  return { anchor: `t:${startOff}-${Math.max(startOff, endOff)}`, blockIndex: startIdx };
}

function findQuoteRangeInRoot(
  root: Node,
  quotedText: string,
  prefixContext = '',
  suffixContext = '',
): Range | null {
  const target = normalizeWhitespace(quotedText);
  if (!target) return null;

  const { segments, fullText } = collectOriginalTextSegments(root);
  if (!fullText) return null;

  // Build normalized string with char-index map back to raw offsets
  const normChars: string[] = [];
  const normToRaw: number[] = [];
  let prevSpace = true;
  for (let i = 0; i < fullText.length; i++) {
    const ch = fullText[i];
    if (/\s/.test(ch)) {
      if (!prevSpace) {
        normChars.push(' ');
        normToRaw.push(i);
        prevSpace = true;
      }
    } else {
      normChars.push(ch);
      normToRaw.push(i);
      prevSpace = false;
    }
  }
  while (normChars.length > 0 && normChars[normChars.length - 1] === ' ') {
    normChars.pop();
    normToRaw.pop();
  }
  const normFull = normChars.join('');
  if (!normFull) return null;

  const matches: number[] = [];
  let pos = normFull.indexOf(target);
  while (pos !== -1) {
    matches.push(pos);
    pos = normFull.indexOf(target, pos + 1);
  }
  if (matches.length === 0) return null;

  let bestPos = matches[0];
  if (matches.length > 1) {
    const pre = normalizeWhitespace(prefixContext);
    const suf = normalizeWhitespace(suffixContext);
    let bestScore = -1;
    for (const m of matches) {
      let score = 0;
      if (pre) {
        const before = normFull.slice(Math.max(0, m - pre.length - 8), m);
        if (before.endsWith(pre) || before.includes(pre)) score += 2;
      }
      if (suf) {
        const after = normFull.slice(m + target.length, m + target.length + suf.length + 8);
        if (after.startsWith(suf) || after.includes(suf)) score += 2;
      }
      if (score > bestScore) {
        bestScore = score;
        bestPos = m;
      }
    }
  }

  const rawStart = normToRaw[bestPos];
  const rawEndLast = normToRaw[bestPos + target.length - 1];
  if (rawStart === undefined || rawEndLast === undefined) return null;

  return rangeFromOffsets(segments, rawStart, segments, rawEndLast + 1);
}

export function resolveAnchorToRange(
  articleEl: HTMLElement,
  anchor: string,
  quote?: { quotedText?: string; prefixContext?: string; suffixContext?: string; blockIndex?: number | null },
): Range | null {
  const trimmed = anchor.trim();
  const expected = quote?.quotedText ? normalizeWhitespace(quote.quotedText) : '';
  const matchesQuote = (range: Range | null): range is Range =>
    Boolean(range && !range.collapsed && (!expected || normalizeWhitespace(range.toString()).includes(expected)));

  const mBlock = BLOCK_RANGE_RE.exec(trimmed);
  if (mBlock) {
    const startIdx = Number.parseInt(mBlock[1], 10);
    const startOff = Number.parseInt(mBlock[2], 10);
    const endIdx = Number.parseInt(mBlock[3], 10);
    const endOff = Number.parseInt(mBlock[4], 10);
    const startEl = articleEl.querySelector<HTMLElement>(`[${LECTO_BLOCK_ATTR}="${startIdx}"]`);
    const endEl = startIdx === endIdx ? startEl : articleEl.querySelector<HTMLElement>(`[${LECTO_BLOCK_ATTR}="${endIdx}"]`);
    if (startEl && endEl) {
      const startSegs = collectOriginalTextSegments(startEl).segments;
      const endSegs = startIdx === endIdx ? startSegs : collectOriginalTextSegments(endEl).segments;
      const range = rangeFromOffsets(startSegs, startOff, endSegs, endOff);
      if (matchesQuote(range)) return range;
    }
  }

  const mText = TEXT_RANGE_RE.exec(trimmed);
  if (mText) {
    const start = Number.parseInt(mText[1], 10);
    const end = Number.parseInt(mText[2], 10);
    const { segments } = collectOriginalTextSegments(articleEl);
    const range = end > start ? rangeFromOffsets(segments, start, segments, end) : null;
    if (matchesQuote(range)) return range;
  }

  // Fallback by TextQuoteSelector (block-scoped first, then chapter-scoped)
  if (expected) {
    const blkIdx = quote?.blockIndex ?? parseBlockIndexFromAnchor(trimmed);
    if (blkIdx !== null && blkIdx !== undefined) {
      const blkEl = articleEl.querySelector<HTMLElement>(`[${LECTO_BLOCK_ATTR}="${blkIdx}"]`);
      if (blkEl) {
        const found = findQuoteRangeInRoot(blkEl, expected, quote?.prefixContext, quote?.suffixContext);
        if (found) return found;
      }
    }
    return findQuoteRangeInRoot(articleEl, expected, quote?.prefixContext, quote?.suffixContext);
  }

  return null;
}

function extractContainingSentence(fullText: string, selStart: number, selEnd: number): string {
  const isSentenceEnd = (ch: string) => /[.!?。！？\n]/.test(ch);
  let s = selStart;
  while (s > 0 && !isSentenceEnd(fullText[s - 1])) s -= 1;
  let e = selEnd;
  while (e < fullText.length && !isSentenceEnd(fullText[e])) e += 1;
  if (e < fullText.length && /[.!?。！？]/.test(fullText[e])) e += 1;
  const sentence = normalizeWhitespace(fullText.slice(s, e));
  return sentence.length > 600 ? normalizeWhitespace(fullText.slice(Math.max(0, selStart - 160), Math.min(fullText.length, selEnd + 160))) : sentence;
}

export function extractSelectionContext(
  articleEl: HTMLElement,
  range: Range,
): { quotedText: string; prefixContext: string; suffixContext: string; sentenceContext: string } {
  const startBlock = findContainingBlockElement(range.startContainer);
  const endBlock = findContainingBlockElement(range.endContainer);
  const scopeRoot: Node = startBlock && startBlock === endBlock ? startBlock : articleEl;

  const { fullText } = collectOriginalTextSegments(scopeRoot);
  const startOff = boundaryOffsetInRoot(scopeRoot, range.startContainer, range.startOffset);
  const endOff = boundaryOffsetInRoot(scopeRoot, range.endContainer, range.endOffset);

  if (startOff !== null && endOff !== null && endOff > startOff) {
    const quotedText = normalizeWhitespace(fullText.slice(startOff, endOff));
    const prefixContext = normalizeWhitespace(fullText.slice(Math.max(0, startOff - 36), startOff)).slice(-32);
    const suffixContext = normalizeWhitespace(fullText.slice(endOff, Math.min(fullText.length, endOff + 36))).slice(0, 32);
    const sentenceContext = extractContainingSentence(fullText, startOff, endOff) || quotedText;
    return { quotedText, prefixContext, suffixContext, sentenceContext };
  }

  const raw = normalizeWhitespace(range.toString());
  return { quotedText: raw, prefixContext: '', suffixContext: '', sentenceContext: raw };
}

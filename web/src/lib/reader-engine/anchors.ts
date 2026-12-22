/**
 * Block-offset anchor serialization, TextQuoteSelector fallback, and selection context.
 * Formats: `b:{idx}` | `b:{startIdx}:{startOff}-b:{endIdx}:{endOff}` | `t:{startOff}-{endOff}`.
 */

export const LECTO_BLOCK_ATTR = 'data-lecto-block';
export const LECTO_TR_ATTR = 'data-lecto-tr';
export const LECTO_UI_ATTR = 'data-lecto-ui';

const BLOCK_RANGE_RE = /^b:(\d+):(\d+)-b:(\d+):(\d+)$/;
const BLOCK_POS_RE = /^b:(\d+)$/;
const TEXT_RANGE_RE = /^t:(\d+)-(\d+)$/;
const SKIP_SEL = `[${LECTO_TR_ATTR}],[${LECTO_UI_ATTR}]`;

interface TextSeg { node: Text; start: number; end: number }

const normWs = (s: string) => s.replace(/\s+/g, ' ').trim();
const asElement = (n: Node | null): Element | null => (n?.nodeType === 1 ? (n as Element) : (n?.parentElement ?? null));
const readBlockIdx = (el: Element | null): number | null => {
  const n = Number.parseInt(el?.getAttribute(LECTO_BLOCK_ATTR) ?? '', 10);
  return Number.isNaN(n) ? null : n;
};

export const isInsideTranslation = (n: Node | null): boolean => Boolean(asElement(n)?.closest(SKIP_SEL));
export const findContainingBlockElement = (n: Node | null): HTMLElement | null => asElement(n)?.closest<HTMLElement>(`[${LECTO_BLOCK_ATTR}]`) ?? null;

export function parseBlockIndexFromAnchor(anchor: string | null | undefined): number | null {
  const s = anchor?.trim();
  const m = s ? (BLOCK_RANGE_RE.exec(s) ?? BLOCK_POS_RE.exec(s)) : null;
  return m ? Number(m[1]) : null;
}

function collectOriginalText(root: Node): { segments: TextSeg[]; fullText: string } {
  const segments: TextSeg[] = [];
  let fullText = '';
  const walker = (root.ownerDocument ?? document).createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) => (isInsideTranslation(n) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  for (let cur = walker.nextNode(); cur; cur = walker.nextNode()) {
    const val = (cur as Text).nodeValue ?? '';
    if (!val) continue;
    segments.push({ node: cur as Text, start: fullText.length, end: fullText.length + val.length });
    fullText += val;
  }
  return { segments, fullText };
}

function boundaryOffsetInRoot(root: Node, container: Node, offset: number, collected = collectOriginalText(root)): number | null {
  if (!root.contains(container)) return null;
  try {
    const probe = (root.ownerDocument ?? document).createRange();
    probe.setStart(root, 0);
    probe.setEnd(container, offset);
    for (const seg of collected.segments) {
      if (container === seg.node) return seg.start + offset;
      if (probe.comparePoint(seg.node, 0) > 0) return seg.start;
    }
    return collected.fullText.length;
  } catch {
    return null;
  }
}

function rangeFromOffsets(startSegs: TextSeg[], startOff: number, endSegs: TextSeg[], endOff: number): Range | null {
  const locate = (segs: TextSeg[], off: number, preferEnd: boolean) => {
    if (!segs.length) return null;
    const clamped = Math.max(0, Math.min(off, segs[segs.length - 1].end));
    const seg = segs.find((s) => (preferEnd ? clamped <= s.end : clamped < s.end)) ?? segs[segs.length - 1];
    return { node: seg.node, offset: Math.max(0, clamped - seg.start) };
  };
  const s = locate(startSegs, startOff, false);
  const e = locate(endSegs, endOff, true);
  if (!s || !e) return null;
  const range = s.node.ownerDocument.createRange();
  range.setStart(s.node, s.offset);
  range.setEnd(e.node, e.offset);
  return range;
}

export function serializeRangeAnchor(articleEl: HTMLElement, range: Range): { anchor: string; blockIndex: number | null } {
  const startEl = findContainingBlockElement(range.startContainer);
  const endEl = findContainingBlockElement(range.endContainer);
  const startIdx = readBlockIdx(startEl);
  const endIdx = readBlockIdx(endEl);
  if (startEl && endEl && startIdx !== null && endIdx !== null) {
    const s = boundaryOffsetInRoot(startEl, range.startContainer, range.startOffset);
    const e = boundaryOffsetInRoot(endEl, range.endContainer, range.endOffset);
    if (s !== null && e !== null && (endIdx > startIdx || e > s)) {
      return { anchor: `b:${startIdx}:${s}-b:${endIdx}:${e}`, blockIndex: startIdx };
    }
  }
  const s = boundaryOffsetInRoot(articleEl, range.startContainer, range.startOffset) ?? 0;
  const e = boundaryOffsetInRoot(articleEl, range.endContainer, range.endOffset) ?? s;
  return { anchor: `t:${s}-${Math.max(s, e)}`, blockIndex: startIdx };
}

function findQuoteRangeInRoot(root: Node, quotedText: string, prefix = '', suffix = ''): Range | null {
  const target = normWs(quotedText);
  const { segments, fullText } = target ? collectOriginalText(root) : { segments: [], fullText: '' };
  if (!fullText) return null;

  const normToRaw: number[] = [];
  let normFull = '';
  for (let i = 0, prevSp = true; i < fullText.length; i++) {
    const sp = /\s/.test(fullText[i]);
    if (sp && prevSp) continue;
    normFull += sp ? ' ' : fullText[i];
    normToRaw.push(i);
    prevSp = sp;
  }
  if (normFull.endsWith(' ')) {
    normFull = normFull.slice(0, -1);
    normToRaw.pop();
  }

  const matches: number[] = [];
  for (let pos = normFull.indexOf(target); pos !== -1; pos = normFull.indexOf(target, pos + 1)) matches.push(pos);
  if (!matches.length) return null;

  const pre = normWs(prefix);
  const suf = normWs(suffix);
  const score = (m: number) =>
    (pre && normFull.slice(Math.max(0, m - pre.length - 8), m).includes(pre) ? 2 : 0) +
    (suf && normFull.slice(m + target.length, m + target.length + suf.length + 8).includes(suf) ? 2 : 0);
  const best = matches.length > 1 ? matches.reduce((a, b) => (score(b) > score(a) ? b : a), matches[0]) : matches[0];
  const rawStart = normToRaw[best];
  const rawEnd = normToRaw[best + target.length - 1];
  return rawStart !== undefined && rawEnd !== undefined ? rangeFromOffsets(segments, rawStart, segments, rawEnd + 1) : null;
}

export function resolveAnchorToRange(
  articleEl: HTMLElement,
  anchor: string,
  quote?: { quotedText?: string; prefixContext?: string; suffixContext?: string; blockIndex?: number | null },
): Range | null {
  const trimmed = anchor.trim();
  const expected = quote?.quotedText ? normWs(quote.quotedText) : '';
  const ok = (r: Range | null): r is Range => Boolean(r && !r.collapsed && (!expected || normWs(r.toString()).includes(expected)));

  const mBlock = BLOCK_RANGE_RE.exec(trimmed);
  if (mBlock) {
    const [, si, so, ei, eo] = mBlock.map(Number);
    const startEl = articleEl.querySelector<HTMLElement>(`[${LECTO_BLOCK_ATTR}="${si}"]`);
    const endEl = si === ei ? startEl : articleEl.querySelector<HTMLElement>(`[${LECTO_BLOCK_ATTR}="${ei}"]`);
    if (startEl && endEl) {
      const sSegs = collectOriginalText(startEl).segments;
      const r = rangeFromOffsets(sSegs, so, si === ei ? sSegs : collectOriginalText(endEl).segments, eo);
      if (ok(r)) return r;
    }
  }

  const mText = TEXT_RANGE_RE.exec(trimmed);
  if (mText) {
    const [, s, e] = mText.map(Number);
    const segs = e > s ? collectOriginalText(articleEl).segments : [];
    const r = segs.length ? rangeFromOffsets(segs, s, segs, e) : null;
    if (ok(r)) return r;
  }

  if (!expected) return null;
  const blkIdx = quote?.blockIndex ?? parseBlockIndexFromAnchor(trimmed);
  const blkEl = blkIdx != null ? articleEl.querySelector<HTMLElement>(`[${LECTO_BLOCK_ATTR}="${blkIdx}"]`) : null;
  return (blkEl && findQuoteRangeInRoot(blkEl, expected, quote?.prefixContext, quote?.suffixContext))
    || findQuoteRangeInRoot(articleEl, expected, quote?.prefixContext, quote?.suffixContext);
}

export function extractSelectionContext(
  articleEl: HTMLElement, range: Range,
): { quotedText: string; prefixContext: string; suffixContext: string; sentenceContext: string } {
  const startBlock = findContainingBlockElement(range.startContainer);
  const scopeRoot: Node = startBlock && startBlock === findContainingBlockElement(range.endContainer) ? startBlock : articleEl;
  const collected = collectOriginalText(scopeRoot);
  const { fullText } = collected;
  const s = boundaryOffsetInRoot(scopeRoot, range.startContainer, range.startOffset, collected);
  const e = boundaryOffsetInRoot(scopeRoot, range.endContainer, range.endOffset, collected);
  if (s === null || e === null || e <= s) {
    const raw = normWs(range.toString());
    return { quotedText: raw, prefixContext: '', suffixContext: '', sentenceContext: raw };
  }

  const quotedText = normWs(fullText.slice(s, e));
  let sentStart = s;
  while (sentStart > 0 && !/[.!?。！？\n]/.test(fullText[sentStart - 1])) sentStart--;
  let sentEnd = e;
  while (sentEnd < fullText.length && !/[.!?。！？\n]/.test(fullText[sentEnd])) sentEnd++;
  if (sentEnd < fullText.length && /[.!?。！？]/.test(fullText[sentEnd])) sentEnd++;
  const sentence = normWs(fullText.slice(sentStart, sentEnd));

  return {
    quotedText,
    prefixContext: normWs(fullText.slice(Math.max(0, s - 36), s)).slice(-32),
    suffixContext: normWs(fullText.slice(e, Math.min(fullText.length, e + 36))).slice(0, 32),
    sentenceContext: (sentence.length > 600 ? normWs(fullText.slice(Math.max(0, s - 160), Math.min(fullText.length, e + 160))) : sentence) || quotedText,
  };
}

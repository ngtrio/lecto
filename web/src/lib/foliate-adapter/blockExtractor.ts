import type {
  ExtractedBlock,
  PlainTranslatableBlock,
  TranslatedBlockInput,
} from './types';

const EXCLUDED_TAGS = new Set([
  'script',
  'style',
  'svg',
  'math',
  'pre',
  'noscript',
  'lecto-tr',
]);

const CANDIDATE_TAGS = new Set([
  'p',
  'h1',
  'h2',
  'h3',
  'h4',
  'h5',
  'h6',
  'li',
  'blockquote',
  'figcaption',
  'dt',
  'dd',
  'td',
  'th',
]);

// Standard SHA-256 constants (RFC 6234).
// Pure synchronous implementation so hashing works identically in Node/jsdom tests
// AND over plain-HTTP self-hosted LAN deployments where window.crypto.subtle is unavailable.
const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

const textEncoder = new TextEncoder();

export function sha256Hex(input: string): string {
  const msg = textEncoder.encode(input);
  const bitLen = msg.length * 8;
  const padLen = ((msg.length + 9 + 63) >> 6) << 6;
  const buf = new Uint8Array(padLen);
  buf.set(msg);
  buf[msg.length] = 0x80;

  const view = new DataView(buf.buffer);
  const highBits = Math.floor(bitLen / 0x100000000);
  const lowBits = bitLen >>> 0;
  view.setUint32(padLen - 8, highBits, false);
  view.setUint32(padLen - 4, lowBits, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;

  const w = new Uint32Array(64);

  for (let offset = 0; offset < padLen; offset += 64) {
    for (let i = 0; i < 16; i++) {
      w[i] = view.getUint32(offset + i * 4, false);
    }
    for (let i = 16; i < 64; i++) {
      const s0 =
        ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^
        ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^
        (w[i - 15] >>> 3);
      const s1 =
        ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^
        ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^
        (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }

    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;

    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;

      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }

    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map((n) => n.toString(16).padStart(8, '0'))
    .join('');
}

export function sha256Hex16(input: string): string {
  return sha256Hex(input).slice(0, 16);
}

/**
 * Matches Rust `str::split_whitespace().collect::<Vec<_>>().join(" ")` exactly
 * using Unicode `White_Space` property (including U+00A0 &nbsp;).
 */
export function normalizeWhitespace(raw: string): string {
  return raw
    .replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
    .replace(/\p{White_Space}+/gu, ' ');
}

function getTagName(el: Element): string {
  return (el.localName || el.tagName).toLowerCase();
}

export function isHiddenOrPagebreakElement(el: Element): boolean {
  for (const attr of Array.from(el.attributes)) {
    const k = attr.name.toLowerCase();
    const v = attr.value;
    if (k === 'hidden') {
      const vLower = v.trim().toLowerCase();
      if (vLower !== 'false' && vLower !== 'until-found') {
        return true;
      }
    }
    if (k === 'role' && v.split(/\p{White_Space}+/u).includes('doc-pagebreak')) {
      return true;
    }
    const isEpubType =
      k === 'epub:type' ||
      k.endsWith(':type') ||
      (attr.namespaceURI === 'http://www.idpf.org/2007/ops' &&
        attr.localName.toLowerCase() === 'type');
    if (isEpubType && v.split(/\p{White_Space}+/u).includes('pagebreak')) {
      return true;
    }
  }
  return false;
}

export function isExcludedElement(el: Element): boolean {
  const tag = getTagName(el);
  if (EXCLUDED_TAGS.has(tag)) return true;
  if (el.getAttribute('data-lecto-tr') === '1') return true;
  if (isHiddenOrPagebreakElement(el)) return true;
  if (tag === 'nav') {
    for (const attr of Array.from(el.attributes)) {
      const k = attr.name.toLowerCase();
      const v = attr.value;
      const isType =
        k === 'epub:type' ||
        k.endsWith(':type') ||
        k === 'type' ||
        (attr.namespaceURI === 'http://www.idpf.org/2007/ops' &&
          attr.localName.toLowerCase() === 'type');
      if (
        (isType && v.split(/\p{White_Space}+/u).includes('toc')) ||
        (k === 'role' && v.split(/\p{White_Space}+/u).includes('doc-toc'))
      ) {
        return true;
      }
    }
  }
  return false;
}

function isCandidateTag(tag: string): boolean {
  return CANDIDATE_TAGS.has(tag);
}

function hasCandidateDescendant(el: Element): boolean {
  for (let child = el.firstElementChild; child; child = child.nextElementSibling) {
    if (isExcludedElement(child)) continue;
    if (isCandidateTag(getTagName(child)) || hasCandidateDescendant(child)) {
      return true;
    }
  }
  return false;
}

function collectText(el: Element, parts: string[]): void {
  for (let child = el.firstChild; child; child = child.nextSibling) {
    if (child.nodeType === 3 || child.nodeType === 4) {
      if (child.nodeValue) parts.push(child.nodeValue);
    } else if (child.nodeType === 1) {
      const childEl = child as Element;
      if (!isExcludedElement(childEl)) {
        collectText(childEl, parts);
      }
    }
  }
}

/**
 * Deterministic leaf-block extractor 100% aligned with Rust
 * `backend/src/epub/mod.rs::extract_blocks_from_html`.
 */
export function extractBlocksFromDocument(doc: Document): ExtractedBlock[] {
  const blocks: ExtractedBlock[] = [];
  let nextIndex = 0;

  const walk = (el: Element): void => {
    if (isExcludedElement(el)) return;
    const tag = getTagName(el);
    if (isCandidateTag(tag) && !hasCandidateDescendant(el)) {
      const parts: string[] = [];
      collectText(el, parts);
      const normalized = normalizeWhitespace(parts.join(''));
      if (normalized.length > 0 && /\p{Alphabetic}/u.test(normalized)) {
        blocks.push({
          blockIndex: nextIndex,
          sourceHash: sha256Hex16(normalized),
          text: normalized,
          element: el,
        });
        nextIndex += 1;
      }
      return;
    }
    for (let child = el.firstElementChild; child; child = child.nextElementSibling) {
      walk(child);
    }
  };

  if (doc.documentElement) {
    walk(doc.documentElement);
  }
  return blocks;
}

/**
 * Parses an HTML/XHTML string with HTML5 DOMParser and returns plain serializable
 * blocks matching the Rust `TranslatableBlock` schema for cross-platform Golden Tests.
 */
export function extractBlocksFromHtml(html: string): PlainTranslatableBlock[] {
  const parser = new DOMParser();
  const doc = parser.parseFromString(html, 'text/html');
  return extractBlocksFromDocument(doc).map((b) => ({
    block_index: b.blockIndex,
    source_hash: b.sourceHash,
    text: b.text,
  }));
}

/**
 * Matches server-returned translated blocks to frontend extracted DOM blocks.
 * Strategy:
 *   1. Exact `(block_index, source_hash)` match.
 *   2. Degraded neighbor-window `source_hash` match within `±windowRadius` indices
 *      (handles rare malformed EPUB HTML where browser DOM repair shifts indices).
 *   3. Unique-hash chapter-wide fallback (only when hash appears once among remaining blocks).
 * Never mis-aligns mismatched hashes.
 */
export function matchTranslatedBlocks(
  extracted: ExtractedBlock[],
  translated: TranslatedBlockInput[],
  windowRadius = 5,
): Map<number, TranslatedBlockInput> {
  const matched = new Map<number, TranslatedBlockInput>();
  const usedExtracted = new Set<number>();
  const remaining: TranslatedBlockInput[] = [];

  // Pass 1: exact index + source_hash match
  for (const tb of translated) {
    const candidate = extracted[tb.block_index];
    if (
      candidate &&
      !usedExtracted.has(candidate.blockIndex) &&
      candidate.sourceHash === tb.source_hash
    ) {
      matched.set(candidate.blockIndex, tb);
      usedExtracted.add(candidate.blockIndex);
    } else {
      remaining.push(tb);
    }
  }

  // Pass 2: neighbor window search expanding outward (1, -1, 2, -2, ...)
  const stillUnmatched: TranslatedBlockInput[] = [];
  for (const tb of remaining) {
    let foundIndex: number | null = null;
    for (let delta = 1; delta <= windowRadius; delta++) {
      for (const idx of [tb.block_index + delta, tb.block_index - delta]) {
        const candidate = extracted[idx];
        if (
          candidate &&
          !usedExtracted.has(candidate.blockIndex) &&
          candidate.sourceHash === tb.source_hash
        ) {
          foundIndex = candidate.blockIndex;
          break;
        }
      }
      if (foundIndex !== null) break;
    }

    if (foundIndex !== null) {
      matched.set(foundIndex, tb);
      usedExtracted.add(foundIndex);
    } else {
      stillUnmatched.push(tb);
    }
  }

  // Pass 3: unique hash fallback across remaining unmatched extracted blocks
  if (stillUnmatched.length > 0) {
    const hashToIndices = new Map<string, number[]>();
    for (const blk of extracted) {
      if (usedExtracted.has(blk.blockIndex)) continue;
      const list = hashToIndices.get(blk.sourceHash) ?? [];
      list.push(blk.blockIndex);
      hashToIndices.set(blk.sourceHash, list);
    }
    for (const tb of stillUnmatched) {
      const indices = hashToIndices.get(tb.source_hash);
      if (indices && indices.length === 1 && !usedExtracted.has(indices[0])) {
        matched.set(indices[0], tb);
        usedExtracted.add(indices[0]);
      }
    }
  }

  return matched;
}

const CJK_CHAR_RE = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/gu;
const WORD_RUN_RE = /[\p{L}\p{N}]+(?:['’-][\p{L}\p{N}]+)*/gu;

/**
 * Counts human-readable units per block across a chapter:
 * - CJK characters count as 1 unit each;
 * - Latin/Cyrillic/etc. alphanumeric runs count as 1 word each.
 * Selects `'字'` when CJK makes up >= 30% of chapter content, otherwise `'词'`.
 */
export function countReadableUnits(texts: string[]): {
  total: number;
  unit: '词' | '字';
  perBlock: number[];
  prefix: number[];
} {
  const perBlock: number[] = new Array(texts.length);
  const prefix: number[] = new Array(texts.length);
  let totalCjk = 0;
  let totalWords = 0;
  let running = 0;

  for (let i = 0; i < texts.length; i++) {
    const t = texts[i];
    const cjk = t.match(CJK_CHAR_RE)?.length ?? 0;
    const nonCjk = cjk > 0 ? t.replace(CJK_CHAR_RE, ' ') : t;
    const words = nonCjk.match(WORD_RUN_RE)?.length ?? 0;
    const count = cjk + words;
    totalCjk += cjk;
    totalWords += words;
    running += count;
    perBlock[i] = count;
    prefix[i] = running;
  }

  const unit: '词' | '字' = totalCjk * 10 >= running * 3 && totalCjk > 0 ? '字' : '词';
  return { total: running, unit, perBlock, prefix };
}

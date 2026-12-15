import type { ExtractedBlock, PlainTranslatableBlock, TranslatedBlockInput } from './types';

const EXCLUDED_TAGS = new Set(['script', 'style', 'svg', 'math', 'pre', 'noscript', 'lecto-tr']);
const CANDIDATE_TAGS = new Set([
  'p', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'li', 'blockquote', 'figcaption', 'dt', 'dd', 'td', 'th',
]);

// Standard SHA-256 (RFC 6234), pure sync JS so hashing matches Rust in jsdom AND plain-HTTP LAN.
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
  view.setUint32(padLen - 8, Math.floor(bitLen / 0x100000000), false);
  view.setUint32(padLen - 4, bitLen >>> 0, false);

  let [h0, h1, h2, h3, h4, h5, h6, h7] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
  ];
  const w = new Uint32Array(64);

  for (let offset = 0; offset < padLen; offset += 64) {
    for (let i = 0; i < 16; i++) w[i] = view.getUint32(offset + i * 4, false);
    for (let i = 16; i < 64; i++) {
      const s0 = ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^ ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^ (w[i - 15] >>> 3);
      const s1 = ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^ ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^ (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let [a, b, c, d, e, f, g, h] = [h0, h1, h2, h3, h4, h5, h6, h7];
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const t1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0;
      d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }
    h0 = (h0 + a) >>> 0; h1 = (h1 + b) >>> 0; h2 = (h2 + c) >>> 0; h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0; h5 = (h5 + f) >>> 0; h6 = (h6 + g) >>> 0; h7 = (h7 + h) >>> 0;
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7].map((n) => n.toString(16).padStart(8, '0')).join('');
}

export const sha256Hex16 = (input: string) => sha256Hex(input).slice(0, 16);

export const normalizeWhitespace = (raw: string) =>
  raw.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '').replace(/\p{White_Space}+/gu, ' ');

const getTagName = (el: Element) => (el.localName || el.tagName).toLowerCase();

function isEpubTypeAttr(attr: Attr, allowBareType = false): boolean {
  const k = attr.name.toLowerCase();
  return (
    k === 'epub:type' ||
    k.endsWith(':type') ||
    (allowBareType && k === 'type') ||
    (attr.namespaceURI === 'http://www.idpf.org/2007/ops' && attr.localName.toLowerCase() === 'type')
  );
}

const hasToken = (value: string, token: string) => value.split(/\p{White_Space}+/u).includes(token);

export function isHiddenOrPagebreakElement(el: Element): boolean {
  for (const attr of Array.from(el.attributes)) {
    const k = attr.name.toLowerCase();
    if (k === 'hidden') {
      const v = attr.value.trim().toLowerCase();
      if (v !== 'false' && v !== 'until-found') return true;
    }
    if (k === 'role' && hasToken(attr.value, 'doc-pagebreak')) return true;
    if (isEpubTypeAttr(attr) && hasToken(attr.value, 'pagebreak')) return true;
  }
  return false;
}

export function isExcludedElement(el: Element): boolean {
  const tag = getTagName(el);
  if (EXCLUDED_TAGS.has(tag) || el.getAttribute('data-lecto-tr') === '1' || isHiddenOrPagebreakElement(el)) {
    return true;
  }
  if (tag === 'nav') {
    for (const attr of Array.from(el.attributes)) {
      const k = attr.name.toLowerCase();
      if ((isEpubTypeAttr(attr, true) && hasToken(attr.value, 'toc')) || (k === 'role' && hasToken(attr.value, 'doc-toc'))) {
        return true;
      }
    }
  }
  return false;
}

function hasCandidateDescendant(el: Element): boolean {
  for (let child = el.firstElementChild; child; child = child.nextElementSibling) {
    if (isExcludedElement(child)) continue;
    if (CANDIDATE_TAGS.has(getTagName(child)) || hasCandidateDescendant(child)) return true;
  }
  return false;
}

function collectText(el: Element, parts: string[]): void {
  for (let child = el.firstChild; child; child = child.nextSibling) {
    if (child.nodeType === 3 || child.nodeType === 4) {
      if (child.nodeValue) parts.push(child.nodeValue);
    } else if (child.nodeType === 1 && !isExcludedElement(child as Element)) {
      collectText(child as Element, parts);
    }
  }
}

/** Deterministic leaf-block extractor 100% aligned with Rust `extract_blocks_from_html`. */
export function extractBlocksFromDocument(doc: Document): ExtractedBlock[] {
  const blocks: ExtractedBlock[] = [];
  const walk = (el: Element): void => {
    if (isExcludedElement(el)) return;
    if (CANDIDATE_TAGS.has(getTagName(el)) && !hasCandidateDescendant(el)) {
      const parts: string[] = [];
      collectText(el, parts);
      const text = normalizeWhitespace(parts.join(''));
      if (text.length > 0 && /\p{Alphabetic}/u.test(text)) {
        blocks.push({ blockIndex: blocks.length, sourceHash: sha256Hex16(text), text, element: el });
      }
      return;
    }
    for (let child = el.firstElementChild; child; child = child.nextElementSibling) walk(child);
  };
  if (doc.documentElement) walk(doc.documentElement);
  return blocks;
}

export function extractBlocksFromHtml(html: string): PlainTranslatableBlock[] {
  const doc = new DOMParser().parseFromString(html, 'text/html');
  return extractBlocksFromDocument(doc).map((b) => ({
    block_index: b.blockIndex,
    source_hash: b.sourceHash,
    text: b.text,
  }));
}

/** 3-pass matcher: exact (index, hash) -> ±windowRadius neighbor -> unique remaining hash. */
export function matchTranslatedBlocks(
  extracted: ExtractedBlock[],
  translated: TranslatedBlockInput[],
  windowRadius = 5,
): Map<number, TranslatedBlockInput> {
  const matched = new Map<number, TranslatedBlockInput>();
  const used = new Set<number>();
  const tryMatch = (idx: number, tb: TranslatedBlockInput) => {
    const c = extracted[idx];
    if (!c || used.has(c.blockIndex) || c.sourceHash !== tb.source_hash) return false;
    matched.set(c.blockIndex, tb);
    used.add(c.blockIndex);
    return true;
  };

  const remaining = translated.filter((tb) => !tryMatch(tb.block_index, tb));
  const unmatched: TranslatedBlockInput[] = [];
  for (const tb of remaining) {
    let ok = false;
    for (let d = 1; d <= windowRadius && !ok; d++) {
      ok = tryMatch(tb.block_index + d, tb) || tryMatch(tb.block_index - d, tb);
    }
    if (!ok) unmatched.push(tb);
  }

  if (unmatched.length > 0) {
    const byHash = new Map<string, number[]>();
    for (const blk of extracted) {
      if (used.has(blk.blockIndex)) continue;
      const list = byHash.get(blk.sourceHash) ?? [];
      list.push(blk.blockIndex);
      byHash.set(blk.sourceHash, list);
    }
    for (const tb of unmatched) {
      const list = byHash.get(tb.source_hash);
      if (list?.length === 1) tryMatch(list[0], tb);
    }
  }
  return matched;
}

const CJK_CHAR_RE = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/gu;
const WORD_RUN_RE = /[\p{L}\p{N}]+(?:['’-][\p{L}\p{N}]+)*/gu;

export function countReadableUnits(texts: string[]): {
  total: number;
  unit: '词' | '字';
  perBlock: number[];
  prefix: number[];
} {
  const perBlock = new Array<number>(texts.length);
  const prefix = new Array<number>(texts.length);
  let totalCjk = 0;
  let running = 0;

  for (let i = 0; i < texts.length; i++) {
    const t = texts[i];
    const cjk = t.match(CJK_CHAR_RE)?.length ?? 0;
    const words = (cjk > 0 ? t.replace(CJK_CHAR_RE, ' ') : t).match(WORD_RUN_RE)?.length ?? 0;
    totalCjk += cjk;
    running += cjk + words;
    perBlock[i] = cjk + words;
    prefix[i] = running;
  }

  return {
    total: running,
    unit: totalCjk * 10 >= running * 3 && totalCjk > 0 ? '字' : '词',
    perBlock,
    prefix,
  };
}

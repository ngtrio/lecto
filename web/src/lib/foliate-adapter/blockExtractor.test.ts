import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  countReadableUnits,
  extractBlocksFromDocument,
  extractBlocksFromHtml,
  matchTranslatedBlocks,
  sha256Hex16,
} from './blockExtractor';
import {
  applyTranslationsToDocument,
  buildReaderStylesheet,
  mountBilingualPlaceholders,
} from './bilingualLayer';
import {
  anchorByTextQuoteSelector,
  filteredCfiToRange,
  rangeToFilteredCfi,
  resolveHighlightRange,
} from './cfiFilter';
import type { PlainTranslatableBlock } from './types';

const CURRENT_DIR = path.dirname(fileURLToPath(import.meta.url));
const GOLDEN_DIR = path.resolve(
  CURRENT_DIR,
  '../../../../fixtures/block-extraction-golden',
);

function loadGoldenPairs(): Array<{
  name: string;
  xhtml: string;
  expected: PlainTranslatableBlock[];
}> {
  const files = fs
    .readdirSync(GOLDEN_DIR)
    .filter((f) => f.endsWith('.xhtml'))
    .sort();
  return files.map((file) => {
    const name = file.replace(/\.xhtml$/, '');
    const xhtml = fs.readFileSync(path.join(GOLDEN_DIR, file), 'utf-8');
    const expected = JSON.parse(
      fs.readFileSync(path.join(GOLDEN_DIR, `${name}.expected.json`), 'utf-8'),
    ) as PlainTranslatableBlock[];
    return { name, xhtml, expected };
  });
}

describe('Cross-Platform TranslatableBlock Golden Tests', () => {
  const pairs = loadGoldenPairs();

  it('discovers all shared golden fixture pairs', () => {
    expect(pairs.length).toBeGreaterThanOrEqual(3);
  });

  for (const { name, xhtml, expected } of pairs) {
    it(`matches Rust backend 100% deterministically for ${name}`, () => {
      const actual = extractBlocksFromHtml(xhtml);
      expect(actual).toEqual(expected);
    });
  }

  it('remains idempotent after mounting <lecto-tr data-lecto-tr="1"> bilingual nodes', () => {
    const { xhtml, expected } = pairs[0];
    const doc = new DOMParser().parseFromString(xhtml, 'text/html');
    const before = extractBlocksFromDocument(doc);
    mountBilingualPlaceholders(doc, before);
    applyTranslationsToDocument(
      doc,
      before,
      before.map((b) => ({
        block_index: b.blockIndex,
        source_hash: b.sourceHash,
        translated_text: `译文 ${b.blockIndex}`,
      })),
      false,
    );

    const after = extractBlocksFromDocument(doc).map((b) => ({
      block_index: b.blockIndex,
      source_hash: b.sourceHash,
      text: b.text,
    }));
    expect(after).toEqual(expected);
  });
});

describe('Degraded neighbor-window source_hash matching', () => {
  it('re-aligns shifted block indices within the neighbor window without mis-aligning', () => {
    const html = `<html><body>
      <p>Extra injected foreword paragraph.</p>
      <p>First canonical paragraph of the chapter.</p>
      <p>Second canonical paragraph of the chapter.</p>
      <p>Third canonical paragraph of the chapter.</p>
    </body></html>`;
    const doc = new DOMParser().parseFromString(html, 'text/html');
    const extracted = extractBlocksFromDocument(doc);

    // Server had indices 0, 1, 2 (shifted by -1 relative to browser DOM)
    const serverBlocks = [
      {
        block_index: 0,
        source_hash: sha256Hex16('First canonical paragraph of the chapter.'),
        translated_text: '第一章第一段。',
      },
      {
        block_index: 1,
        source_hash: sha256Hex16('Second canonical paragraph of the chapter.'),
        translated_text: '第一章第二段。',
      },
      {
        block_index: 2,
        source_hash: sha256Hex16('Unrelated stale paragraph that no longer exists.'),
        translated_text: '不应错配的译文。',
      },
    ];

    const matched = matchTranslatedBlocks(extracted, serverBlocks, 5);
    expect(matched.size).toBe(2);
    expect(matched.get(0)).toBeUndefined();
    expect(matched.get(1)?.translated_text).toBe('第一章第一段。');
    expect(matched.get(2)?.translated_text).toBe('第一章第二段。');
    expect(matched.get(3)).toBeUndefined();
  });
});

describe('CFI isolation with <lecto-tr> and TextQuoteSelector fallback', () => {
  const sampleHtml = `<!DOCTYPE html>
  <html xmlns="http://www.w3.org/1999/xhtml">
    <head><title>Ch 1</title></head>
    <body>
      <h1>Chapter 1 — The Salt Horizon</h1>
      <p>Before dawn broke over <em>Solis Basin</em>, the wind carried a faint mineral scent.</p>
      <p>Do not confuse stillness with safety, Vaelen murmured quietly.</p>
      <ul>
        <li>Check the brass astrolabe before sunrise.</li>
        <li>Record the barometric drift in the leather logbook.</li>
      </ul>
    </body>
  </html>`;

  it('produces 100% identical CFI in dual mode and restores zero-offset in original mode', () => {
    const baseCfi = 'epubcfi(/6/4)';

    // 1. Compute reference CFI on untouched original DOM
    const origDoc = new DOMParser().parseFromString(sampleHtml, 'text/html');
    const origP2 = origDoc.querySelectorAll('p')[1];
    const origTextNode = origP2.firstChild as Text;
    const origRange = origDoc.createRange();
    origRange.setStart(origTextNode, 0);
    origRange.setEnd(origTextNode, 'Do not confuse stillness with safety'.length);
    const referenceCfi = rangeToFilteredCfi(origDoc, baseCfi, origRange);

    // 2. Mount <lecto-tr> bilingual nodes into a second document (dual mode)
    const dualDoc = new DOMParser().parseFromString(sampleHtml, 'text/html');
    const blocks = extractBlocksFromDocument(dualDoc);
    mountBilingualPlaceholders(dualDoc, blocks);
    applyTranslationsToDocument(
      dualDoc,
      blocks,
      blocks.map((b) => ({
        block_index: b.blockIndex,
        source_hash: b.sourceHash,
        translated_text: `【译】${b.text}`,
      })),
      false,
    );

    // Highlight the exact same phrase in the 2nd <p> AFTER <lecto-tr> siblings were injected
    const dualP2 = dualDoc.querySelectorAll('p')[1];
    const dualTextNode = dualP2.firstChild as Text;
    const dualRange = dualDoc.createRange();
    dualRange.setStart(dualTextNode, 0);
    dualRange.setEnd(dualTextNode, 'Do not confuse stillness with safety'.length);
    const dualModeCfi = rangeToFilteredCfi(dualDoc, baseCfi, dualRange);

    expect(dualModeCfi).toBe(referenceCfi);

    // 3. Restore dual-mode CFI back onto untouched original DOM (zero drift!)
    const restoredOnOrig = filteredCfiToRange(origDoc, dualModeCfi);
    expect(restoredOnOrig).not.toBeNull();
    expect(restoredOnOrig?.toString()).toBe('Do not confuse stillness with safety');

    // 4. Also verify highlighting inside child-mounted <li> is 100% CFI-invariant
    const origLi2 = origDoc.querySelectorAll('li')[1];
    const origLiRange = origDoc.createRange();
    origLiRange.setStart(origLi2.firstChild as Text, 11);
    origLiRange.setEnd(origLi2.firstChild as Text, 27);
    const refLiCfi = rangeToFilteredCfi(origDoc, baseCfi, origLiRange);

    const dualLi2 = dualDoc.querySelectorAll('li')[1];
    const dualLiRange = dualDoc.createRange();
    dualLiRange.setStart(dualLi2.firstChild as Text, 11);
    dualLiRange.setEnd(dualLi2.firstChild as Text, 27);
    const dualLiCfi = rangeToFilteredCfi(dualDoc, baseCfi, dualLiRange);

    expect(dualLiCfi).toBe(refLiCfi);
    expect(filteredCfiToRange(origDoc, dualLiCfi)?.toString()).toBe('barometric drift');
  });

  it('falls back to TextQuoteSelector when CFI is broken or drifted', () => {
    const doc = new DOMParser().parseFromString(sampleHtml, 'text/html');
    const blocks = extractBlocksFromDocument(doc);
    mountBilingualPlaceholders(doc, blocks);

    const range = resolveHighlightRange(doc, {
      cfi: 'epubcfi(/6/4!/4/999/1:0,/4/999/1:10)', // intentionally broken CFI
      quoted_text: 'Solis Basin',
      prefix_context: 'Before dawn broke over ',
      suffix_context: ', the wind carried',
      block_index: 1,
    });

    expect(range).not.toBeNull();
    expect(range?.toString()).toBe('Solis Basin');

    // Direct TextQuoteSelector disambiguation across duplicate phrases
    const dupDoc = new DOMParser().parseFromString(
      '<html><body><p>Alpha glass lens one.</p><p>Beta glass lens two.</p></body></html>',
      'text/html',
    );
    const dupRange = anchorByTextQuoteSelector(dupDoc, {
      quoted_text: 'glass lens',
      prefix_context: 'Beta ',
      suffix_context: ' two.',
    });
    expect(dupRange?.toString()).toBe('glass lens');
    expect(dupRange?.startContainer.parentElement?.textContent).toContain('Beta');
  });
});

describe('EPUB 3 pagebreak and hidden metadata handling', () => {
  const pagebreakXhtml = `<?xml version="1.0" encoding="utf-8"?>
  <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
    <body>
      <section>
        <div><span epub:type="pagebreak" role="doc-pagebreak" id="page_1"><span id="p1" hidden="hidden">1</span><span aria-hidden="true" class="page-number">Page 1</span></span></div>
        <h1>Introduction</h1>
        <p>This truly makes a <span epub:type="pagebreak" role="doc-pagebreak" id="page_2"><span id="p2" hidden="hidden">2</span><span aria-hidden="true" class="page-number">Page 2</span></span>difference to daily life.</p>
        <p><span epub:type="pagebreak" id="page_51">Page 51</span>The unemployed welfare state</p>
        <p>Visible <span hidden="hidden">secret metadata</span>text remains clean.</p>
        <p><span role="doc-pagebreak">Page 52</span></p>
      </section>
    </body>
  </html>`;

  it('excludes doc-pagebreak, epub:type=pagebreak, and hidden spans in both HTML and XHTML DOMs', () => {
    const htmlBlocks = extractBlocksFromHtml(pagebreakXhtml);
    expect(htmlBlocks.map((b) => b.text)).toEqual([
      'Introduction',
      'This truly makes a difference to daily life.',
      'The unemployed welfare state',
      'Visible text remains clean.',
    ]);

    // Also verify real XHTML parsing (as used inside foliate-js EPUB 3 iframes)
    const xhtmlDoc = new DOMParser().parseFromString(pagebreakXhtml, 'application/xhtml+xml');
    const xhtmlBlocks = extractBlocksFromDocument(xhtmlDoc);
    expect(xhtmlBlocks.map((b) => b.text)).toEqual(htmlBlocks.map((b) => b.text));
    expect(xhtmlBlocks.map((b) => b.sourceHash)).toEqual(htmlBlocks.map((b) => b.source_hash));
  });

  it('hides EPUB 3 pagebreak anchors and clears floats on <lecto-tr> in reader stylesheet', () => {
    const css = buildReaderStylesheet({
      theme: 'paper',
      font: 'serif',
      fontSize: 18,
      lineHeight: 1.75,
      margin: 'medium',
      layout: 'single',
    });
    expect(css).toContain('[role~="doc-pagebreak"]');
    expect(css).toContain('[*|type~="pagebreak"]');
    expect(css).toContain('display: none !important');
    expect(css).toContain('clear: both !important');
  });

  it('counts readable words/CJK characters accurately across languages', () => {
    const en = countReadableUnits([
      'Introduction to the first edition',
      "The poor will be always with us: this much we can learn from popular wisdom.",
    ]);
    expect(en.unit).toBe('词');
    expect(en.perBlock).toEqual([5, 15]);
    expect(en.prefix).toEqual([5, 20]);
    expect(en.total).toBe(20);

    const zh = countReadableUnits(['第一版导言', '穷人将永远与我们同在。']);
    expect(zh.unit).toBe('字');
    expect(zh.perBlock).toEqual([5, 10]);
    expect(zh.total).toBe(15);
  });
});

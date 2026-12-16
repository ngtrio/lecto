import { describe, expect, it } from 'vitest';
import {
  extractSelectionContext,
  parseBlockIndexFromAnchor,
  resolveAnchorToRange,
  serializeRangeAnchor,
} from './anchors';
import { normalizeRelHref } from './types';

function makeArticle(html: string): HTMLElement {
  const el = document.createElement('article');
  el.innerHTML = html;
  document.body.replaceChildren(el);
  return el;
}

describe('reader-engine anchors & selection context', () => {
  it('serializes and restores single-block range across inline tags while ignoring translation nodes', () => {
    const article = makeArticle(`
      <div class="lecto-pair" data-lecto-pair="0">
        <div class="lecto-orig">
          <p data-lecto-block="0">Before dawn broke over <em>Solis Basin</em>, the wind carried salt.</p>
        </div>
        <div class="lecto-tr" data-lecto-tr="1" data-block-index="0">黎明前，风吹过索利斯盆地，带着咸味。</div>
      </div>
    `);

    const p = article.querySelector<HTMLElement>('[data-lecto-block="0"]')!;
    const em = p.querySelector('em')!;
    const range = document.createRange();
    range.setStart(p.firstChild!, 12); // "broke over "
    range.setEnd(em.firstChild!, 5);   // "Solis"

    const { anchor, blockIndex } = serializeRangeAnchor(article, range);
    expect(blockIndex).toBe(0);
    expect(anchor).toBe('b:0:12-b:0:28');
    expect(parseBlockIndexFromAnchor(anchor)).toBe(0);

    const ctx = extractSelectionContext(article, range);
    expect(ctx.quotedText).toBe('broke over Solis');
    expect(ctx.prefixContext).toContain('Before dawn');
    expect(ctx.suffixContext).toContain('Basin');
    expect(ctx.sentenceContext).toBe('Before dawn broke over Solis Basin, the wind carried salt.');

    const restored = resolveAnchorToRange(article, anchor, { quotedText: ctx.quotedText });
    expect(restored).not.toBeNull();
    expect(restored!.toString()).toBe('broke over Solis');
  });

  it('supports cross-block highlight ranges cleanly', () => {
    const article = makeArticle(`
      <div class="lecto-pair"><div class="lecto-orig"><p data-lecto-block="0">First paragraph ends here.</p></div><div class="lecto-tr" data-lecto-tr="1">第一段</div></div>
      <div class="lecto-pair"><div class="lecto-orig"><p data-lecto-block="1">Second paragraph starts now.</p></div><div class="lecto-tr" data-lecto-tr="1">第二段</div></div>
    `);

    const p0 = article.querySelector('[data-lecto-block="0"]')!;
    const p1 = article.querySelector('[data-lecto-block="1"]')!;
    const range = document.createRange();
    range.setStart(p0.firstChild!, 16); // "ends here."
    range.setEnd(p1.firstChild!, 16);   // "Second paragraph"

    const { anchor, blockIndex } = serializeRangeAnchor(article, range);
    expect(blockIndex).toBe(0);
    expect(anchor).toBe('b:0:16-b:1:16');

    const restored = resolveAnchorToRange(article, anchor);
    expect(restored).not.toBeNull();
    expect(restored!.startContainer).toBe(p0.firstChild);
    expect(restored!.endContainer).toBe(p1.firstChild);
  });

  it('recovers highlight by TextQuoteSelector with disambiguation context if offsets shift', () => {
    const article = makeArticle(`
      <p data-lecto-block="2">The glass lens met the horizon. Later the glass lens dimmed quietly.</p>
    `);

    const restored = resolveAnchorToRange(article, 'b:2:999-b:2:1010', {
      quotedText: 'glass lens',
      prefixContext: 'Later the',
      suffixContext: 'dimmed quietly',
      blockIndex: 2,
    });
    expect(restored).not.toBeNull();
    expect(restored!.toString()).toBe('glass lens');
    expect(restored!.startOffset).toBeGreaterThan(30);
  });

  it('normalizes relative EPUB hrefs identically to Rust', () => {
    expect(normalizeRelHref('Text/../OEBPS/ch01.xhtml#sec1')).toBe('OEBPS/ch01.xhtml');
    expect(normalizeRelHref('./Text/ch%2002.xhtml')).toBe('Text/ch 02.xhtml');
  });
});

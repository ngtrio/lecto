import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  applyTranslationsToDom,
  computeLocator,
  countRenderedTranslations,
  dispatchArticleClick,
  indexChapterDom,
  pairHost,
  renderChapterHighlights,
  sanitizeChapterHtml,
  scrollToProgression,
} from './readerDom';

const WRAPPED_HTML = `
  <div class="lecto-pair" data-lecto-pair="0" data-lecto-tag="p" data-lecto-has-tr="0">
    <div class="lecto-orig" data-lecto-block="0" data-lecto-hash="h0" data-lecto-tag="p"><p>Hello world.</p></div>
    <div class="lecto-tr" data-lecto-tr="1" data-block-index="0" data-lecto-tag="p" data-has-text="0"></div>
  </div>
  <ul>
    <li>
      <div class="lecto-child-pair" data-lecto-pair="1" data-lecto-has-tr="0">
        <div class="lecto-orig" data-lecto-block="1" data-lecto-hash="h1" data-lecto-tag="li">List item.</div>
        <div class="lecto-tr" data-lecto-tr="1" data-block-index="1" data-lecto-tag="li" data-has-text="0"></div>
      </div>
    </li>
  </ul>
  <table><tbody><tr>
    <td data-lecto-mount="cell" data-lecto-has-tr="0">
      <div class="lecto-orig" data-lecto-block="2" data-lecto-hash="h2" data-lecto-tag="td">Cell value.</div>
      <div class="lecto-tr" data-lecto-tr="1" data-block-index="2" data-lecto-tag="td" data-has-text="0"></div>
    </td>
  </tr></tbody></table>
`;

describe('readerDom helpers', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  it('indexes server-wrapped blocks, patches translations with hash verification, and toggles mist veil only on translations', () => {
    const article = document.createElement('article');
    article.innerHTML = WRAPPED_HTML;
    document.body.appendChild(article);

    const domIdx = indexChapterDom(article, [
      { block_index: 0, unit_count: 2 },
      { block_index: 1, unit_count: 2 },
      { block_index: 2, unit_count: 2 },
    ]);
    expect(domIdx.blocks.size).toBe(3);
    expect(domIdx.totalUnits).toBe(6);
    expect(pairHost(domIdx.blocks.get(2)!).tagName).toBe('TD');
    expect(countRenderedTranslations(article)).toBe(0);

    // Matching hashes patch; mismatched hash is skipped
    applyTranslationsToDom(
      article,
      domIdx.blocks,
      [
        { block_index: 0, source_hash: 'h0', translated_text: '你好，世界。' },
        { block_index: 1, source_hash: 'h1', translated_text: '列表项。' },
        { block_index: 2, source_hash: 'WRONG', translated_text: '过期译文' },
      ],
      true,
    );
    expect(countRenderedTranslations(article)).toBe(2);
    expect(article.querySelector('.lecto-pair')?.getAttribute('data-lecto-has-tr')).toBe('1');
    expect(article.querySelector('td')?.getAttribute('data-lecto-has-tr')).toBe('0');

    const onTapZone = vi.fn();
    const click = (el: HTMLElement) =>
      dispatchArticleClick(
        { target: el, clientX: 0, clientY: 0, preventDefault: vi.fn(), stopPropagation: vi.fn() },
        {
          articleEl: article,
          footnotes: {},
          entries: [],
          pointerDownPos: null,
          isTouch: false,
          veilActive: true,
          onFootnoteClick: vi.fn(),
          onInternalLink: vi.fn(),
          onImageClick: vi.fn(),
          onHighlightClick: vi.fn(),
          onTapZone,
        },
      );

    const pair = article.querySelector<HTMLElement>('.lecto-pair')!;
    const orig = pair.querySelector<HTMLElement>('[data-lecto-block="0"]')!;
    const tr = pair.querySelector<HTMLElement>('.lecto-tr')!;
    const childPair = article.querySelector<HTMLElement>('.lecto-child-pair')!;
    const childTr = childPair.querySelector<HTMLElement>('.lecto-tr')!;

    click(orig);
    expect(pair.getAttribute('data-unveiled')).toBeNull();
    expect(onTapZone).toHaveBeenLastCalledWith({ toggledVeil: false });

    click(tr);
    expect(pair.getAttribute('data-unveiled')).toBe('1');
    expect(onTapZone).toHaveBeenLastCalledWith({ toggledVeil: true });

    click(tr);
    expect(pair.getAttribute('data-unveiled')).toBe('0');

    click(childTr);
    expect(childPair.getAttribute('data-unveiled')).toBe('1');
    expect(onTapZone).toHaveBeenLastCalledWith({ toggledVeil: true });
  });

  it('renders inline notes safely without CSS.highlights and computes progression/locator accurately', () => {
    const scroller = document.createElement('div');
    const article = document.createElement('article');
    article.innerHTML = WRAPPED_HTML;
    scroller.appendChild(article);
    document.body.appendChild(scroller);

    Object.defineProperty(scroller, 'scrollHeight', { value: 2000, configurable: true });
    Object.defineProperty(scroller, 'clientHeight', { value: 600, configurable: true });

    const domIdx = indexChapterDom(article, [
      { block_index: 0, unit_count: 200 },
      { block_index: 1, unit_count: 200 },
      { block_index: 2, unit_count: 200 },
    ]);

    const onHighlightClick = vi.fn();
    const entries = renderChapterHighlights(
      article,
      'ch1.xhtml',
      [
        {
          id: 'hl-1',
          spine_href: 'ch1.xhtml',
          anchor: 'b:0:0-b:0:5',
          block_index: 0,
          quoted_text: 'Hello',
          prefix_context: '',
          suffix_context: ' world.',
          color: 'yellow',
          note: 'greeting note',
        },
      ],
      'dual',
      domIdx.blocks,
      null,
      onHighlightClick,
    );
    expect(entries).toHaveLength(1);
    const noteBtn = article.querySelector<HTMLButtonElement>('.lecto-inline-note-item');
    expect(noteBtn?.textContent).toContain('greeting note');
    noteBtn!.click();
    expect(onHighlightClick).toHaveBeenCalledTimes(1);

    scrollToProgression(scroller, 0.5);
    expect(scroller.scrollTop).toBe(700);
    const locator = computeLocator(
      scroller,
      article,
      {
        spine_href: 'ch1.xhtml',
        section_index: 0,
        section_count: 1,
        title: 'Chapter 1',
        html: WRAPPED_HTML,
        blocks: [
          { block_index: 0, unit_count: 200 },
          { block_index: 1, unit_count: 200 },
          { block_index: 2, unit_count: 200 },
        ],
        footnotes: {},
        total_units: 600,
        unit: '词',
      },
      { toc: [], spine: [{ href: 'ch1.xhtml', title: 'Chapter 1', weight: 100 }], total_weight: 100 },
      [0],
      domIdx,
    );
    expect(locator.progression).toBeCloseTo(0.5);
    expect(locator.chapterTotalCount).toBe(600);
  });

  it('sanitizes chapter HTML with DOMPurify while preserving bilingual DOM, links, images, SVG, and MathML', () => {
    const dirty = `
      <div class="lecto-pair" data-lecto-pair="0" data-lecto-tag="p" data-lecto-has-tr="1">
        <div class="lecto-orig" data-lecto-block="0" data-lecto-hash="h0" data-lecto-tag="p">
          <p data-lecto-align="center" style="color:red" onclick="alert(1)">
            Read <a href="#fn1" data-lecto-href="Text/ch01.xhtml#fn1" data-lecto-noteref="fn1">note</a>,
            <a href="https://example.com" target="_blank" rel="noopener noreferrer">ext</a>,
            <a href="javascript:alert(2)">bad</a>.
          </p>
        </div>
        <div class="lecto-tr" data-lecto-tr="1" data-block-index="0" data-lecto-tag="p" data-has-text="1">译文</div>
      </div>
      <span data-lecto-pagebreak="12" id="pg12"></span>
      <img src="/api/v1/books/b1/assets/Images/fig%201.png" alt="Figure" loading="lazy" decoding="async" onerror="alert(3)">
      <svg viewBox="0 0 100 100">
        <defs><clipPath id="c1"><rect width="10" height="10"></rect></clipPath></defs>
        <image href="/api/v1/books/b1/assets/Images/cover.jpg"></image>
        <script>evil()</script>
        <animate attributeName="x" onbegin="alert(4)"></animate>
        <foreignObject><body><script>evil()</script></body></foreignObject>
      </svg>
      <math display="block"><mfrac><mi>a</mi><mi>b</mi></mfrac><maction actiontype="statusline">bad</maction></math>
      <style>body { color: red; }</style>
      <iframe src="https://evil.test"></iframe>
      <form><input value="x"><button>Submit</button></form>
    `;

    const clean = sanitizeChapterHtml(dirty);
    const box = document.createElement('div');
    box.innerHTML = clean;

    // Preserves bilingual contract, links, lazy images, SVG, and MathML
    expect(box.querySelector('.lecto-pair[data-lecto-pair="0"] .lecto-orig[data-lecto-block="0"]')).not.toBeNull();
    expect(box.querySelector('.lecto-tr[data-lecto-tr="1"]')?.textContent).toBe('译文');
    expect(box.querySelector('p')?.getAttribute('data-lecto-align')).toBe('center');
    expect(box.querySelector('a[data-lecto-noteref="fn1"]')?.getAttribute('data-lecto-href')).toBe('Text/ch01.xhtml#fn1');
    const ext = box.querySelector('a[href="https://example.com"]');
    expect(ext?.getAttribute('target')).toBe('_blank');
    expect(ext?.getAttribute('rel')).toBe('noopener noreferrer');
    expect(box.querySelector('span[data-lecto-pagebreak="12"]')?.id).toBe('pg12');
    const img = box.querySelector('img');
    expect(img?.getAttribute('src')).toBe('/api/v1/books/b1/assets/Images/fig%201.png');
    expect(img?.getAttribute('loading')).toBe('lazy');
    expect(img?.getAttribute('decoding')).toBe('async');
    expect(box.querySelector('svg')?.getAttribute('viewBox')).toBe('0 0 100 100');
    expect(box.querySelector('svg image')?.getAttribute('href')).toBe('/api/v1/books/b1/assets/Images/cover.jpg');
    expect(box.querySelector('svg clipPath')).not.toBeNull();
    expect(box.querySelector('math[display="block"] mfrac mi')?.textContent).toBe('a');

    // Strips XSS vectors, publisher styles, and form controls
    for (const bad of ['<script', '<iframe', '<style', '<form', '<input', '<button', '<animate', '<foreignObject', '<maction', 'onclick', 'onerror', 'onbegin', 'javascript:', 'color:red']) {
      expect(clean.toLowerCase()).not.toContain(bad.toLowerCase());
    }
  });
});

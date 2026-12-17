import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '@/lib/api/client';
import { LectoReaderEngine } from './LectoReaderEngine';
import type { TypographyPrefs } from './types';

const BASE_TYPOGRAPHY: TypographyPrefs = {
  theme: 'paper',
  font: 'serif',
  fontSize: 18,
  lineHeight: 1.75,
  layout: 'scroll',
  margin: 'wide',
  bilingualFontScale: 0.9,
  bilingualOpacity: 0.9,
};

function mockChapter() {
  vi.spyOn(api, 'getBookManifest').mockResolvedValue({
    toc: [{ title: 'Chapter 1', href: 'ch1.xhtml' }],
    spine: [{ href: 'ch1.xhtml', title: 'Chapter 1', weight: 100 }],
    total_weight: 100,
    print_page_total: null,
  });
  vi.spyOn(api, 'getChapterContent').mockResolvedValue({
    spine_href: 'ch1.xhtml',
    section_index: 0,
    section_count: 1,
    title: 'Chapter 1',
    html: '<p data-lecto-block="0" data-lecto-tag="p" data-lecto-hash="h0">Hello world.</p><ul><li data-lecto-block="1" data-lecto-tag="li" data-lecto-hash="h1">List item.</li></ul>',
    blocks: [
      { block_index: 0, unit_count: 2 },
      { block_index: 1, unit_count: 2 },
    ],
    footnotes: {},
    total_units: 4,
    unit: '词',
    prev_href: null,
    next_href: null,
  });
}

describe('LectoReaderEngine mobile touch & fallback behavior', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  it('mounts safely without CSS.highlights, mirrors data-margin, and toggles veil only when tapping translations', async () => {
    mockChapter();
    const host = document.createElement('div');
    document.body.appendChild(host);
    const onTapZone = vi.fn();

    const engine = new LectoReaderEngine(
      host,
      { typography: BASE_TYPOGRAPHY, assists: { veil: true, spotlight: true, showInlineNotes: true }, mode: 'dual' },
      { onTapZone },
    );
    await engine.open('book-1', {});
    engine.applyChapterTranslations('ch1.xhtml', [
      { block_index: 0, source_hash: 'h0', translated_text: '你好，世界。' },
      { block_index: 1, source_hash: 'h1', translated_text: '列表项。' },
    ]);

    const root = host.querySelector<HTMLElement>('.lecto-reader-root')!;
    expect(root.getAttribute('data-margin')).toBe('wide');

    engine.setTypography({ ...BASE_TYPOGRAPHY, margin: 'narrow' });
    expect(root.getAttribute('data-margin')).toBe('narrow');

    const pair = host.querySelector<HTMLElement>('.lecto-pair')!;
    const orig = pair.querySelector<HTMLElement>('[data-lecto-block="0"]')!;
    const tr = pair.querySelector<HTMLElement>('.lecto-tr')!;
    const childPair = host.querySelector<HTMLElement>('.lecto-child-pair')!;
    const childTr = childPair.querySelector<HTMLElement>('.lecto-tr')!;

    // Tapping original text leaves veil intact and reports toggledVeil: false (so mobile chrome can toggle)
    orig.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(pair.getAttribute('data-unveiled')).toBeNull();
    expect(onTapZone).toHaveBeenLastCalledWith({ toggledVeil: false });

    // Tapping translation toggles unveil on .lecto-pair and reports toggledVeil: true
    tr.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(pair.getAttribute('data-unveiled')).toBe('1');
    expect(onTapZone).toHaveBeenLastCalledWith({ toggledVeil: true });

    tr.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(pair.getAttribute('data-unveiled')).toBe('0');

    // Tapping list-item translation also toggles unveil on .lecto-child-pair
    childTr.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(childPair.getAttribute('data-unveiled')).toBe('1');
    expect(onTapZone).toHaveBeenLastCalledWith({ toggledVeil: true });

    engine.destroy();
  });

  it('tracks scroll deltas and suppresses synthetic delta after programmatic scrub', async () => {
    mockChapter();
    const host = document.createElement('div');
    document.body.appendChild(host);
    const onScroll = vi.fn();

    const pendingRaf: FrameRequestCallback[] = [];
    vi.spyOn(window, 'requestAnimationFrame').mockImplementation((cb) => {
      pendingRaf.push(cb);
      return pendingRaf.length;
    });
    const flushRaf = () => {
      while (pendingRaf.length) pendingRaf.shift()!(0);
    };

    const engine = new LectoReaderEngine(
      host,
      { typography: BASE_TYPOGRAPHY, assists: { veil: false, spotlight: false, showInlineNotes: true }, mode: 'original' },
      { onScroll },
    );
    await engine.open('book-1', {});

    const scroller = host.querySelector<HTMLElement>('.lecto-reader-scroller')!;
    Object.defineProperty(scroller, 'scrollHeight', { value: 2000, configurable: true });
    Object.defineProperty(scroller, 'clientHeight', { value: 600, configurable: true });

    scroller.scrollTop = 180;
    scroller.dispatchEvent(new Event('scroll'));
    flushRaf();
    expect(onScroll).toHaveBeenLastCalledWith({ scrollTop: 180, maxScroll: 1400, deltaY: 180 });

    // Programmatic scrub updates tracking baseline so subsequent scroll reports deltaY = 0
    engine.scrollToChapterRatio(0.5);
    expect(scroller.scrollTop).toBe(700);
    scroller.dispatchEvent(new Event('scroll'));
    flushRaf();
    expect(onScroll).toHaveBeenLastCalledWith({ scrollTop: 700, maxScroll: 1400, deltaY: 0 });

    engine.destroy();
  });
});

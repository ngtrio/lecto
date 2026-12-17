import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '@/lib/api/client';
import { READER_THEMES } from '@/lib/reader-engine';
import { useReaderStore } from '@/stores/readerStore';
import { useUiStore } from '@/stores/uiStore';
import { ReaderPage } from './ReaderPage';

vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => vi.fn(),
  useParams: () => ({ bookId: 'book-1' }),
  useSearch: () => ({}),
}));

function installMatchMedia(matches: boolean) {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches,
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  });
}

describe('ReaderPage mobile adaptation', () => {
  beforeEach(() => {
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    installMatchMedia(true);
    Object.defineProperty(window, 'innerWidth', { value: 375, configurable: true });
    document.head.innerHTML = '<meta name="theme-color" content="#FAF8F4" />';
    useUiStore.setState({ theme: 'light', toasts: [] });

    vi.spyOn(api, 'authStatus').mockResolvedValue({
      needs_setup: false,
      user: { id: 'u1', username: 'reader', display_name: 'Reader', role: 'admin', is_active: true, created_at: '' },
    });
    vi.spyOn(api, 'getBookDetail').mockResolvedValue({
      id: 'book-1',
      title: 'Dune',
      authors: 'Frank Herbert',
      language: 'en',
      file_size: 1024,
      chapter_count: 1,
      cached_chapters_count: 1,
      cached_spine_hrefs: ['ch1.xhtml'],
      original_filename: 'dune.epub',
      description: '',
      publisher: '',
      isbn: '',
      highlights_count: 0,
      glossary_count: 0,
      toc: [{ title: 'Chapter 1', href: 'ch1.xhtml' }],
      state: { status: 'reading', progression: 0, total_progression: 0.25, bilingual_mode: 'dual' },
    } as Awaited<ReturnType<typeof api.getBookDetail>>);
    vi.spyOn(api, 'getReaderPrefs').mockResolvedValue({
      theme: 'night',
      font: 'serif',
      font_size: 18,
      line_height: 1.78,
      layout: 'scroll',
      margin: 'medium',
      default_bilingual_mode: 'dual',
      veil: true,
      spotlight: true,
      show_inline_notes: true,
      tr_scale: 0.89,
      tr_opacity: 0.9,
    });
    vi.spyOn(api, 'listHighlights').mockResolvedValue([]);
    vi.spyOn(api, 'listGlossary').mockResolvedValue([]);
    vi.spyOn(api, 'upsertReadingState').mockResolvedValue({} as never);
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
      html: '<p data-lecto-block="0" data-lecto-tag="p" data-lecto-hash="h0">Fear is the mind-killer.</p>',
      blocks: [{ block_index: 0, unit_count: 4 }],
      footnotes: {},
      total_units: 4,
      unit: '词',
      prev_href: null,
      next_href: null,
    });
    vi.spyOn(api, 'getChapterTranslations').mockResolvedValue({
      blocks: [{ block_index: 0, source_hash: 'h0', translated_text: '恐惧是思维杀手。' }],
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = '';
    document.head.innerHTML = '';
  });

  it('renders mobile bottom bar, mounts optical console outside header, toggles chrome cleanly, and syncs theme-color', async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <ReaderPage />
        </QueryClientProvider>,
      );
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });

    // theme-color syncs to the active reader theme
    expect(document.querySelector('meta[name="theme-color"]')?.getAttribute('content')).toBe(READER_THEMES.night.bg);

    // Desktop Vernier ruler is hidden; mobile bottom bar is present
    expect(host.querySelector('aside[aria-label="本章游标刻度尺与划线时间轴"]')).toBeNull();
    expect(host.querySelector('[aria-label="阅读进度与双语模式栏"]')).not.toBeNull();
    expect(host.querySelector('input[aria-label="本章阅读进度"]')).not.toBeNull();

    // Tapping a veiled translation does not hide mobile chrome
    const header = host.querySelector('header')!;
    const tr = host.querySelector<HTMLElement>('.lecto-tr')!;
    await act(async () => { tr.dispatchEvent(new MouseEvent('click', { bubbles: true })); });
    expect(header.className).toContain('translate-y-0');

    // Tapping original text hides mobile chrome and shows ambient restore button
    const orig = host.querySelector<HTMLElement>('[data-lecto-block="0"]')!;
    await act(async () => { orig.dispatchEvent(new MouseEvent('click', { bubbles: true })); });
    expect(header.className).toContain('-translate-y-full');
    const restoreBtn = host.querySelector<HTMLButtonElement>('button[aria-label="显示阅读工具栏"]');
    expect(restoreBtn).not.toBeNull();

    // Tapping ambient strip restores chrome
    await act(async () => { restoreBtn!.click(); });
    expect(header.className).toContain('translate-y-0');

    // Opening Optical Console mounts it outside <header> so backdrop-filter does not trap fixed positioning
    const consoleBtn = host.querySelector<HTMLButtonElement>('button[aria-label="调光与排版"]')!;
    await act(async () => { consoleBtn.click(); });
    expect(host.textContent).toContain('OPTICAL CONSOLE');
    expect(header.textContent).not.toContain('OPTICAL CONSOLE');

    // Close console and open selection dock -> 5 color dots + action buttons present
    await act(async () => { host.querySelector<HTMLButtonElement>('button[aria-label="关闭排版面板"]')!.click(); });
    await act(async () => {
      useReaderStore.setState({
        selection: {
          spineHref: 'ch1.xhtml',
          chapterTitle: 'Chapter 1',
          anchor: 'b:0:0-b:0:4',
          blockIndex: 0,
          quotedText: 'Fear',
          prefixContext: '',
          suffixContext: ' is',
          sentenceContext: 'Fear is the mind-killer.',
          rect: { left: 20, top: 100, right: 60, bottom: 120, width: 40, height: 20 },
          highlightId: null,
          color: 'yellow',
          initialNote: '',
        },
      });
    });
    expect(host.querySelectorAll('button[aria-label^="高亮："]').length).toBe(5);
    expect(host.textContent).toContain('AI 释义');

    // Unmounting restores app theme-color
    await act(async () => { root.unmount(); });
    expect(document.querySelector('meta[name="theme-color"]')?.getAttribute('content')).toBe('#FAF8F4');
  });
});

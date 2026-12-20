import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AdminBooksWorkbench } from './AdminBooksWorkbench';
import {
  api,
  type AdminBookWorkbenchDto,
  type AdminChapterProofDto,
  type AdminWorkbenchChapterDto,
  type BookSummaryDto,
} from '@/lib/api/client';

vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => vi.fn(),
}));

const BOOK = {
  id: 'book-1',
  title: 'Basic Economics',
  authors: 'Thomas Sowell',
  language: 'en',
  cover_url: null,
  cached_chapters_count: 0,
  active_translation_job: null,
} as BookSummaryDto;

const chapter = (n: number, title: string, done: boolean, running: boolean): AdminWorkbenchChapterDto => ({
  spine_href: `part000${n + 2}.xhtml`,
  title,
  auto_skip: false,
  status: done ? 'completed' : running ? 'running' : 'untranslated',
  total_blocks: 7,
  completed_blocks: done ? 7 : 0,
  failed_blocks: 0,
});

function makeWorkbench(done: boolean): AdminBookWorkbenchDto {
  return {
    book_id: 'book-1',
    description: '',
    detected_language_label: '英文',
    same_language: false,
    target_lang: 'zh-CN',
    translate_model: 'mock-model',
    batch_size: 24,
    estimated_tokens: 1000,
    status: done ? 'partial' : 'running',
    active_job: done
      ? null
      : {
          book_id: 'book-1',
          status: 'running',
          total_chapters: 1,
          completed_chapters: 0,
          total_blocks: 7,
          completed_blocks: 0,
          failed_blocks_count: 0,
          actual_input_tokens: 300,
          actual_output_tokens: 200,
          current_chapter_href: 'part0003.xhtml',
        },
    glossary_count: 0,
    total_body_chapters: 2,
    completed_chapters: done ? 1 : 0,
    total_blocks: 14,
    completed_blocks: done ? 7 : 0,
    failed_blocks_count: 0,
    chapters: [chapter(1, 'Chapter 1: Scarcity', done, !done), chapter(2, 'Chapter 2: Prices', false, false)],
  };
}

function makeProof(href: string, done: boolean): AdminChapterProofDto {
  return {
    spine_href: href,
    paragraphs: Array.from({ length: 7 }, (_, i) => ({
      block_index: i,
      source: `English paragraph ${i + 1}.`,
      translated: done ? `中文译文第 ${i + 1} 段。` : null,
      status: done ? 'translated' : 'pending',
    })),
  };
}

describe('AdminBooksWorkbench decoupled overview polling + on-demand chapter proof', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  it('polls lightweight workbench overview without re-pulling proof until chapter block count changes', async () => {
    const wbSpy = vi
      .spyOn(api, 'adminGetBookWorkbench')
      .mockResolvedValueOnce(makeWorkbench(false))
      .mockResolvedValueOnce(makeWorkbench(false))
      .mockResolvedValueOnce(makeWorkbench(true));
    const proofSpy = vi
      .spyOn(api, 'adminGetChapterProof')
      .mockResolvedValueOnce(makeProof('part0003.xhtml', false))
      .mockResolvedValueOnce(makeProof('part0003.xhtml', true));

    const qc = new QueryClient({
      defaultOptions: { queries: { staleTime: 15_000, refetchOnWindowFocus: false, retry: false } },
    });
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <AdminBooksWorkbench books={[BOOK]} aiReady onEditBook={vi.fn()} onDeleteBook={vi.fn()} onOpenAiTab={vi.fn()} />
        </QueryClientProvider>,
      );
    });

    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    expect(host.textContent).toContain('正在翻译本章（已完成 0/7 段，余 7 段）');
    expect(host.textContent).toContain('0/7 段 · 0%');
    expect(wbSpy).toHaveBeenCalledTimes(1);
    expect(proofSpy).toHaveBeenCalledTimes(1);

    // First 1.5s poll: chapter is still 0/7 -> workbench polled, proof NOT re-fetched
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    expect(wbSpy).toHaveBeenCalledTimes(2);
    expect(proofSpy).toHaveBeenCalledTimes(1);

    // Second 1.5s poll: chapter completes 7/7 -> proof re-fetched once, running banner cleared
    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    expect(wbSpy).toHaveBeenCalledTimes(3);
    expect(proofSpy).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain('7/7 段 · 100%');
    expect(host.textContent).toContain('中文译文第 7 段。');
    expect(host.textContent).not.toContain('正在翻译本章');

    await act(async () => { root.unmount(); });
  });

  it('toggles the mobile books/chapters drawer open and closes it on chapter pick or Escape', async () => {
    vi.spyOn(api, 'adminGetBookWorkbench').mockResolvedValue(makeWorkbench(true));
    vi.spyOn(api, 'adminGetChapterProof').mockImplementation(async (_, href) => makeProof(href, href === 'part0003.xhtml'));
    const qc = new QueryClient({
      defaultOptions: { queries: { staleTime: 15_000, refetchOnWindowFocus: false, retry: false } },
    });
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <QueryClientProvider client={qc}>
          <AdminBooksWorkbench books={[BOOK]} aiReady onEditBook={vi.fn()} onDeleteBook={vi.fn()} onOpenAiTab={vi.fn()} />
        </QueryClientProvider>,
      );
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });

    const aside = host.querySelector<HTMLElement>('aside[aria-label="书籍与章节列表"]')!;
    expect(aside.className).toContain('hidden');

    const openBtn = host.querySelector<HTMLButtonElement>('button[aria-label="打开书目与章节抽屉"]')!;
    await act(async () => { openBtn.click(); });
    expect(aside.className).toContain('fixed');
    expect(aside.className).not.toMatch(/\bhidden\b/);

    // Escape closes the mobile drawer
    await act(async () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); });
    expect(aside.className).toContain('hidden');

    // Re-open and tap a chapter -> drawer closes automatically
    await act(async () => { openBtn.click(); });
    const chBtn = Array.from(aside.querySelectorAll('button')).find((b) => b.textContent?.includes('Prices'))!;
    await act(async () => { chBtn.click(); });
    expect(aside.className).toContain('hidden');

    await act(async () => { root.unmount(); });
  });
});

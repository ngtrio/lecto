import { useQuery } from '@tanstack/react-query';
import { useNavigate, useParams } from '@tanstack/react-router';
import { ArrowLeft, BookOpen } from 'lucide-react';
import { api } from '@/lib/api/client';

export function ReaderPlaceholderPage() {
  const { bookId } = useParams({ from: '/read/$bookId' });
  const navigate = useNavigate();

  const { data: book, isLoading } = useQuery({
    queryKey: ['book-detail', bookId],
    queryFn: () => api.getBookDetail(bookId),
  });

  return (
    <div className="flex h-full flex-col bg-[var(--bg-canvas)]">
      <header className="flex h-[52px] items-center justify-between border-b border-[var(--border-hairline)] px-4">
        <button
          type="button"
          onClick={() => navigate({ to: '/' })}
          className="inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-[13px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
        >
          <ArrowLeft className="h-4 w-4" />
          返回书库
        </button>
        <div className="font-editorial truncate text-[14.5px] font-semibold">
          {book?.title || '阅读器'}
        </div>
        <span className="rounded-full bg-[var(--accent-soft)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--accent)]">
          M2 接入 foliate-js
        </span>
      </header>

      <main className="flex flex-1 items-center justify-center p-6">
        <div className="max-w-[460px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-7 text-center shadow-sm">
          <BookOpen className="mx-auto mb-3 h-8 w-8 text-[var(--accent)]" />
          <h1 className="font-editorial text-[20px] font-semibold">
            {isLoading ? '正在加载书籍…' : book?.title}
          </h1>
          <p className="mt-2 text-[13px] leading-relaxed text-[var(--ink-secondary)]">
            M1 后端已就绪 EPUB 流式分片传输（<code>/api/v1/books/{bookId}/file</code>）与阅读状态同步接口。下一步 M2 将在此接入{' '}
            <code>foliate-adapter</code> 全功能沉浸式分页/滚动阅读器与多色划线笔记。
          </p>
        </div>
      </main>
    </div>
  );
}

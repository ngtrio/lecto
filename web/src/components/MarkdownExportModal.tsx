import { useEffect } from 'react';
import { useQuery } from '@tanstack/react-query';
import { Copy, Download, FileText, X } from 'lucide-react';
import { api } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

interface MarkdownExportModalProps {
  bookId: string;
  bookTitle: string;
  open: boolean;
  onClose: () => void;
}

export function MarkdownExportModal({
  bookId,
  bookTitle,
  open,
  onClose,
}: MarkdownExportModalProps) {
  const pushToast = useUiStore((s) => s.pushToast);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  const { data: markdown, isLoading, error } = useQuery({
    queryKey: ['highlights-export-md', bookId],
    queryFn: () => api.exportHighlightsMarkdown(bookId),
    enabled: open && Boolean(bookId),
  });

  if (!open) return null;

  const handleCopy = async () => {
    if (!markdown) return;
    try {
      await navigator.clipboard.writeText(markdown);
      pushToast('已复制 Obsidian Markdown 到剪贴板', 'success');
    } catch {
      pushToast('剪贴板复制失败，请手动选中复制', 'error');
    }
  };

  const handleDownload = () => {
    if (!markdown) return;
    const safeName =
      bookTitle.replace(/[\\/:*?"<>|]+/g, '_').trim() || 'lecto-highlights';
    const blob = new Blob([markdown], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${safeName}-notes.md`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
    pushToast('已开始下载 .md 笔记文件', 'success');
  };

  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/45 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-label="导出 Obsidian Markdown 笔记"
        className="flex max-h-[85vh] w-full max-w-[600px] flex-col overflow-hidden rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-[var(--border-hairline)] px-5 py-3.5">
          <div className="flex items-center gap-2">
            <FileText className="h-4 w-4 text-[var(--accent)]" />
            <strong className="text-[15px]">导出 Obsidian Markdown 笔记</strong>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]"
            title="关闭 (Esc)"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto px-5 py-4">
          <p className="mb-3 text-[12.5px] text-[var(--ink-secondary)]">
            含 YAML Frontmatter 与按章节分组的引文/批注，可直接复制或拖入 Obsidian Vault 使用。
          </p>

          {isLoading ? (
            <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] py-12 text-center text-[13px] text-[var(--ink-muted)]">
              正在生成 Markdown 预览…
            </div>
          ) : error ? (
            <div className="rounded-xl border border-[var(--danger)]/30 bg-[var(--danger-soft)] px-4 py-3 text-[13px] text-[var(--danger)]">
              {(error as Error).message}
            </div>
          ) : (
            <pre className="max-h-[420px] overflow-auto whitespace-pre-wrap break-words rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3.5 font-mono text-[12px] leading-relaxed text-[var(--ink-primary)]">
              {markdown}
            </pre>
          )}
        </div>

        <div className="flex justify-end gap-2 border-t border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 py-3">
          <button
            type="button"
            disabled={!markdown}
            onClick={handleCopy}
            className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)] disabled:opacity-50"
          >
            <Copy className="h-3.5 w-3.5" />
            复制 Markdown
          </button>
          <button
            type="button"
            disabled={!markdown}
            onClick={handleDownload}
            className="inline-flex items-center gap-1.5 rounded-md px-3.5 py-1.5 text-[12.5px] font-medium transition hover:opacity-90 disabled:opacity-50"
            style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
          >
            <Download className="h-3.5 w-3.5" />
            下载 .md 文件
          </button>
        </div>
      </div>
    </div>
  );
}

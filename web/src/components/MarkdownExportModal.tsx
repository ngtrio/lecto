import { useQuery } from '@tanstack/react-query';
import { Copy, Download, FileText } from 'lucide-react';
import { api } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';
import { Modal } from './shared';

export function MarkdownExportModal({
  bookId,
  bookTitle,
  open,
  onClose,
}: {
  bookId: string;
  bookTitle: string;
  open: boolean;
  onClose: () => void;
}) {
  const pushToast = useUiStore((s) => s.pushToast);
  const { data: markdown, isLoading, error } = useQuery({
    queryKey: ['highlights-export-md', bookId],
    queryFn: () => api.exportHighlightsMarkdown(bookId),
    enabled: open && Boolean(bookId),
  });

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
    const safeName = bookTitle.replace(/[\\/:*?"<>|]+/g, '_').trim() || 'lecto-highlights';
    const url = URL.createObjectURL(new Blob([markdown], { type: 'text/markdown;charset=utf-8' }));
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
    <Modal
      open={open}
      onClose={onClose}
      title="导出 Obsidian Markdown 笔记"
      icon={<FileText className="h-4 w-4 text-[var(--accent)]" />}
      maxWidth="max-w-[600px]"
      footer={
        <>
          <button
            type="button"
            disabled={!markdown}
            onClick={handleCopy}
            className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] font-medium hover:bg-[var(--bg-subtle)] disabled:opacity-50"
          >
            <Copy className="h-3.5 w-3.5" /> 复制 Markdown
          </button>
          <button
            type="button"
            disabled={!markdown}
            onClick={handleDownload}
            className="lecto-btn-ink inline-flex items-center gap-1.5 rounded-md px-3.5 py-1.5 text-[12.5px] font-medium hover:opacity-90 disabled:opacity-50"
          >
            <Download className="h-3.5 w-3.5" /> 下载 .md 文件
          </button>
        </>
      }
    >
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
    </Modal>
  );
}

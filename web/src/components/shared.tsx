import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useMutation, useQueryClient, type QueryKey } from '@tanstack/react-query';
import {
  AlertTriangle,
  Check,
  Download,
  Loader2,
  Pause,
  Pencil,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import type {
  ActiveTranslationJobSummary,
  HighlightColor,
  HighlightDto,
  TocItem,
} from '@/lib/api/client';
import { HIGHLIGHT_COLOR_KEYS as COLOR_KEYS, HIGHLIGHT_COLORS } from '@/lib/reader-engine';
import { useUiStore } from '@/stores/uiStore';

export { COLOR_KEYS };

export const STATUS_LABELS: Record<string, string> = { all: '全部书籍', reading: '在读', unread: '想读', finished: '已读' };
export const MODE_LABELS: Record<string, string> = { original: '纯原文', dual: '逐段双语', translated: '纯译文' };
export const APP_THEME_COLORS = { light: '#FAF8F4', dark: '#161513' } as const;

export function setDocumentThemeColor(color: string) {
  document.querySelectorAll('meta[name="theme-color"]').forEach((el) => {
    el.setAttribute('content', color);
  });
}

export function useEscapeKey(active: boolean, onEscape: () => void) {
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') onEscape(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [active, onEscape]);
}

export function useToastMutation<TData, TVars = void>({
  mutationFn,
  invalidate,
  successMessage,
  onSuccess,
}: {
  mutationFn: (vars: TVars) => Promise<TData>;
  invalidate?: QueryKey[];
  successMessage?: string | ((data: TData, vars: TVars) => string | null | undefined);
  onSuccess?: (data: TData, vars: TVars) => void;
}) {
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  return useMutation({
    mutationFn,
    onSuccess: (data, vars) => {
      invalidate?.forEach((queryKey) => qc.invalidateQueries({ queryKey }));
      const msg = typeof successMessage === 'function' ? successMessage(data, vars) : successMessage;
      if (msg) pushToast(msg, 'success');
      onSuccess?.(data, vars);
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });
}

export function BrandMark({ size = 'sm' }: { size?: 'sm' | 'md' }) {
  const cls = size === 'md' ? 'h-9 w-9' : 'h-6 w-6';
  return (
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" aria-hidden="true" className={`shrink-0 ${cls}`}>
      <rect width="64" height="64" rx="14" fill="#B05A31" />
      <path d="M15 15C15 13.3 16.3 12 18 12H25C28.5 12 30.8 14 31.4 17V49C30 47 27.5 45.8 24 45.8H18C16.3 45.8 15 44.5 15 42.8Z" fill="#FAF8F4" />
      <path d="M33.6 31C34.8 29.2 37.2 28 40.2 28H46C47.7 28 49 29.3 49 31V42.8C49 44.5 47.7 45.8 46 45.8H40.2C37.2 45.8 34.8 47 33.6 49Z" fill="#FAF8F4" />
      <path d="M42 12.5C42.4 16.2 43.4 17.2 47 17.6C43.4 18 42.4 19 42 22.7C41.6 19 40.6 18 37 17.6C40.6 17.2 41.6 16.2 42 12.5Z" fill="#FAF8F4" />
    </svg>
  );
}

export function ProgressBar({
  pct,
  className = '',
  barClassName = 'bg-[var(--accent)]',
}: {
  pct: number;
  className?: string;
  barClassName?: string;
}) {
  return (
    <div className={`h-1 overflow-hidden rounded-full bg-[var(--bg-subtle)] ${className}`}>
      <div className={`h-full rounded-full transition-all ${barClassName}`} style={{ width: `${Math.max(0, Math.min(100, pct))}%` }} />
    </div>
  );
}

export function Modal({
  open,
  onClose,
  title,
  icon,
  maxWidth = 'max-w-[540px]',
  footer,
  children,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  icon?: ReactNode;
  maxWidth?: string;
  footer?: ReactNode;
  children: ReactNode;
}) {
  useEscapeKey(open, onClose);
  if (!open) return null;
  return (
    <div className="fixed inset-0 z-[60] flex items-end justify-center bg-black/45 p-0 backdrop-blur-xs sm:items-center sm:p-4" onClick={onClose}>
      <div
        role="dialog"
        aria-label={title}
        className={`flex max-h-[88dvh] w-full ${maxWidth} flex-col overflow-hidden rounded-t-2xl border border-b-0 border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl sm:rounded-2xl sm:border-b`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-2 border-b border-[var(--border-hairline)] px-4 py-3 sm:px-5 sm:py-3.5">
          <div className="flex min-w-0 items-center gap-2">
            {icon}
            <strong className="truncate text-[15px] text-[var(--ink-primary)]">{title}</strong>
          </div>
          <button type="button" onClick={onClose} aria-label="关闭弹窗" className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]" title="关闭 (Esc)">
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className={`flex-1 overflow-y-auto px-4 py-4 sm:px-5 ${footer ? '' : 'pb-[calc(env(safe-area-inset-bottom)+16px)] sm:pb-4'}`}>{children}</div>
        {footer && (
          <div className="flex flex-wrap justify-end gap-2 border-t border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-4 pb-[calc(env(safe-area-inset-bottom)+12px)] pt-3 sm:px-5 sm:py-3">
            {footer}
          </div>
        )}
      </div>
    </div>
  );
}

/** Job progress measured in blocks when the worker reports them, otherwise in chapters. */
export function jobProgress(job: ActiveTranslationJobSummary) {
  const byBlocks = Boolean(job.total_blocks);
  const done = byBlocks ? (job.completed_blocks ?? 0) : job.completed_chapters;
  const total = byBlocks ? job.total_blocks! : job.total_chapters;
  const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
  return { done, total, unit: byBlocks ? '段' : '章', pct };
}

export function TranslationJobBadge({
  job,
  cachedCount,
  compact = false,
}: {
  job?: ActiveTranslationJobSummary | null;
  cachedCount: number;
  compact?: boolean;
}) {
  if (job) {
    const { pct } = jobProgress(job);
    const active = job.status === 'running' || job.status === 'queued';
    const paused = job.status === 'paused';
    const label =
      job.status === 'running' ? `翻译中 ${pct}%`
      : job.status === 'queued' ? '排队中'
      : paused ? `已暂停 ${pct}%`
      : `部分异常 (${job.failed_blocks_count})`;
    const cls = active
      ? 'bg-[var(--accent-soft)] text-[var(--accent)]'
      : paused
        ? 'bg-amber-500/15 text-amber-700 dark:text-amber-400'
        : 'bg-[var(--danger-soft)] text-[var(--danger)]';
    return (
      <span className={`inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[10px] font-medium ${cls}`} title={job.pause_reason || undefined}>
        {active ? <Loader2 className="h-2.5 w-2.5 animate-spin" /> : paused ? <Pause className="h-2.5 w-2.5" /> : <AlertTriangle className="h-2.5 w-2.5" />}
        {label}
      </span>
    );
  }
  if (cachedCount > 0) {
    return (
      <span
        className="inline-flex shrink-0 items-center gap-0.5 rounded bg-[var(--success-soft)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--success)]"
        title={`已有 ${cachedCount} 章共享译文缓存`}
      >
        <Sparkles className="h-2.5 w-2.5" />
        {compact ? `已译 ${cachedCount} 章` : '双语就绪'}
      </span>
    );
  }
  return null;
}

function flattenTocMap(items: TocItem[], map = new Map<string, { title: string; order: number }>()) {
  for (const item of items) {
    const base = item.href.split('#')[0].trim();
    if (base && !map.has(base)) map.set(base, { title: item.title, order: map.size });
    if (item.children?.length) flattenTocMap(item.children, map);
  }
  return map;
}

export function TocTree({
  items,
  cachedSet,
  onSelect,
  depth = 0,
}: {
  items: TocItem[];
  cachedSet?: Set<string>;
  onSelect: (href: string) => void;
  depth?: number;
}) {
  if (!items.length) return <p className="py-6 text-center text-[12.5px] text-[var(--ink-muted)]">本书未提供目录结构。</p>;
  return (
    <ul className="space-y-0.5">
      {items.map((item, idx) => {
        const base = item.href.split('#')[0].trim();
        return (
          <li key={`${item.href}-${idx}`}>
            <button
              type="button"
              onClick={() => item.href && onSelect(item.href)}
              className="flex w-full items-center justify-between gap-2 rounded-md py-2.5 pr-2 text-left text-[13px] text-[var(--ink-primary)] transition hover:bg-[var(--bg-subtle)] sm:py-1.5 sm:text-[12.5px]"
              style={{ paddingLeft: `${depth * 14 + 8}px` }}
            >
              <span className="truncate">{item.title}</span>
              {Boolean(base && cachedSet?.has(base)) && (
                <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--success)]" title="本章已有共享译文缓存" />
              )}
            </button>
            {Boolean(item.children?.length) && (
              <TocTree items={item.children!} cachedSet={cachedSet} onSelect={onSelect} depth={depth + 1} />
            )}
          </li>
        );
      })}
    </ul>
  );
}

export function HighlightsList({
  highlights,
  toc,
  isLoading,
  variant = 'default',
  onJump,
  onUpdate,
  onDelete,
  onExport,
}: {
  highlights: HighlightDto[];
  toc?: TocItem[];
  isLoading?: boolean;
  variant?: 'default' | 'reader';
  onJump: (h: HighlightDto) => void;
  onUpdate: (id: string, patch: { color?: HighlightColor; note?: string }) => Promise<unknown> | void;
  onDelete: (id: string) => Promise<unknown> | void;
  onExport: () => void;
}) {
  const isReader = variant === 'reader';
  const [colorFilter, setColorFilter] = useState<'all' | HighlightColor>('all');
  const [search, setSearch] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editNote, setEditNote] = useState('');
  const [editColor, setEditColor] = useState<HighlightColor>('yellow');
  const [saving, setSaving] = useState(false);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return highlights.filter(
      (h) =>
        (colorFilter === 'all' || h.color === colorFilter) &&
        (!q ||
          h.quoted_text.toLowerCase().includes(q) ||
          h.note.toLowerCase().includes(q) ||
          h.chapter_title.toLowerCase().includes(q)),
    );
  }, [highlights, colorFilter, search]);

  const grouped = useMemo(() => {
    if (!toc) return null;
    const tocMap = flattenTocMap(toc);
    const byHref = new Map<string, { title: string; order: number; items: HighlightDto[] }>();
    filtered.forEach((h, i) => {
      const href = h.spine_href.split('#')[0].trim();
      const existing = byHref.get(href);
      if (existing) existing.items.push(h);
      else {
        const tm = tocMap.get(href);
        byHref.set(href, {
          title: h.chapter_title?.trim() || tm?.title || href || '未分章节',
          order: tm ? tm.order : 10000 + i,
          items: [h],
        });
      }
    });
    return Array.from(byHref.values()).sort((a, b) => a.order - b.order);
  }, [filtered, toc]);

  const renderCard = (h: HighlightDto) => {
    const bar = HIGHLIGHT_COLORS[h.color]?.bar ?? HIGHLIGHT_COLORS.yellow.bar;
    const isEd = editingId === h.id;
    return (
      <div
        key={h.id}
        className={
          isReader
            ? 'border border-[var(--border-hairline)] border-l-2 bg-[var(--bg-canvas)] p-3.5'
            : 'rounded-lg border border-[var(--border-hairline)] border-l-[3px] bg-[var(--bg-surface)] p-3 text-[12.5px]'
        }
        style={{ borderLeftColor: bar }}
      >
        {isReader && (
          <div className="font-r-mono mb-1 text-[10px] tracking-[0.08em] text-[var(--ink-muted)] uppercase">
            {h.chapter_title || 'EXCERPT'}
          </div>
        )}
        <button
          type="button"
          onClick={() => onJump(h)}
          className={`block w-full break-words text-left leading-relaxed text-[var(--ink-primary)] transition hover:text-[var(--accent)] ${
            isReader ? 'font-r-orig text-[13.5px] italic' : 'font-editorial'
          }`}
        >
          “{h.quoted_text}”
        </button>

        {isEd ? (
          <div className="mt-2.5 space-y-2">
            <div className="flex items-center gap-2 sm:gap-1.5">
              {COLOR_KEYS.map((c) => (
                <button
                  key={c}
                  type="button"
                  onClick={() => setEditColor(c)}
                  className={`h-6 w-6 rounded-full sm:h-4 sm:w-4 ${editColor === c ? 'ring-2 ring-[var(--ink-primary)] ring-offset-1' : 'opacity-70'}`}
                  style={{ background: HIGHLIGHT_COLORS[c].bar }}
                />
              ))}
            </div>
            <textarea
              rows={isReader ? 3 : 2}
              value={editNote}
              onChange={(e) => setEditNote(e.target.value)}
              placeholder="写下你的批注…"
              className={
                isReader
                  ? 'w-full resize-y border border-[var(--border-strong)] bg-[var(--bg-surface)] p-2 text-base outline-none focus:border-[var(--accent)] sm:text-[12.5px]'
                  : 'lecto-input sm:text-[12px]'
              }
            />
            <div className={`flex justify-end gap-2 text-[11px] ${isReader ? 'font-r-mono' : ''}`}>
              <button
                type="button"
                onClick={() => setEditingId(null)}
                className={`px-2 py-1 text-[var(--ink-muted)] ${isReader ? '' : 'rounded hover:bg-[var(--bg-subtle)]'}`}
              >
                {isReader ? 'CANCEL' : '取消'}
              </button>
              <button
                type="button"
                disabled={saving}
                onClick={async () => {
                  setSaving(true);
                  try {
                    await onUpdate(h.id, { color: editColor, note: editNote });
                    setEditingId(null);
                  } finally {
                    setSaving(false);
                  }
                }}
                className={`lecto-btn-ink inline-flex items-center gap-1 px-2.5 py-1 font-medium ${isReader ? '' : 'rounded'}`}
              >
                <Check className="h-3 w-3" /> {isReader ? 'SAVE' : '保存'}
              </button>
            </div>
          </div>
        ) : (
          <>
            {h.note && <p className="mt-2 whitespace-pre-wrap text-[12px] leading-relaxed text-[var(--ink-secondary)]">{h.note}</p>}
            <div className="mt-2 flex items-center justify-between text-[11px] text-[var(--ink-muted)]">
              <span className={isReader ? 'font-r-mono text-[10.5px]' : ''}>{new Date(h.created_at).toLocaleDateString()}</span>
              <div className="flex items-center gap-1">
                <button
                  type="button"
                  onClick={() => { setEditingId(h.id); setEditNote(h.note); setEditColor(h.color); }}
                  className="rounded p-2 hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)] sm:p-1"
                  title="编辑批注"
                  aria-label="编辑批注"
                >
                  <Pencil className="h-3.5 w-3.5 sm:h-3 sm:w-3" />
                </button>
                <button
                  type="button"
                  onClick={() => onDelete(h.id)}
                  className="rounded p-2 hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] sm:p-1"
                  title="删除划线"
                  aria-label="删除划线"
                >
                  <Trash2 className="h-3.5 w-3.5 sm:h-3 sm:w-3" />
                </button>
              </div>
            </div>
          </>
        )}
      </div>
    );
  };

  return (
    <div className="space-y-3">
      <div className="relative">
        <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-[var(--ink-muted)]" />
        <input
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder="搜索划线或批注…"
          className={
            isReader
              ? 'w-full border border-[var(--border-strong)] bg-[var(--bg-canvas)] py-2 pr-3 pl-8 text-base outline-none focus:border-[var(--accent)] sm:py-1.5 sm:text-[12.5px]'
              : 'lecto-input py-1.5 pl-8 sm:text-[12.5px]'
          }
        />
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setColorFilter('all')}
            className={
              isReader
                ? `font-r-mono border px-2 py-0.5 text-[10.5px] transition ${
                    colorFilter === 'all'
                      ? 'lecto-btn-ink border-[var(--accent)]'
                      : 'border-[var(--border-hairline)] text-[var(--ink-muted)]'
                  }`
                : `rounded-full px-2.5 py-1 text-[11px] font-medium transition ${
                    colorFilter === 'all' ? 'lecto-btn-ink' : 'bg-[var(--bg-subtle)] text-[var(--ink-secondary)]'
                  }`
            }
          >
            {isReader ? `ALL ${highlights.length}` : `全部 (${highlights.length})`}
          </button>
          {COLOR_KEYS.map((c) => (
            <button
              key={c}
              type="button"
              onClick={() => setColorFilter(colorFilter === c ? 'all' : c)}
              className={`${isReader ? 'h-6 w-6 sm:h-4 sm:w-4' : 'h-6 w-6 sm:h-5 sm:w-5'} rounded-full transition ${
                colorFilter === c ? 'scale-110 ring-2 ring-[var(--ink-primary)] ring-offset-1' : 'opacity-80 hover:opacity-100'
              }`}
              style={{ background: HIGHLIGHT_COLORS[c].bar }}
              title={HIGHLIGHT_COLORS[c].label}
            />
          ))}
        </div>
        <button
          type="button"
          onClick={onExport}
          disabled={highlights.length === 0}
          className={
            isReader
              ? 'font-r-mono inline-flex items-center gap-1 border border-[var(--border-strong)] px-2.5 py-1 text-[11px] text-[var(--ink-primary)] transition hover:border-[var(--accent)] hover:text-[var(--accent)] disabled:opacity-40'
              : 'inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)] disabled:opacity-45'
          }
        >
          <Download className="h-3 w-3" /> 导出 MD
        </button>
      </div>

      {isLoading ? (
        <p className="py-8 text-center text-[12.5px] text-[var(--ink-muted)]">正在加载划线与笔记…</p>
      ) : filtered.length === 0 ? (
        <div
          className={`border border-dashed px-4 py-8 text-center text-[12.5px] text-[var(--ink-muted)] ${
            isReader ? 'border-[var(--border-strong)]' : 'rounded-xl border-[var(--border-hairline)]'
          }`}
        >
          {highlights.length === 0 ? '暂无划线。在正文选中文本即可高亮、记笔记或 AI 释义。' : '当前筛选条件下暂无匹配笔记。'}
        </div>
      ) : grouped ? (
        grouped.map((g) => (
          <div key={g.title} className="space-y-2">
            <div className="text-[11px] font-semibold tracking-wider text-[var(--ink-muted)] uppercase">
              {g.title} ({g.items.length})
            </div>
            {g.items.map(renderCard)}
          </div>
        ))
      ) : (
        <div className="space-y-3">{filtered.map(renderCard)}</div>
      )}
    </div>
  );
}

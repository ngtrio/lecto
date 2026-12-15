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
import { HIGHLIGHT_COLORS } from '@/lib/foliate-adapter/bilingualLayer';
import { useUiStore } from '@/stores/uiStore';

export const STATUS_LABELS: Record<string, string> = {
  all: '全部书籍',
  reading: '在读',
  unread: '想读',
  finished: '已读',
};

export const MODE_LABELS: Record<string, string> = {
  original: '纯原文',
  dual: '逐段双语',
  translated: '纯译文',
};

export const TARGET_LANG_OPTIONS = [
  { value: 'zh-CN', label: '简体中文 (zh-CN)' },
  { value: 'zh-TW', label: '繁體中文 (zh-TW)' },
  { value: 'ja', label: '日本語 (ja)' },
  { value: 'ko', label: '한국어 (ko)' },
  { value: 'en', label: 'English (en)' },
];

export const COLOR_KEYS: HighlightColor[] = ['yellow', 'green', 'blue', 'pink', 'purple'];

export function useEscapeKey(active: boolean, onEscape: () => void) {
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onEscape();
    };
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
  return (
    <span
      className={`font-editorial inline-flex items-center justify-center font-bold lecto-btn-ink ${
        size === 'md' ? 'h-9 w-9 rounded-lg text-[17px]' : 'h-6 w-6 rounded-md text-[13px]'
      }`}
    >
      L
    </span>
  );
}

export function ProgressBar({ pct, className = '' }: { pct: number; className?: string }) {
  return (
    <div className={`h-1 overflow-hidden rounded-full bg-[var(--bg-subtle)] ${className}`}>
      <div
        className="h-full rounded-full bg-[var(--accent)] transition-all"
        style={{ width: `${Math.max(0, Math.min(100, pct))}%` }}
      />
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
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/45 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-label={title}
        className={`flex max-h-[88vh] w-full ${maxWidth} flex-col overflow-hidden rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-[var(--border-hairline)] px-5 py-3.5">
          <div className="flex items-center gap-2">
            {icon}
            <strong className="text-[15px] text-[var(--ink-primary)]">{title}</strong>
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
        <div className="flex-1 overflow-y-auto px-5 py-4">{children}</div>
        {footer && (
          <div className="flex justify-end gap-2 border-t border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 py-3">
            {footer}
          </div>
        )}
      </div>
    </div>
  );
}

export function computeJobPct(job?: ActiveTranslationJobSummary | null): number {
  if (!job) return 0;
  if (job.total_blocks && job.total_blocks > 0) {
    return Math.min(100, Math.round(((job.completed_blocks ?? 0) / job.total_blocks) * 100));
  }
  return job.total_chapters > 0 ? Math.min(100, Math.round((job.completed_chapters / job.total_chapters) * 100)) : 0;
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
    const pct = computeJobPct(job);
    const active = job.status === 'running' || job.status === 'queued';
    const paused = job.status === 'paused';
    const label =
      job.status === 'running'
        ? `翻译中 ${pct}%`
        : job.status === 'queued'
          ? '排队中'
          : paused
            ? `已暂停 ${pct}%`
            : `部分异常 (${job.failed_blocks_count})`;
    const cls = active
      ? 'bg-[var(--accent-soft)] text-[var(--accent)]'
      : paused
        ? 'bg-amber-500/15 text-amber-700 dark:text-amber-400'
        : 'bg-[var(--danger-soft)] text-[var(--danger)]';
    return (
      <span
        className={`inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[10px] font-medium ${cls}`}
        title={job.pause_reason || undefined}
      >
        {active ? (
          <Loader2 className="h-2.5 w-2.5 animate-spin" />
        ) : paused ? (
          <Pause className="h-2.5 w-2.5" />
        ) : (
          <AlertTriangle className="h-2.5 w-2.5" />
        )}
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

export function flattenTocMap(items: TocItem[], map = new Map<string, { title: string; order: number }>()) {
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
  currentHref,
  onSelect,
  depth = 0,
}: {
  items: TocItem[];
  cachedSet?: Set<string>;
  currentHref?: string;
  onSelect: (href: string) => void;
  depth?: number;
}) {
  if (!items.length) {
    return <p className="py-6 text-center text-[12.5px] text-[var(--ink-muted)]">本书未提供目录结构。</p>;
  }
  return (
    <ul className="space-y-0.5">
      {items.map((item, idx) => {
        const base = item.href.split('#')[0].trim();
        const active = Boolean(currentHref && base && base === currentHref.split('#')[0].trim());
        const cached = Boolean(cachedSet && base && cachedSet.has(base));
        return (
          <li key={`${item.href}-${idx}`}>
            <button
              type="button"
              onClick={() => item.href && onSelect(item.href)}
              className={`flex w-full items-center justify-between gap-2 rounded-md py-1.5 pr-2 text-left text-[12.5px] transition ${
                active
                  ? 'bg-[var(--accent-soft)] font-semibold text-[var(--accent)]'
                  : 'text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)]'
              }`}
              style={{ paddingLeft: `${depth * 14 + 8}px` }}
            >
              <span className="truncate">{item.title}</span>
              {cached && (
                <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--success)]" title="本章已有共享译文缓存" />
              )}
            </button>
            {item.children && item.children.length > 0 && (
              <TocTree items={item.children} cachedSet={cachedSet} currentHref={currentHref} onSelect={onSelect} depth={depth + 1} />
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
  searchable = false,
  onJump,
  onUpdate,
  onDelete,
  onExport,
}: {
  highlights: HighlightDto[];
  toc: TocItem[];
  isLoading?: boolean;
  searchable?: boolean;
  onJump: (h: HighlightDto) => void;
  onUpdate: (id: string, patch: { color?: HighlightColor; note?: string }) => Promise<void> | void;
  onDelete: (id: string) => Promise<void> | void;
  onExport: () => void;
}) {
  const [colorFilter, setColorFilter] = useState<'all' | HighlightColor>('all');
  const [search, setSearch] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editNote, setEditNote] = useState('');
  const [editColor, setEditColor] = useState<HighlightColor>('yellow');
  const [saving, setSaving] = useState(false);

  const grouped = useMemo(() => {
    const tocMap = flattenTocMap(toc);
    const q = search.trim().toLowerCase();
    const filtered = highlights.filter((h) => {
      if (colorFilter !== 'all' && h.color !== colorFilter) return false;
      if (q && !h.quoted_text.toLowerCase().includes(q) && !h.note.toLowerCase().includes(q) && !h.chapter_title.toLowerCase().includes(q)) return false;
      return true;
    });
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
  }, [highlights, toc, colorFilter, search]);

  return (
    <div className="space-y-3">
      {searchable && (
        <div className="relative">
          <Search className="pointer-events-none absolute left-2.5 top-2.5 h-3.5 w-3.5 text-[var(--ink-muted)]" />
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="搜索划线原文或批注…"
            className="lecto-input pl-8 py-1.5 text-[12.5px]"
          />
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setColorFilter('all')}
            className={`rounded-full px-2.5 py-1 text-[11px] font-medium transition ${
              colorFilter === 'all' ? 'lecto-btn-ink' : 'bg-[var(--bg-subtle)] text-[var(--ink-secondary)]'
            }`}
          >
            全部 ({highlights.length})
          </button>
          {COLOR_KEYS.map((c) => (
            <button
              key={c}
              type="button"
              onClick={() => setColorFilter(colorFilter === c ? 'all' : c)}
              className={`h-5 w-5 rounded-full transition ${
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
          className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)] disabled:opacity-45"
        >
          <Download className="h-3 w-3" />
          导出 MD
        </button>
      </div>

      {isLoading ? (
        <p className="py-8 text-center text-[12.5px] text-[var(--ink-muted)]">正在加载划线与笔记…</p>
      ) : grouped.length === 0 ? (
        <div className="rounded-xl border border-dashed border-[var(--border-hairline)] px-4 py-8 text-center text-[12.5px] text-[var(--ink-muted)]">
          {highlights.length === 0 ? '暂无划线。在阅读器中选中文本即可添加多色高亮与批注。' : '当前筛选条件下暂无划线。'}
        </div>
      ) : (
        grouped.map((g) => (
          <div key={g.title} className="space-y-2">
            <div className="text-[11px] font-semibold uppercase tracking-wider text-[var(--ink-muted)]">
              {g.title} ({g.items.length})
            </div>
            {g.items.map((h) => {
              const bar = HIGHLIGHT_COLORS[h.color]?.bar ?? HIGHLIGHT_COLORS.yellow.bar;
              const isEd = editingId === h.id;
              return (
                <div
                  key={h.id}
                  className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-3 text-[12.5px]"
                  style={{ borderLeftWidth: '3px', borderLeftColor: bar }}
                >
                  <button
                    type="button"
                    onClick={() => onJump(h)}
                    className="font-editorial block w-full text-left leading-relaxed text-[var(--ink-primary)] hover:text-[var(--accent)]"
                  >
                    “{h.quoted_text}”
                  </button>
                  {isEd ? (
                    <div className="mt-2.5 space-y-2">
                      <div className="flex items-center gap-1.5">
                        {COLOR_KEYS.map((c) => (
                          <button
                            key={c}
                            type="button"
                            onClick={() => setEditColor(c)}
                            className={`h-4 w-4 rounded-full ${editColor === c ? 'ring-2 ring-[var(--ink-primary)] ring-offset-1' : 'opacity-70'}`}
                            style={{ background: HIGHLIGHT_COLORS[c].bar }}
                          />
                        ))}
                      </div>
                      <textarea
                        rows={2}
                        value={editNote}
                        onChange={(e) => setEditNote(e.target.value)}
                        placeholder="写下你的批注…"
                        className="lecto-input text-[12px]"
                      />
                      <div className="flex justify-end gap-1.5">
                        <button
                          type="button"
                          onClick={() => setEditingId(null)}
                          className="rounded px-2 py-1 text-[11px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]"
                        >
                          取消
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
                          className="lecto-btn-ink inline-flex items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium"
                        >
                          <Check className="h-3 w-3" /> 保存
                        </button>
                      </div>
                    </div>
                  ) : (
                    <>
                      {h.note && <p className="mt-1.5 whitespace-pre-wrap text-[12px] text-[var(--ink-secondary)]">{h.note}</p>}
                      <div className="mt-2 flex items-center justify-between text-[11px] text-[var(--ink-muted)]">
                        <span>{new Date(h.created_at).toLocaleDateString()}</span>
                        <div className="flex items-center gap-1">
                          <button
                            type="button"
                            onClick={() => { setEditingId(h.id); setEditNote(h.note); setEditColor(h.color); }}
                            className="rounded p-1 hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                            title="编辑批注"
                          >
                            <Pencil className="h-3 w-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() => onDelete(h.id)}
                            className="rounded p-1 hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                            title="删除划线"
                          >
                            <Trash2 className="h-3 w-3" />
                          </button>
                        </div>
                      </div>
                    </>
                  )}
                </div>
              );
            })}
          </div>
        ))
      )}
    </div>
  );
}

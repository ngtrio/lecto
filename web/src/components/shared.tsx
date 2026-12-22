import { useEffect, useMemo, useState, type ReactNode, type RefObject } from 'react';
import { useMutation, useQueryClient, type QueryKey } from '@tanstack/react-query';
import { AlertTriangle, Check, Download, Loader2, Pause, Pencil, Search, Sparkles, Trash2, X } from 'lucide-react';
import type { HighlightColor, HighlightDto, TocItem, TranslationJobDto } from '@/lib/api/client';
import { HIGHLIGHT_COLOR_KEYS as COLOR_KEYS, HIGHLIGHT_COLORS, normalizeRelHref } from '@/lib/reader-engine';
import { useUiStore } from '@/stores/uiStore';

export { COLOR_KEYS };
export const STATUS_LABELS: Record<string, string> = { all: '全部书籍', reading: '在读', unread: '想读', finished: '已读' };
export const MODE_LABELS: Record<string, string> = { original: '纯原文', dual: '逐段双语', translated: '纯译文' };
export const APP_THEME_COLORS = { light: '#FAF8F4', dark: '#161513' } as const;

export const setDocumentThemeColor = (color: string) =>
  document.querySelectorAll('meta[name="theme-color"]').forEach((el) => el.setAttribute('content', color));

export function useEscapeKey(active: boolean, onEscape: () => void) {
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') onEscape(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [active, onEscape]);
}

export function useToastMutation<TData, TVars = void>({ mutationFn, invalidate, successMessage, onSuccess }: {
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

export function Field({ label, hint, className, children }: { label: ReactNode; hint?: string; className?: string; children: ReactNode }) {
  return (
    <div className={className}>
      {typeof label === 'string' ? <label className="lecto-label">{label}</label> : label}
      {children}
      {hint && <p className="mt-1 text-[11px] text-[var(--ink-muted)]">{hint}</p>}
    </div>
  );
}

export function SearchInput({ value, onChange, placeholder, inputRef, rightSlot, className = '', wrapperClassName = '' }: {
  value: string; onChange: (v: string) => void; placeholder: string;
  inputRef?: RefObject<HTMLInputElement | null>; rightSlot?: ReactNode; className?: string; wrapperClassName?: string;
}) {
  return (
    <div className={`relative ${wrapperClassName}`}>
      <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-[var(--ink-muted)]" />
      <input ref={inputRef} value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} className={`lecto-input pl-8 ${className || 'py-1.5 sm:text-[12.5px]'}`} />
      {rightSlot}
    </div>
  );
}

export function ResponsiveAside({ open, onClose, ariaLabel, mobileClassName, desktopClassName, children }: {
  open: boolean; onClose: () => void; ariaLabel?: string; mobileClassName: string; desktopClassName: string; children: ReactNode;
}) {
  useEscapeKey(open, onClose);
  return (
    <>
      {open && <div className="fixed inset-0 z-40 bg-black/35 lg:hidden" onClick={onClose} />}
      <aside aria-label={ariaLabel} className={`${open ? `fixed inset-y-0 left-0 z-50 shadow-2xl ${mobileClassName}` : 'hidden'} shrink-0 border-r border-[var(--border-hairline)] lg:static lg:z-auto lg:max-w-none lg:shadow-none ${desktopClassName}`}>{children}</aside>
    </>
  );
}

export function BrandMark({ size = 'sm' }: { size?: 'sm' | 'md' }) {
  return (
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" aria-hidden="true" className={`shrink-0 ${size === 'md' ? 'h-9 w-9' : 'h-6 w-6'}`}>
      <rect width="64" height="64" rx="14" fill="#B05A31" />
      <path d="M15 15C15 13.3 16.3 12 18 12H25C28.5 12 30.8 14 31.4 17V49C30 47 27.5 45.8 24 45.8H18C16.3 45.8 15 44.5 15 42.8Z" fill="#FAF8F4" />
      <path d="M33.6 31C34.8 29.2 37.2 28 40.2 28H46C47.7 28 49 29.3 49 31V42.8C49 44.5 47.7 45.8 46 45.8H40.2C37.2 45.8 34.8 47 33.6 49Z" fill="#FAF8F4" />
      <path d="M42 12.5C42.4 16.2 43.4 17.2 47 17.6C43.4 18 42.4 19 42 22.7C41.6 19 40.6 18 37 17.6C40.6 17.2 41.6 16.2 42 12.5Z" fill="#FAF8F4" />
    </svg>
  );
}

export function ProgressBar({ pct, className = '', barClassName = 'bg-[var(--accent)]' }: { pct: number; className?: string; barClassName?: string }) {
  return (
    <div className={`h-1 overflow-hidden rounded-full bg-[var(--bg-subtle)] ${className}`}>
      <div className={`h-full rounded-full transition-all ${barClassName}`} style={{ width: `${Math.max(0, Math.min(100, pct))}%` }} />
    </div>
  );
}

export function Modal({ open, onClose, title, icon, maxWidth = 'max-w-[540px]', footer, children }: {
  open: boolean; onClose: () => void; title: string; icon?: ReactNode; maxWidth?: string; footer?: ReactNode; children: ReactNode;
}) {
  useEscapeKey(open, onClose);
  if (!open) return null;
  return (
    <div className="fixed inset-0 z-[60] flex items-end justify-center bg-black/45 p-0 backdrop-blur-xs sm:items-center sm:p-4" onClick={onClose}>
      <div role="dialog" aria-label={title} className={`flex max-h-[88dvh] w-full ${maxWidth} flex-col overflow-hidden rounded-t-2xl border border-b-0 border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl sm:rounded-2xl sm:border-b`} onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-between gap-2 border-b border-[var(--border-hairline)] px-4 py-3 sm:px-5 sm:py-3.5">
          <div className="flex min-w-0 items-center gap-2">{icon}<strong className="truncate text-[15px] text-[var(--ink-primary)]">{title}</strong></div>
          <button type="button" onClick={onClose} aria-label="关闭弹窗" title="关闭 (Esc)" className="lecto-icon-btn"><X className="h-4 w-4" /></button>
        </div>
        <div className={`flex-1 overflow-y-auto px-4 py-4 sm:px-5 ${footer ? '' : 'pb-[calc(env(safe-area-inset-bottom)+16px)] sm:pb-4'}`}>{children}</div>
        {footer && <div className="flex flex-wrap justify-end gap-2 border-t border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-4 pb-[calc(env(safe-area-inset-bottom)+12px)] pt-3 sm:px-5 sm:py-3">{footer}</div>}
      </div>
    </div>
  );
}

/** Job progress measured in blocks when the worker reports them, otherwise in chapters. */
export function jobProgress(job: TranslationJobDto) {
  const byBlocks = Boolean(job.total_blocks);
  const done = byBlocks ? (job.completed_blocks ?? 0) : job.completed_chapters;
  const total = byBlocks ? job.total_blocks : job.total_chapters;
  return { done, total, unit: byBlocks ? '段' : '章', pct: total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0 };
}

export function TranslationJobBadge({ job, cachedCount, compact = false }: { job?: TranslationJobDto | null; cachedCount: number; compact?: boolean }) {
  if (job) {
    const { pct } = jobProgress(job);
    const active = job.status === 'running';
    const paused = job.status === 'paused';
    const cls = active ? 'bg-[var(--accent-soft)] text-[var(--accent)]' : paused ? 'bg-amber-500/15 text-amber-700 dark:text-amber-400' : 'bg-[var(--danger-soft)] text-[var(--danger)]';
    return (
      <span className={`inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[10px] font-medium ${cls}`} title={job.pause_reason || undefined}>
        {active ? <Loader2 className="h-2.5 w-2.5 animate-spin" /> : paused ? <Pause className="h-2.5 w-2.5" /> : <AlertTriangle className="h-2.5 w-2.5" />}
        {active ? `翻译中 ${pct}%` : paused ? `已暂停 ${pct}%` : `部分异常 (${job.failed_blocks_count})`}
      </span>
    );
  }
  if (cachedCount <= 0) return null;
  return (
    <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-[var(--success-soft)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--success)]" title={`已有 ${cachedCount} 章共享译文缓存`}>
      <Sparkles className="h-2.5 w-2.5" /> {compact ? `已译 ${cachedCount} 章` : '双语就绪'}
    </span>
  );
}

export function flattenToc(items: TocItem[], depth = 0): Array<{ item: TocItem; depth: number }> {
  const out: Array<{ item: TocItem; depth: number }> = [];
  for (const item of items) {
    out.push({ item, depth });
    if (item.children?.length) out.push(...flattenToc(item.children, depth + 1));
  }
  return out;
}

export function TocTree({ items, cachedSet, onSelect, searchable = false, currentHref }: {
  items: TocItem[]; cachedSet?: Set<string>; onSelect: (href: string) => void; searchable?: boolean; currentHref?: string;
}) {
  const [query, setQuery] = useState('');
  const flat = useMemo(() => flattenToc(items), [items]);
  const normCurrent = currentHref ? normalizeRelHref(currentHref) : '';
  const q = searchable ? query.trim().toLowerCase() : '';
  const filtered = q ? flat.filter(({ item }) => item.title.toLowerCase().includes(q)) : flat;

  return (
    <div className={searchable ? 'space-y-3' : undefined}>
      {searchable && (
        <>
          <SearchInput value={query} onChange={setQuery} placeholder="检索章节…" className="rounded-none border-[var(--border-strong)] py-2 sm:py-1.5 sm:text-[12.5px]" />
          <div className="font-r-mono flex items-center justify-between text-[10.5px] text-[var(--ink-muted)]">
            <span>{filtered.length} SECTIONS</span>
            <span className="inline-flex items-center gap-1.5"><span className="h-1.5 w-1.5 rounded-full bg-emerald-500" />已译缓存</span>
          </div>
        </>
      )}
      {!filtered.length ? (
        <p className="py-8 text-center text-[12.5px] text-[var(--ink-muted)]">{flat.length ? '未找到匹配章节' : '本书未提供目录结构。'}</p>
      ) : (
        <div className={searchable ? 'divide-y divide-[var(--border-hairline)]' : 'space-y-0.5'}>
          {filtered.map(({ item, depth }, idx) => {
            const active = Boolean(normCurrent && normalizeRelHref(item.href) === normCurrent);
            const cached = Boolean(cachedSet?.size && (cachedSet.has(normalizeRelHref(item.href)) || cachedSet.has(item.href.split('#')[0].trim())));
            return (
              <button key={`${item.href}-${idx}`} type="button" onClick={() => item.href && onSelect(item.href)} style={{ paddingLeft: `${depth * 14 + (searchable ? 0 : 8)}px` }} className={`flex w-full items-center justify-between gap-2.5 text-left text-[13px] transition ${searchable ? 'py-3 hover:text-[var(--accent)] md:py-2.5' : 'rounded-md py-2.5 pr-2 hover:bg-[var(--bg-subtle)] sm:py-1.5 sm:text-[12.5px]'}`}>
                <span className="flex min-w-0 items-baseline gap-3">
                  {searchable && <span className={`font-r-mono text-[10.5px] tabular-nums ${active ? 'text-[var(--accent)]' : 'text-[var(--ink-muted)]'}`}>{String(idx + 1).padStart(2, '0')}</span>}
                  <span className={`truncate ${active ? 'font-semibold text-[var(--accent)]' : 'text-[var(--ink-primary)]'}`}>{item.title}</span>
                </span>
                {(cached || searchable) && <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${cached ? (searchable ? 'bg-emerald-500 shadow-[0_0_6px_rgba(16,185,129,0.55)]' : 'bg-[var(--success)]') : 'bg-[var(--border-strong)]'}`} title={cached ? '本章已有共享译文缓存' : undefined} />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function HighlightsList({ highlights, toc, isLoading, variant = 'default', onJump, onUpdate, onDelete, onExport }: {
  highlights: HighlightDto[]; toc?: TocItem[]; isLoading?: boolean; variant?: 'default' | 'reader';
  onJump: (h: HighlightDto) => void;
  onUpdate: (id: string, patch: { color?: HighlightColor; note?: string }) => Promise<unknown> | void;
  onDelete: (id: string) => Promise<unknown> | void;
  onExport: () => void;
}) {
  const r = variant === 'reader';
  const [colorFilter, setColorFilter] = useState<'all' | HighlightColor>('all');
  const [search, setSearch] = useState('');
  const [editing, setEditing] = useState<{ id: string; note: string; color: HighlightColor } | null>(null);
  const [saving, setSaving] = useState(false);

  const q = search.trim().toLowerCase();
  const filtered = highlights.filter((h) =>
    (colorFilter === 'all' || h.color === colorFilter) &&
    (!q || h.quoted_text.toLowerCase().includes(q) || h.note.toLowerCase().includes(q) || h.chapter_title.toLowerCase().includes(q)),
  );

  const grouped = useMemo(() => {
    if (!toc) return null;
    const tocMap = new Map<string, { title: string; order: number }>();
    for (const { item } of flattenToc(toc)) {
      const base = item.href.split('#')[0].trim();
      if (base && !tocMap.has(base)) tocMap.set(base, { title: item.title, order: tocMap.size });
    }
    const byHref = new Map<string, { title: string; order: number; items: HighlightDto[] }>();
    filtered.forEach((h, i) => {
      const href = h.spine_href.split('#')[0].trim();
      const tm = tocMap.get(href);
      const g = byHref.get(href) ?? { title: h.chapter_title?.trim() || tm?.title || href || '未分章节', order: tm ? tm.order : 10000 + i, items: [] };
      g.items.push(h);
      byHref.set(href, g);
    });
    return Array.from(byHref.values()).sort((a, b) => a.order - b.order);
  }, [filtered, toc]);

  const sharp = r ? 'rounded-none border-[var(--border-strong)]' : '';
  const colorDots = (selected: string, onPick: (c: HighlightColor) => void, small = false) =>
    COLOR_KEYS.map((c) => (
      <button key={c} type="button" title={HIGHLIGHT_COLORS[c].label} onClick={() => onPick(c)} className={`h-6 w-6 rounded-full transition ${small ? 'sm:h-4 sm:w-4' : 'sm:h-4.5 sm:w-4.5'} ${selected === c ? 'scale-110 ring-2 ring-[var(--ink-primary)] ring-offset-1' : 'opacity-75 hover:opacity-100'}`} style={{ background: HIGHLIGHT_COLORS[c].bar }} />
    ));

  const renderCard = (h: HighlightDto) => (
    <div key={h.id} className={`border border-[var(--border-hairline)] p-3 text-[12.5px] ${r ? 'border-l-2 bg-[var(--bg-canvas)] p-3.5' : 'rounded-lg border-l-[3px] bg-[var(--bg-surface)]'}`} style={{ borderLeftColor: HIGHLIGHT_COLORS[h.color]?.bar ?? HIGHLIGHT_COLORS.yellow.bar }}>
      {r && <div className="font-r-mono mb-1 text-[10px] tracking-[0.08em] text-[var(--ink-muted)] uppercase">{h.chapter_title || 'EXCERPT'}</div>}
      <button type="button" onClick={() => onJump(h)} className={`block w-full break-words text-left leading-relaxed text-[var(--ink-primary)] transition hover:text-[var(--accent)] ${r ? 'font-r-orig text-[13.5px] italic' : 'font-editorial'}`}>“{h.quoted_text}”</button>
      {editing?.id === h.id ? (
        <div className="mt-2.5 space-y-2">
          <div className="flex items-center gap-1.5">{colorDots(editing.color, (color) => setEditing((e) => e && { ...e, color }), true)}</div>
          <textarea rows={r ? 3 : 2} value={editing.note} onChange={(e) => setEditing((ed) => ed && { ...ed, note: e.target.value })} placeholder="写下你的批注…" className={`lecto-input sm:text-[12px] ${r ? 'rounded-none border-[var(--border-strong)] bg-[var(--bg-surface)]' : ''}`} />
          <div className="flex justify-end gap-2 text-[11px]">
            <button type="button" onClick={() => setEditing(null)} className="rounded px-2 py-1 text-[var(--ink-muted)] hover:bg-[var(--bg-subtle)]">取消</button>
            <button type="button" disabled={saving} onClick={async () => { setSaving(true); try { await onUpdate(h.id, { color: editing.color, note: editing.note }); setEditing(null); } finally { setSaving(false); } }} className={`lecto-btn-primary gap-1 px-2.5 py-1 text-[11px] ${r ? 'rounded-none' : ''}`}><Check className="h-3 w-3" /> 保存</button>
          </div>
        </div>
      ) : (
        <>
          {h.note && <p className="mt-2 whitespace-pre-wrap text-[12px] leading-relaxed text-[var(--ink-secondary)]">{h.note}</p>}
          <div className="mt-2 flex items-center justify-between text-[11px] text-[var(--ink-muted)]">
            <span className={r ? 'font-r-mono text-[10.5px]' : ''}>{new Date(h.created_at).toLocaleDateString()}</span>
            <div className="flex items-center gap-1">
              <button type="button" onClick={() => setEditing({ id: h.id, note: h.note, color: h.color })} className="rounded p-2 hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)] sm:p-1" title="编辑批注" aria-label="编辑批注"><Pencil className="h-3.5 w-3.5 sm:h-3 sm:w-3" /></button>
              <button type="button" onClick={() => onDelete(h.id)} className="rounded p-2 hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] sm:p-1" title="删除划线" aria-label="删除划线"><Trash2 className="h-3.5 w-3.5 sm:h-3 sm:w-3" /></button>
            </div>
          </div>
        </>
      )}
    </div>
  );

  return (
    <div className="space-y-3">
      <SearchInput value={search} onChange={setSearch} placeholder="搜索划线或批注…" className={`py-1.5 sm:text-[12.5px] ${sharp}`} />
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <button type="button" onClick={() => setColorFilter('all')} className={`px-2.5 py-1 text-[11px] font-medium transition ${r ? 'font-r-mono border py-0.5 text-[10.5px]' : 'rounded-full'} ${colorFilter === 'all' ? 'lecto-btn-ink border-[var(--accent)]' : 'border-[var(--border-hairline)] bg-[var(--bg-subtle)] text-[var(--ink-secondary)]'}`}>{r ? `ALL ${highlights.length}` : `全部 (${highlights.length})`}</button>
          {colorDots(colorFilter, (c) => setColorFilter(colorFilter === c ? 'all' : c))}
        </div>
        <button type="button" onClick={onExport} disabled={!highlights.length} className={`lecto-btn px-2.5 py-1 text-[11.5px] ${r ? 'font-r-mono rounded-none border-[var(--border-strong)] bg-transparent text-[11px]' : ''}`}><Download className="h-3 w-3" /> 导出 MD</button>
      </div>
      {isLoading ? (
        <p className="py-8 text-center text-[12.5px] text-[var(--ink-muted)]">正在加载划线与笔记…</p>
      ) : !filtered.length ? (
        <div className={`lecto-empty ${sharp}`}>{highlights.length ? '当前筛选条件下暂无匹配笔记。' : '暂无划线。在正文选中文本即可高亮、记笔记或 AI 释义。'}</div>
      ) : grouped ? (
        grouped.map((g) => <div key={g.title} className="space-y-2"><div className="text-[11px] font-semibold tracking-wider text-[var(--ink-muted)] uppercase">{g.title} ({g.items.length})</div>{g.items.map(renderCard)}</div>)
      ) : (
        <div className="space-y-3">{filtered.map(renderCard)}</div>
      )}
    </div>
  );
}

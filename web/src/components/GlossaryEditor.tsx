import { useEffect, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { Check, Loader2, Plus, Sparkles, Trash2 } from 'lucide-react';
import { api, type GlossaryTermDto } from '@/lib/api/client';
import { useToastMutation } from './shared';

const EMPTY_NEW = { source_term: '', target_term: '', note: '' };

export function GlossaryEditor({
  bookId,
  allowExtract = false,
  aiConfigured = true,
  readOnly = false,
  onChanged,
  compact = false,
}: {
  bookId: string;
  allowExtract?: boolean;
  aiConfigured?: boolean;
  readOnly?: boolean;
  onChanged?: () => void;
  compact?: boolean;
}) {
  const [adding, setAdding] = useState(EMPTY_NEW);
  const [drafts, setDrafts] = useState<Record<string, { target: string; note: string }>>({});

  useEffect(() => { setDrafts({}); setAdding(EMPTY_NEW); }, [bookId]);

  const invalidate = [['book-glossary', bookId], ['admin-book-workbench', bookId], ['book-detail', bookId]];
  const { data: terms = [], isLoading } = useQuery({
    queryKey: ['book-glossary', bookId],
    queryFn: () => api.listGlossary(bookId),
    enabled: Boolean(bookId),
  });

  const useGlossaryMut = <TData, TVars = void>(
    mutationFn: (vars: TVars) => Promise<TData>,
    successMessage?: string | ((data: TData) => string),
    after?: (vars: TVars) => void,
  ) =>
    useToastMutation({
      mutationFn,
      invalidate,
      successMessage,
      onSuccess: (_, vars) => { after?.(vars); onChanged?.(); },
    });

  const addMut = useGlossaryMut(
    () => api.createGlossaryTerm(bookId, { source_term: adding.source_term.trim(), target_term: adding.target_term.trim(), note: adding.note.trim() }),
    '已添加术语条目',
    () => setAdding(EMPTY_NEW),
  );
  const updateMut = useGlossaryMut(
    ({ id, target_term, note }: { id: string; target_term: string; note: string }) => api.updateGlossaryTerm(bookId, id, { target_term, note }),
    undefined,
    ({ id }) => setDrafts((p) => { const n = { ...p }; delete n[id]; return n; }),
  );
  const deleteMut = useGlossaryMut((id: string) => api.deleteGlossaryTerm(bookId, id), '已删除术语');
  const extractMut = useGlossaryMut(() => api.adminExtractGlossary(bookId), (list) => `术语提取完成，当前共 ${list.length} 条`);

  const editDraft = (t: GlossaryTermDto, patch: Partial<{ target: string; note: string }>) =>
    setDrafts((p) => ({ ...p, [t.id]: { ...(p[t.id] ?? { target: t.target_term, note: t.note }), ...patch } }));

  const saveDraft = (t: GlossaryTermDto) => {
    const d = drafts[t.id];
    const target_term = d?.target.trim();
    if (d && target_term) updateMut.mutate({ id: t.id, target_term, note: d.note.trim() });
  };

  return (
    <div className="space-y-3">
      {!readOnly && allowExtract && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="text-[12px] text-[var(--ink-secondary)]">共 {terms.length} 条术语</div>
          <button
            type="button"
            disabled={!aiConfigured || extractMut.isPending}
            onClick={() => extractMut.mutate()}
            className="inline-flex items-center gap-1 rounded-md border border-[var(--accent)]/40 bg-[var(--accent-soft)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--accent)] hover:opacity-90 disabled:opacity-45"
          >
            {extractMut.isPending ? <Loader2 className="h-3 w-3 animate-spin" /> : <Sparkles className="h-3 w-3" />} AI 提取术语
          </button>
        </div>
      )}

      {!readOnly && (
        <form
          onSubmit={(e) => { e.preventDefault(); if (adding.source_term.trim() && adding.target_term.trim()) addMut.mutate(); }}
          className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-2.5"
        >
          <div className={`grid gap-2 ${compact ? 'grid-cols-1' : 'grid-cols-1 sm:grid-cols-2'}`}>
            <input value={adding.source_term} onChange={(e) => setAdding((a) => ({ ...a, source_term: e.target.value }))} placeholder="英文原词（如 Solis Basin）" className="lecto-input py-1.5 sm:text-[12px]" />
            <input value={adding.target_term} onChange={(e) => setAdding((a) => ({ ...a, target_term: e.target.value }))} placeholder="规范译名（如 索利斯盆地）" className="lecto-input py-1.5 sm:text-[12px]" />
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <input value={adding.note} onChange={(e) => setAdding((a) => ({ ...a, note: e.target.value }))} placeholder="备注（可选，如人名/地名）" className="lecto-input min-w-[140px] flex-1 py-1.5 sm:py-1 sm:text-[12px]" />
            <button type="submit" disabled={addMut.isPending || !adding.source_term.trim() || !adding.target_term.trim()} className="lecto-btn-ink inline-flex shrink-0 items-center gap-1 rounded-lg px-3 py-2 text-[12px] font-medium disabled:opacity-45 sm:py-1.5">
              <Plus className="h-3.5 w-3.5" /> 添加
            </button>
          </div>
        </form>
      )}

      {isLoading ? (
        <p className="py-6 text-center text-[12.5px] text-[var(--ink-muted)]">正在加载术语表…</p>
      ) : terms.length === 0 ? (
        <div className="rounded-xl border border-dashed border-[var(--border-hairline)] px-4 py-6 text-center text-[12px] text-[var(--ink-muted)]">
          {readOnly ? '本书暂无术语条目。' : '本书暂无术语条目。添加后每批翻译会自动注入参考译名。'}
        </div>
      ) : (
        <div className="space-y-1.5">
          {terms.map((t) => {
            if (readOnly) {
              return (
                <div key={t.id} className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[12px]">
                  <div className="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-0.5">
                    <span className="min-w-0 break-words font-semibold text-[var(--ink-primary)]">{t.source_term}</span>
                    <span className="min-w-0 break-words text-[var(--ink-secondary)]">{t.target_term}</span>
                  </div>
                  {t.note && <p className="mt-1 text-[11.5px] text-[var(--ink-muted)]">{t.note}</p>}
                </div>
              );
            }
            const draft = drafts[t.id];
            const dirty = Boolean(draft && (draft.target !== t.target_term || draft.note !== t.note));
            return (
              <div key={t.id} className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[12px]">
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate font-semibold text-[var(--ink-primary)]">{t.source_term}</span>
                  <button type="button" aria-label="删除术语" onClick={() => deleteMut.mutate(t.id)} className="rounded p-2 text-[var(--ink-muted)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] sm:p-1" title="删除术语">
                    <Trash2 className="h-3.5 w-3.5 sm:h-3 sm:w-3" />
                  </button>
                </div>
                <div className="mt-1.5 flex flex-wrap items-center gap-1.5 sm:flex-nowrap">
                  <input value={draft ? draft.target : t.target_term} onChange={(e) => editDraft(t, { target: e.target.value })} onKeyDown={(e) => { if (e.key === 'Enter') saveDraft(t); }} className="lecto-input min-w-[120px] flex-1 py-1.5 sm:py-1 sm:text-[12px]" />
                  {!compact && (
                    <input value={draft ? draft.note : t.note} onChange={(e) => editDraft(t, { note: e.target.value })} onKeyDown={(e) => { if (e.key === 'Enter') saveDraft(t); }} placeholder="备注" className="lecto-input min-w-[100px] flex-1 py-1.5 sm:w-28 sm:flex-none sm:py-1 sm:text-[11.5px]" />
                  )}
                  {dirty && (
                    <button type="button" onClick={() => saveDraft(t)} className="lecto-btn-ink inline-flex shrink-0 items-center gap-0.5 rounded px-2.5 py-1.5 text-[11px] font-medium sm:px-2 sm:py-1">
                      <Check className="h-3 w-3" /> 保存
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

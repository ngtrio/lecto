import { useEffect, useState, type FormEvent } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Check, CheckCircle2, HelpCircle, Loader2, Lock, Plus, Sparkles, Trash2 } from 'lucide-react';
import { api, type GlossaryStatus, type GlossaryTermDto } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';
import { useToastMutation } from './shared';

const NEXT_STATUS: Record<GlossaryStatus, GlossaryStatus> = {
  proposed: 'confirmed',
  confirmed: 'locked',
  locked: 'confirmed',
};

export function GlossaryStatusBadge({ status, onClick }: { status: GlossaryStatus; onClick: () => void }) {
  const cfg =
    status === 'locked'
      ? { icon: Lock, label: '强制锁定', cls: 'border-[var(--accent)]/40 bg-[var(--accent-soft)] text-[var(--accent)]' }
      : status === 'confirmed'
        ? { icon: CheckCircle2, label: '已确认', cls: 'border-[var(--success)]/35 bg-[var(--success-soft)] text-[var(--success)]' }
        : { icon: HelpCircle, label: '待审核', cls: 'border-[var(--border-strong)] bg-[var(--bg-subtle)] text-[var(--ink-secondary)]' };
  const Icon = cfg.icon;
  return (
    <button
      type="button"
      onClick={onClick}
      title="点击切换三态：待审核 → 已确认 → 强制锁定"
      className={`inline-flex shrink-0 items-center gap-1 rounded-full border px-2 py-0.5 text-[10.5px] font-medium transition hover:opacity-85 ${cfg.cls}`}
    >
      <Icon className="h-2.5 w-2.5" />
      {cfg.label}
    </button>
  );
}

interface GlossaryEditorProps {
  bookId: string;
  allowExtract?: boolean;
  aiConfigured?: boolean;
  onChanged?: () => void;
  compact?: boolean;
}

export function GlossaryEditor({
  bookId,
  allowExtract = false,
  aiConfigured = true,
  onChanged,
  compact = false,
}: GlossaryEditorProps) {
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const [src, setSrc] = useState('');
  const [tgt, setTgt] = useState('');
  const [note, setNote] = useState('');
  const [status, setStatus] = useState<GlossaryStatus>('locked');
  const [drafts, setDrafts] = useState<Record<string, { target: string; note: string }>>({});
  const [confirmingAll, setConfirmingAll] = useState(false);

  // Reset per-book local edit drafts whenever bookId changes
  useEffect(() => {
    setDrafts({});
    setSrc('');
    setTgt('');
    setNote('');
  }, [bookId]);

  const invalidate = [['book-glossary', bookId], ['admin-book-workbench', bookId], ['book-detail', bookId]];

  const { data: terms = [], isLoading } = useQuery({
    queryKey: ['book-glossary', bookId],
    queryFn: () => api.listGlossary(bookId),
    enabled: Boolean(bookId),
  });

  const addMut = useToastMutation({
    mutationFn: () => api.createGlossaryTerm(bookId, { source_term: src.trim(), target_term: tgt.trim(), note: note.trim(), status }),
    invalidate,
    successMessage: '已添加术语条目',
    onSuccess: () => { setSrc(''); setTgt(''); setNote(''); onChanged?.(); },
  });

  const updateMut = useToastMutation({
    mutationFn: ({ id, data }: { id: string; data: { target_term?: string; note?: string; status?: GlossaryStatus } }) =>
      api.updateGlossaryTerm(bookId, id, data),
    invalidate,
    onSuccess: (_, { id }) => {
      setDrafts((prev) => { const n = { ...prev }; delete n[id]; return n; });
      onChanged?.();
    },
  });

  const deleteMut = useToastMutation({
    mutationFn: (id: string) => api.deleteGlossaryTerm(bookId, id),
    invalidate,
    successMessage: '已删除术语',
    onSuccess: () => onChanged?.(),
  });

  const extractMut = useToastMutation({
    mutationFn: () => api.adminExtractGlossary(bookId),
    invalidate,
    successMessage: (list) => `术语预提取完成，当前共 ${list.length} 条`,
    onSuccess: () => onChanged?.(),
  });

  const proposedTerms = terms.filter((t) => t.status === 'proposed');

  const handleConfirmAll = async () => {
    if (!proposedTerms.length) return;
    setConfirmingAll(true);
    try {
      await Promise.all(proposedTerms.map((t) => api.updateGlossaryTerm(bookId, t.id, { status: 'confirmed' })));
      invalidate.forEach((queryKey) => qc.invalidateQueries({ queryKey }));
      pushToast(`已批量确认 ${proposedTerms.length} 条待审术语`, 'success');
      onChanged?.();
    } catch (e) {
      pushToast((e as Error).message, 'error');
    } finally {
      setConfirmingAll(false);
    }
  };

  const handleAdd = (e: FormEvent) => {
    e.preventDefault();
    if (!src.trim() || !tgt.trim()) return;
    addMut.mutate();
  };

  const saveDraft = (t: GlossaryTermDto) => {
    const d = drafts[t.id];
    if (!d) return;
    const nt = d.target.trim();
    if (!nt) return;
    updateMut.mutate({ id: t.id, data: { target_term: nt, note: d.note.trim() } });
  };

  return (
    <div className="space-y-3">
      {allowExtract && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="text-[12px] text-[var(--ink-secondary)]">
            共 {terms.length} 条 · 锁定 {terms.filter((t) => t.status === 'locked').length} · 确认 {terms.filter((t) => t.status === 'confirmed').length} · 待审 {proposedTerms.length}
          </div>
          <div className="flex items-center gap-1.5">
            {proposedTerms.length > 0 && (
              <button
                type="button"
                disabled={confirmingAll}
                onClick={handleConfirmAll}
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium hover:bg-[var(--bg-subtle)] disabled:opacity-50"
              >
                {confirmingAll ? <Loader2 className="h-3 w-3 animate-spin" /> : <CheckCircle2 className="h-3 w-3 text-[var(--success)]" />}
                一键确认待审 ({proposedTerms.length})
              </button>
            )}
            <button
              type="button"
              disabled={!aiConfigured || extractMut.isPending}
              onClick={() => extractMut.mutate()}
              className="inline-flex items-center gap-1 rounded-md border border-[var(--accent)]/40 bg-[var(--accent-soft)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--accent)] hover:opacity-90 disabled:opacity-45"
            >
              {extractMut.isPending ? <Loader2 className="h-3 w-3 animate-spin" /> : <Sparkles className="h-3 w-3" />}
              AI 提取候选术语
            </button>
          </div>
        </div>
      )}

      <form onSubmit={handleAdd} className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-2.5">
        <div className={`grid gap-2 ${compact ? 'grid-cols-1' : 'grid-cols-1 sm:grid-cols-2'}`}>
          <input value={src} onChange={(e) => setSrc(e.target.value)} placeholder="英文原词（如 Solis Basin）" className="lecto-input py-1.5 text-[12px]" />
          <input value={tgt} onChange={(e) => setTgt(e.target.value)} placeholder="规范译名（如 索利斯盆地）" className="lecto-input py-1.5 text-[12px]" />
        </div>
        <div className="mt-2 flex flex-wrap items-center gap-2">
          <input value={note} onChange={(e) => setNote(e.target.value)} placeholder="备注（可选，如人名/地名）" className="lecto-input flex-1 py-1 text-[12px]" />
          <select value={status} onChange={(e) => setStatus(e.target.value as GlossaryStatus)} className="lecto-input w-auto py-1 text-[11.5px]">
            <option value="locked">强制锁定</option>
            <option value="confirmed">已确认</option>
            <option value="proposed">待审核</option>
          </select>
          <button
            type="submit"
            disabled={addMut.isPending || !src.trim() || !tgt.trim()}
            className="lecto-btn-ink inline-flex items-center gap-1 rounded-lg px-3 py-1.5 text-[12px] font-medium disabled:opacity-45"
          >
            <Plus className="h-3.5 w-3.5" /> 添加
          </button>
        </div>
      </form>

      {isLoading ? (
        <p className="py-6 text-center text-[12.5px] text-[var(--ink-muted)]">正在加载术语表…</p>
      ) : terms.length === 0 ? (
        <div className="rounded-xl border border-dashed border-[var(--border-hairline)] px-4 py-6 text-center text-[12px] text-[var(--ink-muted)]">
          本书暂无术语条目。锁定术语将在译后做机械防漂移校验。
        </div>
      ) : (
        <div className="space-y-1.5">
          {terms.map((t) => {
            const draft = drafts[t.id];
            const dirty = Boolean(draft && (draft.target !== t.target_term || draft.note !== t.note));
            return (
              <div key={t.id} className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[12px]">
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate font-semibold text-[var(--ink-primary)]">{t.source_term}</span>
                  <div className="flex items-center gap-1.5">
                    <GlossaryStatusBadge status={t.status} onClick={() => updateMut.mutate({ id: t.id, data: { status: NEXT_STATUS[t.status] } })} />
                    <button
                      type="button"
                      onClick={() => deleteMut.mutate(t.id)}
                      className="rounded p-1 text-[var(--ink-muted)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                      title="删除术语"
                    >
                      <Trash2 className="h-3 w-3" />
                    </button>
                  </div>
                </div>
                <div className="mt-1.5 flex items-center gap-1.5">
                  <input
                    value={draft ? draft.target : t.target_term}
                    onChange={(e) => setDrafts((p) => ({ ...p, [t.id]: { target: e.target.value, note: p[t.id]?.note ?? t.note } }))}
                    onKeyDown={(e) => { if (e.key === 'Enter') saveDraft(t); }}
                    className="lecto-input flex-1 py-1 text-[12px]"
                  />
                  {!compact && (
                    <input
                      value={draft ? draft.note : t.note}
                      onChange={(e) => setDrafts((p) => ({ ...p, [t.id]: { target: p[t.id]?.target ?? t.target_term, note: e.target.value } }))}
                      onKeyDown={(e) => { if (e.key === 'Enter') saveDraft(t); }}
                      placeholder="备注"
                      className="lecto-input w-28 py-1 text-[11.5px]"
                    />
                  )}
                  {dirty && (
                    <button
                      type="button"
                      onClick={() => saveDraft(t)}
                      className="lecto-btn-ink inline-flex items-center gap-0.5 rounded px-2 py-1 text-[11px] font-medium"
                    >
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

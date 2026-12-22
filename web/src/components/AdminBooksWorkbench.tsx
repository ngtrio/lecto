import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import {
  AlertTriangle, BookOpen, ChevronDown, Columns2, Loader2, Menu, MoreHorizontal, Pencil,
  Play, RotateCcw, Rows2, SlidersHorizontal, Sparkles, Square, Trash2, Upload, X,
} from 'lucide-react';
import { BookCover } from '@/components/BookCover';
import { GlossaryEditor } from '@/components/GlossaryEditor';
import { ResponsiveAside, SearchInput, useToastMutation } from '@/components/shared';
import {
  api, type AdminBookWorkbenchDto, type AdminChapterProofDto,
  type AdminWorkbenchChapterDto, type BookSummaryDto,
} from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

const BRIEF_TEMPLATES = [
  ['文学小说', '体裁：文学小说。译文笔调克制自然，注重人物口吻、称谓与意象连贯，避免翻译腔。'],
  ['社科非虚构', '体裁：社科非虚构。译文论证清晰晓畅，核心学术概念全书严格按术语表统一。'],
  ['技术专著', '体裁：技术专著。专业术语精准一致，代码标识符、命令行与数学符号保持原文不译。'],
  ['历史传记', '体裁：历史传记。人名、地名、典籍名与官职严格统一，叙事沉稳庄重。'],
] as const;

const STATUS_TEXT: Record<string, string> = { running: '翻译中', ready: '全书已就绪', partial: '部分已译' };
const stripPrefix = (title: string) => title.replace(/^(Chapter\s+\d+|Letter\s+[IVX]+|[IVX]+)\s*[·:\-—]\s*/i, '').trim() || title;
const fmtTokens = (n: number) => (n <= 0 ? '0' : n < 1000 ? `${n}` : `${(n / 1000).toFixed(1)}K`);
const pctOf = (done: number, total: number) => (total > 0 ? Math.round((done / total) * 100) : 0);
const chTone = (ch: AdminWorkbenchChapterDto, pct: number) =>
  ch.failed_blocks > 0 ? 'font-semibold text-[var(--danger)]'
  : ch.status === 'completed' ? 'font-medium text-[var(--success)]'
  : ch.status === 'running' ? 'font-medium text-[var(--accent)]'
  : pct > 0 ? '' : 'text-[var(--ink-muted)]';

export function AdminBooksWorkbench({ books, aiReady, onEditBook, onDeleteBook, onOpenAiTab }: {
  books: BookSummaryDto[]; aiReady: boolean;
  onEditBook: (bookId: string) => void; onDeleteBook: (book: BookSummaryDto) => void; onOpenAiTab: () => void;
}) {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const prevStatusRef = useRef<string | undefined>(undefined);

  const [dragOver, setDragOver] = useState(false);
  const [importedCount, setImportedCount] = useState(0);
  const [openMenu, setOpenMenu] = useState<'books' | 'overflow' | null>(null);
  const [bookSearch, setBookSearch] = useState('');
  const [hoveredSegHref, setHoveredSegHref] = useState<string | null>(null);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [st, setSt] = useState({ bookId: books[0]?.id ?? '', surface: 'manuscript' as 'manuscript' | 'brief', href: undefined as string | undefined, selected: null as string[] | null, allowSameLang: false });

  const activeBook = books.find((b) => b.id === st.bookId) ?? books[0] ?? null;
  const activeBookId = activeBook?.id ?? null;
  const stMatches = st.bookId === activeBookId;
  const blankState = { bookId: activeBookId ?? '', surface: 'manuscript' as const, href: undefined, selected: null, allowSameLang: false };
  const patchSt = (p: Partial<typeof st>) => setSt((s) => ({ ...(s.bookId === activeBookId ? s : blankState), ...p }));
  const switchBook = (bookId: string) => { setOpenMenu(null); setSt({ ...blankState, bookId }); };

  useEffect(() => {
    if (!openMenu) return;
    const onDown = (e: MouseEvent) => { if (!(e.target as Element | null)?.closest?.('[data-menu-root]')) setOpenMenu(null); };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [openMenu]);

  const { data: workbench, isLoading: wbLoading, error: wbError } = useQuery({
    queryKey: ['admin-book-workbench', activeBookId],
    queryFn: () => api.adminGetBookWorkbench(activeBookId!),
    enabled: Boolean(activeBookId),
    placeholderData: (prev) => (prev?.book_id === activeBookId ? prev : undefined),
    refetchInterval: (q) => (q.state.data?.status === 'running' ? 1500 : false),
  });

  useEffect(() => {
    const prev = prevStatusRef.current;
    prevStatusRef.current = workbench?.status;
    if (prev === 'running' && workbench?.status && workbench.status !== 'running') qc.invalidateQueries({ queryKey: ['books'] });
  }, [workbench?.status, qc]);

  const bodyChapters = (workbench?.chapters ?? []).filter((c) => !c.auto_skip);
  const bodyIdx = new Map(bodyChapters.map((c, i) => [c.spine_href, i + 1]));
  const reqHref = stMatches ? st.href : undefined;
  const surface = stMatches ? st.surface : 'manuscript';
  const allowSameLang = stMatches ? st.allowSameLang : false;
  const focusedChapter = !workbench || !bodyChapters.length ? null
    : (reqHref ? workbench.chapters.find((c) => c.spine_href === reqHref) : null)
      ?? bodyChapters.find((c) => c.status === 'running')
      ?? bodyChapters.find((c) => c.status === 'partial' || c.status === 'completed')
      ?? bodyChapters[0];

  const proofHref = surface === 'manuscript' && focusedChapter && !focusedChapter.auto_skip ? focusedChapter.spine_href : null;
  const { data: proof } = useQuery({
    queryKey: ['admin-chapter-proof', activeBookId, proofHref, focusedChapter?.completed_blocks ?? 0, focusedChapter?.failed_blocks ?? 0],
    queryFn: () => api.adminGetChapterProof(activeBookId!, proofHref!),
    enabled: Boolean(activeBookId && proofHref),
    placeholderData: (prev) => (prev?.spine_href === proofHref ? prev : undefined),
  });

  const invalidateBook = (id: string) => [['admin-book-workbench', id], ['admin-chapter-proof', id], ['books']].forEach((queryKey) => qc.invalidateQueries({ queryKey }));

  const uploadMut = useToastMutation({
    mutationFn: api.adminUploadBooks,
    invalidate: [['books']],
    onSuccess: ({ results }) => {
      setImportedCount((n) => n + results.length);
      if (results[0]) switchBook(results[0].id);
      const added = results.filter((r) => !r.duplicate).length;
      const dups = results.length - added;
      pushToast(added && dups ? `已入库 ${added} 本新书，跳过 ${dups} 本重复文件` : added ? `成功入库 ${added} 本 EPUB 并完成正文体检` : '检测到重复文件（SHA-256 一致），已自动跳过', added ? 'success' : 'default');
    },
  });
  const startChaptersMut = useToastMutation({ mutationFn: api.adminCreateTranslationJob, successMessage: (job) => `已启动翻译（目标 ${job.total_chapters} 章）`, onSuccess: (job) => { invalidateBook(job.book_id); patchSt({ surface: 'manuscript' }); setMobileNavOpen(false); } });
  const stopJobMut = useToastMutation({ mutationFn: api.adminStopTranslationJob, successMessage: '已停止翻译，保留全部已译断点', onSuccess: (job) => invalidateBook(job.book_id) });

  const uploading = uploadMut.isPending;
  const uploadFiles = (fileList: FileList | null) => {
    if (!fileList?.length) return;
    const epubs = Array.from(fileList).filter((f) => f.name.toLowerCase().endsWith('.epub'));
    if (!epubs.length) return pushToast('仅支持上传标准 .epub 文件', 'error');
    uploadMut.mutate(epubs);
  };
  const fileInput = <input ref={fileInputRef} type="file" accept=".epub" multiple className="hidden" onChange={(e) => { uploadFiles(e.target.files); e.target.value = ''; }} />;
  const dropHandlers = {
    onDragOver: (e: React.DragEvent) => { e.preventDefault(); setDragOver(true); },
    onDragLeave: (e: React.DragEvent) => { if (e.currentTarget === e.target) setDragOver(false); },
    onDrop: (e: React.DragEvent) => { e.preventDefault(); setDragOver(false); uploadFiles(e.dataTransfer.files); },
  };
  const uploadBtn = (cls: string, iconCls: string) => (
    <button type="button" disabled={uploading} aria-label="导入 EPUB 书籍" title="导入 EPUB 书籍" onClick={() => fileInputRef.current?.click()} className={`inline-flex shrink-0 items-center justify-center rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:border-[var(--accent)] hover:text-[var(--accent)] disabled:opacity-50 ${cls}`}>
      {uploading ? <Loader2 className={`${iconCls} animate-spin text-[var(--accent)]`} /> : <Upload className={iconCls} />}
    </button>
  );

  if (!books.length) {
    return (
      <div {...dropHandlers} className="flex h-full flex-col items-center justify-center p-4 text-center sm:p-8">
        {fileInput}
        <div className={`w-full max-w-[460px] rounded-2xl border-2 border-dashed p-6 transition sm:p-10 ${dragOver ? 'border-[var(--accent)] bg-[var(--accent-soft)]/40' : 'border-[var(--border-strong)] bg-[var(--bg-surface)]'}`}>
          <Upload className="mx-auto h-8 w-8 text-[var(--accent)]" />
          <h2 className="font-editorial mt-3 text-[20px] font-semibold">导入第一本 EPUB 电子书</h2>
          <p className="mt-1.5 text-[13px] leading-relaxed text-[var(--ink-secondary)]">拖拽 `.epub` 文件至此，或点击下方按钮选择文件。原书文件 100% 不可变只读，译文按章共享缓存。</p>
          <button type="button" disabled={uploading} onClick={() => fileInputRef.current?.click()} className="lecto-btn-primary mt-5 gap-2 px-4 py-2 text-[13px]">{uploading ? <Loader2 className="h-4 w-4 animate-spin" /> : <Upload className="h-4 w-4" />} {uploading ? '正在解析并入库…' : '选择 EPUB 文件'}</button>
        </div>
      </div>
    );
  }

  const effectiveSelected = (stMatches ? st.selected : null) ?? bodyChapters.filter((c) => c.status !== 'completed').map((c) => c.spine_href);
  const selectedBody = bodyChapters.filter((c) => effectiveSelected.includes(c.spine_href));
  const selectedPending = selectedBody.reduce((s, c) => s + Math.max(0, c.total_blocks - c.completed_blocks), 0);
  const selectedDone = selectedBody.reduce((s, c) => s + c.completed_blocks, 0);
  const totalPct = pctOf(workbench?.completed_blocks ?? 0, workbench?.total_blocks ?? 0);
  const firstFailed = bodyChapters.find((c) => c.failed_blocks > 0) ?? null;
  const q = bookSearch.trim().toLowerCase();
  const filteredBooks = books.filter((b) => !q || b.title.toLowerCase().includes(q) || b.authors.toLowerCase().includes(q));
  const inspected = bodyChapters.find((c) => c.spine_href === hoveredSegHref) ?? focusedChapter;

  const focusChapter = (href: string) => { patchSt({ href, surface: 'manuscript' }); setMobileNavOpen(false); };
  const toggleMenu = (m: 'books' | 'overflow') => setOpenMenu((cur) => (cur === m ? null : m));
  const toggleChapter = (href: string) => patchSt({ selected: effectiveSelected.includes(href) ? effectiveSelected.filter((h) => h !== href) : [...effectiveSelected, href] });
  const applyPreset = (preset: 'trial1' | 'untranslated' | 'allBody') => {
    const untranslated = bodyChapters.filter((c) => c.status !== 'completed');
    const trial = untranslated[0] ?? bodyChapters[0];
    patchSt({ selected: (preset === 'trial1' ? (trial ? [trial] : []) : preset === 'untranslated' ? untranslated : bodyChapters).map((c) => c.spine_href) });
  };
  const launchSelected = (overrideHrefs?: string[], forceOverride?: boolean) => {
    if (!activeBookId || !workbench) return;
    if (!aiReady) { pushToast('请先在「全局 AI」配置模型接口', 'error'); onOpenAiTab(); return; }
    if (workbench.same_language && !allowSameLang) {
      pushToast(`检测到本书为${workbench.detected_language_label}，与目标语种相同；如需强翻请先在「定调与术语」中勾选允许同语种翻译`, 'error');
      patchSt({ surface: 'brief' });
      return;
    }
    const targets = overrideHrefs ?? selectedBody.map((c) => c.spine_href);
    if (!targets.length) return;
    const metas = bodyChapters.filter((c) => targets.includes(c.spine_href));
    startChaptersMut.mutate({ book_id: activeBookId, target_chapters: targets, allow_same_language: allowSameLang, force_retranslate: forceOverride ?? (metas.length > 0 && metas.every((c) => c.status === 'completed')) });
  };

  const startLabel = selectedBody.length > 0 && selectedBody.every((c) => c.status === 'completed') ? `重翻已选 ${selectedBody.length} 章`
    : workbench?.status === 'paused' && selectedPending > 0 ? `继续翻译（余 ${selectedPending} 段）`
    : selectedPending > 0 && selectedDone > 0 ? `补翻缺失 ${selectedPending} 段（${selectedBody.length} 章）`
    : `翻译已选 ${selectedBody.length} 章`;
  const statusLabel = workbench?.status === 'paused' ? workbench.active_job?.pause_reason || '已停止' : STATUS_TEXT[workbench?.status ?? ''] ?? '待启动';

  return (
    <div {...dropHandlers} className="relative flex h-full overflow-hidden bg-[var(--bg-canvas)]">
      {fileInput}
      {dragOver && (
        <div className="pointer-events-none absolute inset-0 z-50 flex items-center justify-center bg-[var(--bg-canvas)]/85 backdrop-blur-xs">
          <div className="rounded-xl border-2 border-dashed border-[var(--accent)] bg-[var(--bg-surface)] px-8 py-6 text-center shadow-lg"><Upload className="mx-auto h-7 w-7 text-[var(--accent)]" /><div className="mt-2 text-[14px] font-semibold">松开鼠标导入 EPUB 书籍</div></div>
        </div>
      )}

      <ResponsiveAside open={mobileNavOpen} onClose={() => setMobileNavOpen(false)} ariaLabel="书籍与章节列表" mobileClassName="flex w-[300px] max-w-[88vw] bg-[var(--bg-sidebar)] pl-[env(safe-area-inset-left)] pt-[env(safe-area-inset-top)]" desktopClassName="flex-col lg:flex lg:w-[262px] lg:bg-[var(--bg-sidebar)]/55 lg:pl-0 lg:pt-0">
        <div className="flex items-center justify-between border-b border-[var(--border-hairline)] px-3 py-2 lg:hidden">
          <span className="text-[12.5px] font-semibold">书目与章节</span>
          <button type="button" aria-label="关闭书目与章节抽屉" onClick={() => setMobileNavOpen(false)} className="lecto-icon-btn hover:bg-[var(--bg-hover)]"><X className="h-4 w-4" /></button>
        </div>

        <div data-menu-root className="relative flex items-center gap-1.5 border-b border-[var(--border-hairline)] px-2.5 py-2">
          <button type="button" onClick={() => toggleMenu('books')} className="flex min-w-0 flex-1 items-center gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2 py-1.5 text-left hover:border-[var(--border-strong)]">
            {activeBook && <BookCover book={activeBook} className="h-[30px] w-[21px] shrink-0 rounded-[2px] shadow-xs" />}
            <div className="min-w-0 flex-1">
              <div className="truncate text-[12.5px] font-semibold leading-tight">{activeBook?.title}</div>
              <div className="mt-0.5 font-mono text-[10px] tabular-nums text-[var(--ink-muted)]">{workbench ? `${workbench.completed_chapters}/${workbench.total_body_chapters}章 · ${totalPct}%` : '加载中…'}</div>
            </div>
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-[var(--ink-muted)]" />
          </button>
          {uploadBtn('h-[42px] w-[32px]', 'h-3.5 w-3.5')}
          {openMenu === 'books' && (
            <div className="absolute inset-x-2.5 top-[54px] z-30 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] py-1.5 shadow-xl">
              <div className="px-2 pb-1.5"><SearchInput value={bookSearch} onChange={setBookSearch} placeholder={`筛选 ${books.length} 本书…`} className="h-9 pr-2 sm:h-7 sm:text-[11.5px]" /></div>
              <div className="max-h-[300px] divide-y divide-[var(--border-hairline)]/60 overflow-y-auto">
                {filteredBooks.map((b) => {
                  const job = b.active_translation_job;
                  return (
                    <button key={b.id} type="button" onClick={() => switchBook(b.id)} className={`flex w-full items-center gap-2 px-2.5 py-2 text-left transition ${b.id === activeBookId ? 'bg-[var(--accent-soft)]/50' : 'hover:bg-[var(--bg-subtle)]/60'}`}>
                      <BookCover book={b} className="h-[28px] w-[20px] shrink-0 rounded-[2px] shadow-xs" />
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-[12px] font-medium">{b.title}</div>
                        <div className="font-mono text-[10px] tabular-nums text-[var(--ink-muted)]">{job?.status === 'running' ? <span className="text-[var(--accent)]">翻译中…</span> : `已缓存 ${b.cached_chapters_count ?? 0} 章`}</div>
                      </div>
                      {job && job.failed_blocks_count > 0 && <span className="rounded bg-[var(--danger-soft)] px-1 font-mono text-[9.5px] font-semibold text-[var(--danger)]">!{job.failed_blocks_count}</span>}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>

        {importedCount > 0 && (
          <div className="flex items-center justify-between gap-1.5 border-b border-[var(--border-hairline)] bg-[var(--success-soft)]/70 px-2.5 py-1 text-[11px] text-[var(--success)]">
            <span className="truncate">已导入 {importedCount} 本书</span>
            <button type="button" onClick={() => setImportedCount(0)} className="rounded p-0.5 hover:bg-black/5"><X className="h-3 w-3" /></button>
          </div>
        )}

        <div className="border-b border-[var(--border-hairline)] px-2.5 py-2">
          <button type="button" onClick={() => { patchSt({ surface: surface === 'brief' ? 'manuscript' : 'brief' }); setMobileNavOpen(false); }} className={`w-full rounded-md border px-2.5 py-1.5 text-left transition ${surface === 'brief' ? 'border-[var(--accent)] bg-[var(--accent-soft)]/50' : 'border-[var(--border-hairline)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]'}`}>
            <div className="flex items-center justify-between text-[11.5px]"><span className="inline-flex items-center gap-1 font-medium"><SlidersHorizontal className="h-3 w-3 text-[var(--accent)]" /> 定调与术语</span><span className="text-[10.5px] text-[var(--accent)]">{surface === 'brief' ? '回书稿' : '编辑'}</span></div>
            <div className="mt-1 flex items-center justify-between font-mono text-[10px] tabular-nums text-[var(--ink-muted)]"><span className="truncate">{workbench?.detected_language_label || activeBook?.language || '—'} → {workbench?.target_lang || 'zh-CN'}</span><span>术语 {workbench?.glossary_count ?? 0}</span></div>
          </button>
        </div>

        <div className="flex items-center justify-between px-2.5 py-1.5 font-mono text-[10.5px] tabular-nums text-[var(--ink-muted)]">
          <span>目录 {selectedBody.length}/{bodyChapters.length}</span>
          <div className="flex items-center gap-1.5 font-sans">
            {([['trial1', '试翻1章'], ['untranslated', '未译'], ['allBody', '全选']] as const).map(([p, label], i) => (
              <span key={p} className="inline-flex items-center gap-1.5">{i > 0 && <span>·</span>}<button type="button" onClick={() => applyPreset(p)} className="hover:text-[var(--accent)]">{label}</button></span>
            ))}
          </div>
        </div>

        <div className="flex-1 divide-y divide-[var(--border-hairline)]/45 overflow-y-auto px-1 pb-4">
          {wbLoading && !workbench ? (
            <div className="flex items-center justify-center gap-1.5 py-8 text-[12px] text-[var(--ink-muted)]"><Loader2 className="h-3.5 w-3.5 animate-spin" /> 正在分析章节…</div>
          ) : (
            (workbench?.chapters ?? []).map((ch) => {
              const isFocused = focusedChapter?.spine_href === ch.spine_href && surface === 'manuscript';
              const pct = pctOf(ch.completed_blocks, ch.total_blocks);
              return (
                <div key={ch.spine_href} className={`flex items-center gap-2 rounded px-1.5 py-2.5 transition lg:gap-1.5 lg:py-1.5 ${isFocused ? 'bg-[var(--bg-surface)] shadow-[inset_2px_0_0_var(--accent)]' : 'hover:bg-[var(--bg-hover)]/45'}`}>
                  <input type="checkbox" disabled={ch.auto_skip} checked={!ch.auto_skip && effectiveSelected.includes(ch.spine_href)} onChange={() => toggleChapter(ch.spine_href)} className="h-4 w-4 shrink-0 cursor-pointer accent-[var(--accent)] disabled:opacity-20 lg:h-3 lg:w-3" />
                  <button type="button" onClick={() => focusChapter(ch.spine_href)} className="flex min-w-0 flex-1 items-center justify-between gap-1 text-left">
                    <span className="flex min-w-0 items-center gap-1">
                      {!ch.auto_skip && <span className={`w-[22px] shrink-0 font-mono text-[10px] ${isFocused ? 'font-semibold text-[var(--accent)]' : 'text-[var(--ink-muted)]'}`}>C{bodyIdx.get(ch.spine_href)}</span>}
                      <span title={ch.title} className={`truncate text-[12px] leading-tight ${ch.auto_skip ? 'text-[var(--ink-muted)]' : isFocused ? 'font-semibold' : ''}`}>{ch.auto_skip ? ch.title : stripPrefix(ch.title)}</span>
                    </span>
                    <span className="flex shrink-0 items-center gap-1 font-mono text-[10px] tabular-nums">
                      {ch.auto_skip ? <span className="max-w-[60px] truncate text-[var(--ink-muted)]">{ch.skip_reason || '跳过'}</span> : (
                        <>
                          {ch.failed_blocks > 0 && <span className="rounded bg-[var(--danger-soft)] px-1 text-[9px] font-semibold text-[var(--danger)]">!{ch.failed_blocks}</span>}
                          <span className="text-[9.5px] text-[var(--ink-muted)]">{ch.completed_blocks}/{ch.total_blocks}</span>
                          <span className={`w-[28px] text-right ${chTone(ch, pct)}`}>{pct}%</span>
                        </>
                      )}
                    </span>
                  </button>
                </div>
              );
            })
          )}
        </div>

        <div className="border-t border-[var(--border-hairline)] bg-[var(--bg-sidebar)] px-2.5 pb-[calc(env(safe-area-inset-bottom)+10px)] pt-2.5 lg:pb-2.5">
          {!aiReady ? (
            <button type="button" onClick={() => { setMobileNavOpen(false); onOpenAiTab(); }} className="flex h-10 w-full items-center justify-center gap-1.5 rounded-md border border-[var(--accent)]/40 bg-[var(--accent-soft)] text-[12px] font-medium text-[var(--accent)] lg:h-8"><Sparkles className="h-3.5 w-3.5" /> 先配置全局 AI 接口</button>
          ) : workbench?.status === 'running' ? (
            <button type="button" disabled={stopJobMut.isPending} onClick={() => stopJobMut.mutate(workbench.book_id)} className="lecto-btn h-10 w-full border-[var(--border-strong)] text-[12px] lg:h-8"><Square className="h-3 w-3 fill-current" /> 停止翻译</button>
          ) : (
            <button type="button" disabled={!selectedBody.length || startChaptersMut.isPending} onClick={() => launchSelected()} className="lecto-btn-primary h-10 w-full text-[12px] disabled:opacity-40 lg:h-8">{startChaptersMut.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />} {startLabel}</button>
          )}
        </div>
      </ResponsiveAside>

      <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-[var(--bg-surface)]">
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)]/70 px-3 py-2 lg:hidden">
          <button type="button" aria-label="打开书目与章节抽屉" onClick={() => setMobileNavOpen(true)} className="flex min-w-0 flex-1 items-center gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-left">
            <Menu className="h-4 w-4 shrink-0 text-[var(--ink-secondary)]" />
            {activeBook && <BookCover book={activeBook} compact className="h-[26px] w-[18px] shrink-0 rounded-[2px] shadow-xs" />}
            <span className="min-w-0 flex-1 truncate text-[12.5px] font-semibold">{activeBook?.title}</span>
            <span className="shrink-0 text-[11px] text-[var(--ink-muted)]">选书/目录</span>
          </button>
          {uploadBtn('h-9 w-9', 'h-4 w-4')}
        </div>

        <div className="shrink-0 border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 py-2 sm:px-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex min-w-0 flex-wrap items-center gap-2 font-mono text-[11.5px] tabular-nums">
              <span className={`rounded-full px-2 py-0.5 text-[11px] font-semibold ${workbench?.status === 'ready' ? 'bg-[var(--success-soft)] text-[var(--success)]' : 'bg-[var(--accent-soft)] text-[var(--accent)]'}`}>{totalPct}%</span>
              <span className="font-semibold text-[var(--ink-primary)]">{workbench ? `${workbench.completed_blocks}/${workbench.total_blocks} 段` : '—'}</span>
              <span className="text-[var(--ink-secondary)]">· {workbench ? `${workbench.completed_chapters}/${workbench.total_body_chapters} 章` : '—'}</span>
              <span className={workbench?.status === 'running' ? 'font-medium text-[var(--accent)]' : workbench?.status === 'paused' ? 'text-[var(--danger)]' : 'text-[var(--ink-muted)]'}>· {statusLabel}</span>
              {workbench && <span className="hidden text-[10.5px] text-[var(--ink-muted)] xl:inline">· {fmtTokens((workbench.active_job?.actual_input_tokens ?? 0) + (workbench.active_job?.actual_output_tokens ?? 0))}/{fmtTokens(workbench.estimated_tokens)} tok{workbench.translate_model ? ` · ${workbench.translate_model}` : ''}</span>}
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              {workbench && workbench.failed_blocks_count > 0 && firstFailed && (
                <button type="button" onClick={() => focusChapter(firstFailed.spine_href)} className="inline-flex items-center gap-1 rounded-full bg-[var(--danger-soft)] px-2 py-0.5 font-mono text-[11px] font-semibold text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white"><AlertTriangle className="h-3 w-3" /> {workbench.failed_blocks_count} 异常</button>
              )}
              {activeBook && (
                <>
                  <button type="button" onClick={() => navigate({ to: '/read/$bookId', params: { bookId: activeBook.id } })} className="lecto-btn h-7 gap-1 whitespace-nowrap rounded px-2 py-0.5 text-[11.5px] font-normal text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] sm:h-auto"><BookOpen className="h-3 w-3" /> <span className="hidden sm:inline">去前台</span>阅读</button>
                  <div data-menu-root className="relative">
                    <button type="button" title="书籍管理" aria-label="书籍管理" onClick={() => toggleMenu('overflow')} className="inline-flex h-7 w-7 items-center justify-center rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] sm:h-6 sm:w-6"><MoreHorizontal className="h-3.5 w-3.5" /></button>
                    {openMenu === 'overflow' && (
                      <div className="absolute right-0 top-7 z-30 w-[164px] rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] py-1 shadow-lg">
                        <button type="button" onClick={() => { setOpenMenu(null); onEditBook(activeBook.id); }} className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12px] hover:bg-[var(--bg-subtle)]"><Pencil className="h-3.5 w-3.5 text-[var(--ink-secondary)]" /> 编辑元数据 / 封面</button>
                        <button type="button" onClick={() => { setOpenMenu(null); onDeleteBook(activeBook); }} className="mt-1 flex w-full items-center gap-2 border-t border-[var(--border-hairline)] px-3 pt-2 pb-1.5 text-left text-[12px] text-[var(--danger)] hover:bg-[var(--danger-soft)]"><Trash2 className="h-3.5 w-3.5" /> 删除书籍</button>
                      </div>
                    )}
                  </div>
                </>
              )}
            </div>
          </div>

          {bodyChapters.length > 0 && (
            <div className="mt-2 border-t border-[var(--border-hairline)]/65 pt-2">
              <div className="no-scrollbar flex items-end gap-1 overflow-x-auto pb-0.5" onMouseLeave={() => setHoveredSegHref(null)}>
                {bodyChapters.map((ch, idx) => {
                  const pct = pctOf(ch.completed_blocks, ch.total_blocks);
                  const total = Math.max(1, ch.total_blocks);
                  const isFocused = focusedChapter?.spine_href === ch.spine_href && surface === 'manuscript';
                  return (
                    <button key={ch.spine_href} type="button" style={{ flexGrow: total, flexBasis: 0 }} onMouseEnter={() => setHoveredSegHref(ch.spine_href)} onClick={() => focusChapter(ch.spine_href)} className={`flex min-w-[42px] flex-col rounded-[3px] px-1 py-1.5 text-left transition sm:min-w-[32px] sm:py-1 ${isFocused ? 'bg-[var(--bg-surface)] shadow-xs ring-1 ring-[var(--accent)]/55' : hoveredSegHref === ch.spine_href ? 'bg-[var(--bg-surface)]/80 ring-1 ring-[var(--border-strong)]' : 'hover:bg-[var(--bg-surface)]/60'}`}>
                      <div className="mb-1 flex items-center justify-between gap-0.5 font-mono text-[9.5px] leading-none tabular-nums">
                        <span className={isFocused ? 'font-semibold text-[var(--accent)]' : 'text-[var(--ink-muted)]'}>C{idx + 1}</span>
                        <span className={chTone(ch, pct)}>{ch.failed_blocks > 0 ? `!${ch.failed_blocks}` : `${pct}%`}</span>
                      </div>
                      <div className="flex h-2 w-full overflow-hidden rounded-[2px] bg-[var(--border-hairline)]/85">
                        {ch.completed_blocks > 0 && <span className="h-full transition-all duration-300" style={{ width: `${(ch.completed_blocks / total) * 100}%`, background: ch.status === 'completed' && !ch.failed_blocks ? 'var(--success)' : 'var(--accent)' }} />}
                        {ch.failed_blocks > 0 && <span className="h-full transition-all duration-300" style={{ width: `${Math.max((ch.failed_blocks / total) * 100, 6)}%`, background: 'var(--danger)' }} />}
                      </div>
                    </button>
                  );
                })}
              </div>
              {inspected && !inspected.auto_skip && (
                <div className="mt-1 truncate font-mono text-[10px] tabular-nums text-[var(--ink-secondary)]">
                  <strong className="text-[var(--ink-primary)]">C{bodyIdx.get(inspected.spine_href)} · {stripPrefix(inspected.title)}</strong> · 覆盖 {inspected.completed_blocks}/{inspected.total_blocks} 段（{pctOf(inspected.completed_blocks, inspected.total_blocks)}%）{inspected.failed_blocks > 0 ? ` · 含 ${inspected.failed_blocks} 处异常` : ''}{inspected.status === 'running' ? ' · 正在翻译本章' : ''}
                </div>
              )}
            </div>
          )}
        </div>

        <div className="flex-1 overflow-y-auto">
          {wbError ? (
            <div className="p-8 text-center text-[13px] text-[var(--danger)]">加载书籍翻译工作台失败：{(wbError as Error).message}</div>
          ) : surface === 'brief' && workbench ? (
            <BriefAndGlossarySurface workbench={workbench} aiReady={aiReady} allowSameLang={allowSameLang} onAllowSameLangChange={(v) => patchSt({ allowSameLang: v })} onOpenAiTab={onOpenAiTab} onBack={() => patchSt({ surface: 'manuscript' })} onTrial={() => bodyChapters[0] && launchSelected([bodyChapters[0].spine_href], false)} />
          ) : workbench && focusedChapter ? (
            <ManuscriptProofSurface key={`${workbench.book_id}:${focusedChapter.spine_href}`} workbench={workbench} chapter={focusedChapter} proof={proof ?? null} onTranslate={() => launchSelected([focusedChapter.spine_href], false)} onOpenBrief={() => patchSt({ surface: 'brief' })} />
          ) : (
            <div className="flex h-full items-center justify-center p-10 text-[13px] text-[var(--ink-muted)]"><Loader2 className="mr-2 h-4 w-4 animate-spin" /> 正在加载翻译工作台…</div>
          )}
        </div>
      </main>
    </div>
  );
}

function ManuscriptProofSurface({ workbench, chapter, proof, onTranslate, onOpenBrief }: {
  workbench: AdminBookWorkbenchDto; chapter: AdminWorkbenchChapterDto; proof: AdminChapterProofDto | null;
  onTranslate: () => void; onOpenBrief: () => void;
}) {
  const pushToast = useUiStore((s) => s.pushToast);
  const firstFailedRef = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState<'facing' | 'interleaved'>('facing');
  const [showPendingTail, setShowPendingTail] = useState(false);

  const retryMut = useToastMutation({
    mutationFn: (blockIndex: number) => api.adminRetryChapterBlock(workbench.book_id, { spine_href: chapter.spine_href, block_index: blockIndex }),
    invalidate: [['admin-book-workbench', workbench.book_id], ['admin-chapter-proof', workbench.book_id], ['books']],
    onSuccess: (res, idx) => pushToast(res.status === 'translated' ? `已带上下文重翻第 ${idx + 1} 段` : res.error_reason || '重试仍未成功', res.status === 'translated' ? 'success' : 'error'),
  });

  if (chapter.auto_skip) return <div className="flex h-full items-center justify-center p-10 text-center text-[13px] text-[var(--ink-muted)]">当前为非正文页（{chapter.skip_reason || '已自动跳过'}），请在左侧目录或顶部覆盖条选择正文章节。</div>;

  const paragraphs = proof?.paragraphs ?? [];
  const { total_blocks: totalCount, completed_blocks: doneCount, failed_blocks: failedCount } = chapter;
  const isRunning = chapter.status === 'running';
  const pendingCount = Math.max(0, totalCount - doneCount - failedCount);
  const firstFailedIdx = paragraphs.find((p) => p.status === 'failed')?.block_index ?? -1;
  const hasVisible = isRunning || paragraphs.some((p) => p.status !== 'pending');
  const facing = layout === 'facing';

  return (
    <div className={`mx-auto w-full px-3.5 pb-[calc(env(safe-area-inset-bottom)+56px)] pt-4 sm:px-5 sm:pb-20 ${facing ? 'max-w-[1200px]' : 'max-w-[840px]'}`}>
      <header className="flex flex-wrap items-center justify-between gap-2.5 border-b border-[var(--border-hairline)] pb-3">
        <div className="flex min-w-0 flex-wrap items-baseline gap-2.5">
          <h2 className="font-editorial text-[19px] font-semibold leading-snug">{chapter.title}</h2>
          <span className="font-mono text-[11px] tabular-nums text-[var(--ink-muted)]">{doneCount}/{totalCount} 段 · {pctOf(doneCount, totalCount)}%</span>
          {failedCount > 0 && <button type="button" onClick={() => firstFailedRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' })} className="inline-flex items-center gap-1 rounded bg-[var(--danger-soft)] px-1.5 py-0.5 font-mono text-[10.5px] font-semibold text-[var(--danger)]"><AlertTriangle className="h-2.5 w-2.5" /> {failedCount} 处异常 · 定位</button>}
        </div>
        <div className="flex items-center gap-1.5 text-[11px]">
          {pendingCount > 0 && workbench.status !== 'running' && <button type="button" onClick={onTranslate} className="lecto-btn-primary gap-1 rounded px-2 py-0.5 text-[11px]"><Play className="h-2.5 w-2.5" /> {doneCount > 0 ? `补翻本章 ${pendingCount} 段` : '翻译本章'}</button>}
          <button type="button" onClick={() => setLayout((l) => (l === 'facing' ? 'interleaved' : 'facing'))} className="lecto-btn hidden gap-1 rounded px-2 py-0.5 text-[11px] font-normal text-[var(--ink-secondary)] md:inline-flex">{facing ? <><Columns2 className="h-3 w-3" /> 对开书页</> : <><Rows2 className="h-3 w-3" /> 段间双语</>}</button>
        </div>
      </header>

      {!proof ? (
        <div className="flex items-center justify-center gap-2 py-16 text-[13px] text-[var(--ink-muted)]"><Loader2 className="h-4 w-4 animate-spin" /> 正在读取本章书稿…</div>
      ) : !hasVisible ? (
        <div className="py-14 text-center">
          <p className="font-editorial text-[16px] text-[var(--ink-secondary)]">本章尚待翻译（共 {totalCount} 段）</p>
          <p className="mt-1.5 text-[12.5px] text-[var(--ink-muted)]">可先在定调与术语中确认专名，再试翻本章进行双语抽检。</p>
          <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
            <button type="button" onClick={onOpenBrief} className="lecto-btn font-normal"><Sparkles className="h-3.5 w-3.5 text-[var(--accent)]" /> 先设定调与术语</button>
            <button type="button" onClick={onTranslate} className="lecto-btn-primary"><Play className="h-3.5 w-3.5" /> 试翻本章</button>
          </div>
        </div>
      ) : (
        <article className="mt-4 divide-y divide-[var(--border-hairline)]/45">
          {paragraphs.map((p) => {
            if (p.status === 'pending') return null;
            const failed = p.status === 'failed';
            const isRetrying = retryMut.isPending && retryMut.variables === p.block_index;
            return (
              <div key={p.block_index} ref={p.block_index === firstFailedIdx ? firstFailedRef : undefined} className={failed ? 'my-2 rounded-r-md border-l-2 border-[var(--danger)] bg-[var(--danger-soft)]/55 px-3.5 py-2.5' : 'group py-2.5'}>
                <div className={facing ? 'grid grid-cols-1 gap-1.5 md:grid-cols-[24px_1fr_1fr] md:gap-5' : 'space-y-1.5'}>
                  {facing && <span className={`pt-0.5 font-mono text-[10px] tabular-nums ${failed ? 'font-semibold text-[var(--danger)]' : 'hidden select-none text-[var(--ink-muted)]/55 md:inline'}`}>¶{p.block_index + 1}</span>}
                  <p className={`font-editorial m-0 text-[13.5px] leading-[1.64] ${facing && !failed ? 'md:border-r md:border-[var(--border-hairline)]/60 md:pr-5' : ''}`}>{p.source}</p>
                  {failed ? (
                    <div className="flex flex-col justify-between gap-2">
                      <div className="flex items-start gap-1.5 text-[12px] text-[var(--danger)]"><AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" /><span>{p.error_reason || '段落翻译异常'}</span></div>
                      <button type="button" disabled={isRetrying} onClick={() => retryMut.mutate(p.block_index)} className="inline-flex w-fit items-center gap-1.5 rounded border border-[var(--danger)]/40 bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] font-medium text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:opacity-60"><RotateCcw className={`h-3 w-3 ${isRetrying ? 'animate-spin' : ''}`} /> {isRetrying ? '正携前后文重试…' : '带上下文重试此段'}</button>
                    </div>
                  ) : (
                    <div className="relative">
                      <p className={`m-0 text-[13.5px] leading-[1.68] ${facing ? 'text-[var(--ink-primary)]' : 'text-[var(--ink-secondary)]'}`}>{p.translated}</p>
                      <button type="button" disabled={isRetrying} onClick={() => retryMut.mutate(p.block_index)} title="带前后文重翻此段" className="pointer-events-none absolute -right-1 -top-1 rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)]/95 px-1.5 py-0.5 text-[10px] text-[var(--ink-muted)] opacity-0 shadow-xs transition hover:border-[var(--accent)] hover:text-[var(--accent)] group-hover:pointer-events-auto group-hover:opacity-100 disabled:opacity-70 [@media(hover:none)]:pointer-events-auto [@media(hover:none)]:static [@media(hover:none)]:mt-1.5 [@media(hover:none)]:inline-flex [@media(hover:none)]:px-2 [@media(hover:none)]:py-1 [@media(hover:none)]:text-[11px] [@media(hover:none)]:opacity-85">{isRetrying ? '重翻中…' : '重翻'}</button>
                    </div>
                  )}
                </div>
              </div>
            );
          })}
          {isRunning && pendingCount > 0 && (
            <div className="mt-3 rounded-md border border-[var(--accent)]/30 bg-[var(--accent-soft)]/30 px-3.5 py-2.5">
              <span className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-[var(--accent)]"><span className="lecto-pulse-dot !h-1.5 !w-1.5" /> 正在翻译本章（已完成 {doneCount}/{totalCount} 段，余 {pendingCount} 段）</span>
            </div>
          )}
          {pendingCount > 0 && !isRunning && (
            <div className="mt-4 rounded-lg border border-dashed border-[var(--border-strong)] bg-[var(--bg-canvas)]/70 px-4 py-3">
              <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                <span className="text-[var(--ink-secondary)]">本章余下 <strong>{pendingCount}</strong> 段尚未翻译</span>
                <div className="flex items-center gap-2">
                  <button type="button" onClick={() => setShowPendingTail((v) => !v)} className="text-[11.5px] text-[var(--ink-muted)] hover:text-[var(--ink-primary)]">{showPendingTail ? '收起未译原文' : '预览未译原文'}</button>
                  {workbench.status !== 'running' && <button type="button" onClick={onTranslate} className="lecto-btn-primary gap-1 px-2.5 py-1 text-[11.5px]"><Play className="h-3 w-3" /> 续翻本章余文</button>}
                </div>
              </div>
              {showPendingTail && <div className="mt-3 space-y-2.5 border-t border-[var(--border-hairline)] pt-3">{paragraphs.filter((p) => p.status === 'pending').slice(0, 12).map((p) => <p key={p.block_index} className="font-editorial m-0 text-[13px] leading-[1.62] text-[var(--ink-muted)]">{p.source}</p>)}</div>}
            </div>
          )}
        </article>
      )}
    </div>
  );
}

function BriefAndGlossarySurface({ workbench, aiReady, allowSameLang, onAllowSameLangChange, onOpenAiTab, onBack, onTrial }: {
  workbench: AdminBookWorkbenchDto; aiReady: boolean; allowSameLang: boolean;
  onAllowSameLangChange: (v: boolean) => void; onOpenAiTab: () => void; onBack: () => void; onTrial: () => void;
}) {
  const [briefDraft, setBriefDraft] = useState(workbench.description || '');
  useEffect(() => { setBriefDraft(workbench.description || ''); }, [workbench.book_id, workbench.description]);
  const saveBriefMut = useToastMutation({ mutationFn: () => api.adminUpdateBook(workbench.book_id, { description: briefDraft }), invalidate: [['admin-book-workbench', workbench.book_id], ['books']], successMessage: '已保存本书语境定调' });

  return (
    <div className="mx-auto max-w-[980px] px-3.5 pb-[calc(env(safe-area-inset-bottom)+56px)] pt-5 sm:px-5 sm:pb-20">
      <div className="mb-5 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-hairline)] pb-3">
        <div><h2 className="font-editorial text-[19px] font-semibold">本书定调与术语表</h2><p className="text-[12px] text-[var(--ink-muted)]">本书简介与术语表会随每批请求自动注入，不影响已有译文。</p></div>
        <button type="button" onClick={onBack} className="lecto-btn py-1 text-[12px] font-normal text-[var(--ink-secondary)]">回到双语书稿</button>
      </div>
      <div className="grid grid-cols-1 gap-7 lg:grid-cols-[1fr_1.2fr]">
        <section className="space-y-4">
          <div><h3 className="text-[13px] font-semibold">本书语境定调</h3><p className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">保存至书籍简介字段，每批翻译自动携带书名、章名与前 300 字定调说明。</p></div>
          <div className="flex flex-wrap gap-1.5">{BRIEF_TEMPLATES.map(([label, text]) => <button key={label} type="button" onClick={() => setBriefDraft(text)} className="rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-0.5 text-[11.5px] text-[var(--ink-secondary)] hover:border-[var(--accent)] hover:text-[var(--accent)]">+ {label}</button>)}</div>
          <textarea value={briefDraft} onChange={(e) => setBriefDraft(e.target.value)} rows={4} placeholder="简述本书题材、时代背景、人称敬称或文风要求…" className="lecto-input resize-none leading-[1.6] sm:text-[12.5px]" />
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" disabled={saveBriefMut.isPending} onClick={() => saveBriefMut.mutate()} className="lecto-btn border-[var(--border-strong)] text-[12px]">{saveBriefMut.isPending && <Loader2 className="h-3 w-3 animate-spin" />} 保存本书定调</button>
            {workbench.status === 'untranslated' && <button type="button" onClick={onTrial} className="lecto-btn-primary text-[12px]"><Play className="h-3 w-3" /> 试翻第 1 章抽检</button>}
          </div>
          {workbench.same_language && (
            <label className="flex cursor-pointer items-start gap-2 rounded-md border border-[var(--danger)]/35 bg-[var(--danger-soft)]/50 p-3 text-[12px] text-[var(--danger)]">
              <input type="checkbox" checked={allowSameLang} onChange={(e) => onAllowSameLangChange(e.target.checked)} className="mt-0.5 h-3.5 w-3.5 shrink-0" />
              <span>检测到本书正文为 <strong>{workbench.detected_language_label}</strong>，与目标语种（{workbench.target_lang}）一致。勾选以允许强行翻译。</span>
            </label>
          )}
          <div className="space-y-2 border-t border-[var(--border-hairline)] pt-3 text-[12px]">
            <div className="flex flex-wrap items-center justify-between gap-1.5"><span className="font-medium text-[var(--ink-secondary)]">翻译策略：≤{workbench.batch_size} 段/批 · 前5滑窗 + 后2预览</span><button type="button" onClick={onOpenAiTab} className="shrink-0 text-[11.5px] text-[var(--accent)] hover:underline">全局 AI 设置 →</button></div>
            {workbench.system_prompt && <div className="rounded-md bg-[var(--bg-sidebar)]/65 px-2.5 py-2 text-[11.5px] text-[var(--ink-secondary)]"><span className="font-medium text-[var(--ink-primary)]">全局提示词：</span>{workbench.system_prompt}</div>}
          </div>
        </section>
        <section className="space-y-2.5">
          <div><h3 className="text-[13px] font-semibold">全书术语表</h3><p className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">添加的专有名词会在每批翻译时注入参考译名，保持全书一致。</p></div>
          <GlossaryEditor bookId={workbench.book_id} allowExtract aiConfigured={aiReady} />
        </section>
      </div>
    </div>
  );
}

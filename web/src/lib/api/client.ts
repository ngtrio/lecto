export type HighlightColor = 'yellow' | 'green' | 'blue' | 'pink' | 'purple';

export interface UserDto {
  id: string;
  username: string;
  display_name: string;
  role: string;
  is_active: boolean;
  created_at: string;
}

interface AuthStatusResponse {
  needs_setup: boolean;
  user?: UserDto | null;
}

export interface ReaderPrefs {
  theme: string;
  font: string;
  font_size: number;
  line_height: number;
  layout: string;
  margin: string;
  default_bilingual_mode: string;
  veil: boolean;
  spotlight: boolean;
  show_inline_notes: boolean;
  tr_scale: number;
  tr_opacity: number;
}

interface ReadingStateDto {
  status: string;
  anchor?: string | null;
  spine_href?: string | null;
  progression: number;
  total_progression: number;
  bilingual_mode: string;
}

export interface ManifestSpineItemDto {
  href: string;
  title: string;
  weight: number;
}

export interface BookManifestDto {
  toc: TocItem[];
  spine: ManifestSpineItemDto[];
  total_weight: number;
  print_page_total?: string | null;
}

export interface ChapterContentDto {
  spine_href: string;
  section_index: number;
  section_count: number;
  title: string;
  html: string;
  css?: string;
  blocks: { block_index: number; unit_count: number }[];
  footnotes: Record<string, string>;
  total_units: number;
  unit: '词' | '字';
  prev_href?: string | null;
  next_href?: string | null;
}

export interface TocItem {
  title: string;
  href: string;
  children?: TocItem[];
}

export interface ActiveTranslationJobSummary {
  status: string;
  total_chapters: number;
  completed_chapters: number;
  failed_blocks_count: number;
  pause_reason?: string | null;
  total_blocks?: number | null;
  completed_blocks?: number | null;
  current_chapter_href?: string | null;
  current_chapter_title?: string | null;
}

export interface BookSummaryDto {
  id: string;
  title: string;
  authors: string;
  language: string;
  file_size: number;
  cover_url?: string | null;
  chapter_count: number;
  cached_chapters_count: number;
  active_translation_job?: ActiveTranslationJobSummary | null;
  state: ReadingStateDto;
}

interface BookDetailDto extends BookSummaryDto {
  original_filename: string;
  description: string;
  publisher: string;
  isbn: string;
  cached_spine_hrefs: string[];
  highlights_count: number;
  glossary_count: number;
  toc: TocItem[];
}

interface BookListResponse {
  items: BookSummaryDto[];
  status_counts: { all: number; reading: number; unread: number; finished: number };
}

export interface HighlightDto {
  id: string;
  book_id: string;
  spine_href: string;
  chapter_title: string;
  anchor: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context: string;
  suffix_context: string;
  color: HighlightColor;
  note: string;
  created_at: string;
}

interface CreateHighlightRequest {
  spine_href: string;
  chapter_title?: string;
  anchor: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context?: string;
  suffix_context?: string;
  color?: HighlightColor;
  note?: string;
}

export interface TranslatedBlockDto { block_index: number; source_hash: string; translated_text: string; }

export interface AiConfigDto {
  configured: boolean;
  base_url: string;
  api_key_masked: string;
  has_api_key: boolean;
  translate_model: string;
  lookup_model?: string | null;
  target_lang: string;
  system_prompt?: string | null;
}

interface AiConfigPatch {
  base_url?: string;
  api_key?: string;
  clear_api_key?: boolean;
  translate_model?: string;
  lookup_model?: string;
  target_lang?: string;
  system_prompt?: string;
}

export interface TestAiConnectionResponse { ok: boolean; latency_ms: number; model: string; reply_preview: string; error?: string | null; }
export interface GlossaryTermDto { id: string; source_term: string; target_term: string; note: string; }

interface TranslationJobDto {
  book_id: string;
  status: string;
  total_chapters: number;
  completed_chapters: number;
  failed_blocks_count: number;
  actual_input_tokens: number;
  actual_output_tokens: number;
  pause_reason?: string | null;
}

interface CreateTranslationJobRequest {
  book_id: string;
  target_chapters?: string[];
  allow_same_language?: boolean;
  force_retranslate?: boolean;
}

export interface AdminWorkbenchChapterDto {
  spine_href: string;
  title: string;
  auto_skip: boolean;
  skip_reason?: string | null;
  status: 'completed' | 'running' | 'partial' | 'untranslated' | 'skip';
  total_blocks: number;
  completed_blocks: number;
  batching_blocks: number;
  failed_blocks: number;
}

export interface AdminBookWorkbenchDto {
  book_id: string;
  description: string;
  detected_language_label: string;
  same_language: boolean;
  target_lang: string;
  translate_model?: string | null;
  system_prompt?: string | null;
  batch_size: number;
  estimated_tokens: number;
  status: 'untranslated' | 'running' | 'paused' | 'partial' | 'ready';
  active_job?: TranslationJobDto | null;
  glossary_count: number;
  total_body_chapters: number;
  completed_chapters: number;
  total_blocks: number;
  completed_blocks: number;
  failed_blocks_count: number;
  actual_input_tokens: number;
  actual_output_tokens: number;
  chapters: AdminWorkbenchChapterDto[];
  proof?: AdminChapterProofDto | null;
}

interface AdminProofParagraphDto {
  block_index: number;
  source: string;
  translated?: string | null;
  status: 'translated' | 'batching' | 'pending' | 'failed';
  error_reason?: string | null;
}

export interface AdminChapterProofDto {
  spine_href: string;
  total_blocks: number;
  completed_blocks: number;
  batching_blocks: number;
  failed_blocks: number;
  paragraphs: AdminProofParagraphDto[];
}

class ApiError extends Error {
  constructor(public status: number, public code: string, message: string) {
    super(message);
  }
}

export async function fetchChecked(url: string, init?: RequestInit): Promise<Response> {
  const res = await fetch(url, { credentials: 'include', ...init });
  if (!res.ok) {
    let code = 'HTTP_ERROR';
    let message = `请求失败 (${res.status})`;
    try {
      const body = (await res.json()) as { error?: { code?: string; message?: string } };
      if (body?.error?.code) code = body.error.code;
      if (body?.error?.message) message = body.error.message;
    } catch { /* ignore non-JSON body */ }
    throw new ApiError(res.status, code, message);
  }
  return res;
}

const enc = encodeURIComponent;
const json = <T,>(url: string, method = 'GET', body?: unknown): Promise<T> =>
  fetchChecked(url, {
    method,
    ...(body !== undefined ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {}),
  }).then((r) => r.json() as Promise<T>);

const qs = (params?: Record<string, string | number | boolean | undefined | null>) => {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params ?? {})) {
    if (v !== undefined && v !== null && String(v).trim() !== '') sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : '';
};

export const api = {
  // Auth
  authStatus: () => json<AuthStatusResponse>('/api/v1/auth/status'),
  setupAdmin: (data: { username: string; display_name: string; password: string }) => json<UserDto>('/api/v1/auth/setup', 'POST', data),
  login: (data: { username: string; password: string }) => json<UserDto>('/api/v1/auth/login', 'POST', data),
  logout: () => json<{ ok: boolean }>('/api/v1/auth/logout', 'POST'),
  updateMe: (data: { display_name?: string; current_password?: string; new_password?: string }) => json<UserDto>('/api/v1/auth/me', 'PATCH', data),
  checkInvite: (token: string) => json<{ valid: boolean }>(`/api/v1/invites/${enc(token)}`),
  acceptInvite: (token: string, data: { username: string; display_name: string; password: string }) => json<UserDto>(`/api/v1/invites/${enc(token)}/accept`, 'POST', data),

  // Settings
  getReaderPrefs: () => json<ReaderPrefs>('/api/v1/settings/reader'),
  updateReaderPrefs: (prefs: ReaderPrefs) => json<ReaderPrefs>('/api/v1/settings/reader', 'PUT', prefs),

  // Library, Streaming Reader & Highlights
  listBooks: (params?: Record<string, string | number | undefined>) => json<BookListResponse>(`/api/v1/books${qs(params)}`),
  getBookDetail: (id: string) => json<BookDetailDto>(`/api/v1/books/${enc(id)}`),
  getBookManifest: (id: string) => json<BookManifestDto>(`/api/v1/books/${enc(id)}/manifest`),
  getChapterContent: (id: string, href: string) => json<ChapterContentDto>(`/api/v1/books/${enc(id)}/chapters/content${qs({ href })}`),
  upsertReadingState: (bookId: string, data: Partial<ReadingStateDto>) => json<ReadingStateDto>(`/api/v1/books/${enc(bookId)}/state`, 'PUT', data),
  listHighlights: (bookId: string) => json<HighlightDto[]>(`/api/v1/books/${enc(bookId)}/highlights`),
  createHighlight: (bookId: string, data: CreateHighlightRequest) => json<HighlightDto>(`/api/v1/books/${enc(bookId)}/highlights`, 'POST', data),
  updateHighlight: (id: string, data: { color?: HighlightColor; note?: string }) => json<HighlightDto>(`/api/v1/highlights/${enc(id)}`, 'PATCH', data),
  deleteHighlight: (id: string) => json<{ ok: boolean }>(`/api/v1/highlights/${enc(id)}`, 'DELETE'),
  exportHighlightsMarkdown: (bookId: string) => fetchChecked(`/api/v1/books/${enc(bookId)}/highlights/export.md`).then((r) => r.text()),

  // Translations & Glossary
  getChapterTranslations: (bookId: string, href: string) => json<{ blocks: TranslatedBlockDto[] }>(`/api/v1/books/${enc(bookId)}/chapters/translations${qs({ href })}`),
  listGlossary: (bookId: string) => json<GlossaryTermDto[]>(`/api/v1/books/${enc(bookId)}/glossary`),
  createGlossaryTerm: (bookId: string, data: { source_term: string; target_term: string; note?: string }) => json<GlossaryTermDto>(`/api/v1/books/${enc(bookId)}/glossary`, 'POST', data),
  updateGlossaryTerm: (bookId: string, termId: string, data: { source_term?: string; target_term?: string; note?: string }) => json<GlossaryTermDto>(`/api/v1/books/${enc(bookId)}/glossary/${enc(termId)}`, 'PATCH', data),
  deleteGlossaryTerm: (bookId: string, termId: string) => json<{ ok: boolean }>(`/api/v1/books/${enc(bookId)}/glossary/${enc(termId)}`, 'DELETE'),

  // Admin
  adminUploadBooks: (files: File[]) => {
    const fd = new FormData();
    files.forEach((f) => fd.append('files', f, f.name));
    return fetchChecked('/api/v1/admin/books/upload', { method: 'POST', body: fd }).then((r) => r.json() as Promise<{ results: { duplicate: boolean; book: BookSummaryDto }[] }>);
  },
  adminGetBookWorkbench: (bookId: string, opts?: { href?: string; proof?: boolean }) =>
    json<AdminBookWorkbenchDto>(`/api/v1/admin/books/${enc(bookId)}/translation-workbench${qs({ href: opts?.href, proof: opts?.proof })}`),
  adminRetryChapterBlock: (bookId: string, data: { spine_href: string; block_index: number }) => json<AdminProofParagraphDto>(`/api/v1/admin/books/${enc(bookId)}/chapters/retry-block`, 'POST', data),
  adminExtractGlossary: (bookId: string) => json<GlossaryTermDto[]>(`/api/v1/admin/books/${enc(bookId)}/glossary/extract`, 'POST'),
  adminUpdateBook: (bookId: string, data: { title?: string; authors?: string; language?: string; description?: string; publisher?: string; isbn?: string }) => json<BookSummaryDto>(`/api/v1/admin/books/${enc(bookId)}`, 'PATCH', data),
  adminReplaceCover: (bookId: string, file: File) => {
    const fd = new FormData();
    fd.append('file', file, file.name);
    return fetchChecked(`/api/v1/admin/books/${enc(bookId)}/cover`, { method: 'PUT', body: fd }).then((r) => r.json() as Promise<BookSummaryDto>);
  },
  adminDeleteBook: (bookId: string) => json<{ ok: boolean }>(`/api/v1/admin/books/${enc(bookId)}`, 'DELETE'),
  adminGetAiConfig: () => json<AiConfigDto>('/api/v1/admin/settings/ai'),
  adminUpdateAiConfig: (data: AiConfigPatch) => json<AiConfigDto>('/api/v1/admin/settings/ai', 'PUT', data),
  adminTestAiConfig: (data: { base_url?: string; api_key?: string; model?: string } = {}) => json<TestAiConnectionResponse>('/api/v1/admin/settings/ai/test', 'POST', data),
  adminCreateTranslationJob: (data: CreateTranslationJobRequest) => json<TranslationJobDto>('/api/v1/admin/translation-jobs', 'POST', data),
  adminStopTranslationJob: (bookId: string) => json<TranslationJobDto>(`/api/v1/admin/translation-jobs/${enc(bookId)}/stop`, 'POST'),
  adminListUsers: () => json<UserDto[]>('/api/v1/admin/users'),
  adminCreateUser: (data: { username: string; display_name: string; password: string; role?: string }) => json<UserDto>('/api/v1/admin/users', 'POST', data),
  adminUpdateUser: (id: string, data: { display_name?: string; is_active?: boolean; reset_password?: string }) => json<UserDto>(`/api/v1/admin/users/${enc(id)}`, 'PATCH', data),
  adminCreateInvite: () => json<{ token: string }>('/api/v1/admin/invites', 'POST'),
};

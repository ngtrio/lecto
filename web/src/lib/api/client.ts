export type HighlightColor = 'yellow' | 'green' | 'blue' | 'pink' | 'purple';
export type GlossaryStatus = 'proposed' | 'confirmed' | 'locked';

export interface UserDto {
  id: string;
  username: string;
  display_name: string;
  role: string;
  is_active: boolean;
  created_at: string;
}

export interface AuthStatusResponse {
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
}

export interface ReadingStateDto {
  status: string;
  locator_cfi?: string | null;
  spine_href?: string | null;
  progression: number;
  total_progression: number;
  bilingual_mode: string;
  last_read_at?: string | null;
}

export interface TocItem {
  title: string;
  href: string;
  children?: TocItem[];
}

export interface TagDto { id: string; name: string; book_count: number; }
export interface ShelfDto { id: string; name: string; sort_order: number; book_count: number; created_at: string; }
export interface InviteResponse { token: string; expires_at: string; }
export interface InviteCheckResponse { valid: boolean; expires_at?: string | null; }

export interface ActiveTranslationJobSummary {
  id: string;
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

export interface JobLiveProgressDto {
  total_blocks: number;
  completed_blocks: number;
  current_chapter_href?: string | null;
  current_chapter_title?: string | null;
  blocks_per_minute: number;
  eta_seconds?: number | null;
}

export interface BookSummaryDto {
  id: string;
  title: string;
  authors: string;
  language: string;
  format: string;
  file_size: number;
  has_cover: boolean;
  cover_url?: string | null;
  chapter_count: number;
  cached_chapters_count: number;
  active_translation_job?: ActiveTranslationJobSummary | null;
  tags: string[];
  shelf_ids: string[];
  state: ReadingStateDto;
  created_at: string;
  updated_at: string;
}

export interface BookDetailDto extends BookSummaryDto {
  sha256: string;
  original_filename: string;
  description: string;
  publisher: string;
  isbn: string;
  cached_spine_hrefs: string[];
  highlights_count: number;
  glossary_count: number;
  toc: TocItem[];
}

export interface BookListResponse {
  items: BookSummaryDto[];
  total: number;
  page: number;
  limit: number;
  status_counts: { all: number; reading: number; unread: number; finished: number };
}

export interface UploadedBookResult {
  filename: string;
  duplicate: boolean;
  book: BookSummaryDto;
}

export interface UploadBooksResponse {
  results: UploadedBookResult[];
}

export interface HighlightDto {
  id: string;
  book_id: string;
  spine_href: string;
  chapter_title: string;
  cfi: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context: string;
  suffix_context: string;
  color: HighlightColor;
  note: string;
  created_at: string;
  updated_at: string;
}

export interface CreateHighlightRequest {
  spine_href: string;
  chapter_title?: string;
  cfi: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context?: string;
  suffix_context?: string;
  color?: HighlightColor;
  note?: string;
}

export interface UpdateHighlightRequest { color?: HighlightColor; note?: string; chapter_title?: string; }

export interface TranslatedBlockDto { block_index: number; source_hash: string; translated_text: string; }

export interface ChapterTranslationsResponse {
  book_id: string;
  spine_href: string;
  target_lang: string;
  profile_hash?: string | null;
  total_blocks: number;
  completed_blocks: number;
  complete: boolean;
  blocks: TranslatedBlockDto[];
}

export interface AiConfigDto {
  configured: boolean;
  base_url: string;
  api_key_masked: string;
  has_api_key: boolean;
  translate_model: string;
  lookup_model?: string | null;
  target_lang: string;
  system_prompt?: string | null;
  prompt_version: number;
  updated_at?: string | null;
}

export interface AiConfigPatch {
  base_url?: string;
  api_key?: string;
  clear_api_key?: boolean;
  translate_model?: string;
  lookup_model?: string;
  target_lang?: string;
  system_prompt?: string;
}

export interface UserAiSettingsResponse {
  use_personal_override: boolean;
  personal?: AiConfigDto | null;
  global_configured: boolean;
  global_translate_model?: string | null;
  global_lookup_model?: string | null;
  global_target_lang: string;
  effective_source: 'personal' | 'global' | 'none';
}

export interface TestAiConfigRequest { base_url?: string; api_key?: string; model?: string; }
export interface TestAiConnectionResponse { ok: boolean; latency_ms: number; model: string; reply_preview: string; error?: string | null; }

export interface GlossaryTermDto {
  id: string;
  book_id: string;
  source_term: string;
  target_term: string;
  note: string;
  status: GlossaryStatus;
  updated_by: string;
  updated_at: string;
}

export interface TranslationJobDto {
  id: string;
  book_id: string;
  book_title: string;
  requested_by: string;
  target_lang: string;
  profile_hash: string;
  status: string;
  total_chapters: number;
  completed_chapters: number;
  skipped_chapters: string[];
  failed_blocks_count: number;
  estimated_tokens: number;
  actual_input_tokens: number;
  actual_output_tokens: number;
  pause_reason?: string | null;
  error_message?: string | null;
  created_at: string;
  updated_at: string;
  live?: JobLiveProgressDto | null;
}

export interface CreateTranslationJobRequest {
  book_id: string;
  skipped_chapters?: string[];
  target_chapters?: string[];
  target_lang?: string;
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
  block_states: number[];
}

export interface AdminBookWorkbenchDto {
  book_id: string;
  title: string;
  authors: string;
  language: string;
  description: string;
  detected_language_label: string;
  same_language: boolean;
  ai_configured: boolean;
  target_lang: string;
  translate_model?: string | null;
  system_prompt?: string | null;
  batch_size: number;
  estimated_tokens: number;
  status: 'untranslated' | 'running' | 'paused' | 'partial' | 'ready';
  active_job?: TranslationJobDto | null;
  glossary_counts: { total: number; locked: number; confirmed: number; proposed: number };
  total_body_chapters: number;
  completed_chapters: number;
  total_blocks: number;
  completed_blocks: number;
  failed_blocks_count: number;
  actual_input_tokens: number;
  actual_output_tokens: number;
  blocks_per_minute: number;
  eta_seconds?: number | null;
  chapters: AdminWorkbenchChapterDto[];
}

export interface AdminProofParagraphDto {
  block_index: number;
  source: string;
  translated?: string | null;
  status: 'translated' | 'batching' | 'pending' | 'failed';
  error_reason?: string | null;
}

export interface AdminChapterProofDto {
  book_id: string;
  spine_href: string;
  title: string;
  total_blocks: number;
  completed_blocks: number;
  batching_blocks: number;
  failed_blocks: number;
  paragraphs: AdminProofParagraphDto[];
}

export class ApiError extends Error {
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

const qs = (params?: Record<string, string | number | undefined | null>) => {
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
  checkInvite: (token: string) => json<InviteCheckResponse>(`/api/v1/invites/${enc(token)}`),
  acceptInvite: (token: string, data: { username: string; display_name: string; password: string }) => json<UserDto>(`/api/v1/invites/${enc(token)}/accept`, 'POST', data),

  // Settings
  getReaderPrefs: () => json<ReaderPrefs>('/api/v1/settings/reader'),
  updateReaderPrefs: (prefs: ReaderPrefs) => json<ReaderPrefs>('/api/v1/settings/reader', 'PUT', prefs),
  getUserAiSettings: () => json<UserAiSettingsResponse>('/api/v1/settings/ai'),
  updateUserAiSettings: (data: AiConfigPatch & { enabled: boolean }) => json<UserAiSettingsResponse>('/api/v1/settings/ai', 'PUT', data),
  testUserAiConfig: (data: TestAiConfigRequest = {}) => json<TestAiConnectionResponse>('/api/v1/settings/ai/test', 'POST', data),

  // Library & Highlights
  listBooks: (params: Record<string, string | number | undefined>) => json<BookListResponse>(`/api/v1/books${qs(params)}`),
  getBookDetail: (id: string) => json<BookDetailDto>(`/api/v1/books/${enc(id)}`),
  upsertReadingState: (bookId: string, data: Partial<ReadingStateDto>) => json<ReadingStateDto>(`/api/v1/books/${enc(bookId)}/state`, 'PUT', data),
  listTags: () => json<TagDto[]>('/api/v1/tags'),
  listHighlights: (bookId: string, params?: { color?: string; spine_href?: string }) => json<HighlightDto[]>(`/api/v1/books/${enc(bookId)}/highlights${qs(params)}`),
  createHighlight: (bookId: string, data: CreateHighlightRequest) => json<HighlightDto>(`/api/v1/books/${enc(bookId)}/highlights`, 'POST', data),
  updateHighlight: (id: string, data: UpdateHighlightRequest) => json<HighlightDto>(`/api/v1/highlights/${enc(id)}`, 'PATCH', data),
  deleteHighlight: (id: string) => json<{ ok: boolean }>(`/api/v1/highlights/${enc(id)}`, 'DELETE'),
  exportHighlightsMarkdown: (bookId: string) => fetchChecked(`/api/v1/books/${enc(bookId)}/highlights/export.md`).then((r) => r.text()),

  // Translations & Glossary
  getChapterTranslations: (bookId: string, href: string) => json<ChapterTranslationsResponse>(`/api/v1/books/${enc(bookId)}/chapters/translations${qs({ href })}`),
  listGlossary: (bookId: string) => json<GlossaryTermDto[]>(`/api/v1/books/${enc(bookId)}/glossary`),
  createGlossaryTerm: (bookId: string, data: { source_term: string; target_term: string; note?: string; status?: GlossaryStatus }) => json<GlossaryTermDto>(`/api/v1/books/${enc(bookId)}/glossary`, 'POST', data),
  updateGlossaryTerm: (bookId: string, termId: string, data: { source_term?: string; target_term?: string; note?: string; status?: GlossaryStatus }) => json<GlossaryTermDto>(`/api/v1/books/${enc(bookId)}/glossary/${enc(termId)}`, 'PATCH', data),
  deleteGlossaryTerm: (bookId: string, termId: string) => json<{ ok: boolean }>(`/api/v1/books/${enc(bookId)}/glossary/${enc(termId)}`, 'DELETE'),

  // Shelves
  listShelves: () => json<ShelfDto[]>('/api/v1/shelves'),
  createShelf: (name: string) => json<ShelfDto>('/api/v1/shelves', 'POST', { name }),
  deleteShelf: (id: string) => json<{ ok: boolean }>(`/api/v1/shelves/${enc(id)}`, 'DELETE'),
  addBookToShelf: (shelfId: string, bookId: string) => json<{ ok: boolean }>(`/api/v1/shelves/${enc(shelfId)}/books/${enc(bookId)}`, 'PUT'),
  removeBookFromShelf: (shelfId: string, bookId: string) => json<{ ok: boolean }>(`/api/v1/shelves/${enc(shelfId)}/books/${enc(bookId)}`, 'DELETE'),

  // Admin
  adminUploadBooks: (files: File[]) => {
    const fd = new FormData();
    files.forEach((f) => fd.append('files', f, f.name));
    return fetchChecked('/api/v1/admin/books/upload', { method: 'POST', body: fd }).then((r) => r.json() as Promise<UploadBooksResponse>);
  },
  adminGetBookWorkbench: (bookId: string) => json<AdminBookWorkbenchDto>(`/api/v1/admin/books/${enc(bookId)}/translation-workbench`),
  adminGetChapterProof: (bookId: string, href: string) => json<AdminChapterProofDto>(`/api/v1/admin/books/${enc(bookId)}/chapters/proof${qs({ href })}`),
  adminRetryChapterBlock: (bookId: string, data: { spine_href: string; block_index: number }) => json<AdminProofParagraphDto>(`/api/v1/admin/books/${enc(bookId)}/chapters/retry-block`, 'POST', data),
  adminExtractGlossary: (bookId: string) => json<GlossaryTermDto[]>(`/api/v1/admin/books/${enc(bookId)}/glossary/extract`, 'POST'),
  adminUpdateBook: (bookId: string, data: { title?: string; authors?: string; language?: string; description?: string; publisher?: string; isbn?: string; tags?: string[] }) => json<BookSummaryDto>(`/api/v1/admin/books/${enc(bookId)}`, 'PATCH', data),
  adminReplaceCover: (bookId: string, file: File) => {
    const fd = new FormData();
    fd.append('file', file, file.name);
    return fetchChecked(`/api/v1/admin/books/${enc(bookId)}/cover`, { method: 'PUT', body: fd }).then((r) => r.json() as Promise<BookSummaryDto>);
  },
  adminDeleteBook: (bookId: string) => json<{ ok: boolean }>(`/api/v1/admin/books/${enc(bookId)}`, 'DELETE'),
  adminGetAiConfig: () => json<AiConfigDto>('/api/v1/admin/settings/ai'),
  adminUpdateAiConfig: (data: AiConfigPatch) => json<AiConfigDto>('/api/v1/admin/settings/ai', 'PUT', data),
  adminTestAiConfig: (data: TestAiConfigRequest = {}) => json<TestAiConnectionResponse>('/api/v1/admin/settings/ai/test', 'POST', data),
  adminCreateTranslationJob: (data: CreateTranslationJobRequest) => json<TranslationJobDto>('/api/v1/admin/translation-jobs', 'POST', data),
  adminPauseTranslationJob: (id: string) => json<TranslationJobDto>(`/api/v1/admin/translation-jobs/${enc(id)}/pause`, 'POST'),
  adminResumeTranslationJob: (id: string) => json<TranslationJobDto>(`/api/v1/admin/translation-jobs/${enc(id)}/resume`, 'POST'),
  adminCancelTranslationJob: (id: string) => json<TranslationJobDto>(`/api/v1/admin/translation-jobs/${enc(id)}/cancel`, 'POST'),
  adminRetryFailedBlocks: (id: string) => json<TranslationJobDto>(`/api/v1/admin/translation-jobs/${enc(id)}/retry-failed`, 'POST'),
  adminListUsers: () => json<UserDto[]>('/api/v1/admin/users'),
  adminCreateUser: (data: { username: string; display_name: string; password: string; role?: string }) => json<UserDto>('/api/v1/admin/users', 'POST', data),
  adminUpdateUser: (id: string, data: { display_name?: string; is_active?: boolean; reset_password?: string }) => json<UserDto>(`/api/v1/admin/users/${enc(id)}`, 'PATCH', data),
  adminCreateInvite: () => json<InviteResponse>('/api/v1/admin/invites', 'POST'),
};

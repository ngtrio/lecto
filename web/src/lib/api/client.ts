import type { components } from './schema';
import type { TranslatedBlockDto } from './sse';

export type UserDto = components['schemas']['UserDto'];
export type AuthStatusResponse = components['schemas']['AuthStatusResponse'];
export type ReaderPrefs = components['schemas']['ReaderPrefs'];
export type ReadingStateDto = components['schemas']['ReadingStateDto'];
export type TranslationPreflight = components['schemas']['TranslationPreflight'];
export type TocItem = components['schemas']['TocItem'];
export type TagDto = components['schemas']['TagDto'];
export type ShelfDto = components['schemas']['ShelfDto'];
export type InviteResponse = components['schemas']['InviteResponse'];
export type InviteCheckResponse = components['schemas']['InviteCheckResponse'];

// ============================================================================
// M2 / M3 / M4 DTOs (will be backed directly by schema.d.ts after gen:api)
// ============================================================================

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

export type BookTranslationProgressDto = ActiveTranslationJobSummary;

export interface TranslationJobChapterProgressDto {
  spine_href: string;
  title: string;
  status: string;
  total_blocks: number;
  completed_blocks: number;
  failed_blocks: number;
}

export interface TranslationPreviewPairDto {
  block_index: number;
  source: string;
  translated: string;
}

export interface JobLiveProgressDto {
  total_blocks: number;
  completed_blocks: number;
  current_chapter_href?: string | null;
  current_chapter_title?: string | null;
  current_chapter_total_blocks: number;
  current_chapter_completed_blocks: number;
  blocks_per_minute: number;
  eta_seconds?: number | null;
  activity_note?: string | null;
  recent_previews: TranslationPreviewPairDto[];
  chapters: TranslationJobChapterProgressDto[];
  last_activity_at: string;
}

export type BookSummaryDto = components['schemas']['BookSummaryDto'] & {
  active_translation_job?: ActiveTranslationJobSummary | null;
};

export type BookDetailDto = components['schemas']['BookDetailDto'] & {
  active_translation_job?: ActiveTranslationJobSummary | null;
};

export type BookListResponse = Omit<
  components['schemas']['BookListResponse'],
  'items'
> & {
  items: BookSummaryDto[];
};

export type UploadedBookResult = Omit<
  components['schemas']['UploadedBookResult'],
  'book'
> & {
  book: BookSummaryDto;
};

export type UploadBooksResponse = {
  results: UploadedBookResult[];
};

export type HighlightColor = 'yellow' | 'green' | 'blue' | 'pink' | 'purple';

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
  color: string;
  note: string;
  created_at: string;
  updated_at: string;
}

export interface CreateHighlightRequest {
  spine_href: string;
  chapter_title?: string | null;
  cfi: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context?: string | null;
  suffix_context?: string | null;
  color?: string | null;
  note?: string | null;
}

export interface UpdateHighlightRequest {
  color?: string | null;
  note?: string | null;
  chapter_title?: string | null;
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

export interface UpdateAdminAiConfigRequest {
  base_url: string;
  api_key?: string | null;
  clear_api_key?: boolean;
  translate_model: string;
  lookup_model?: string | null;
  target_lang?: string | null;
  system_prompt?: string | null;
}

export interface UserAiSettingsResponse {
  use_personal_override: boolean;
  personal?: AiConfigDto | null;
  global_configured: boolean;
  global_translate_model?: string | null;
  global_lookup_model?: string | null;
  global_target_lang: string;
  effective_source: string; // 'personal' | 'global' | 'none'
}

export interface UpdateUserAiConfigRequest {
  enabled: boolean;
  base_url?: string | null;
  api_key?: string | null;
  clear_api_key?: boolean;
  translate_model?: string | null;
  lookup_model?: string | null;
  target_lang?: string | null;
  system_prompt?: string | null;
}

export interface TestAiConfigRequest {
  base_url?: string | null;
  api_key?: string | null;
  model?: string | null;
}

export interface TestAiConnectionResponse {
  ok: boolean;
  latency_ms: number;
  model: string;
  reply_preview: string;
  error?: string | null;
}

export type GlossaryStatus = 'proposed' | 'confirmed' | 'locked';

export interface GlossaryTermDto {
  id: string;
  book_id: string;
  source_term: string;
  target_term: string;
  note: string;
  status: string;
  updated_by?: string;
  updated_at: string;
}

export interface CreateGlossaryRequest {
  source_term: string;
  target_term: string;
  note?: string | null;
  status?: string | null;
}

export interface UpdateGlossaryRequest {
  source_term?: string | null;
  target_term?: string | null;
  note?: string | null;
  status?: string | null;
}

export interface ChapterTranslationsResponse {
  book_id?: string;
  spine_href: string;
  target_lang?: string;
  profile_hash?: string | null;
  total_blocks: number;
  completed_blocks?: number;
  complete?: boolean;
  blocks: TranslatedBlockDto[];
}

export interface TranslationJobDto {
  id: string;
  book_id: string;
  book_title?: string | null;
  requested_by: string;
  target_lang: string;
  profile_hash: string;
  status: string;
  total_chapters: number;
  completed_chapters: number;
  skipped_chapters?: string[];
  failed_blocks_count: number;
  estimated_tokens: number;
  actual_input_tokens: number;
  actual_output_tokens: number;
  pause_reason?: string | null;
  error_message?: string | null;
  live?: JobLiveProgressDto | null;
  created_at: string;
  updated_at: string;
}

export interface CreateTranslationJobRequest {
  book_id: string;
  skipped_chapters?: string[] | null;
  target_chapters?: string[] | null;
  target_lang?: string | null;
  allow_same_language?: boolean;
  force_retranslate?: boolean;
}

export interface GlossaryCountsDto {
  total: number;
  locked: number;
  confirmed: number;
  proposed: number;
}

export interface AdminWorkbenchChapterDto {
  spine_href: string;
  title: string;
  auto_skip: boolean;
  skip_reason?: string | null;
  status: string; // 'completed' | 'running' | 'partial' | 'untranslated' | 'skip'
  total_blocks: number;
  completed_blocks: number;
  batching_blocks: number;
  failed_blocks: number;
  /** Per-block positional status: 0=pending, 1=translated, 2=batching, 3=failed. */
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
  status: string; // 'untranslated' | 'running' | 'paused' | 'partial' | 'ready'
  active_job?: TranslationJobDto | null;
  glossary_counts: GlossaryCountsDto;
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
  status: string; // 'translated' | 'batching' | 'pending' | 'failed'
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

export interface RetryBlockRequest {
  spine_href: string;
  block_index: number;
}

export class ApiError extends Error {
  status: number;
  code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, {
    credentials: 'include',
    ...init,
  });

  if (!res.ok) {
    let code = 'HTTP_ERROR';
    let message = `请求失败 (${res.status})`;
    try {
      const body = (await res.json()) as {
        error?: { code?: string; message?: string };
      };
      if (body?.error?.code) code = body.error.code;
      if (body?.error?.message) message = body.error.message;
    } catch {
      // ignore non-JSON error body
    }
    throw new ApiError(res.status, code, message);
  }

  return (await res.json()) as T;
}

async function requestText(url: string, init?: RequestInit): Promise<string> {
  const res = await fetch(url, {
    credentials: 'include',
    ...init,
  });

  if (!res.ok) {
    let code = 'HTTP_ERROR';
    let message = `请求失败 (${res.status})`;
    try {
      const body = (await res.json()) as {
        error?: { code?: string; message?: string };
      };
      if (body?.error?.code) code = body.error.code;
      if (body?.error?.message) message = body.error.message;
    } catch {
      // ignore non-JSON error body
    }
    throw new ApiError(res.status, code, message);
  }

  return await res.text();
}

function jsonInit(method: string, body?: unknown): RequestInit {
  return {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  };
}

export const api = {
  // Auth
  authStatus: () => request<AuthStatusResponse>('/api/v1/auth/status'),
  setupAdmin: (data: components['schemas']['SetupRequest']) =>
    request<UserDto>('/api/v1/auth/setup', jsonInit('POST', data)),
  login: (data: components['schemas']['LoginRequest']) =>
    request<UserDto>('/api/v1/auth/login', jsonInit('POST', data)),
  logout: () => request<{ ok: boolean }>('/api/v1/auth/logout', { method: 'POST' }),
  updateMe: (data: components['schemas']['UpdateMeRequest']) =>
    request<UserDto>('/api/v1/auth/me', jsonInit('PATCH', data)),
  checkInvite: (token: string) =>
    request<InviteCheckResponse>(`/api/v1/invites/${encodeURIComponent(token)}`),
  acceptInvite: (token: string, data: components['schemas']['AcceptInviteRequest']) =>
    request<UserDto>(
      `/api/v1/invites/${encodeURIComponent(token)}/accept`,
      jsonInit('POST', data),
    ),

  // Settings (Reader + Personal AI Override)
  getReaderPrefs: () => request<ReaderPrefs>('/api/v1/settings/reader'),
  updateReaderPrefs: (prefs: ReaderPrefs) =>
    request<ReaderPrefs>('/api/v1/settings/reader', jsonInit('PUT', prefs)),
  getUserAiSettings: () => request<UserAiSettingsResponse>('/api/v1/settings/ai'),
  updateUserAiSettings: (data: UpdateUserAiConfigRequest) =>
    request<UserAiSettingsResponse>('/api/v1/settings/ai', jsonInit('PUT', data)),
  testUserAiConfig: (data: TestAiConfigRequest = {}) =>
    request<TestAiConnectionResponse>(
      '/api/v1/settings/ai/test',
      jsonInit('POST', data),
    ),

  // Library (Front-end)
  listBooks: (params: {
    status?: string;
    shelf_id?: string;
    tag?: string;
    lang?: string;
    q?: string;
    sort?: string;
    page?: number;
    limit?: number;
  }) => {
    const sp = new URLSearchParams();
    Object.entries(params).forEach(([k, v]) => {
      if (v !== undefined && v !== null && String(v).trim() !== '') {
        sp.set(k, String(v));
      }
    });
    const qs = sp.toString();
    return request<BookListResponse>(`/api/v1/books${qs ? `?${qs}` : ''}`);
  },
  getBookDetail: (id: string) =>
    request<BookDetailDto>(`/api/v1/books/${encodeURIComponent(id)}`),
  getReadingState: (bookId: string) =>
    request<ReadingStateDto>(`/api/v1/books/${encodeURIComponent(bookId)}/state`),
  upsertReadingState: (
    bookId: string,
    data: components['schemas']['UpdateReadingStateRequest'],
  ) =>
    request<ReadingStateDto>(
      `/api/v1/books/${encodeURIComponent(bookId)}/state`,
      jsonInit('PUT', data),
    ),
  listTags: () => request<TagDto[]>('/api/v1/tags'),

  // Highlights & Obsidian Markdown Export
  listHighlights: (
    bookId: string,
    params?: { color?: string; spine_href?: string },
  ) => {
    const sp = new URLSearchParams();
    if (params?.color) sp.set('color', params.color);
    if (params?.spine_href) sp.set('spine_href', params.spine_href);
    const qs = sp.toString();
    return request<HighlightDto[]>(
      `/api/v1/books/${encodeURIComponent(bookId)}/highlights${qs ? `?${qs}` : ''}`,
    );
  },
  createHighlight: (bookId: string, data: CreateHighlightRequest) =>
    request<HighlightDto>(
      `/api/v1/books/${encodeURIComponent(bookId)}/highlights`,
      jsonInit('POST', data),
    ),
  updateHighlight: (highlightId: string, data: UpdateHighlightRequest) =>
    request<HighlightDto>(
      `/api/v1/highlights/${encodeURIComponent(highlightId)}`,
      jsonInit('PATCH', data),
    ),
  deleteHighlight: (highlightId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/highlights/${encodeURIComponent(highlightId)}`,
      { method: 'DELETE' },
    ),
  exportHighlightsMarkdown: (bookId: string) =>
    requestText(`/api/v1/books/${encodeURIComponent(bookId)}/highlights/export.md`),

  // Chapter Translations (Cached) & Book Glossary
  getChapterTranslations: (bookId: string, spineHref: string) => {
    const sp = new URLSearchParams({ href: spineHref });
    return request<ChapterTranslationsResponse>(
      `/api/v1/books/${encodeURIComponent(bookId)}/chapters/translations?${sp.toString()}`,
    );
  },
  listGlossary: (bookId: string) =>
    request<GlossaryTermDto[]>(
      `/api/v1/books/${encodeURIComponent(bookId)}/glossary`,
    ),
  createGlossaryTerm: (bookId: string, data: CreateGlossaryRequest) =>
    request<GlossaryTermDto>(
      `/api/v1/books/${encodeURIComponent(bookId)}/glossary`,
      jsonInit('POST', data),
    ),
  updateGlossaryTerm: (
    bookId: string,
    termId: string,
    data: UpdateGlossaryRequest,
  ) =>
    request<GlossaryTermDto>(
      `/api/v1/books/${encodeURIComponent(bookId)}/glossary/${encodeURIComponent(termId)}`,
      jsonInit('PATCH', data),
    ),
  deleteGlossaryTerm: (bookId: string, termId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/books/${encodeURIComponent(bookId)}/glossary/${encodeURIComponent(termId)}`,
      { method: 'DELETE' },
    ),

  // Personal Shelves
  listShelves: () => request<ShelfDto[]>('/api/v1/shelves'),
  createShelf: (name: string) =>
    request<ShelfDto>('/api/v1/shelves', jsonInit('POST', { name })),
  updateShelf: (id: string, data: components['schemas']['UpdateShelfRequest']) =>
    request<ShelfDto>(`/api/v1/shelves/${encodeURIComponent(id)}`, jsonInit('PATCH', data)),
  deleteShelf: (id: string) =>
    request<{ ok: boolean }>(`/api/v1/shelves/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  addBookToShelf: (shelfId: string, bookId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/shelves/${encodeURIComponent(shelfId)}/books/${encodeURIComponent(bookId)}`,
      { method: 'PUT' },
    ),
  removeBookFromShelf: (shelfId: string, bookId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/shelves/${encodeURIComponent(shelfId)}/books/${encodeURIComponent(bookId)}`,
      { method: 'DELETE' },
    ),

  // Admin Backend — Books, AI, Glossary Extract, Translation Jobs, Users
  adminUploadBooks: (files: File[]) => {
    const fd = new FormData();
    files.forEach((f) => fd.append('files', f, f.name));
    return request<UploadBooksResponse>('/api/v1/admin/books/upload', {
      method: 'POST',
      body: fd,
    });
  },
  adminGetPreflight: (bookId: string) =>
    request<TranslationPreflight>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}/translation-preflight`,
    ),
  adminGetBookWorkbench: (bookId: string) =>
    request<AdminBookWorkbenchDto>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}/translation-workbench`,
    ),
  adminGetChapterProof: (bookId: string, spineHref: string) => {
    const sp = new URLSearchParams({ href: spineHref });
    return request<AdminChapterProofDto>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}/chapters/proof?${sp.toString()}`,
    );
  },
  adminRetryChapterBlock: (bookId: string, data: RetryBlockRequest) =>
    request<AdminProofParagraphDto>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}/chapters/retry-block`,
      jsonInit('POST', data),
    ),
  adminExtractGlossary: (bookId: string) =>
    request<GlossaryTermDto[]>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}/glossary/extract`,
      { method: 'POST' },
    ),
  adminUpdateBook: (
    bookId: string,
    data: components['schemas']['UpdateBookRequest'],
  ) =>
    request<BookSummaryDto>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}`,
      jsonInit('PATCH', data),
    ),
  adminReplaceCover: (bookId: string, file: File) => {
    const fd = new FormData();
    fd.append('file', file, file.name);
    return request<BookSummaryDto>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}/cover`,
      { method: 'PUT', body: fd },
    );
  },
  adminDeleteBook: (bookId: string) =>
    request<{ ok: boolean }>(
      `/api/v1/admin/books/${encodeURIComponent(bookId)}`,
      { method: 'DELETE' },
    ),

  // Admin Global AI Config
  adminGetAiConfig: () => request<AiConfigDto>('/api/v1/admin/settings/ai'),
  adminUpdateAiConfig: (data: UpdateAdminAiConfigRequest) =>
    request<AiConfigDto>('/api/v1/admin/settings/ai', jsonInit('PUT', data)),
  adminTestAiConfig: (data: TestAiConfigRequest = {}) =>
    request<TestAiConnectionResponse>(
      '/api/v1/admin/settings/ai/test',
      jsonInit('POST', data),
    ),

  // Admin Background Translation Jobs
  adminListTranslationJobs: () =>
    request<TranslationJobDto[]>('/api/v1/admin/translation-jobs'),
  adminCreateTranslationJob: (data: CreateTranslationJobRequest) =>
    request<TranslationJobDto>(
      '/api/v1/admin/translation-jobs',
      jsonInit('POST', data),
    ),
  adminPauseTranslationJob: (jobId: string) =>
    request<TranslationJobDto>(
      `/api/v1/admin/translation-jobs/${encodeURIComponent(jobId)}/pause`,
      { method: 'POST' },
    ),
  adminResumeTranslationJob: (jobId: string) =>
    request<TranslationJobDto>(
      `/api/v1/admin/translation-jobs/${encodeURIComponent(jobId)}/resume`,
      { method: 'POST' },
    ),
  adminCancelTranslationJob: (jobId: string) =>
    request<TranslationJobDto>(
      `/api/v1/admin/translation-jobs/${encodeURIComponent(jobId)}/cancel`,
      { method: 'POST' },
    ),
  adminRetryFailedBlocks: (jobId: string) =>
    request<TranslationJobDto>(
      `/api/v1/admin/translation-jobs/${encodeURIComponent(jobId)}/retry-failed`,
      { method: 'POST' },
    ),

  // Admin Users & Invites
  adminListUsers: () => request<UserDto[]>('/api/v1/admin/users'),
  adminCreateUser: (data: components['schemas']['CreateUserRequest']) =>
    request<UserDto>('/api/v1/admin/users', jsonInit('POST', data)),
  adminUpdateUser: (
    id: string,
    data: components['schemas']['UpdateUserRequest'],
  ) =>
    request<UserDto>(
      `/api/v1/admin/users/${encodeURIComponent(id)}`,
      jsonInit('PATCH', data),
    ),
  adminCreateInvite: () =>
    request<InviteResponse>('/api/v1/admin/invites', { method: 'POST' }),
};

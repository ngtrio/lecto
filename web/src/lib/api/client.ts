export type HighlightColor = 'yellow' | 'green' | 'blue' | 'pink' | 'purple';

export interface UserDto {
  id: string; username: string; display_name: string; role: string; is_active: boolean; created_at: string;
}
export interface ReaderPrefs {
  theme: string; font: string; font_size: number; line_height: number; layout: string; margin: string;
  default_bilingual_mode: string; veil: boolean; spotlight: boolean; show_inline_notes: boolean;
  tr_scale: number; tr_opacity: number;
}
interface ReadingStateDto {
  status: string; anchor?: string | null; spine_href?: string | null;
  progression: number; total_progression: number; bilingual_mode: string;
}
export interface ManifestSpineItemDto { href: string; title: string; weight: number; }
export interface TocItem { title: string; href: string; children?: TocItem[]; }
export interface BookManifestDto {
  toc: TocItem[]; spine: ManifestSpineItemDto[]; total_weight: number; print_page_total?: string | null;
}
export interface ChapterContentDto {
  spine_href: string; section_index: number; section_count: number; title: string; html: string;
  blocks: { block_index: number; unit_count: number }[];
  footnotes: Record<string, string>; total_units: number; unit: '词' | '字';
  translated_count?: number; prev_href?: string | null; next_href?: string | null;
}
export interface TranslationJobDto {
  book_id: string; status: string; total_chapters: number; completed_chapters: number;
  total_blocks: number; completed_blocks: number; failed_blocks_count: number;
  actual_input_tokens: number; actual_output_tokens: number;
  current_chapter_href?: string | null; current_chapter_title?: string | null; pause_reason?: string | null;
}
export interface BookSummaryDto {
  id: string; title: string; authors: string; language: string; cover_url?: string | null;
  chapter_count: number; cached_chapters_count: number;
  active_translation_job?: TranslationJobDto | null; state: ReadingStateDto;
}
interface BookDetailDto extends BookSummaryDto {
  file_size: number; original_filename: string; description: string; publisher: string; isbn: string;
  cached_spine_hrefs: string[]; highlights_count: number; glossary_count: number; toc: TocItem[];
}
export interface HighlightDto {
  id: string; book_id: string; spine_href: string; chapter_title: string; anchor: string;
  block_index?: number | null; quoted_text: string; prefix_context: string; suffix_context: string;
  color: HighlightColor; note: string; created_at: string;
}
export interface TranslatedBlockDto { block_index: number; source_hash: string; translated_text: string; }
export interface AiConfigDto {
  configured: boolean; base_url: string; api_key_masked: string; has_api_key: boolean;
  translate_model: string; lookup_model?: string | null; target_lang: string; system_prompt?: string | null;
}
export interface TestAiConnectionResponse {
  ok: boolean; latency_ms: number; model: string; reply_preview: string; error?: string | null;
}
export interface GlossaryTermDto { id: string; source_term: string; target_term: string; note: string; }
export interface AdminWorkbenchChapterDto {
  spine_href: string; title: string; auto_skip: boolean; skip_reason?: string | null;
  status: 'completed' | 'running' | 'partial' | 'untranslated' | 'skip';
  total_blocks: number; completed_blocks: number; failed_blocks: number;
}
export interface AdminBookWorkbenchDto {
  book_id: string; description: string; detected_language_label: string; same_language: boolean;
  target_lang: string; translate_model?: string | null; system_prompt?: string | null;
  batch_size: number; estimated_tokens: number;
  status: 'untranslated' | 'running' | 'paused' | 'partial' | 'ready';
  active_job?: TranslationJobDto | null; glossary_count: number; total_body_chapters: number;
  completed_chapters: number; total_blocks: number; completed_blocks: number; failed_blocks_count: number;
  chapters: AdminWorkbenchChapterDto[];
}
interface AdminProofParagraphDto {
  block_index: number; source: string; translated?: string | null;
  status: 'translated' | 'pending' | 'failed'; error_reason?: string | null;
}
export interface AdminChapterProofDto { spine_href: string; paragraphs: AdminProofParagraphDto[]; }

class ApiError extends Error {
  constructor(public status: number, public code: string, message: string) { super(message); }
}

export async function fetchChecked(url: string, init?: RequestInit): Promise<Response> {
  const res = await fetch(url, { credentials: 'include', ...init });
  if (!res.ok) {
    let code = 'HTTP_ERROR';
    let message = `请求失败 (${res.status})`;
    try {
      const { error } = (await res.json()) as { error?: { code?: string; message?: string } };
      if (error?.code) code = error.code;
      if (error?.message) message = error.message;
    } catch { /* ignore non-JSON body */ }
    throw new ApiError(res.status, code, message);
  }
  return res;
}

const API = '/api/v1';
const enc = encodeURIComponent;
const book = (id: string, sub = '') => `/books/${enc(id)}${sub}`;
const adminBook = (id: string, sub = '') => `/admin/books/${enc(id)}${sub}`;
const req = <T,>(path: string, method = 'GET', body?: unknown): Promise<T> =>
  fetchChecked(`${API}${path}`, { method, ...(body !== undefined ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {}) }).then((r) => r.json() as Promise<T>);
const post = <T,>(p: string, b?: unknown) => req<T>(p, 'POST', b);
const put = <T,>(p: string, b?: unknown) => req<T>(p, 'PUT', b);
const patch = <T,>(p: string, b?: unknown) => req<T>(p, 'PATCH', b);
const del = <T,>(p: string) => req<T>(p, 'DELETE');
const upload = <T,>(path: string, method: 'POST' | 'PUT', field: string, files: File[]): Promise<T> => {
  const fd = new FormData();
  files.forEach((f) => fd.append(field, f, f.name));
  return fetchChecked(`${API}${path}`, { method, body: fd }).then((r) => r.json() as Promise<T>);
};
const qs = (params?: Record<string, string | number | boolean | undefined | null>) => {
  const s = new URLSearchParams(Object.entries(params ?? {}).filter(([, v]) => v != null && String(v).trim() !== '').map(([k, v]) => [k, String(v)])).toString();
  return s ? `?${s}` : '';
};

type Ok = { ok: boolean };
type Creds = { username: string; display_name: string; password: string };
type HighlightInput = Pick<HighlightDto, 'spine_href' | 'anchor' | 'quoted_text'> &
  Partial<Pick<HighlightDto, 'chapter_title' | 'block_index' | 'prefix_context' | 'suffix_context' | 'color' | 'note'>>;
type AiConfigPatch = Partial<Pick<AiConfigDto, 'base_url' | 'translate_model' | 'target_lang'>> & {
  api_key?: string; clear_api_key?: boolean; lookup_model?: string; system_prompt?: string;
};

export const api = {
  authStatus: () => req<{ needs_setup: boolean; user?: UserDto | null }>('/auth/status'),
  setupAdmin: (d: Creds) => post<UserDto>('/auth/setup', d),
  login: (d: { username: string; password: string }) => post<UserDto>('/auth/login', d),
  logout: () => post<Ok>('/auth/logout'),
  updateMe: (d: { display_name?: string; current_password?: string; new_password?: string }) => patch<UserDto>('/auth/me', d),
  checkInvite: (token: string) => req<{ valid: boolean }>(`/invites/${enc(token)}`),
  acceptInvite: (token: string, d: Creds) => post<UserDto>(`/invites/${enc(token)}/accept`, d),

  getReaderPrefs: () => req<ReaderPrefs>('/settings/reader'),
  updateReaderPrefs: (prefs: ReaderPrefs) => put<ReaderPrefs>('/settings/reader', prefs),

  listBooks: (params?: Record<string, string | number | undefined>) =>
    req<{ items: BookSummaryDto[]; status_counts: { all: number; reading: number; unread: number; finished: number } }>(`/books${qs(params)}`),
  getBookDetail: (id: string) => req<BookDetailDto>(book(id)),
  getBookManifest: (id: string) => req<BookManifestDto>(book(id, '/manifest')),
  getChapterContent: (id: string, href: string) => req<ChapterContentDto>(book(id, `/chapters/content${qs({ href })}`)),
  upsertReadingState: (id: string, d: Partial<ReadingStateDto>) => put<ReadingStateDto>(book(id, '/state'), d),
  listHighlights: (id: string) => req<HighlightDto[]>(book(id, '/highlights')),
  createHighlight: (id: string, d: HighlightInput) => post<HighlightDto>(book(id, '/highlights'), d),
  updateHighlight: (id: string, d: { color?: HighlightColor; note?: string }) => patch<HighlightDto>(`/highlights/${enc(id)}`, d),
  deleteHighlight: (id: string) => del<Ok>(`/highlights/${enc(id)}`),
  exportHighlightsMarkdown: (id: string) => fetchChecked(`${API}${book(id, '/highlights/export.md')}`).then((r) => r.text()),

  getChapterTranslations: (id: string, href: string) => req<{ blocks: TranslatedBlockDto[] }>(book(id, `/chapters/translations${qs({ href })}`)),
  listGlossary: (id: string) => req<GlossaryTermDto[]>(book(id, '/glossary')),
  createGlossaryTerm: (id: string, d: { source_term: string; target_term: string; note?: string }) => post<GlossaryTermDto>(book(id, '/glossary'), d),
  updateGlossaryTerm: (id: string, termId: string, d: { source_term?: string; target_term?: string; note?: string }) => patch<GlossaryTermDto>(book(id, `/glossary/${enc(termId)}`), d),
  deleteGlossaryTerm: (id: string, termId: string) => del<Ok>(book(id, `/glossary/${enc(termId)}`)),

  adminUploadBooks: (files: File[]) => upload<{ results: { id: string; duplicate: boolean }[] }>('/admin/books/upload', 'POST', 'files', files),
  adminGetBookWorkbench: (id: string) => req<AdminBookWorkbenchDto>(adminBook(id, '/translation-workbench')),
  adminGetChapterProof: (id: string, href: string) => req<AdminChapterProofDto>(adminBook(id, `/chapters/proof${qs({ href })}`)),
  adminRetryChapterBlock: (id: string, d: { spine_href: string; block_index: number }) => post<AdminProofParagraphDto>(adminBook(id, '/chapters/retry-block'), d),
  adminExtractGlossary: (id: string) => post<GlossaryTermDto[]>(adminBook(id, '/glossary/extract')),
  adminUpdateBook: (id: string, d: { title?: string; authors?: string; language?: string; description?: string; publisher?: string; isbn?: string }) => patch<Ok>(adminBook(id), d),
  adminReplaceCover: (id: string, file: File) => upload<Ok>(adminBook(id, '/cover'), 'PUT', 'file', [file]),
  adminDeleteBook: (id: string) => del<Ok>(adminBook(id)),
  adminGetAiConfig: () => req<AiConfigDto>('/admin/settings/ai'),
  adminUpdateAiConfig: (d: AiConfigPatch) => put<AiConfigDto>('/admin/settings/ai', d),
  adminTestAiConfig: (d: { base_url?: string; api_key?: string; model?: string } = {}) => post<TestAiConnectionResponse>('/admin/settings/ai/test', d),
  adminCreateTranslationJob: (d: { book_id: string; target_chapters?: string[]; allow_same_language?: boolean; force_retranslate?: boolean }) => post<TranslationJobDto>('/admin/translation-jobs', d),
  adminStopTranslationJob: (id: string) => post<TranslationJobDto>(`/admin/translation-jobs/${enc(id)}/stop`),
  adminListUsers: () => req<UserDto[]>('/admin/users'),
  adminCreateUser: (d: Creds & { role?: string }) => post<UserDto>('/admin/users', d),
  adminUpdateUser: (id: string, d: { display_name?: string; is_active?: boolean; reset_password?: string }) => patch<UserDto>(`/admin/users/${enc(id)}`, d),
  adminCreateInvite: () => post<{ token: string }>('/admin/invites'),
};

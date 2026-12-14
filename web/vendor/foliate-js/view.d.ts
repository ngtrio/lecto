import type { Overlayer } from './overlayer.js';

export interface FoliateSection {
  id: string;
  cfi?: string;
  linear?: string;
  size?: number;
  load?: () => Promise<string>;
  unload?: () => void;
  createDocument?: () => Promise<Document>;
  resolveHref?: (href: string) => string;
}

export interface FoliateTocItem {
  label: string;
  href?: string;
  subitems?: FoliateTocItem[] | null;
}

export interface FoliateResources {
  opf?: Document;
  manifest?: Array<{ id: string; href: string; mediaType: string }>;
  spine?: Array<{ idref: string; id?: string; linear?: string }>;
  cfis?: string[];
  resolveCFI?: (cfi: string) => { index: number; anchor: (doc: Document) => Range };
}

export interface FoliateBook {
  sections: FoliateSection[];
  toc?: FoliateTocItem[];
  metadata?: Record<string, unknown>;
  rendition?: { layout?: string };
  dir?: string;
  resources?: FoliateResources;
  resolveHref: (href: string) => { index: number; anchor: (doc: Document) => Node | number } | null;
  resolveCFI?: (cfi: string) => { index: number; anchor: (doc: Document) => Range };
  destroy?: () => void;
}

export interface FoliateContentEntry {
  index: number;
  doc: Document;
  frame?: HTMLIFrameElement;
  overlayer?: Overlayer;
}

export interface FoliateRenderer extends HTMLElement {
  setStyles?: (styles: string | [string, string]) => void;
  render?: () => void;
  getContents: () => FoliateContentEntry[];
  goTo: (resolved: unknown) => Promise<void>;
  scrollToAnchor?: (anchor: unknown, select?: boolean) => Promise<void>;
  prev: (distance?: number) => Promise<void>;
  next: (distance?: number) => Promise<void>;
  prevSection?: () => Promise<void>;
  nextSection?: () => Promise<void>;
  destroy?: () => void;
  scrolled?: boolean;
}

export class View extends HTMLElement {
  book: FoliateBook;
  renderer: FoliateRenderer;
  isFixedLayout: boolean;
  lastLocation: {
    fraction?: number;
    section?: { current: number; total: number };
    location?: { current: number; next: number; total: number };
    tocItem?: { label?: string; href?: string };
    cfi?: string;
    range?: Range;
  } | null;
  open(book: string | File | FoliateBook): Promise<void>;
  close(): void;
  init(opts: { lastLocation?: string; showTextStart?: boolean }): Promise<void>;
  goTo(target: unknown): Promise<{ index: number; anchor: (doc: Document) => Range | Element | number } | undefined>;
  goToFraction(fraction: number): Promise<void>;
  prev(distance?: number): Promise<void>;
  next(distance?: number): Promise<void>;
  deselect(): void;
  getCFI(index: number, range?: Range): string;
  resolveCFI(cfi: string): { index: number; anchor: (doc: Document) => Range };
  resolveNavigation(target: unknown): { index: number; anchor?: (doc: Document) => Range | Element | number } | undefined;
}

export function makeBook(file: string | File): Promise<FoliateBook>;

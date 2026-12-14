export const isCFI: RegExp;
export function joinIndir(...parts: string[]): string;
export function parse(cfi: string): unknown;
export function collapse(parsed: unknown, toEnd?: boolean): unknown;
export function compare(a: unknown, b: unknown): number;
export function fromRange(range: Range, filter?: (node: Node) => number): string;
export function toRange(doc: Document, parts: unknown, filter?: (node: Node) => number): Range;
export function toElement(doc: Document, parts: unknown): Element | null;
export const fake: {
  fromIndex(index: number): string;
  toIndex(parts: unknown): number;
};

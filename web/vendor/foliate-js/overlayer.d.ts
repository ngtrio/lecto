export class Overlayer {
  readonly element: SVGSVGElement;
  add(
    key: string,
    range: Range | ((root: Node) => Range),
    draw: (rects: DOMRectList | DOMRect[], options?: Record<string, unknown>) => SVGElement,
    options?: Record<string, unknown>,
  ): void;
  remove(key: string): void;
  redraw(): void;
  hitTest(point: { x: number; y: number }): [string?, Range?];
  static highlight(rects: DOMRectList | DOMRect[], options?: Record<string, unknown>): SVGElement;
  static outline(rects: DOMRectList | DOMRect[], options?: Record<string, unknown>): SVGElement;
  static underline(rects: DOMRectList | DOMRect[], options?: Record<string, unknown>): SVGElement;
}

# `TranslatableBlock` Golden Fixtures

Golden corpus validating 100% deterministic alignment between:
- Translation/preflight block extraction: `backend/src/epub/mod.rs` (`extract_blocks_from_html`)
- Streaming chapter sanitizer & `data-lecto-block` annotator: `backend/src/epub/render.rs` (`sanitize_and_annotate_chapter`)

Both paths consume `epub::collect_blocks` as a single source of truth so block indices and hashes never diverge.

## Alignment Contract

1. **HTML5 Parsing**: Parse chapter XHTML with `scraper` (`html5ever`), starting from `<body>` (or the document root if `<body>` is absent).
2. **Excluded Subtrees** (skipped during both block discovery and descendant text collection):
   - Dropped subtrees: `script`, `style`, `noscript`, `template`, `head`, `link`, `meta`, `base`, `iframe`, `object`, `embed`, `applet`, `foreignobject`, `form`, `input`, `button`, `textarea`, `select`, `option`
   - Non-prose subtrees: `svg`, `math`, `pre`
   - Hidden elements: `hidden` attribute present unless its value is `"false"` or `"until-found"`
   - Print pagebreak markers: `type` / `*:type` containing `pagebreak`, or `role` containing `doc-pagebreak`
   - Embedded TOC navigation: `<nav>` with `type` / `*:type` containing `toc`, or `role` containing `doc-toc`
3. **Candidate Block Tags**:
   `p`, `h1`, `h2`, `h3`, `h4`, `h5`, `h6`, `li`, `blockquote`, `figcaption`, `dt`, `dd`, `td`, `th`
4. **Leaf-Block DFS Rule**:
   A non-excluded candidate element emits a block **if and only if** it has no non-excluded candidate descendant element (e.g. `<blockquote><p>...</p></blockquote>` emits only the inner `<p>`).
5. **Text Extraction & Normalization**:
   - Concatenate descendant text nodes while skipping excluded subtrees.
   - Normalize whitespace by splitting on Unicode whitespace (`str::split_whitespace`, including U+00A0 `&nbsp;`) and joining with a single ASCII space `' '`.
   - Skip blocks that contain no alphabetic character (`char::is_alphabetic`).
6. **Deterministic Index & Hash**:
   - Sequential 0-based `block_index`.
   - `source_hash = hex(sha256(utf8(text)))[..16]`.

## Fixture Pairs

Each `<name>.xhtml` file has a matching `<name>.expected.json` containing an array of `{ "block_index": number, "source_hash": string, "text": string }`.

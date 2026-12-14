# Cross-Platform `TranslatableBlock` Golden Fixtures

Shared test corpus validating 100% deterministic alignment between:
- Rust backend: `backend/src/epub/mod.rs` (`extract_blocks_from_html`)
- TypeScript frontend: `web/src/lib/foliate-adapter/blockExtractor.ts`

## Alignment Contract

1. **HTML5 Parsing**: Parse chapter XHTML with an HTML5-compliant parser (`scraper`/`html5ever` in Rust; browser DOM / `jsdom` HTML parser in TS).
2. **Excluded Subtrees** (skipped entirely during DFS and text collection):
   - Tags: `script`, `style`, `svg`, `math`, `pre`, `noscript`
   - `<nav>` where any attribute name ends with `type` and its whitespace-separated tokens include `toc` (e.g. `epub:type="toc"`), OR `role="doc-toc"`.
3. **Candidate Block Tags**:
   `p`, `h1`, `h2`, `h3`, `h4`, `h5`, `h6`, `li`, `blockquote`, `figcaption`, `dt`, `dd`, `td`, `th`
4. **Leaf-Block DFS Rule**:
   A candidate element emits a block **if and only if** it has no non-excluded candidate descendant element. (e.g. `<blockquote><p>...</p></blockquote>` emits only the inner `<p>`; `<li><p>...</p></li>` emits only the inner `<p>`).
5. **Text Extraction & Normalization**:
   - Concatenate descendant text nodes skipping excluded subtrees.
   - Normalize whitespace by splitting on Unicode whitespace (`\s+`, including U+00A0 `&nbsp;`) and joining with a single ASCII space `' '` (trimmed).
   - Skip blocks that are empty or contain no alphabetic character (`char::is_alphabetic` / `/\p{L}/u`).
6. **Deterministic Index & Hash**:
   - Sequential 0-based `block_index`.
   - `source_hash = hex(sha256(utf8(text))).slice(0, 16)`.

## Fixture Pairs

Each `<name>.xhtml` file has a matching `<name>.expected.json` containing an array of `{ "block_index": number, "source_hash": string, "text": string }`.

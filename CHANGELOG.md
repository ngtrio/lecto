# Changelog

## [0.1.1](https://github.com/ngtrio/lecto/compare/v0.1.0...v0.1.1) (2026-12-16)


### Features

* **ui:** add Lecto brand icon, favicons, PWA manifest, and pre-1.0 patch release rule ([#3](https://github.com/ngtrio/lecto/issues/3)) ([0fbf19b](https://github.com/ngtrio/lecto/commit/0fbf19b8c34e5396b49f3128b803a75e6b6ceb91))


### Bug Fixes

* **auth:** restrict glossary mutations and edit controls to admins ([0db6b36](https://github.com/ngtrio/lecto/commit/0db6b364a25c7badb6ffda3c4d0db4a0e095beef))

## 0.1.0 (2026-12-16)


### Features

* Lecto MVP + production Two-Pane Editorial Desk admin translation workbench ([9f61048](https://github.com/ngtrio/lecto/commit/9f61048a41b21f5ce9a1b002fcab399f15c2538f))
* **reader:** add page/print-page/word progress footer and remove mask mode ([16561a8](https://github.com/ngtrio/lecto/commit/16561a8b6c3fb0e3075c21dc26f29643492bd403))
* **translation:** prompt-cached chapter prefix and cross-language token batching ([874e726](https://github.com/ngtrio/lecto/commit/874e7261b4ea5c9939b7f0a2f320477137d915cd))


### Bug Fixes

* **epub:** hide EPUB 3 pagebreak markers in reader and exclude from text extraction ([913ee00](https://github.com/ngtrio/lecto/commit/913ee0073156aca6eeb12c3ccbcc5d1866bbf7d0))
* **workbench:** validate source_hash for chapter coverage and expose incremental fill ([ac6b0ed](https://github.com/ngtrio/lecto/commit/ac6b0ed2ebc9fb833914dfb20c438fe883969110))


### Refactoring

* replace foliate-js with streaming DOM reader, trim codebase, and slim SQLite to 9 core tables ([39f9229](https://github.com/ngtrio/lecto/commit/39f922970d95dc9d3112aee7c18e4c51b591bd4c))
* simplify backend/frontend architecture (-56% LOC) and fix 7 latent bugs ([a88b549](https://github.com/ngtrio/lecto/commit/a88b54903fc4546f067281219201211e16fe3230))


### CI/CD

* add GitHub Actions CI/CD, multi-arch GHCR publish, and release-please ([da613fe](https://github.com/ngtrio/lecto/commit/da613fefc828bac174443ba29c3a0a4707c2efc9))

#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

cargo run --bin gen-openapi -- backend/openapi.json
pnpm --dir web run gen:api
echo "Generated backend/openapi.json and web/src/lib/api/schema.d.ts"

#!/usr/bin/env bash
# Prepare a release PR for Lecto (bumps Cargo.toml, Cargo.lock via cargo, web/package.json, and CHANGELOG.md).
#
# Usage:
#   ./scripts/release.sh <version>           # e.g. ./scripts/release.sh 0.1.1
#   ./scripts/release.sh <version> --push    # also push branch & open PR via gh
#   ./scripts/release.sh --tag <version>     # after release PR merges to main, create & push v<version> tag

set -euo pipefail

usage() {
  cat <<'EOF'
Usage:
  ./scripts/release.sh <version> [--push]
  ./scripts/release.sh --tag <version>

Examples:
  ./scripts/release.sh 0.1.1
  ./scripts/release.sh 0.1.1 --push
  ./scripts/release.sh --tag 0.1.1
EOF
  exit 1
}

[ $# -ge 1 ] || usage

MODE="prepare"
PUSH_PR="false"
if [ "$1" = "--tag" ]; then
  MODE="tag"
  shift
  [ $# -eq 1 ] || usage
  RAW_VER="$1"
else
  RAW_VER="$1"
  shift
  if [ "${1:-}" = "--push" ]; then
    PUSH_PR="true"
  elif [ -n "${1:-}" ]; then
    usage
  fi
fi

VERSION="${RAW_VER#v}"
TAG="v${VERSION}"

if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$ ]]; then
  echo "ERROR: Invalid SemVer version '$RAW_VER' (expected e.g. 0.1.1 or 0.2.0-rc.1)." >&2
  exit 1
fi

if [ -n "$(git status --porcelain)" ]; then
  echo "ERROR: Working tree is not clean. Commit or stash changes first." >&2
  exit 1
fi

if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
  echo "ERROR: Tag ${TAG} already exists." >&2
  exit 1
fi

if [ "$MODE" = "tag" ]; then
  BRANCH=$(git branch --show-current)
  [ "$BRANCH" = "main" ] || { echo "ERROR: Switch to 'main' before tagging (current: $BRANCH)." >&2; exit 1; }
  git pull --ff-only origin main

  python3 - "$VERSION" <<'PY'
import json, pathlib, sys, tomllib
expected = sys.argv[1]
cargo_ver = tomllib.loads(pathlib.Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
web_ver = json.loads(pathlib.Path("web/package.json").read_text())["version"]
lock = tomllib.loads(pathlib.Path("Cargo.lock").read_text())
lock_vers = [p["version"] for p in lock["package"] if p["name"] == "lecto-backend"]
assert cargo_ver == expected, f"Cargo.toml ({cargo_ver}) != {expected}"
assert web_ver == expected, f"web/package.json ({web_ver}) != {expected}"
assert lock_vers == [expected], f"Cargo.lock ({lock_vers}) != {expected}"
PY

  git tag -a "$TAG" -m "Release $TAG"
  git push origin "$TAG"
  echo "Pushed tag ${TAG}. GitHub Actions will now verify CI, publish multi-arch GHCR images, and create the GitHub Release."
  exit 0
fi

# MODE=prepare
BRANCH=$(git branch --show-current)
[ "$BRANCH" = "main" ] || { echo "ERROR: Start a release from 'main' (current: $BRANCH)." >&2; exit 1; }

RELEASE_BRANCH="release/${TAG}"
git checkout -b "$RELEASE_BRANCH"

# 1. Update Cargo.toml and web/package.json while preserving formatting
python3 - "$VERSION" <<'PY'
import pathlib, re, sys

version = sys.argv[1]

cargo_path = pathlib.Path("Cargo.toml")
cargo_text = cargo_path.read_text()
updated_cargo, n1 = re.subn(
    r'(?m)^(\[workspace\.package\]\n(?:[^\[]*\n)*?version\s*=\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
    cargo_text,
    count=1,
)
assert n1 == 1, "Failed to locate [workspace.package] version in Cargo.toml"
cargo_path.write_text(updated_cargo)

web_path = pathlib.Path("web/package.json")
web_text = web_path.read_text()
updated_web, n2 = re.subn(
    r'(?m)^(\s*"version"\s*:\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
    web_text,
    count=1,
)
assert n2 == 1, "Failed to locate version in web/package.json"
web_path.write_text(updated_web)
PY

# 2. Update Cargo.lock natively via Cargo (no third-party TOML hacks)
cargo update --workspace --offline

# 3. Prepend Conventional-Commits entry to CHANGELOG.md
LAST_TAG=$(git describe --tags --abbrev=0 2>/dev/null || true)
python3 - "$VERSION" "$LAST_TAG" <<'PY'
import datetime, pathlib, re, subprocess, sys

version = sys.argv[1]
last_tag = sys.argv[2]
rev_range = f"{last_tag}..HEAD" if last_tag else "HEAD"
raw = subprocess.check_output(
    ["git", "log", rev_range, "--no-merges", "--format=%H%x1f%s"], text=True
).splitlines()

sections = {"feat": ("Features", []), "fix": ("Bug Fixes", []), "perf": ("Performance", []), "refactor": ("Refactoring", [])}
pat = re.compile(r'^(feat|fix|perf|refactor)(?:\(([^)]+)\))?(!)?:\s*(.+)$')
for line in raw:
    if "\x1f" not in line:
        continue
    sha, subject = line.split("\x1f", 1)
    m = pat.match(subject.strip())
    if not m:
        continue
    kind, scope, breaking, desc = m.groups()
    short = sha[:7]
    prefix = f"**{scope}:** " if scope else ""
    brk = "**[BREAKING]** " if breaking else ""
    sections[kind][1].append(f"* {brk}{prefix}{desc} ([{short}](https://github.com/ngtrio/lecto/commit/{sha}))")

today = datetime.date.today().isoformat()
heading = f"## [{version}](https://github.com/ngtrio/lecto/compare/{last_tag}...v{version}) ({today})" if last_tag else f"## {version} ({today})"
parts = [heading, ""]
has_entries = False
for key in ("feat", "fix", "perf", "refactor"):
    title, items = sections[key]
    if items:
        has_entries = True
        parts.append(f"### {title}")
        parts.append("")
        parts.extend(items)
        parts.append("")
if not has_entries:
    parts.append("* Maintenance release.")
    parts.append("")

entry = "\n".join(parts).rstrip() + "\n"
cl_path = pathlib.Path("CHANGELOG.md")
if cl_path.exists():
    existing = cl_path.read_text()
    if existing.startswith("# Changelog\n"):
        rest = existing[len("# Changelog\n"):].lstrip("\n")
        cl_path.write_text(f"# Changelog\n\n{entry}\n{rest}")
    else:
        cl_path.write_text(f"# Changelog\n\n{entry}\n{existing}")
else:
    cl_path.write_text(f"# Changelog\n\n{entry}")
PY

# 4. Verify Cargo.lock matches Cargo.toml under --locked
cargo metadata --locked --format-version 1 >/dev/null

git add Cargo.toml Cargo.lock web/package.json CHANGELOG.md
git commit -m "chore(release): prepare ${TAG}"

echo ""
echo "Prepared release branch '${RELEASE_BRANCH}'."
if [ "$PUSH_PR" = "true" ]; then
  git push -u origin "$RELEASE_BRANCH"
  gh pr create \
    --base main \
    --head "$RELEASE_BRANCH" \
    --title "chore(release): ${TAG}" \
    --body "Prepare release \`${TAG}\` (updates \`Cargo.toml\`, \`Cargo.lock\`, \`web/package.json\`, and \`CHANGELOG.md\`).

After merging to \`main\`, run:
\`\`\`bash
./scripts/release.sh --tag ${VERSION}
\`\`\`"
else
  echo "Next steps:"
  echo "  1. Review diff: git show HEAD"
  echo "  2. Push & open PR: git push -u origin ${RELEASE_BRANCH} && gh pr create --base main --head ${RELEASE_BRANCH} --title 'chore(release): ${TAG}'"
  echo "  3. After PR passes CI and merges, tag & publish: ./scripts/release.sh --tag ${VERSION}"
fi

#!/usr/bin/env bash
# Checks edge-mark.sh against a throwaway repository: bash .github/scripts/edge-mark.test.sh
set -euo pipefail

SCRIPT="$(cd "$(dirname "$0")" && pwd)/edge-mark.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cd "$WORK"
git init -q
git config user.name test
git config user.email test@example.com
# A throwaway repository: no machine-wide hooks.
mkdir .nohooks && git config core.hooksPath "$WORK/.nohooks"
fail() { echo "FAIL: $*" >&2; exit 1; }

mkdir -p .github/workflows
echo a > app.txt
git add -A && git commit -qm first
FIRST=$(git rev-parse HEAD)
echo b > .github/workflows/ci.yml
git add -A && git commit -qm "workflow change"
SECOND=$(git rev-parse HEAD)

out="$(bash "$SCRIPT" read ios)" || fail "no ref at all reads without an error"
[ -z "$out" ] || fail "no ref at all reads as no mark"

git update-ref refs/edge/ios "$FIRST"
[ "$(bash "$SCRIPT" read ios)" = "$FIRST" ] || fail "without a mark ref, the older ref is read"

MARK=$(bash "$SCRIPT" mark ios "$SECOND")
[ "$(git rev-parse "$MARK^{tree}")" = "$(git hash-object -t tree /dev/null)" ] || fail "a mark commit has an empty tree"
[ "$(git rev-list --parents -n 1 "$MARK" | wc -w)" -eq 1 ] || fail "a mark commit has no parent"
git update-ref refs/edge-marks/ios "$MARK"
[ "$(bash "$SCRIPT" read ios)" = "$SECOND" ] || fail "a mark ref wins over the older ref"

git update-ref refs/edge-marks/desktop "$FIRST"
if bash "$SCRIPT" read desktop 2> /dev/null; then fail "a mark ref at an ordinary commit is an error"; fi

GONE=0123456789abcdef0123456789abcdef01234567
git update-ref refs/edge-marks/mac "$(bash "$SCRIPT" mark mac "$GONE")"
[ "$(bash "$SCRIPT" read mac)" = "$GONE" ] || fail "a mark recording a commit the clone lacks still reads as that commit"

git update-ref refs/edge-marks/mac "$(git commit-tree "$(git hash-object -t tree /dev/null)" -m main)"
if bash "$SCRIPT" read mac 2> /dev/null; then fail "a mark whose subject is not a commit id is an error"; fi
if bash "$SCRIPT" mark mac HEAD > /dev/null 2>&1; then fail "only a full commit id is marked"; fi

echo "edge-mark: all checks passed"

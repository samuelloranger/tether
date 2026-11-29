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

[ -z "$(bash "$SCRIPT" read ios)" ] || fail "no ref reads as no mark"

git update-ref refs/edge/ios "$FIRST"
[ "$(bash "$SCRIPT" read ios)" = "$FIRST" ] || fail "a ref at a shipped commit reads as that commit"

MARK=$(bash "$SCRIPT" mark ios "$SECOND")
[ "$(git rev-parse "$MARK^{tree}")" = "$(git hash-object -t tree /dev/null)" ] || fail "a mark commit has an empty tree"
[ "$(git rev-list --parents -n 1 "$MARK" | wc -w)" -eq 1 ] || fail "a mark commit has no parent"
git update-ref refs/edge/ios "$MARK"
[ "$(bash "$SCRIPT" read ios)" = "$SECOND" ] || fail "a mark commit reads as the commit it records"

NEXT=$(bash "$SCRIPT" mark ios "$FIRST")
[ -z "$(git diff --name-only "$MARK" "$NEXT")" ] || fail "moving one mark to the next changes no file"

STRAY=$(git commit-tree "$(git hash-object -t tree /dev/null)" -m 0123456789abcdef0123456789abcdef01234567)
git update-ref refs/edge/mac "$STRAY"
if bash "$SCRIPT" read mac 2> /dev/null; then fail "a mark recording a commit the clone lacks is an error"; fi

echo "edge-mark: all checks passed"

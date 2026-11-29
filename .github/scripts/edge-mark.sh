#!/usr/bin/env bash
# Reads and moves the edge marks: the commit each platform's last edge build shipped.
#
#   edge-mark.sh read <platform>          prints the shipped commit, nothing when there is none
#   edge-mark.sh mark <platform> <sha>    prints a mark commit recording <sha>
#
# refs/edge/<platform> points at a mark commit: an empty tree, no parent, the shipped commit
# as its message. The workflow token cannot move a ref across a commit that changes
# .github/workflows/ (GitHub wants the `workflows` permission for that), so a ref pointing at
# the shipped commit itself got stuck behind every workflow change. Moving one mark commit to
# another changes no file. A ref that still points at a shipped commit is read as before.
#
# Works on the local refs/edge/*; fetch them first, push `mark`'s output to move one.
set -euo pipefail

EMPTY_TREE=$(git hash-object -t tree /dev/null)

case "${1:-}" in
  read)
    platform=${2:?usage: edge-mark.sh read <platform>}
    mark="$(git rev-parse -q --verify "refs/edge/$platform^{commit}" || true)"
    [ -n "$mark" ] || exit 0
    if [ "$(git rev-parse "$mark^{tree}")" = "$EMPTY_TREE" ]; then
      shipped="$(git log -1 --format=%s "$mark")"
      git rev-parse -q --verify "$shipped^{commit}" > /dev/null \
        || { echo "::error::refs/edge/$platform records $shipped, which this clone lacks" >&2; exit 1; }
      echo "$shipped"
    else
      echo "$mark"
    fi
    ;;
  mark)
    platform=${2:?usage: edge-mark.sh mark <platform> <sha>}
    sha="$(git rev-parse --verify "${3:?usage: edge-mark.sh mark <platform> <sha>}^{commit}")"
    GIT_AUTHOR_NAME="github-actions[bot]" GIT_AUTHOR_EMAIL="41898282+github-actions[bot]@users.noreply.github.com" \
      GIT_COMMITTER_NAME="github-actions[bot]" GIT_COMMITTER_EMAIL="41898282+github-actions[bot]@users.noreply.github.com" \
      git commit-tree "$EMPTY_TREE" -m "$sha" -m "edge $platform"
    ;;
  *)
    echo "usage: edge-mark.sh read <platform> | mark <platform> <sha>" >&2
    exit 2
    ;;
esac

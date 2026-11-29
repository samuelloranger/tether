#!/usr/bin/env bash
# Reads and moves the edge marks: the commit each platform's last edge build shipped.
#
#   edge-mark.sh read <platform>          prints the shipped commit, nothing when there is none
#   edge-mark.sh mark <platform> <sha>    prints a mark commit recording <sha>
#
# refs/edge-marks/<platform> points at a mark commit: an empty tree, no parent, the shipped
# commit as its message. The workflow token cannot move a ref across a change to
# .github/workflows/ (GitHub wants the `workflows` permission for that), so the older
# refs/edge/<platform>, which pointed at the shipped commit itself, got stuck behind every
# workflow change. Creating a mark ref or moving it to another mark commit changes no file.
# Without a mark ref, the older ref is read.
#
# Works on the local refs; fetch refs/edge-marks/* and refs/edge/* first, then push `mark`'s
# output to refs/edge-marks/<platform>. `read` prints a recorded commit even when the clone
# lacks it (history rewritten since): the caller then finds it in no history and rebuilds.
set -euo pipefail

EMPTY_TREE=$(git hash-object -t tree /dev/null)

case "${1:-}" in
  read)
    platform=${2:?usage: edge-mark.sh read <platform>}
    mark="$(git rev-parse -q --verify "refs/edge-marks/$platform^{commit}" || true)"
    if [ -z "$mark" ]; then
      git rev-parse -q --verify "refs/edge/$platform^{commit}" || true
      exit 0
    fi
    [ "$(git rev-parse "$mark^{tree}")" = "$EMPTY_TREE" ] \
      || { echo "::error::refs/edge-marks/$platform is not a mark commit" >&2; exit 1; }
    shipped="$(git log -1 --format=%s "$mark")"
    [[ "$shipped" =~ ^[0-9a-f]{40}$ ]] \
      || { echo "::error::refs/edge-marks/$platform records '$shipped', not a commit id" >&2; exit 1; }
    echo "$shipped"
    ;;
  mark)
    platform=${2:?usage: edge-mark.sh mark <platform> <sha>}
    sha=${3:?usage: edge-mark.sh mark <platform> <sha>}
    [[ "$sha" =~ ^[0-9a-f]{40}$ ]] || { echo "::error::'$sha' is not a full commit id" >&2; exit 2; }
    GIT_AUTHOR_NAME="github-actions[bot]" GIT_AUTHOR_EMAIL="41898282+github-actions[bot]@users.noreply.github.com" \
      GIT_COMMITTER_NAME="github-actions[bot]" GIT_COMMITTER_EMAIL="41898282+github-actions[bot]@users.noreply.github.com" \
      git commit-tree "$EMPTY_TREE" -m "$sha" -m "edge $platform"
    ;;
  *)
    echo "usage: edge-mark.sh read <platform> | mark <platform> <sha>" >&2
    exit 2
    ;;
esac

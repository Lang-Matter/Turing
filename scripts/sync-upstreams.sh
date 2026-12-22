#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
declare -A branches=( [oh-my-openagent]=dev [oh-my-openagent-pi]=main [opencode]=dev [omo-desktop]=main )
for dir in oh-my-openagent oh-my-openagent-pi omo-desktop opencode; do
  branch="${branches[$dir]}"
  if [ -d "$dir/.git" ] || [ -f "$dir/.git" ]; then
    echo "== $dir ($branch)"
    git -C "$dir" fetch origin "$branch" >/dev/null 2>&1 || true
    git -C "$dir" pull --ff-only origin "$branch" >/dev/null 2>&1 || true
    if git -C "$dir" remote get-url upstream >/dev/null 2>&1; then
      git -C "$dir" fetch upstream "$branch" >/dev/null 2>&1 || true
      if git -C "$dir" rev-parse --verify "upstream/$branch" >/dev/null 2>&1; then
        git -C "$dir" merge --ff-only "upstream/$branch" >/dev/null 2>&1 || \
          git -C "$dir" rebase "upstream/$branch" >/dev/null 2>&1 || \
          echo "  (manual reconcile needed for $dir)"
      fi
    fi
    sha=$(git -C "$dir" rev-parse HEAD)
    git update-index --cacheinfo 160000,"$sha","$dir"
    echo "  pointer $dir -> $sha"
  else
    echo "== $dir (not checked out; run: git submodule update --init --depth 1 $dir)"
  fi
done
echo "Pointers updated in the index. Commit them to keep the umbrella in sync."

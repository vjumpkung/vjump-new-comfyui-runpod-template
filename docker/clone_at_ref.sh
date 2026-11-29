#!/usr/bin/env bash
# Build-time only (FR-IMG-8, D-51). usage: clone_at_ref.sh <url> <dir> <ref>
# An empty ref clones the default branch HEAD (legacy). A ref (SHA, tag or branch) is fetched
# alone at depth 1 and checked out on the default branch, which tracks origin, so `git pull`
# keeps working for custom_script.sh.
set -euo pipefail
if (( $# != 3 )); then echo "usage: clone_at_ref.sh <url> <dir> <ref>" >&2; exit 2; fi
url=$1 dir=$2 ref=$3
if [[ -z $ref ]]; then exec git clone --depth=1 "$url" "$dir"; fi
branch=$(git ls-remote --symref "$url" HEAD | awk '$1 == "ref:" && $3 == "HEAD" { sub("^refs/heads/", "", $2); print $2 }')
if [[ -z $branch ]]; then echo "clone_at_ref.sh: no default branch for $url" >&2; exit 1; fi
git init --quiet --initial-branch="$branch" "$dir"
git -C "$dir" remote add -t "$branch" origin "$url"
git -C "$dir" fetch --quiet --depth=1 origin "$ref"
git -C "$dir" checkout --quiet -B "$branch" FETCH_HEAD
git -C "$dir" update-ref "refs/remotes/origin/$branch" HEAD
git -C "$dir" remote set-head origin "$branch"
git -C "$dir" branch --quiet --set-upstream-to="origin/$branch"

#!/usr/bin/env bash
# Put the rulesets of .github/rulesets on GitHub (ADR-12, ADR-22): a ruleset with the same name is updated, a new one is
# created. Rulesets on GitHub that have no file here are left alone. Needs gh, logged in as an admin of the repository.
#
#   scripts/rulesets.sh [owner/repository]     default: the repository of this clone (gh repo view)
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

case ${1:-} in -h|--help) usage 0 ;; esac
require gh jq

repo=${1:-}
[ -n "$repo" ] || repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner) || die "no repository: give owner/repository"
existing=$(gh api "repos/$repo/rulesets" --paginate --jq '.[] | "\(.name)\t\(.id)"') || die "cannot read the rulesets of $repo"

for file in .github/rulesets/*.json; do
  name=$(jq -r .name "$file")
  id=$(printf '%s\n' "$existing" | awk -F '\t' -v n="$name" '$1 == n { print $2 }')
  if [ -n "$id" ]; then
    gh api --method PUT "repos/$repo/rulesets/$id" --input "$file" >/dev/null || die "cannot update $name on $repo"
    ok "updated $name on $repo"
  else
    gh api --method POST "repos/$repo/rulesets" --input "$file" >/dev/null || die "cannot create $name on $repo"
    ok "created $name on $repo"
  fi
done

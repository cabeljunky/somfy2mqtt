#!/usr/bin/env bash
# Check the name of a branch and the title of its pull request, which becomes the commit message on main (squash merge).
#
#   tests/names.sh <branch> <title>
#
# Branch: <type>/<what>, such as feat/cc1101-receiver, in lower case. Title: Conventional Commits, such as
# "feat(mqtt): tilt of venetian blinds" or "fix!: ...", at most 72 characters. Dependabot makes its own branches.
set -euo pipefail
[ $# -eq 2 ] || { sed -n '4p' "$0" | sed 's/^# *//' >&2; exit 2; }
types='feat|fix|docs|test|ci|build|refactor|perf|chore|revert'
failed=0
[[ $1 =~ ^(($types|feature)/[a-z0-9]+([._-][a-z0-9]+)*|dependabot/.+)$ ]] ||
  { echo "ERROR branch '$1': use <type>/<what>, such as feat/cc1101-receiver ($types)" >&2; failed=1; }
[[ $2 =~ ^($types)(\([a-z0-9-]+\))?!?:\ [^\ ].*$ ]] ||
  { echo "ERROR title '$2': use <type>(<scope>): <what>, such as 'feat(mqtt): tilt of venetian blinds' ($types)" >&2; failed=1; }
[ ${#2} -le 72 ] || { echo "ERROR title: ${#2} characters, at most 72" >&2; failed=1; }
[ $failed = 0 ] && echo "OK    branch and title"

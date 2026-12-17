#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Livspeil contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Every commit in BASE..HEAD, merges aside, carries a Signed-off-by line of
# its own author (the Developer Certificate of Origin, D110).
# Usage: .github/scripts/check-signoff.sh BASE HEAD

set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "usage: $0 BASE HEAD" >&2
    exit 2
fi

base=$(git rev-parse --verify --quiet --end-of-options "$1^{commit}") || { echo "no such commit: BASE" >&2; exit 2; }
head=$(git rev-parse --verify --quiet --end-of-options "$2^{commit}") || { echo "no such commit: HEAD" >&2; exit 2; }
commits=$(git rev-list --no-merges "$base..$head")

missing=0
for commit in $commits; do
    email=$(git show -s --no-mailmap --format=%ae "$commit")
    signed=$(git show -s --format='%(trailers:key=Signed-off-by,valueonly)' "$commit")
    if [ -z "$email" ] || ! grep -qiF -- "<$email>" <<<"$signed"; then
        echo "not signed off by its author: $commit"
        missing=1
    fi
done

if [ "$missing" -ne 0 ]; then
    echo "Sign your commits off with: git rebase --signoff BASE (see CONTRIBUTING.md, \"Sign-off\")."
    exit 1
fi
echo "Every commit is signed off."

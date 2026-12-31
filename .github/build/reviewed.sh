set -euo pipefail

commit=$(git rev-parse --verify 'HEAD^{commit}')
if ! git merge-base --is-ancestor "$commit" origin/main; then
    echo 'Only a revision from main can be published' >&2
    exit 1
fi
repo="repos/${GITHUB_REPOSITORY:?}"
head=$(gh api "$repo/commits/$commit/pulls" --jq ".[] | select(.base.ref == \"main\" and .merged_at != null and .merge_commit_sha == \"$commit\") | .head.sha")
if [[ ! $head =~ ^[0-9a-f]+$ || ${#head} != "${#commit}" ]]; then
    echo 'Expected a release commit merged through a pull request to main' >&2
    exit 1
fi
reviewed=$(gh api "$repo/commits/$head" --jq '.commit.tree.sha')
if [[ $reviewed != "$(git rev-parse 'HEAD^{tree}')" ]]; then
    echo 'The release differs from the reviewed tree; update the release branch and run CI again' >&2
    exit 1
fi
run=$(gh api "$repo/actions/workflows/ci.yml/runs?head_sha=$head&event=pull_request&per_page=1" \
    --jq '.workflow_runs[0] | select(.conclusion == "success") | .id')
if [[ ! $run =~ ^[0-9]+$ ]]; then
    echo 'The latest pull request CI run must have succeeded' >&2
    exit 1
fi
jobs=$(gh api "$repo/actions/runs/$run/jobs" --jq '[.jobs[] | select(.conclusion == "success") | .name]')
jq -e '(["check", "audit", "images"] - .) == []' <<< "$jobs" >/dev/null
echo "Release tree verified against CI run $run"

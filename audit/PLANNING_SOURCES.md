# Planning Sources & Audit Exclusions

## Authoritative Active Plan: GitHub
- Status: **CAPTURED**
- Repository: `jtanori/rust-admin`
- Details: Fetched milestones and issues (excluding PRs) for `jtanori/rust-admin` (issue limit: 1000).
- Warning: Older `gh` CLI detected (no `--slurp`); milestones are capped at the first 100.
- Artifacts (when captured):
  - `audit/GITHUB_PLAN.md` — milestone-grouped summary (requires `python3`)
  - `audit/github_milestones.json` — all milestones (open & closed)
  - `audit/github_issues.json` — all issues, excluding PRs (open & closed, with bodies)

## Intentionally Ignored Planning Docs
- Pattern: `docs/**/ADD-*.md`
- Reason: Raw planning docs with non-standard layouts; active tracking lives in GitHub milestones and issues.
- Matched files (filenames only; **contents were NOT read**): **7**
- Skip list: `audit/ignored_docs.txt`

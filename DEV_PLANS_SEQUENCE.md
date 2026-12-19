# Development Plans: Sequence of 5 Issues

## Overview
All plans follow the same template: Scope → Scope Decisions → File Map & API Plan → Test Plan → Out of Scope

---

## 1. #82 RestAiProvider: Preserve error distinctions from server
**Status**: New plan created (follow-up from PR #80)
**Effort**: Small (~1-2 days)

### Key Points
- Extend error parsing in `RestAiProvider.post_json()` for `"RATE_LIMITED"` and `"TIMEOUT"` codes
- Map HTTP 429 → `RateLimited`, 408 → `Timeout`
- Server (admin-axum) may need to return distinct status codes
- **Files**: `admin-rest/src/ai.rs`, `admin-axum/src/ai.rs` (if needed)

### Alignment
✅ Direct follow-up to PR #80 - completes the error handling story
✅ Uses existing response body parsing pattern

---

## 2. #83 PredictiveTextInput: Completion outlives draft/dismissal gaps
**Status**: New plan created (follow-up from PR #80)
**Effort**: Small (~1-2 days)

### Key Points
- Verify `Effect::watch` on `value` advances generation for parent updates
- Fix empty input: advance generation before early return
- Verify all `value.set()` paths update `last_known_value` first
- Clear suggestion/error on generation advance
- **Files**: `admin-ui/src/predictive_text_input.rs`

### Alignment
✅ Direct follow-up to PR #80 - fixes generation tracking gaps
✅ Builds on existing `suggestion_generation` and `last_known_value` patterns

---

## 3. #84 PredictiveTextInput: Improve operation authority over caller-owned draft
**Status**: New plan created (follow-up from PR #80)
**Effort**: Medium (~2-3 days)

### Key Points
- Add `improve_draft` to state to preserve displaced draft
- Show "Restore draft" when improve result discarded due to stale generation
- Add visual loading state during improve (disable input or spinner)
- **Files**: `admin-ui/src/predictive_text_input.rs`

### Alignment
✅ Direct follow-up to PR #80 - completes the improve UX
✅ Uses existing generation tracking for improve action

---

## 4. #79 Add measured TelemetryHud
**Status**: Existing detailed plan (child of #14)
**Effort**: Medium-Large (~3-5 days)

### Key Points
- `<TelemetryHud />` with `⌘.` toggle showing real FPS, memory (N/A if unavailable), cache/SSE counters
- No dependency cycles: pass telemetry sources as props, not imports
- New `admin-query` cache stats API + new `admin-ui/telemetry_hud.rs`
- **Files**: `admin-query/src/cache.rs`, `admin-ui/src/telemetry_hud.rs`, `examples/crm-demo/src/main.rs`

### Alignment
✅ New feature that observes the AI components we just built
✅ Uses provider pattern for telemetry sources (similar to AiProvider)
✅ No cycles - pure signal passing

---

## 5. #77 Add global federated search provider
**Status**: Existing detailed plan (child of #14)
**Effort**: Large (~5-7 days)

### Key Points
- New `SearchProvider` trait in `admin-core` (mirrors `AiProvider` pattern)
- Server endpoint `GET /api/_admin/search` with RBAC filtering
- `RestSearchProvider` WASM adapter (mirrors `RestAiProvider`)
- Extend `<CommandPalette />` with optional federated search
- **Files**: `admin-core/src/search.rs`, `admin-axum/src/search.rs`, `admin-rest/src/search.rs`, `admin-ui/src/command_palette.rs`

### Alignment
✅ Leverages the provider contract pattern we just established
✅ Extends CommandPalette (existing UI component)
✅ Uses same WASM adapter pattern as RestAiProvider
✅ Server-side auth/RBAC mandatory - consistent with admin-axum

---

## Sequence Dependencies

```
#82 ──────┐
#83 ──────┤  (independent, can run in parallel)
#84 ──────┘
    │
    ▼
#79 ──────► Uses admin-query (independent)
    │
    ▼
#77 ──────► Uses SearchProvider pattern (architecturally aligned)
```

## Recommendation

**Start with #82-84 in parallel** (small, same crate, same author context)
→ Then **#79** (new feature, builds on admin-query)
→ Then **#77** (largest, leverages provider pattern)

All plans are detailed and ready for implementation.

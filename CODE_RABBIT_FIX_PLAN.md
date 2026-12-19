# CodeRabbit Review Fix Plan

## In-Scope (Fix in this PR)

### 1. Duplicate endpoint slash in admin-rest
- **File**: `crates/admin-rest/src/ai.rs`
- **Issue**: URL construction adds duplicate slash when path starts with `/`
- **Fix**: Trim leading slash from path in `url()` method

### 2. Provider future WASM contract compatibility
- **Files**: `crates/admin-core/src/ai.rs`, `crates/admin-rest/src/ai.rs`
- **Issue**: `AiProvider` trait requires `Send` futures but browser HTTP futures are non-`Send`
- **Fix**: Use `async_trait` with `?Send` bound (already done), ensure WASM adapter properly uses `spawn_local`

### 3. Discard improvement results after newer edits
- **File**: `crates/admin-ui/src/predictive_text_input.rs`
- **Issue**: `Improve` action doesn't check generation before applying result
- **Fix**: Add generation tracking to improve action, discard if stale

### 4. Validate completions against every value revision
- **File**: `crates/admin-ui/src/predictive_text_input.rs`
- **Issue**: Parent updates don't advance generation, stale completions can apply
- **Fix**: Add effect to advance generation when `value` signal changes externally

### 4b. Discard pending completion when Escape dismisses suggestion
- **File**: `crates/admin-ui/src/predictive_text_input.rs`
- **Issue**: Escape only clears displayed suggestion, doesn't cancel pending request
- **Fix**: Advance generation on Escape to cancel pending completion

### 5. Decode error code from response body before status fallback
- **File**: `crates/admin-rest/src/ai.rs`
- **Issue**: Server returns error details in body but adapter only uses status code
- **Fix**: Parse JSON error response first, fall back to status-based mapping

### 6. Preserve complete uppercase mapping
- **File**: `crates/admin-core/src/ai.rs`
- **Issue**: `ch.to_uppercase().next()` only takes first char, loses multi-char mappings (e.g., "ﬃ" → "FFI")
- **Fix**: Append full uppercase mapping instead of first char

### 7. Exclude Shift+Tab from suggestion acceptance
- **File**: `crates/admin-ui/src/predictive_text_input.rs`
- **Issue**: Shift+Tab should preserve default reverse-focus behavior
- **Fix**: Check `!ev.shift_key()` in Tab handler

### 8. Keep Improve button visible while pending
- **File**: `crates/admin-ui/src/predictive_text_input.rs`
- **Issue**: `!state.is_improving.get()` hides button during request, prevents seeing "Improving..." state
- **Fix**: Remove visibility condition, rely on disabled state

### 9. Borrow suggestion before cloning
- **File**: `crates/admin-core/src/ai.rs`
- **Issue**: Double allocation when extracting suggestion from context JSON
- **Fix**: Use `as_ref()` to borrow, only allocate when value is string

---

## Follow-up Issues (Out of Scope)

### 1. RestAiProvider error distinction preservation
- Server distinguishes throttling (429) from not configured (503) but both return 503
- Adapter conflates timeout with upstream failure
- Adapter conflates invalid credential with missing session

### 2. Completion outlives draft gaps
- Parent updates to controlled value don't advance generation
- Clearing field returns before advancing generation

### 3. Improve operation authority over caller-owned draft
- Improve captures text at start, leaves field editable
- Writes result without checking if draft changed
- Parent receives normal field-change event, no draft recovery

---
//! Guided onboarding tour overlay with selector-bound spotlight steps.
//!
//! `<GuidedTourOverlay />` renders a step-by-step tooltip anchored to a DOM
//! selector, with a spotlight cutout, focus trap, escape/skip handling, and
//! best-effort versioned `localStorage` progress persistence.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_arch = "wasm32")]
use crate::utils::WindowKeyListener;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::closure::Closure;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

/// Default storage key for guided-tour progress. Progress is scoped to the
/// storage key rather than the step list, so hosts mounting multiple
/// independent tours should pass a distinct `storage_key` per tour.
pub const DEFAULT_TOUR_STORAGE_KEY: &str = "rust-admin:guided-tour:v1";
/// Current persisted progress schema version.
pub const TOUR_PROGRESS_VERSION: u8 = 1;
/// Minimum inset between the tooltip and viewport edges, in CSS pixels.
pub const TOUR_VIEWPORT_MARGIN: f64 = 12.0;
const TOOLTIP_GAP: f64 = 12.0;
static GUIDED_TOUR_SEQ: AtomicU64 = AtomicU64::new(1);

/// Preferred side of the target where the tooltip should appear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TourPlacement {
    #[default]
    Auto,
    Top,
    Bottom,
    Left,
    Right,
}

/// A single selector-bound tour step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TourStep {
    pub id: String,
    pub selector: String,
    pub title: String,
    pub body: String,
    pub placement: TourPlacement,
}

impl TourStep {
    /// Creates a step with automatic tooltip placement.
    pub fn new(
        id: impl Into<String>,
        selector: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            selector: selector.into(),
            title: title.into(),
            body: body.into(),
            placement: TourPlacement::Auto,
        }
    }

    /// Sets the preferred tooltip placement.
    pub fn placement(mut self, placement: TourPlacement) -> Self {
        self.placement = placement;
        self
    }
}

/// Why the host closed the tour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TourCloseReason {
    Completed,
    Skipped,
}

/// Optional label overrides; missing fields fall back to i18n keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TourLabels {
    pub back: Option<String>,
    pub next: Option<String>,
    pub skip: Option<String>,
    pub finish: Option<String>,
    pub target_missing: Option<String>,
}

/// Persisted progress for a tour.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TourProgress {
    #[serde(default)]
    pub completed_steps: Vec<String>,
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub skipped: bool,
}

/// Outcome of decoding raw saved-tour JSON from browser storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedTourProgress {
    Loaded(TourProgress),
    UnsupportedVersion(u8),
    Invalid,
}

#[derive(Serialize)]
struct TourProgressEnvelopeRef<'a> {
    version: u8,
    completed_steps: &'a [String],
    finished: bool,
    skipped: bool,
}

#[derive(Deserialize)]
struct TourProgressEnvelope {
    version: u8,
    #[serde(default)]
    completed_steps: Vec<String>,
    #[serde(default)]
    finished: bool,
    #[serde(default)]
    skipped: bool,
}

#[derive(Deserialize)]
struct VersionProbe {
    version: u64,
}

/// Serializes progress inside a versioned envelope.
pub fn serialize_tour_progress(progress: &TourProgress) -> Option<String> {
    serde_json::to_string(&TourProgressEnvelopeRef {
        version: TOUR_PROGRESS_VERSION,
        completed_steps: &progress.completed_steps,
        finished: progress.finished,
        skipped: progress.skipped,
    })
    .ok()
}

/// Decodes raw tour progress JSON, flagging unsupported schema versions.
pub fn deserialize_tour_progress(raw: &str) -> DecodedTourProgress {
    if let Ok(envelope) = serde_json::from_str::<TourProgressEnvelope>(raw) {
        return if (1..=TOUR_PROGRESS_VERSION).contains(&envelope.version) {
            DecodedTourProgress::Loaded(TourProgress {
                completed_steps: envelope.completed_steps,
                finished: envelope.finished,
                skipped: envelope.skipped,
            })
        } else {
            DecodedTourProgress::UnsupportedVersion(envelope.version)
        };
    }
    if let Ok(probe) = serde_json::from_str::<VersionProbe>(raw) {
        let current = u64::from(TOUR_PROGRESS_VERSION);
        if probe.version == 0 || probe.version > current {
            let clamped = u8::try_from(probe.version).unwrap_or(u8::MAX);
            return DecodedTourProgress::UnsupportedVersion(clamped);
        }
        return DecodedTourProgress::Invalid;
    }
    DecodedTourProgress::Invalid
}

fn local_storage() -> Option<web_sys::Storage> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.local_storage().ok().flatten()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Loads persisted progress best-effort. Corruption, unsupported versions, or
/// unavailable storage yield empty progress so the tour can still run.
pub fn load_tour_progress(storage_key: &str) -> TourProgress {
    let Some(storage) = local_storage() else {
        return TourProgress::default();
    };
    let Ok(Some(raw)) = storage.get_item(storage_key) else {
        return TourProgress::default();
    };
    match deserialize_tour_progress(&raw) {
        DecodedTourProgress::Loaded(progress) => progress,
        DecodedTourProgress::UnsupportedVersion(_) | DecodedTourProgress::Invalid => {
            TourProgress::default()
        }
    }
}

/// Merges incoming progress with a snapshot already stored under the same key.
///
/// Completion is monotonic: completed step ids are unioned (preserving the
/// stored order first) and terminal `finished`/`skipped` flags are only ever
/// turned on. A stale tab saving earlier progress therefore cannot erase a
/// peer tab's completion. This is still best-effort because `localStorage`
/// offers no atomic read-modify-write across tabs.
pub fn merge_tour_progress(stored: &TourProgress, incoming: &TourProgress) -> TourProgress {
    let mut completed_steps = stored.completed_steps.clone();
    for id in &incoming.completed_steps {
        if !completed_steps.iter().any(|existing| existing == id) {
            completed_steps.push(id.clone());
        }
    }
    TourProgress {
        completed_steps,
        finished: stored.finished || incoming.finished,
        skipped: stored.skipped || incoming.skipped,
    }
}

/// Persists progress best-effort. Refuses to overwrite a newer/unsupported
/// schema version, reconciles with any current same-key snapshot via
/// [`merge_tour_progress`], and returns `false` when storage is unavailable or
/// fails.
pub fn persist_tour_progress(storage_key: &str, progress: &TourProgress) -> bool {
    let Some(storage) = local_storage() else {
        return false;
    };
    let stored = match storage.get_item(storage_key).ok().flatten() {
        Some(raw) => match deserialize_tour_progress(&raw) {
            DecodedTourProgress::Loaded(existing) => Some(existing),
            DecodedTourProgress::UnsupportedVersion(_) => return false,
            DecodedTourProgress::Invalid => None,
        },
        None => None,
    };
    let merged = stored
        .as_ref()
        .map(|existing| merge_tour_progress(existing, progress))
        .unwrap_or_else(|| progress.clone());
    let Some(json) = serialize_tour_progress(&merged) else {
        return false;
    };
    storage.set_item(storage_key, &json).is_ok()
}

/// Returns `true` when the tour was finished or skipped.
pub fn is_tour_completed(storage_key: &str) -> bool {
    let progress = load_tour_progress(storage_key);
    progress.finished || progress.skipped
}

/// Target element rectangle in viewport coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TargetRect {
    pub top: f64,
    pub left: f64,
    pub width: f64,
    pub height: f64,
}

impl TargetRect {
    fn is_usable(&self) -> bool {
        self.top.is_finite()
            && self.left.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }
}

/// Viewport dimensions in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
}

/// Measured tooltip dimensions in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TooltipSize {
    pub width: f64,
    pub height: f64,
}

/// Resolved tooltip position and spotlight rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TourLayout {
    pub placement: TourPlacement,
    pub tooltip_left: f64,
    pub tooltip_top: f64,
    pub centered: bool,
    pub spotlight: Option<TargetRect>,
}

fn side_preference(requested: TourPlacement) -> TourPlacement {
    if requested == TourPlacement::Auto {
        TourPlacement::Bottom
    } else {
        requested
    }
}

fn opposite(placement: TourPlacement) -> TourPlacement {
    match placement {
        TourPlacement::Top => TourPlacement::Bottom,
        TourPlacement::Bottom => TourPlacement::Top,
        TourPlacement::Left => TourPlacement::Right,
        TourPlacement::Right => TourPlacement::Left,
        TourPlacement::Auto => TourPlacement::Bottom,
    }
}

fn candidate_position(
    placement: TourPlacement,
    target: TargetRect,
    tooltip: TooltipSize,
) -> (f64, f64) {
    let centered_left = target.left + (target.width - tooltip.width) / 2.0;
    let centered_top = target.top + (target.height - tooltip.height) / 2.0;
    match placement {
        TourPlacement::Top => (centered_left, target.top - TOOLTIP_GAP - tooltip.height),
        TourPlacement::Bottom => (centered_left, target.top + target.height + TOOLTIP_GAP),
        TourPlacement::Left => (target.left - TOOLTIP_GAP - tooltip.width, centered_top),
        TourPlacement::Right => (target.left + target.width + TOOLTIP_GAP, centered_top),
        TourPlacement::Auto => candidate_position(TourPlacement::Bottom, target, tooltip),
    }
}

fn fits_viewport(
    left: f64,
    top: f64,
    tooltip: TooltipSize,
    viewport: Viewport,
    margin: f64,
) -> bool {
    left >= margin
        && top >= margin
        && left + tooltip.width <= viewport.width - margin
        && top + tooltip.height <= viewport.height - margin
}

fn clamp_axis(value: f64, viewport_size: f64, tooltip_size: f64, margin: f64) -> f64 {
    let max = (viewport_size - tooltip_size - margin).max(margin);
    value.clamp(margin, max)
}

fn available_space(placement: TourPlacement, target: TargetRect, viewport: Viewport) -> f64 {
    match placement {
        TourPlacement::Top => target.top,
        TourPlacement::Bottom => viewport.height - (target.top + target.height),
        TourPlacement::Left => target.left,
        TourPlacement::Right => viewport.width - (target.left + target.width),
        TourPlacement::Auto => 0.0,
    }
}

/// Computes the tooltip position from the target rectangle, falling back to a
/// centered tooltip with no spotlight when the target is missing or zero-area.
pub fn compute_tour_layout(
    target: Option<TargetRect>,
    viewport: Viewport,
    tooltip: TooltipSize,
    requested: TourPlacement,
    margin: f64,
) -> TourLayout {
    let margin = if margin.is_finite() && margin >= 0.0 {
        margin
    } else {
        0.0
    };
    let tooltip = TooltipSize {
        width: tooltip.width.max(0.0),
        height: tooltip.height.max(0.0),
    };
    let centered_left = clamp_axis(
        (viewport.width - tooltip.width) / 2.0,
        viewport.width,
        tooltip.width,
        margin,
    );
    let centered_top = clamp_axis(
        (viewport.height - tooltip.height) / 2.0,
        viewport.height,
        tooltip.height,
        margin,
    );

    let Some(target) = target.filter(TargetRect::is_usable) else {
        return TourLayout {
            placement: requested,
            tooltip_left: centered_left,
            tooltip_top: centered_top,
            centered: true,
            spotlight: None,
        };
    };

    let mut placement = side_preference(requested);
    let (mut left, mut top) = candidate_position(placement, target, tooltip);

    if requested == TourPlacement::Auto {
        let order = [
            TourPlacement::Bottom,
            TourPlacement::Top,
            TourPlacement::Right,
            TourPlacement::Left,
        ];
        let chosen = order
            .iter()
            .copied()
            .find(|candidate| {
                let (candidate_left, candidate_top) =
                    candidate_position(*candidate, target, tooltip);
                fits_viewport(candidate_left, candidate_top, tooltip, viewport, margin)
            })
            .unwrap_or_else(|| {
                order
                    .iter()
                    .copied()
                    .max_by(|a, b| {
                        available_space(*a, target, viewport)
                            .partial_cmp(&available_space(*b, target, viewport))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .unwrap_or(TourPlacement::Bottom)
            });
        placement = chosen;
        let (chosen_left, chosen_top) = candidate_position(chosen, target, tooltip);
        left = chosen_left;
        top = chosen_top;
    } else if !fits_viewport(left, top, tooltip, viewport, margin) {
        let flipped = opposite(placement);
        let (flipped_left, flipped_top) = candidate_position(flipped, target, tooltip);
        if fits_viewport(flipped_left, flipped_top, tooltip, viewport, margin) {
            placement = flipped;
            left = flipped_left;
            top = flipped_top;
        }
    }

    TourLayout {
        placement,
        tooltip_left: clamp_axis(left, viewport.width, tooltip.width, margin),
        tooltip_top: clamp_axis(top, viewport.height, tooltip.height, margin),
        centered: false,
        spotlight: Some(target),
    }
}

/// Picks the starting step index, honoring an explicit override and otherwise
/// resuming at the first uncompleted step.
pub fn initial_step_index(
    steps: &[TourStep],
    progress: &TourProgress,
    start_step: Option<usize>,
) -> usize {
    if steps.is_empty() {
        return 0;
    }
    if let Some(start) = start_step {
        return start.min(steps.len() - 1);
    }
    steps
        .iter()
        .position(|step| !progress.completed_steps.iter().any(|id| id == &step.id))
        .unwrap_or(0)
}

/// Index of the next step, or `None` on the last step.
pub fn next_step_index(current: usize, total: usize) -> Option<usize> {
    (current + 1 < total).then_some(current + 1)
}

/// Index of the previous step, clamped at the first step.
pub fn previous_step_index(current: usize) -> usize {
    current.saturating_sub(1)
}

/// Marks `step_id` completed without duplicating existing entries.
pub fn progress_for_step(progress: &TourProgress, step_id: &str) -> TourProgress {
    let mut next = progress.clone();
    if !next.completed_steps.iter().any(|id| id == step_id) {
        next.completed_steps.push(step_id.to_string());
    }
    next
}

/// Marks every step completed and the tour finished.
pub fn progress_for_finish(steps: &[TourStep], progress: &TourProgress) -> TourProgress {
    let mut next = progress.clone();
    for step in steps {
        if !next.completed_steps.iter().any(|id| id == &step.id) {
            next.completed_steps.push(step.id.clone());
        }
    }
    next.finished = true;
    next.skipped = false;
    next
}

/// Marks the tour skipped while preserving completed steps.
pub fn progress_for_skip(progress: &TourProgress) -> TourProgress {
    let mut next = progress.clone();
    next.skipped = true;
    next
}

#[cfg(target_arch = "wasm32")]
fn current_viewport() -> Viewport {
    let Some(window) = web_sys::window() else {
        return Viewport::default();
    };
    let width = window
        .inner_width()
        .ok()
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0);
    let height = window
        .inner_height()
        .ok()
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0);
    Viewport { width, height }
}

#[cfg(not(target_arch = "wasm32"))]
fn current_viewport() -> Viewport {
    Viewport::default()
}

#[cfg(target_arch = "wasm32")]
fn measure_target(
    selector: &str,
    scroll_into_view: bool,
    target_rect: RwSignal<Option<TargetRect>>,
    viewport: RwSignal<Viewport>,
) {
    let next_viewport = current_viewport();
    if viewport
        .try_get_untracked()
        .is_some_and(|current| current != next_viewport)
    {
        let _ = viewport.try_set(next_viewport);
    }
    let clear_target = || {
        if target_rect
            .try_get_untracked()
            .is_some_and(|current| current.is_some())
        {
            let _ = target_rect.try_set(None);
        }
    };
    let Some(window) = web_sys::window() else {
        clear_target();
        return;
    };
    let Some(document) = window.document() else {
        clear_target();
        return;
    };
    let element = if selector.trim().is_empty() {
        None
    } else {
        document.query_selector(selector).ok().flatten()
    };
    let Some(element) = element else {
        clear_target();
        return;
    };
    if scroll_into_view {
        element.scroll_into_view();
    }
    let rect = element.get_bounding_client_rect();
    let measured = TargetRect {
        top: rect.top(),
        left: rect.left(),
        width: rect.width(),
        height: rect.height(),
    };
    let next = measured.is_usable().then_some(measured);
    if target_rect
        .try_get_untracked()
        .is_some_and(|current| current != next)
    {
        let _ = target_rect.try_set(next);
    }
}

#[cfg(target_arch = "wasm32")]
struct TourListeners {
    window: web_sys::Window,
    on_scroll: Closure<dyn FnMut(web_sys::Event)>,
    on_resize: Closure<dyn FnMut(web_sys::Event)>,
}

#[cfg(target_arch = "wasm32")]
impl TourListeners {
    fn new(
        selector: String,
        target_rect: RwSignal<Option<TargetRect>>,
        viewport: RwSignal<Viewport>,
    ) -> Option<Self> {
        let window = web_sys::window()?;
        let selector_for_scroll = selector.clone();
        let on_scroll = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            measure_target(&selector_for_scroll, false, target_rect, viewport);
        });
        let on_resize = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            measure_target(&selector, false, target_rect, viewport);
        });
        let options = web_sys::AddEventListenerOptions::new();
        options.set_capture(true);
        options.set_passive(true);
        window
            .add_event_listener_with_callback_and_add_event_listener_options(
                "scroll",
                on_scroll.as_ref().unchecked_ref(),
                &options,
            )
            .ok()?;
        window
            .add_event_listener_with_callback_and_add_event_listener_options(
                "resize",
                on_resize.as_ref().unchecked_ref(),
                &options,
            )
            .ok()?;
        Some(Self {
            window,
            on_scroll,
            on_resize,
        })
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for TourListeners {
    fn drop(&mut self) {
        let _ = self.window.remove_event_listener_with_callback_and_bool(
            "scroll",
            self.on_scroll.as_ref().unchecked_ref(),
            true,
        );
        let _ = self.window.remove_event_listener_with_callback_and_bool(
            "resize",
            self.on_resize.as_ref().unchecked_ref(),
            true,
        );
    }
}

#[cfg(target_arch = "wasm32")]
fn active_html_element() -> Option<web_sys::HtmlElement> {
    let active = web_sys::window()?.document()?.active_element()?;
    active.dyn_into::<web_sys::HtmlElement>().ok()
}

#[cfg(target_arch = "wasm32")]
fn remaining_tour_tooltip(own_tour_id: &str) -> Option<web_sys::HtmlElement> {
    let document = web_sys::window()?.document()?;
    let list = document
        .query_selector_all(r#"[data-guided-tour="open"]"#)
        .ok()?;
    let mut candidate: Option<web_sys::Element> = None;
    for index in 0..list.length() {
        let Some(node) = list.item(index) else {
            continue;
        };
        let Ok(element) = node.dyn_into::<web_sys::Element>() else {
            continue;
        };
        if element.get_attribute("data-guided-tour-id").as_deref() == Some(own_tour_id) {
            continue;
        }
        candidate = Some(element);
    }
    candidate?
        .query_selector(r#"[data-guided-tour-tooltip="true"]"#)
        .ok()
        .flatten()?
        .dyn_into::<web_sys::HtmlElement>()
        .ok()
}

/// Restores focus when the tour deactivates or is disposed. If another tour is
/// still open (this tour was covered), focus moves to that tour's tooltip
/// instead of the page element behind it. `restore` consumes the element so
/// focus is restored once.
#[cfg(target_arch = "wasm32")]
struct FocusRestoreGuard {
    tour_id: String,
    element: Option<web_sys::HtmlElement>,
}

#[cfg(target_arch = "wasm32")]
impl FocusRestoreGuard {
    fn new(tour_id: String) -> Self {
        Self {
            tour_id,
            element: None,
        }
    }

    fn capture(&mut self) {
        self.element = active_html_element();
    }

    fn restore(&mut self) {
        let Some(element) = self.element.take() else {
            return;
        };
        if let Some(tooltip) = remaining_tour_tooltip(&self.tour_id) {
            let _ = tooltip.focus();
        } else {
            let _ = element.focus();
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for FocusRestoreGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(target_arch = "wasm32")]
fn focusable_in(container: &web_sys::Element) -> Vec<web_sys::HtmlElement> {
    const FOCUSABLE_SELECTOR: &str = "button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex=\"-1\"])";
    let mut out = Vec::new();
    let Ok(list) = container.query_selector_all(FOCUSABLE_SELECTOR) else {
        return out;
    };
    for index in 0..list.length() {
        let Some(node) = list.item(index) else {
            continue;
        };
        if let Ok(element) = node.dyn_into::<web_sys::HtmlElement>() {
            out.push(element);
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
fn cycle_tooltip_focus(container: &web_sys::HtmlElement, backwards: bool) {
    let focusables = focusable_in(container);
    if focusables.is_empty() {
        let _ = container.focus();
        return;
    }
    let active = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.active_element());
    let active_node: Option<&web_sys::Node> = active.as_ref().map(|element| {
        let node: &web_sys::Node = element.as_ref();
        node
    });
    let current = active_node.and_then(|node| {
        focusables.iter().position(|focusable| {
            let focusable_node: &web_sys::Node = focusable.as_ref();
            focusable_node.is_same_node(Some(node))
        })
    });
    let len = focusables.len();
    let next = match (current, backwards) {
        (Some(index), false) => (index + 1) % len,
        (Some(index), true) => (index + len - 1) % len,
        (None, false) => 0,
        (None, true) => len - 1,
    };
    let _ = focusables[next].focus();
}

#[cfg(target_arch = "wasm32")]
fn is_tour_topmost(tour_id: &str) -> bool {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return true;
    };
    let Ok(list) = document.query_selector_all(r#"[data-guided-tour="open"]"#) else {
        return true;
    };
    let mut last: Option<web_sys::Element> = None;
    for index in 0..list.length() {
        let Some(node) = list.item(index) else {
            continue;
        };
        if let Ok(element) = node.dyn_into::<web_sys::Element>() {
            last = Some(element);
        }
    }
    last.and_then(|element| element.get_attribute("data-guided-tour-id"))
        .is_none_or(|id| id == tour_id)
}

/// `<GuidedTourOverlay />` renders a selector-bound spotlight tour while
/// `is_open` is true. The host owns opening/closing; this component never
/// mutates `is_open` and invokes `on_close` on Finish/Skip/Escape.
#[component]
pub fn GuidedTourOverlay(
    #[prop(into)] steps: Vec<TourStep>,
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<TourCloseReason>,
    /// Overrides the versioned `localStorage` record key. Progress is scoped to
    /// this key; pass a distinct key for each independent tour.
    #[prop(into, optional)]
    storage_key: Option<String>,
    #[prop(optional)] start_step: Option<usize>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] labels: Option<TourLabels>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let resolved_storage_key = storage_key.unwrap_or_else(|| DEFAULT_TOUR_STORAGE_KEY.to_string());
    let storage_key = StoredValue::new(resolved_storage_key);
    let tour_id = StoredValue::new(format!(
        "guided-tour-{}",
        GUIDED_TOUR_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let labels = StoredValue::new(labels.unwrap_or_default());
    let progress = RwSignal::new(load_tour_progress(&storage_key.get_value()));
    let initial_index = initial_step_index(&steps, &progress.get_untracked(), start_step);
    let step_index = RwSignal::new(initial_index);
    let steps = StoredValue::new(steps);

    let target_rect = RwSignal::new(Option::<TargetRect>::None);
    let tooltip_size = RwSignal::new(TooltipSize {
        width: 320.0,
        height: 160.0,
    });
    let viewport = RwSignal::new(current_viewport());
    let tooltip_ref = NodeRef::<leptos::html::Div>::new();

    let is_active = Signal::derive(move || {
        if !is_open.get() {
            return false;
        }
        if disabled.map(|signal| signal.get()).unwrap_or(false) {
            return false;
        }
        steps.with_value(|list| !list.is_empty())
    });

    #[cfg(target_arch = "wasm32")]
    {
        let focus_restore = StoredValue::new_local(FocusRestoreGuard::new(tour_id.get_value()));
        let key_listener = StoredValue::new_local(Option::<WindowKeyListener>::None);
        let listeners = StoredValue::new_local(Option::<TourListeners>::None);

        Effect::new(move |prev: Option<(bool, usize)>| {
            let (was_active, previous_index) = prev.unwrap_or((false, usize::MAX));
            let active = is_active.get();
            let index = step_index.get();

            if active {
                if !was_active {
                    if let Some(mut slot) = focus_restore.try_write_value() {
                        slot.capture();
                    }
                    let listener = WindowKeyListener::new(move |event: web_sys::KeyboardEvent| {
                        if event.default_prevented() || event.is_composing() {
                            return;
                        }
                        if !is_active.try_get_untracked().unwrap_or(false) {
                            return;
                        }
                        let topmost = tour_id.with_value(|id| is_tour_topmost(id));
                        if !topmost {
                            return;
                        }
                        match event.key().as_str() {
                            "Escape" => {
                                event.prevent_default();
                                let next = progress_for_skip(&progress.get_untracked());
                                persist_tour_progress(&storage_key.get_value(), &next);
                                progress.set(next);
                                let _ = on_close.try_run(TourCloseReason::Skipped);
                            }
                            "Tab" => {
                                event.prevent_default();
                                if let Some(container) = tooltip_ref.get_untracked() {
                                    cycle_tooltip_focus(&container, event.shift_key());
                                }
                            }
                            _ => {}
                        }
                    });
                    if let Some(mut slot) = key_listener.try_write_value() {
                        *slot = listener;
                    }
                }

                if !was_active || previous_index != index {
                    let selector = steps.with_value(|list| {
                        list.get(index)
                            .map(|step| step.selector.clone())
                            .unwrap_or_default()
                    });
                    measure_target(&selector, true, target_rect, viewport);
                    if let Some(mut slot) = listeners.try_write_value() {
                        *slot = TourListeners::new(selector, target_rect, viewport);
                    }
                    request_animation_frame(move || {
                        if !is_active.try_get_untracked().unwrap_or(false) {
                            return;
                        }
                        if let Some(container) = tooltip_ref.get_untracked() {
                            let width = container.offset_width();
                            let height = container.offset_height();
                            if width > 0 && height > 0 {
                                let next = TooltipSize {
                                    width: f64::from(width),
                                    height: f64::from(height),
                                };
                                if tooltip_size
                                    .try_get_untracked()
                                    .is_some_and(|current| current != next)
                                {
                                    let _ = tooltip_size.try_set(next);
                                }
                            }
                            let _ = container.focus();
                        }
                    });
                }
            } else if was_active {
                if let Some(mut slot) = key_listener.try_write_value() {
                    *slot = None;
                }
                if let Some(mut slot) = listeners.try_write_value() {
                    *slot = None;
                }
                if let Some(mut slot) = focus_restore.try_write_value() {
                    slot.restore();
                }
            }

            (active, index)
        });

        // Re-measure only the tooltip when the viewport or step changes so a
        // narrowed viewport's wrapped body updates placement without moving
        // focus (focus movement stays tied to open/step transitions above).
        Effect::new(move |_| {
            let active = is_active.get();
            let _step = step_index.get();
            let _viewport = viewport.get();
            if !active {
                return;
            }
            request_animation_frame(move || {
                if !is_active.try_get_untracked().unwrap_or(false) {
                    return;
                }
                if let Some(container) = tooltip_ref.get_untracked() {
                    let width = container.offset_width();
                    let height = container.offset_height();
                    if width > 0 && height > 0 {
                        let next = TooltipSize {
                            width: f64::from(width),
                            height: f64::from(height),
                        };
                        if tooltip_size
                            .try_get_untracked()
                            .is_some_and(|current| current != next)
                        {
                            let _ = tooltip_size.try_set(next);
                        }
                    }
                }
            });
        });
    }

    view! {
        {move || {
            if !is_active.get() {
                return view! { <span class="hidden" /> }.into_any();
            }
            let total = steps.with_value(Vec::len);
            if total == 0 {
                return view! { <span class="hidden" /> }.into_any();
            }
            let index = step_index.get().min(total - 1);
            let step = steps.with_value(|list| list[index].clone());
            let layout = compute_tour_layout(
                target_rect.get(),
                viewport.get(),
                tooltip_size.get(),
                step.placement,
                TOUR_VIEWPORT_MARGIN,
            );
            let title_id = format!("{}-step-title", tour_id.get_value());
            let body_id = format!("{}-step-body", tour_id.get_value());
            let current_str = (index + 1).to_string();
            let total_str = total.to_string();
            let progress_text = i18n.tf(
                "tour.step_progress",
                &[("current", &current_str), ("total", &total_str)],
            );
            let back_text = labels
                .with_value(|value| value.back.clone())
                .unwrap_or_else(|| i18n.t("action.back"));
            let next_text = labels
                .with_value(|value| value.next.clone())
                .unwrap_or_else(|| i18n.t("action.next"));
            let skip_text = labels
                .with_value(|value| value.skip.clone())
                .unwrap_or_else(|| i18n.t("action.skip"));
            let finish_text = labels
                .with_value(|value| value.finish.clone())
                .unwrap_or_else(|| i18n.t("action.finish"));
            let missing_text = labels
                .with_value(|value| value.target_missing.clone())
                .unwrap_or_else(|| i18n.t("tour.target_missing"));
            let is_last = index + 1 >= total;
            let spotlight_view = if let Some(spot) = layout.spotlight {
                view! {
                    <div
                        class="pointer-events-none fixed rounded-lg ring-2 ring-indigo-400 transition-all"
                        style=format!(
                            "left: {}px; top: {}px; width: {}px; height: {}px; box-shadow: 0 0 0 9999px rgba(0, 0, 0, 0.55);",
                            spot.left, spot.top, spot.width, spot.height
                        )
                    ></div>
                }
                .into_any()
            } else {
                view! { <div class="pointer-events-none fixed inset-0 bg-black/55"></div> }.into_any()
            };
            let base_button = format!(
                "inline-flex h-8 cursor-pointer items-center justify-center rounded-md px-3 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40 {}",
                crate::utils::FOCUS_RING
            );
            let back_class = format!("{base_button} bg-zinc-100 text-zinc-700 hover:bg-zinc-200 dark:bg-zinc-800 dark:text-zinc-100 dark:hover:bg-zinc-700");
            let skip_class = format!("{base_button} text-zinc-500 hover:bg-zinc-100 hover:text-zinc-800 dark:text-zinc-400 dark:hover:bg-zinc-800 dark:hover:text-zinc-100");
            let next_class = format!("{base_button} bg-indigo-600 text-white hover:bg-indigo-500");
            let finish_class = format!("{base_button} bg-emerald-600 text-white hover:bg-emerald-500");
            let tour_id_value = tour_id.get_value();

            view! {
                <div
                    class=format!("fixed inset-0 z-[80] {}", class)
                    data-dialog-open="true"
                    data-guided-tour="open"
                    data-guided-tour-id=tour_id_value
                >
                    {spotlight_view}
                    <div
                        node_ref=tooltip_ref
                        role="dialog"
                        aria-modal="true"
                        aria-labelledby=title_id.clone()
                        aria-describedby=body_id.clone()
                        tabindex="-1"
                        data-guided-tour-tooltip="true"
                        class="pointer-events-auto fixed z-[81] w-80 max-w-[calc(100vw-2rem)] rounded-xl border border-zinc-200 bg-white p-4 text-zinc-900 shadow-2xl focus:outline-none dark:border-zinc-700 dark:bg-zinc-950 dark:text-zinc-100"
                        style=format!(
                            "left: {}px; top: {}px; max-height: calc(100vh - {}px); overflow-y: auto;",
                            layout.tooltip_left,
                            layout.tooltip_top,
                            TOUR_VIEWPORT_MARGIN * 2.0,
                        )
                    >
                        <p class="font-mono text-[10px] font-semibold uppercase tracking-wider text-indigo-500 dark:text-indigo-400">
                            {progress_text}
                        </p>
                        <h3 id=title_id.clone() class="mt-1 text-sm font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                            {step.title.clone()}
                        </h3>
                        <p id=body_id.clone() class="mt-1 text-xs leading-relaxed text-zinc-600 dark:text-zinc-400">
                            {step.body.clone()}
                        </p>
                        {if layout.centered {
                            Some(view! {
                                <p role="status" class="mt-2 rounded-md bg-amber-50 px-2 py-1 text-[11px] text-amber-700 dark:bg-amber-950/40 dark:text-amber-300">
                                    {missing_text}
                                </p>
                            })
                        } else {
                            None
                        }}
                        <div class="mt-4 flex items-center justify-between gap-2 border-t border-zinc-100 pt-3 dark:border-zinc-800">
                            <div class="flex items-center gap-1">
                                <button
                                    type="button"
                                    class=back_class
                                    disabled=index == 0
                                    on:click=move |_| {
                                        let current = step_index.get_untracked();
                                        step_index.set(previous_step_index(current));
                                    }
                                >
                                    {back_text}
                                </button>
                                <button
                                    type="button"
                                    class=skip_class
                                    on:click=move |_| {
                                        let next = progress_for_skip(&progress.get_untracked());
                                        persist_tour_progress(&storage_key.get_value(), &next);
                                        progress.set(next);
                                        let _ = on_close.try_run(TourCloseReason::Skipped);
                                    }
                                >
                                    {skip_text}
                                </button>
                            </div>
                            {if is_last {
                                view! {
                                    <button
                                        type="button"
                                        class=finish_class
                                        on:click=move |_| {
                                            let all_steps = steps.with_value(|list| list.clone());
                                            let next = progress_for_finish(&all_steps, &progress.get_untracked());
                                            persist_tour_progress(&storage_key.get_value(), &next);
                                            progress.set(next);
                                            let _ = on_close.try_run(TourCloseReason::Completed);
                                        }
                                    >
                                        {finish_text}
                                    </button>
                                }
                                .into_any()
                            } else {
                                view! {
                                    <button
                                        type="button"
                                        class=next_class
                                        on:click=move |_| {
                                            let current = step_index.get_untracked();
                                            let total = steps.with_value(|list| list.len());
                                            if let Some(step_id) = steps.with_value(|list| {
                                                list.get(current).map(|step| step.id.clone())
                                            }) {
                                                let next = progress_for_step(&progress.get_untracked(), &step_id);
                                                persist_tour_progress(&storage_key.get_value(), &next);
                                                progress.set(next);
                                            }
                                            if let Some(next) = next_step_index(current, total) {
                                                step_index.set(next);
                                            }
                                        }
                                    >
                                        {next_text}
                                    </button>
                                }
                                .into_any()
                            }}
                        </div>
                    </div>
                </div>
            }
            .into_any()
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_steps() -> Vec<TourStep> {
        vec![
            TourStep::new("welcome", "#welcome", "Welcome", "Start here"),
            TourStep::new("grid", "#grid", "Grid", "Browse records"),
            TourStep::new("done", "#done", "Done", "You are ready"),
        ]
    }

    fn target() -> TargetRect {
        TargetRect {
            top: 100.0,
            left: 100.0,
            width: 100.0,
            height: 50.0,
        }
    }

    fn tooltip() -> TooltipSize {
        TooltipSize {
            width: 200.0,
            height: 100.0,
        }
    }

    #[test]
    fn auto_prefers_bottom_when_it_fits() {
        let layout = compute_tour_layout(
            Some(target()),
            Viewport {
                width: 800.0,
                height: 600.0,
            },
            tooltip(),
            TourPlacement::Auto,
            TOUR_VIEWPORT_MARGIN,
        );
        assert_eq!(layout.placement, TourPlacement::Bottom);
        assert_eq!(layout.tooltip_left, 50.0);
        assert_eq!(layout.tooltip_top, 162.0);
        assert!(!layout.centered);
        assert_eq!(layout.spotlight, Some(target()));
    }

    #[test]
    fn explicit_top_flips_to_bottom_when_clipped() {
        let layout = compute_tour_layout(
            Some(target()),
            Viewport {
                width: 800.0,
                height: 600.0,
            },
            tooltip(),
            TourPlacement::Top,
            TOUR_VIEWPORT_MARGIN,
        );
        assert_eq!(layout.placement, TourPlacement::Bottom);
        assert_eq!(layout.tooltip_top, 162.0);
    }

    #[test]
    fn explicit_right_flips_left_when_clipped() {
        let right_edge = TargetRect {
            top: 200.0,
            left: 740.0,
            width: 40.0,
            height: 40.0,
        };
        let layout = compute_tour_layout(
            Some(right_edge),
            Viewport {
                width: 800.0,
                height: 600.0,
            },
            tooltip(),
            TourPlacement::Right,
            TOUR_VIEWPORT_MARGIN,
        );
        assert_eq!(layout.placement, TourPlacement::Left);
        assert_eq!(layout.tooltip_left, 528.0);
    }

    #[test]
    fn tooltip_is_clamped_inside_viewport_margins() {
        let layout = compute_tour_layout(
            Some(TargetRect {
                top: 150.0,
                left: 150.0,
                width: 50.0,
                height: 50.0,
            }),
            Viewport {
                width: 300.0,
                height: 300.0,
            },
            TooltipSize {
                width: 200.0,
                height: 250.0,
            },
            TourPlacement::Auto,
            TOUR_VIEWPORT_MARGIN,
        );
        assert!(layout.tooltip_left >= TOUR_VIEWPORT_MARGIN);
        assert!(layout.tooltip_left <= 300.0 - 200.0 - TOUR_VIEWPORT_MARGIN);
        assert!(layout.tooltip_top >= TOUR_VIEWPORT_MARGIN);
        assert!(layout.tooltip_top <= 300.0 - 250.0 - TOUR_VIEWPORT_MARGIN);
    }

    #[test]
    fn offscreen_target_still_yields_visible_clamped_tooltip() {
        let layout = compute_tour_layout(
            Some(TargetRect {
                top: -500.0,
                left: -500.0,
                width: 200.0,
                height: 200.0,
            }),
            Viewport {
                width: 800.0,
                height: 600.0,
            },
            tooltip(),
            TourPlacement::Auto,
            TOUR_VIEWPORT_MARGIN,
        );
        assert!(!layout.centered);
        assert!(layout.tooltip_left >= TOUR_VIEWPORT_MARGIN);
        assert!(layout.tooltip_top >= TOUR_VIEWPORT_MARGIN);
        assert!(layout.tooltip_left + 200.0 <= 800.0 - TOUR_VIEWPORT_MARGIN);
        assert!(layout.tooltip_top + 100.0 <= 600.0 - TOUR_VIEWPORT_MARGIN);
    }

    #[test]
    fn missing_and_zero_area_targets_center_without_spotlight() {
        let viewport = Viewport {
            width: 800.0,
            height: 600.0,
        };
        let missing = compute_tour_layout(None, viewport, tooltip(), TourPlacement::Auto, 12.0);
        assert!(missing.centered);
        assert_eq!(missing.spotlight, None);
        assert_eq!(missing.tooltip_left, 300.0);
        assert_eq!(missing.tooltip_top, 250.0);

        let zero = compute_tour_layout(
            Some(TargetRect {
                top: 10.0,
                left: 10.0,
                width: 0.0,
                height: 20.0,
            }),
            viewport,
            tooltip(),
            TourPlacement::Auto,
            12.0,
        );
        assert!(zero.centered);
        assert_eq!(zero.spotlight, None);
    }

    #[test]
    fn initial_step_honors_override_and_completed_steps() {
        let steps = sample_steps();
        let empty = TourProgress::default();
        assert_eq!(initial_step_index(&steps, &empty, None), 0);
        assert_eq!(initial_step_index(&steps, &empty, Some(2)), 2);
        assert_eq!(initial_step_index(&steps, &empty, Some(99)), 2);
        assert_eq!(initial_step_index(&[], &empty, Some(1)), 0);

        let completed = TourProgress {
            completed_steps: vec!["welcome".into()],
            ..Default::default()
        };
        assert_eq!(initial_step_index(&steps, &completed, None), 1);

        let all_complete = TourProgress {
            completed_steps: vec!["welcome".into(), "grid".into(), "done".into()],
            ..Default::default()
        };
        assert_eq!(initial_step_index(&steps, &all_complete, None), 0);
    }

    #[test]
    fn navigation_helpers_clamp_and_bound() {
        assert_eq!(next_step_index(0, 3), Some(1));
        assert_eq!(next_step_index(2, 3), None);
        assert_eq!(next_step_index(0, 0), None);
        assert_eq!(previous_step_index(0), 0);
        assert_eq!(previous_step_index(2), 1);
    }

    #[test]
    fn progress_transitions_track_completion_skip_and_finish() {
        let steps = sample_steps();
        let start = TourProgress::default();
        let after_step = progress_for_step(&start, "welcome");
        let after_step_again = progress_for_step(&after_step, "welcome");
        assert_eq!(after_step.completed_steps, vec!["welcome"]);
        assert_eq!(after_step_again, after_step);

        let skipped = progress_for_skip(&after_step);
        assert!(skipped.skipped);
        assert!(!skipped.finished);
        assert_eq!(skipped.completed_steps, vec!["welcome"]);

        let finished = progress_for_finish(&steps, &after_step);
        assert!(finished.finished);
        assert!(!finished.skipped);
        assert_eq!(finished.completed_steps, vec!["welcome", "grid", "done"]);
    }

    #[test]
    fn progress_codec_round_trips_and_reports_versions() {
        let progress = TourProgress {
            completed_steps: vec!["welcome".into()],
            finished: false,
            skipped: true,
        };
        let raw = serialize_tour_progress(&progress).expect("serializes");
        assert_eq!(
            deserialize_tour_progress(&raw),
            DecodedTourProgress::Loaded(progress)
        );

        assert_eq!(
            deserialize_tour_progress("not json"),
            DecodedTourProgress::Invalid
        );
        assert_eq!(
            deserialize_tour_progress(r#"{"version":0}"#),
            DecodedTourProgress::UnsupportedVersion(0)
        );
        assert_eq!(
            deserialize_tour_progress(r#"{"version":2,"completed_steps":[]}"#),
            DecodedTourProgress::UnsupportedVersion(2)
        );
        let bad_current = serde_json::json!({
            "version": TOUR_PROGRESS_VERSION,
            "completed_steps": "not-an-array"
        })
        .to_string();
        assert_eq!(
            deserialize_tour_progress(&bad_current),
            DecodedTourProgress::Invalid
        );
    }

    #[test]
    fn merge_tour_progress_is_monotonic_and_deduplicates_steps() {
        let stored = TourProgress {
            completed_steps: vec!["welcome".into(), "grid".into()],
            finished: true,
            skipped: false,
        };
        let stale = TourProgress {
            completed_steps: vec!["welcome".into()],
            finished: false,
            skipped: false,
        };
        let merged = merge_tour_progress(&stored, &stale);
        assert_eq!(merged.completed_steps, vec!["welcome", "grid"]);
        assert!(merged.finished);
        assert!(!merged.skipped);

        let newer = TourProgress {
            completed_steps: vec!["grid".into(), "done".into()],
            finished: false,
            skipped: true,
        };
        let merged = merge_tour_progress(&stored, &newer);
        assert_eq!(merged.completed_steps, vec!["welcome", "grid", "done"]);
        assert!(merged.finished);
        assert!(merged.skipped);
    }

    #[test]
    fn storage_helpers_are_safe_without_a_window() {
        assert_eq!(
            load_tour_progress("guided-tour-test"),
            TourProgress::default()
        );
        assert!(!persist_tour_progress(
            "guided-tour-test",
            &TourProgress::default()
        ));
        assert!(!is_tour_completed("guided-tour-test"));
    }
}

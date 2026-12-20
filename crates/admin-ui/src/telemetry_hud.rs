//! Real-time telemetry HUD showing measured FPS, memory, cache stats, and SSE
//! counters.
//!
//! Every value is measured from a real source or rendered as `N/A`. The HUD
//! never invents frame rates, heap sizes, or counters.
use admin_query::CacheStats;
use leptos::prelude::*;

/// Maximum number of frame deltas kept in the rolling FPS average.
pub const MAX_FRAME_SAMPLES: usize = 60;

/// Default keyboard shortcut (`Mod` = ⌘ on macOS, Ctrl elsewhere).
pub const DEFAULT_HUD_SHORTCUT: &str = "Mod+.";

/// Telemetry data sources passed from the host application.
///
/// Each field is optional; missing sources render as `N/A` (or are omitted
/// when they are optional counters).
#[derive(Clone, Copy, Default)]
pub struct TelemetrySources {
    /// Optional signal for active driver count (e.g., SSE driver).
    pub active_driver: Option<Signal<Option<u64>>>,
    /// Optional signal for total row count across resources.
    pub total_rows: Option<Signal<Option<u64>>>,
    /// Optional signal for SWR cache statistics.
    pub cache_stats: Option<Signal<Option<CacheStats>>>,
    /// Optional signal for SSE connection state.
    pub sse_connected: Option<Signal<bool>>,
    /// Optional signal for SSE sequence number.
    pub sse_seq: Option<Signal<u64>>,
    /// Optional signal for the count of dropped/lagged SSE frames.
    pub sse_lagged: Option<Signal<u64>>,
}

/// A single measured frame-timing sample.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameTiming {
    fps: f64,
    frame_time_ms: f64,
}

/// Pushes a frame delta (in milliseconds) into the rolling window and returns
/// the smoothed timing when a valid measurement exists.
///
/// Missing, zero, negative, and non-finite deltas are ignored.
#[cfg(any(target_arch = "wasm32", test))]
fn push_frame_delta(samples: &mut Vec<f64>, delta_ms: Option<f64>) -> Option<FrameTiming> {
    let ms = delta_ms?;
    if !ms.is_finite() || ms <= 0.0 {
        return None;
    }
    samples.push(ms);
    if samples.len() > MAX_FRAME_SAMPLES {
        let excess = samples.len() - MAX_FRAME_SAMPLES;
        samples.drain(..excess);
    }
    let avg_ms = samples.iter().sum::<f64>() / samples.len() as f64;
    (avg_ms > 0.0).then_some(FrameTiming {
        fps: 1000.0 / avg_ms,
        frame_time_ms: avg_ms,
    })
}

/// Parses reflected `performance.memory` values into megabytes.
///
/// Returns `None` when the browser does not expose the API or the values are
/// not usable.
#[cfg(any(target_arch = "wasm32", test))]
fn parse_memory_mb(used_bytes: Option<f64>, limit_bytes: Option<f64>) -> Option<f64> {
    let (used, limit) = (used_bytes?, limit_bytes?);
    if used.is_finite() && limit.is_finite() && used >= 0.0 && limit > 0.0 {
        Some(used / 1_048_576.0)
    } else {
        None
    }
}

fn format_fps_value(fps: Option<f64>) -> String {
    match fps {
        Some(value) if value.is_finite() => format!("{value:.1}"),
        _ => "N/A".to_string(),
    }
}

fn format_frame_time_value(frame_time_ms: Option<f64>) -> String {
    match frame_time_ms {
        Some(value) if value.is_finite() => format!("{value:.1} ms"),
        _ => "N/A".to_string(),
    }
}

fn format_memory_value(memory_mb: Option<f64>) -> String {
    match memory_mb {
        Some(value) if value.is_finite() => format!("{value:.1} MB"),
        _ => "N/A".to_string(),
    }
}

fn format_cache_summary(stats: Option<&CacheStats>) -> String {
    match stats {
        Some(stats) => format!(
            "{}  H:{} M:{} R:{}",
            stats.entry_count, stats.hits, stats.misses, stats.rollbacks
        ),
        None => "N/A".to_string(),
    }
}

fn format_sse_status(connected: Option<bool>) -> &'static str {
    match connected {
        Some(true) => "live",
        Some(false) => "offline",
        None => "N/A",
    }
}

fn format_sse_seq(seq: Option<u64>) -> String {
    match seq {
        Some(seq) => format!("#{seq}"),
        None => "N/A".to_string(),
    }
}

fn format_sse_lagged(lagged: Option<u64>) -> String {
    match lagged {
        Some(count) if count > 0 => format!("LAG {count}"),
        _ => String::new(),
    }
}

/// Whether a keyboard target is an editable control that should keep its
/// normal input behavior instead of triggering the HUD shortcut.
#[cfg(any(target_arch = "wasm32", test))]
fn is_editable_target(tag_name: &str, content_editable: bool) -> bool {
    content_editable
        || matches!(
            tag_name.to_ascii_lowercase().as_str(),
            "input" | "textarea" | "select"
        )
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ShortcutSpec {
    /// Platform primary modifier: ⌘ on macOS, Ctrl elsewhere.
    primary: bool,
    meta: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String,
}

#[cfg(any(target_arch = "wasm32", test))]
fn parse_shortcut(shortcut: &str) -> ShortcutSpec {
    let tokens: Vec<&str> = shortcut
        .split('+')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .collect();
    let Some((key_token, modifier_tokens)) = tokens.split_last() else {
        return ShortcutSpec::default();
    };

    let mut spec = ShortcutSpec {
        key: key_token.to_ascii_lowercase(),
        ..ShortcutSpec::default()
    };
    for token in modifier_tokens {
        match token.to_ascii_lowercase().as_str() {
            "mod" | "primary" => spec.primary = true,
            "meta" | "cmd" | "command" | "super" => spec.meta = true,
            "ctrl" | "control" => spec.ctrl = true,
            "alt" | "option" | "opt" => spec.alt = true,
            "shift" => spec.shift = true,
            _ => {}
        }
    }
    spec
}

/// Matches a keyboard event against a shortcut string such as `"Mod+."`,
/// `"Meta+Shift+k"`, or `"Ctrl+/"`.
#[cfg(any(target_arch = "wasm32", test))]
fn shortcut_matches(
    shortcut: &str,
    key: &str,
    meta: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> bool {
    let spec = parse_shortcut(shortcut);
    if spec.key.is_empty() {
        return false;
    }

    // `>` is what US layouts report for Shift+. on some browsers; treat it as
    // the same shortcut key without requiring an explicit Shift modifier.
    let shifted_dot = spec.key == "." && key == ">";
    let key_matches = key.eq_ignore_ascii_case(&spec.key) || shifted_dot;
    if !key_matches {
        return false;
    }

    let primary_ok = if spec.primary { meta || ctrl } else { true };
    let meta_ok = if spec.primary {
        true
    } else {
        meta == spec.meta
    };
    let ctrl_ok = if spec.primary {
        true
    } else {
        ctrl == spec.ctrl
    };
    let alt_ok = alt == spec.alt;
    let shift_ok = if spec.shift {
        shift
    } else {
        !shift || shifted_dot
    };

    primary_ok && meta_ok && ctrl_ok && alt_ok && shift_ok
}

/// Browser monotonic clock in milliseconds.
///
/// `std::time::Instant::now()` panics on `wasm32-unknown-unknown`, so frame
/// deltas are measured with `performance.now()` instead.
#[cfg(target_arch = "wasm32")]
fn browser_now_ms() -> Option<f64> {
    web_sys::window()?.performance().map(|p| p.now())
}

#[cfg(target_arch = "wasm32")]
fn read_memory_mb() -> Option<f64> {
    let window = web_sys::window()?;
    let performance = js_sys::Reflect::get(&window, &"performance".into()).ok()?;
    let memory = js_sys::Reflect::get(&performance, &"memory".into()).ok()?;
    let used = js_sys::Reflect::get(&memory, &"usedJSHeapSize".into())
        .ok()?
        .as_f64();
    let limit = js_sys::Reflect::get(&memory, &"jsHeapSizeLimit".into())
        .ok()?
        .as_f64();
    parse_memory_mb(used, limit)
}

/// Telemetry HUD component.
///
/// Shows real-time metrics including:
/// - FPS / frame time (measured via `requestAnimationFrame`)
/// - Memory usage (via `performance.memory` when available, otherwise `N/A`)
/// - SWR cache entries, hits, misses, rollbacks
/// - SSE connected state, sequence, lagged frames
///
/// Toggle with `⌘.` (Mac) / `Ctrl+.` (Windows/Linux) or the TL button.
#[component]
pub fn TelemetryHud(
    /// Optional telemetry sources. Each field is optional and renders as N/A when absent.
    #[prop(optional)]
    sources: TelemetrySources,
    /// Initial open state.
    #[prop(default = false)]
    default_open: bool,
    /// Optional controlled open signal.
    #[prop(optional)]
    open: Option<RwSignal<bool>>,
    /// Keyboard shortcut to toggle (default: `Mod+.`, where `Mod` is ⌘ on macOS / Ctrl elsewhere).
    #[prop(default = DEFAULT_HUD_SHORTCUT)]
    shortcut: &'static str,
    /// Additional CSS class.
    #[prop(optional)]
    class: String,
    /// Optional callback when toggle state changes.
    #[prop(optional)]
    on_toggle: Option<Callback<bool>>,
) -> impl IntoView {
    let is_open = open.unwrap_or_else(|| RwSignal::new(default_open));

    // Measured values. `None` until a real sample exists (rendered as N/A).
    let fps = RwSignal::new(None::<f64>);
    let frame_time_ms = RwSignal::new(None::<f64>);
    let memory_mb = RwSignal::new(None::<f64>);

    #[cfg(target_arch = "wasm32")]
    let frame_times = RwSignal::new(Vec::<f64>::new());
    #[cfg(target_arch = "wasm32")]
    let last_frame = RwSignal::new(None::<f64>);
    #[cfg(target_arch = "wasm32")]
    let frame_generation = RwSignal::new(0u64);

    // Animation frame loop measuring real frame deltas while open.
    #[cfg(target_arch = "wasm32")]
    {
        #[allow(clippy::too_many_arguments)]
        fn tick(
            frame_times: RwSignal<Vec<f64>>,
            last_frame: RwSignal<Option<f64>>,
            fps: RwSignal<Option<f64>>,
            frame_time_ms: RwSignal<Option<f64>>,
            is_open: RwSignal<bool>,
            frame_generation: RwSignal<u64>,
            generation: u64,
        ) {
            // Drop callbacks scheduled before a close/reopen before touching
            // sampling state, so a stale frame cannot seed the new sampler.
            let still_open = is_open.try_get_untracked() == Some(true);
            let same_generation = frame_generation.try_get_untracked() == Some(generation);
            if !still_open || !same_generation {
                return;
            }

            let delta_ms = browser_now_ms().and_then(|now| {
                let prev = last_frame.try_get_untracked().flatten();
                let _ = last_frame.try_set(Some(now));
                prev.map(|prev| now - prev)
            });
            if let Some(timing) = frame_times
                .try_update(|samples| push_frame_delta(samples, delta_ms))
                .flatten()
            {
                let _ = fps.try_set(Some(timing.fps));
                let _ = frame_time_ms.try_set(Some(timing.frame_time_ms));
            }

            let still_open = is_open.try_get_untracked() == Some(true);
            let same_generation = frame_generation.try_get_untracked() == Some(generation);
            if still_open && same_generation {
                let _ = request_animation_frame_with_handle(move || {
                    tick(
                        frame_times,
                        last_frame,
                        fps,
                        frame_time_ms,
                        is_open,
                        frame_generation,
                        generation,
                    );
                });
            }
        }

        Effect::new(move |_| {
            if !is_open.get() {
                return;
            }
            frame_times.set(Vec::new());
            fps.set(None);
            frame_time_ms.set(None);
            last_frame.set(None);
            let generation = frame_generation
                .try_update(|g| {
                    *g = g.wrapping_add(1);
                    *g
                })
                .unwrap_or(0);

            let _ = request_animation_frame_with_handle(move || {
                tick(
                    frame_times,
                    last_frame,
                    fps,
                    frame_time_ms,
                    is_open,
                    frame_generation,
                    generation,
                );
            });

            on_cleanup(move || {
                let _ = frame_generation.try_update(|g| *g = g.wrapping_add(1));
            });
        });
    }

    // Memory polling: immediate sample on open, then every 2 seconds.
    #[cfg(target_arch = "wasm32")]
    {
        use std::time::Duration;

        Effect::new(move |_| {
            if !is_open.get() {
                return;
            }
            memory_mb.set(read_memory_mb());
            let handle = set_interval_with_handle(
                move || {
                    let _ = memory_mb.try_set(read_memory_mb());
                },
                Duration::from_millis(2000),
            );
            on_cleanup(move || {
                if let Ok(handle) = handle {
                    handle.clear();
                }
            });
        });
    }

    let toggle_open = Callback::new(move |_: ()| {
        let next = !is_open.get_untracked();
        is_open.set(next);
        if let Some(cb) = on_toggle {
            cb.run(next);
        }
    });

    // Global keyboard listener; detaches on cleanup/unmount.
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        Effect::new(move |_| {
            let handle = window_event_listener_untyped("keydown", move |raw: web_sys::Event| {
                let Ok(ev) = raw.dyn_into::<web_sys::KeyboardEvent>() else {
                    return;
                };
                let editing = ev
                    .target()
                    .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok())
                    .map(|target| {
                        is_editable_target(&target.tag_name(), target.is_content_editable())
                    })
                    .unwrap_or(false);
                if editing {
                    return;
                }
                if shortcut_matches(
                    shortcut,
                    &ev.key(),
                    ev.meta_key(),
                    ev.ctrl_key(),
                    ev.alt_key(),
                    ev.shift_key(),
                ) {
                    ev.prevent_default();
                    toggle_open.run(());
                }
            });
            on_cleanup(move || handle.remove());
        });
    }

    let format_fps = move || format_fps_value(fps.get());
    let format_frame_time = move || format_frame_time_value(frame_time_ms.get());
    let format_memory = move || format_memory_value(memory_mb.get());

    let cache_summary = move || {
        let stats = sources.cache_stats.and_then(|signal| signal.get());
        format_cache_summary(stats.as_ref())
    };
    let sse_connected = move || sources.sse_connected.map(|signal| signal.get());
    let sse_seq = move || sources.sse_seq.map(|signal| signal.get());
    let sse_lagged = move || sources.sse_lagged.map(|signal| signal.get());

    let shortcut_hint = format!("Telemetry HUD ({shortcut})");

    view! {
        <div
            class=move || {
                let open_width = if is_open.get() { "w-72" } else { "w-auto" };
                format!(
                    "fixed bottom-4 right-4 z-50 rounded-lg border border-line bg-panel/95 text-ink backdrop-blur-sm shadow-xl {open_width} {}",
                    class
                )
            }
            style="transition: width 0.2s ease, opacity 0.2s ease;"
            role="region"
            aria-label="Telemetry HUD"
            title=shortcut_hint
        >
            <div class="p-2 flex items-center gap-2">
                <button
                    type="button"
                    class="flex items-center gap-1 px-2 py-1 text-xs rounded hover:bg-surface transition-colors"
                    on:click=move |_| toggle_open.run(())
                    aria-label="Toggle telemetry HUD"
                    aria-expanded=move || if is_open.get() { "true" } else { "false" }
                >
                    {move || if is_open.get() { "▼" } else { "▶" }}
                    <span class="font-mono text-zinc-500 dark:text-zinc-400">"TEL"</span>
                </button>

                {move || {
                    is_open.get().then(|| view! {
                        <div class="flex-1 flex flex-col gap-1 min-w-0">
                            // FPS / Frame Time
                            <div class="flex items-center gap-2 text-xs">
                                <span class="w-16 text-zinc-500 dark:text-zinc-400 font-mono">
                                    {format_fps}
                                </span>
                                <span class="text-zinc-400 dark:text-zinc-500">"FPS"</span>
                                <span class="flex-1 h-1.5 bg-zinc-800/50 rounded-full overflow-hidden">
                                    <div
                                        class="h-full bg-primary transition-all"
                                        style=move || {
                                            let width = (fps.get().unwrap_or(0.0).clamp(0.0, 120.0) / 120.0) * 100.0;
                                            format!("width: {width}%")
                                        }
                                    ></div>
                                </span>
                                <span class="w-20 text-right text-zinc-500 dark:text-zinc-400 font-mono">
                                    {format_frame_time}
                                </span>
                            </div>

                            // Memory
                            <div class="flex items-center gap-2 text-xs">
                                <span class="w-16 text-zinc-500 dark:text-zinc-400 font-mono">
                                    {format_memory}
                                </span>
                                <span class="text-zinc-400 dark:text-zinc-500">"MEM"</span>
                            </div>

                            // Cache Stats
                            <div class="flex items-center gap-2 text-xs">
                                <span class="text-zinc-400 dark:text-zinc-500">"CACHE"</span>
                                <span class="flex-1 text-right text-zinc-500 dark:text-zinc-400 font-mono">
                                    {cache_summary}
                                </span>
                            </div>

                            // SSE Stats
                            <div class="flex items-center gap-2 text-xs">
                                <span class="text-zinc-400 dark:text-zinc-500">"SSE"</span>
                                <span class=move || match sse_connected() {
                                    Some(true) => "w-2 h-2 rounded-full bg-green-500",
                                    Some(false) => "w-2 h-2 rounded-full bg-red-500",
                                    None => "w-2 h-2 rounded-full bg-zinc-500",
                                }></span>
                                <span class="text-zinc-500 dark:text-zinc-400 font-mono">
                                    {move || format_sse_status(sse_connected())}
                                </span>
                                <span class="flex-1 text-right text-zinc-500 dark:text-zinc-400 font-mono">
                                    {move || format_sse_seq(sse_seq())}
                                </span>
                                {move || {
                                    let lag = format_sse_lagged(sse_lagged());
                                    (!lag.is_empty()).then(|| view! {
                                        <span class="text-[10px] text-amber-500 dark:text-amber-400">{lag}</span>
                                    })
                                }}
                            </div>

                            // Active Driver / Total Rows (optional)
                            {move || {
                                let driver = sources.active_driver.and_then(|s| s.get());
                                let rows = sources.total_rows.and_then(|s| s.get());
                                (driver.is_some() || rows.is_some()).then(|| view! {
                                    <div class="flex items-center gap-2 text-xs border-t border-line/50 pt-1 mt-1">
                                        {driver.map(|d| view! {
                                            <span class="text-zinc-400 dark:text-zinc-500">"DRV"</span>
                                            <span class="font-mono text-zinc-500 dark:text-zinc-400">{d}</span>
                                        })}
                                        {rows.map(|r| view! {
                                            <span class="text-zinc-400 dark:text-zinc-500">"ROWS"</span>
                                            <span class="font-mono text-zinc-500 dark:text-zinc-400">{r}</span>
                                        })}
                                    </div>
                                })
                            }}
                        </div>
                    })
                }}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_without_delta_has_no_measurement() {
        let mut samples = Vec::new();
        assert_eq!(push_frame_delta(&mut samples, None), None);
        assert!(samples.is_empty());
    }

    #[test]
    fn invalid_frame_deltas_are_ignored() {
        let mut samples = Vec::new();
        assert_eq!(push_frame_delta(&mut samples, Some(0.0)), None);
        assert_eq!(push_frame_delta(&mut samples, Some(-4.0)), None);
        assert_eq!(push_frame_delta(&mut samples, Some(f64::NAN)), None);
        assert_eq!(push_frame_delta(&mut samples, Some(f64::INFINITY)), None);
        assert!(samples.is_empty());
    }

    #[test]
    fn frame_delta_produces_fps_and_ms() {
        let mut samples = Vec::new();
        let timing = push_frame_delta(&mut samples, Some(16.0)).unwrap();
        assert_eq!(timing.frame_time_ms, 16.0);
        assert!((timing.fps - 62.5).abs() < 1e-9);
    }

    #[test]
    fn frame_deltas_are_smoothed_and_windowed() {
        let mut samples = Vec::new();
        for _ in 0..MAX_FRAME_SAMPLES {
            push_frame_delta(&mut samples, Some(10.0));
        }
        assert_eq!(samples.len(), MAX_FRAME_SAMPLES);

        // A much slower frame shifts the average, and the oldest sample is
        // dropped once the window is full.
        push_frame_delta(&mut samples, Some(20.0));
        assert_eq!(samples.len(), MAX_FRAME_SAMPLES);
        let expected_avg =
            ((MAX_FRAME_SAMPLES - 1) as f64 * 10.0 + 20.0) / MAX_FRAME_SAMPLES as f64;
        let avg = samples.iter().sum::<f64>() / samples.len() as f64;
        assert!((avg - expected_avg).abs() < 1e-9);
    }

    #[test]
    fn memory_parsing_requires_valid_reflected_values() {
        assert_eq!(parse_memory_mb(None, None), None);
        assert_eq!(parse_memory_mb(Some(1.0), None), None);
        assert_eq!(parse_memory_mb(Some(1.0), Some(0.0)), None);
        assert_eq!(parse_memory_mb(Some(-1.0), Some(1.0)), None);
        assert_eq!(parse_memory_mb(Some(f64::NAN), Some(1.0)), None);
        assert_eq!(
            parse_memory_mb(Some(10.0 * 1_048_576.0), Some(100.0 * 1_048_576.0)),
            Some(10.0)
        );
    }

    #[test]
    fn formatters_render_na_when_measurements_are_missing() {
        assert_eq!(format_fps_value(None), "N/A");
        assert_eq!(format_fps_value(Some(60.0)), "60.0");
        assert_eq!(format_frame_time_value(None), "N/A");
        assert_eq!(format_frame_time_value(Some(16.67)), "16.7 ms");
        assert_eq!(format_memory_value(None), "N/A");
        assert_eq!(format_memory_value(Some(21.4)), "21.4 MB");
    }

    #[test]
    fn cache_summary_formats_stats_or_na() {
        assert_eq!(format_cache_summary(None), "N/A");
        let stats = CacheStats {
            entry_count: 3,
            hits: 7,
            misses: 2,
            rollbacks: 1,
            invalidation_revision: 4,
        };
        assert_eq!(format_cache_summary(Some(&stats)), "3  H:7 M:2 R:1");
    }

    #[test]
    fn sse_formatting_handles_missing_sources_and_lag() {
        assert_eq!(format_sse_status(None), "N/A");
        assert_eq!(format_sse_status(Some(true)), "live");
        assert_eq!(format_sse_status(Some(false)), "offline");
        assert_eq!(format_sse_seq(None), "N/A");
        assert_eq!(format_sse_seq(Some(12)), "#12");
        assert_eq!(format_sse_lagged(None), "");
        assert_eq!(format_sse_lagged(Some(0)), "");
        assert_eq!(format_sse_lagged(Some(3)), "LAG 3");
    }

    #[test]
    fn editable_targets_are_ignored() {
        assert!(is_editable_target("INPUT", false));
        assert!(is_editable_target("textarea", false));
        assert!(is_editable_target("select", false));
        assert!(is_editable_target("div", true));
        assert!(!is_editable_target("div", false));
        assert!(!is_editable_target("button", false));
    }

    #[test]
    fn default_shortcut_matches_meta_or_ctrl() {
        assert!(shortcut_matches("Mod+.", ".", true, false, false, false));
        assert!(shortcut_matches("Mod+.", ".", false, true, false, false));
        assert!(!shortcut_matches("Mod+.", ".", false, false, false, false));
        assert!(!shortcut_matches("Mod+.", "k", true, false, false, false));
        assert!(!shortcut_matches("Mod+.", ".", true, false, true, false));
    }

    #[test]
    fn shortcut_respects_explicit_modifiers_and_shifted_dot() {
        assert!(shortcut_matches(
            "Meta+Shift+k",
            "K",
            true,
            false,
            false,
            true
        ));
        assert!(!shortcut_matches(
            "Meta+Shift+k",
            "k",
            true,
            false,
            false,
            false
        ));
        assert!(shortcut_matches("Ctrl+.", ".", false, true, false, false));
        assert!(shortcut_matches("Mod+.", ">", true, false, false, true));
    }
}

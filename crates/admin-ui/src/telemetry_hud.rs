//! Real-time telemetry HUD showing FPS, memory, cache stats, and SSE counters.
use admin_query::CacheStats;
use leptos::prelude::*;
use std::time::{Duration, Instant};
use wasm_bindgen::JsCast;

/// Telemetry data sources passed from the host application.
#[derive(Clone, Default)]
pub struct TelemetrySources {
    /// Optional signal for active driver count (e.g., SSE driver).
    pub active_driver: Option<ReadSignal<Option<u64>>>,
    /// Optional signal for total row count across resources.
    pub total_rows: Option<ReadSignal<Option<u64>>>,
    /// Optional signal for SWR cache statistics.
    pub cache_stats: Option<ReadSignal<Option<CacheStats>>>,
    /// Optional signal for SSE connection state.
    pub sse_connected: Option<ReadSignal<bool>>,
    /// Optional signal for SSE sequence number.
    pub sse_seq: Option<ReadSignal<u64>>,
    /// Optional signal for SSE lagged state.
    pub sse_lagged: Option<ReadSignal<bool>>,
}

/// Telemetry HUD component.
///
/// Shows real-time metrics including:
/// - FPS / frame time (measured via `requestAnimationFrame`)
/// - Memory usage (via `performance.memory` when available)
/// - SWR cache entries, hits, misses, rollbacks
/// - SSE connected state, sequence, lagged
///
/// Toggle with `⌘.` (Mac) / `Ctrl+.` (Windows/Linux).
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
    /// Keyboard shortcut to toggle (default: `Meta+.` / `Ctrl+.`).
    #[prop(default = "Meta+.")]
    _shortcut: &'static str,
    /// Additional CSS class.
    #[prop(optional)]
    class: String,
    /// Optional callback when toggle state changes.
    #[prop(optional)]
    on_toggle: Option<Callback<bool>>,
) -> impl IntoView {
    let is_open = open.unwrap_or_else(|| RwSignal::new(default_open));

    // FPS tracking state
    let frame_times = RwSignal::new(Vec::<f64>::new());
    let last_frame = RwSignal::new(None::<Instant>);
    let fps = RwSignal::new(0.0);
    let frame_time_ms = RwSignal::new(0.0);

    // Memory tracking (polled periodically)
    let memory_mb = RwSignal::new(None::<f64>);

    // Animation frame loop for FPS measurement
    Effect::new(move |_| {
        if !is_open.get() {
            return;
        }

        let frame_times = frame_times;
        let last_frame = last_frame;
        let fps = fps;
        let frame_time_ms = frame_time_ms;
        let is_open = is_open;

        fn loop_fn(
            frame_times: RwSignal<Vec<f64>>,
            last_frame: RwSignal<Option<Instant>>,
            fps: RwSignal<f64>,
            frame_time_ms: RwSignal<f64>,
            is_open: RwSignal<bool>,
        ) {
            let now = Instant::now();
            let prev = last_frame.get_untracked();
            let delta = prev.map(|p| (now - p).as_secs_f64() * 1000.0);

            if let Some(ms) = delta {
                frame_times.update(|times| {
                    times.push(ms);
                    // Keep last 60 frames for smoothing
                    if times.len() > 60 {
                        times.drain(0..times.len() - 60);
                    }
                });

                // Calculate smoothed FPS
                let times = frame_times.get_untracked();
                if times.len() >= 2 {
                    let avg_ms = times.iter().sum::<f64>() / times.len() as f64;
                    if avg_ms > 0.0 {
                        fps.set(1000.0 / avg_ms);
                        frame_time_ms.set(avg_ms);
                    }
                }
            }

            last_frame.set(Some(now));

            if is_open.get_untracked() {
                request_animation_frame(move || {
                    loop_fn(frame_times, last_frame, fps, frame_time_ms, is_open);
                });
            }
        }

        request_animation_frame(move || {
            loop_fn(frame_times, last_frame, fps, frame_time_ms, is_open);
        });

        on_cleanup(move || {
            // Animation frame cleanup is automatic when the callback isn't called again
        });
    });

    // Memory polling (every 2 seconds when open)
    Effect::new(move |_| {
        if !is_open.get() {
            return;
        }

        let memory_mb = memory_mb;
        let is_open = is_open;

        let handle = set_interval_with_handle(
            move || {
                if !is_open.get_untracked() {
                    return;
                }
                let window = window();
                if let Ok(performance) = js_sys::Reflect::get(&window, &"performance".into()) {
                    if let Ok(memory) = js_sys::Reflect::get(&performance, &"memory".into()) {
                        if let (Ok(used), Ok(limit)) = (
                            js_sys::Reflect::get(&memory, &"usedJSHeapSize".into()),
                            js_sys::Reflect::get(&memory, &"jsHeapSizeLimit".into()),
                        ) {
                            if let (Some(used), Some(limit)) = (used.as_f64(), limit.as_f64()) {
                                if limit > 0.0 {
                                    memory_mb.set(Some(used / 1_048_576.0));
                                }
                            }
                        }
                    }
                }
            },
            Duration::from_millis(2000),
        );

        on_cleanup(move || {
            if let Ok(h) = handle {
                h.clear();
            }
        });
    });

    // Toggle handler for keyboard shortcut
    let toggle_open = Callback::new(move |_: ()| {
        is_open.update(|open| {
            *open = !*open;
            if let Some(cb) = &on_toggle {
                cb.run(*open);
            }
        });
    });

    // Global keyboard listener for shortcut using Leptos's window_event_listener_untyped
    Effect::new(move |_| {
        // Use Leptos's window_event_listener_untyped which handles cleanup automatically
        let _listener = window_event_listener_untyped("keydown", move |ev: web_sys::Event| {
            if let Ok(kb_ev) = ev.dyn_into::<web_sys::KeyboardEvent>() {
                let is_meta = kb_ev.meta_key() || kb_ev.ctrl_key();
                let key = kb_ev.key();
                let is_dot = key == "." || key == ">";

                // Ignore if typing in input/textarea/contenteditable
                let target = kb_ev
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok());
                let is_editing = target
                    .as_ref()
                    .map(|t| {
                        t.is_content_editable()
                            || matches!(
                                t.tag_name().to_lowercase().as_str(),
                                "input" | "textarea" | "select"
                            )
                    })
                    .unwrap_or(false);

                if is_meta && is_dot && !is_editing {
                    kb_ev.prevent_default();
                    toggle_open.run(());
                }
            }
        });

        on_cleanup(move || {
            // window_event_listener_untyped returns a handle that implements Drop for cleanup
            // The handle is dropped here automatically
        });
    });

    // Formatters
    let format_fps = move || format!("{:.1}", fps.get());
    let format_frame_time = move || format!("{:.1} ms", frame_time_ms.get());
    let format_memory = move || {
        memory_mb
            .get()
            .map(|mb| format!("{:.1} MB", mb))
            .unwrap_or_else(|| "N/A".to_string())
    };

    // Cache stats display
    let cache_entries = move || {
        sources
            .cache_stats
            .as_ref()
            .and_then(|s| s.get())
            .map(|stats| stats.entry_count)
    };
    let cache_hits = move || {
        sources
            .cache_stats
            .as_ref()
            .and_then(|s| s.get())
            .map(|stats| stats.hits)
    };
    let cache_misses = move || {
        sources
            .cache_stats
            .as_ref()
            .and_then(|s| s.get())
            .map(|stats| stats.misses)
    };
    let cache_rollbacks = move || {
        sources
            .cache_stats
            .as_ref()
            .and_then(|s| s.get())
            .map(|stats| stats.rollbacks)
    };

    // SSE stats display
    let sse_connected = move || {
        sources
            .sse_connected
            .as_ref()
            .map(|s| s.get())
            .unwrap_or(false)
    };
    let sse_seq = move || sources.sse_seq.as_ref().map(|s| s.get()).unwrap_or(0);
    let sse_lagged = move || {
        sources
            .sse_lagged
            .as_ref()
            .map(|s| s.get())
            .unwrap_or(false)
    };

    view! {
        <div
            class=format!(
                "fixed bottom-4 right-4 z-50 rounded-lg border bg-panel/95 backdrop-blur-sm shadow-xl {} {}",
                if is_open.get() { "w-72" } else { "w-auto" },
                class
            )
            style="transition: width 0.2s ease, opacity 0.2s ease;"
            on:mouseenter=move |_| is_open.set(true)
            on:mouseleave=move |_| is_open.set(false)
        >
            <div class="p-2 flex items-center gap-2">
                <button
                    type="button"
                    class="flex items-center gap-1 px-2 py-1 text-xs rounded hover:bg-surface transition-colors"
                    on:click=move |_ev: web_sys::MouseEvent| {
                        is_open.update(|open| {
                            *open = !*open;
                            if let Some(cb) = &on_toggle {
                                cb.run(*open);
                            }
                        });
                    }
                    aria-label="Toggle telemetry HUD"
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
                                        style=move || format!("width: {}%", (fps.get().min(120.0) / 120.0 * 100.0))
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
                                    {move || cache_entries().map(|e| e.to_string()).unwrap_or_else(|| "N/A".to_string())}
                                </span>
                                <span class="text-[10px] text-green-500 dark:text-green-400">
                                    {move || cache_hits().map(|h| format!("H:{}", h)).unwrap_or_default()}
                                </span>
                                <span class="text-[10px] text-red-500 dark:text-red-400">
                                    {move || cache_misses().map(|m| format!(" M:{}", m)).unwrap_or_default()}
                                </span>
                                <span class="text-[10px] text-amber-500 dark:text-amber-400">
                                    {move || cache_rollbacks().map(|r| format!(" R:{}", r)).unwrap_or_default()}
                                </span>
                            </div>

                            // SSE Stats
                            <div class="flex items-center gap-2 text-xs">
                                <span class="text-zinc-400 dark:text-zinc-500">"SSE"</span>
                                <span class=move || if sse_connected() { "w-2 h-2 rounded-full bg-green-500" } else { "w-2 h-2 rounded-full bg-red-500" }></span>
                                <span class="flex-1 text-right text-zinc-500 dark:text-zinc-400 font-mono">
                                    {move || format!("#{}", sse_seq())}
                                </span>
                                {move || sse_lagged().then(|| view! {
                                    <span class="text-[10px] text-amber-500 dark:text-amber-400">"LAG"</span>
                                })}
                            </div>

                            // Active Driver / Total Rows (optional)
                            {move || {
                                let driver = sources.active_driver.as_ref().and_then(|s| s.get());
                                let rows = sources.total_rows.as_ref().and_then(|s| s.get());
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

//! Drag-and-drop binary upload zone with instant local preview.

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{DragEvent, File, FileReader, HtmlInputElement};

#[component]
pub fn FileUploadZone(
    #[prop(into, optional)] accept: Option<String>,
    #[prop(default = 5_242_880u64)] max_size_bytes: u64,
    on_file_selected: Callback<(String, Vec<u8>)>,
) -> impl IntoView {
    let (dragging, set_dragging) = signal(false);
    let (preview_url, set_preview_url) = signal(Option::<String>::None);
    let (file_name, set_file_name) = signal(Option::<String>::None);
    let (error, set_error) = signal(Option::<String>::None);
    let (size, set_size) = signal(0u64);

    let accept = accept.unwrap_or_else(|| "image/*,.pdf,.csv".to_string());

    let process_file = move |file: File| {
        if file.size() as u64 > max_size_bytes {
            set_error.set(Some(format!(
                "File exceeds the {:.1} MB limit",
                max_size_bytes as f64 / 1_048_576.0
            )));
            return;
        }

        set_error.set(None);
        set_file_name.set(Some(file.name()));
        set_size.set(file.size() as u64);

        if let Ok(url) = web_sys::Url::create_object_url_with_blob(&file) {
            set_preview_url.set(Some(url));
        }

        let Ok(reader) = FileReader::new() else {
            set_error.set(Some("Browser FileReader unavailable".to_string()));
            return;
        };

        let reader_for_load = reader.clone();
        let file_name = file.name();
        let onload = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            if let Ok(result) = reader_for_load.result() {
                let bytes = js_sys::Uint8Array::new(&result).to_vec();
                on_file_selected.run((file_name.clone(), bytes));
            }
        });

        reader.set_onload(Some(onload.as_ref().unchecked_ref()));
        onload.forget();
        let _ = reader.read_as_array_buffer(&file);
    };

    view! {
        <div class="flex w-full flex-col gap-2">
            <div
                class=move || {
                    let base = "relative flex cursor-pointer flex-col items-center justify-center rounded-xl border-2 border-dashed p-6 transition-all";
                    if dragging.get() {
                        format!("{base} border-indigo-500 bg-indigo-500/10")
                    } else {
                        format!("{base} border-zinc-300 bg-zinc-50/60 hover:border-zinc-400 dark:border-zinc-700 dark:bg-zinc-900/40 dark:hover:border-zinc-500")
                    }
                }
                on:dragover=move |event: DragEvent| {
                    event.prevent_default();
                    set_dragging.set(true);
                }
                on:dragleave=move |_| set_dragging.set(false)
                on:drop=move |event: DragEvent| {
                    event.prevent_default();
                    set_dragging.set(false);
                    if let Some(transfer) = event.data_transfer() {
                        if let Some(files) = transfer.files() {
                            if let Some(file) = files.get(0) {
                                process_file(file);
                            }
                        }
                    }
                }
            >
                <input
                    type="file"
                    accept=accept
                    class="absolute inset-0 h-full w-full cursor-pointer opacity-0"
                    on:change=move |event| {
                        let Some(target) = event_target::<HtmlInputElement>(&event) else {
                            return;
                        };
                        if let Some(files) = target.files() {
                            if let Some(file) = files.get(0) {
                                process_file(file);
                            }
                        }
                    }
                />

                {move || match preview_url.get() {
                    Some(url) => view! {
                        <div class="flex flex-col items-center gap-2">
                            <img
                                src=url
                                alt="Upload preview"
                                class="max-h-32 rounded-lg border border-zinc-200 object-cover shadow-md dark:border-zinc-700"
                            />
                            <span class="font-mono text-xs text-zinc-600 dark:text-zinc-300">
                                {file_name.get_untracked().unwrap_or_default()}
                            </span>
                            <span class="text-[10px] text-zinc-500">
                                {format!("{:.1} KB • click or drag to replace", size.get_untracked() as f64 / 1024.0)}
                            </span>
                        </div>
                    }.into_any(),
                    None => view! {
                        <div class="pointer-events-none flex flex-col items-center gap-1.5 text-center">
                            <span class="text-2xl">"📁"</span>
                            <span class="text-xs font-medium text-zinc-700 dark:text-zinc-200">
                                "Drop a file here or click to browse"
                            </span>
                            <span class="text-[11px] text-zinc-500">
                                "Binary is read in WASM and streamed to the provider"
                            </span>
                        </div>
                    }.into_any(),
                }}
            </div>

            {move || error.get().map(|message| view! {
                <span class="text-xs font-medium text-rose-500">{message}</span>
            })}
        </div>
    }
}

fn event_target<T>(event: &web_sys::Event) -> Option<T>
where
    T: JsCast,
{
    event.target()?.dyn_into::<T>().ok()
}

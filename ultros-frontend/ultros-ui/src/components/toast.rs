use crate::components::icon::Icon;
use crate::global_state::toasts::{Toast, ToastLevel, use_toast};
use crate::i18n::{t_string, use_i18n};
use icondata as i;
use leptos::leptos_dom::helpers::set_timeout;
use leptos::prelude::*;
#[cfg(feature = "hydrate")]
use wasm_bindgen::JsCast;

pub fn toast_color_class(level: &ToastLevel) -> &'static str {
    match level {
        ToastLevel::Info => {
            "bg-[color:var(--color-background-elevated)] border-[color:var(--color-outline)] text-[color:var(--color-text)]"
        }
        ToastLevel::Success => "toast-success",
        ToastLevel::Warning => "toast-warning",
        ToastLevel::Error => "toast-error",
    }
}

pub fn toast_icon(level: &ToastLevel) -> icondata::Icon {
    match level {
        ToastLevel::Info => i::BsInfoCircle,
        ToastLevel::Success => i::BsCheckCircle,
        ToastLevel::Warning => i::BsExclamationTriangle,
        ToastLevel::Error => i::BsExclamationCircle,
    }
}

#[component]
pub fn ToastItem(toast: Toast) -> impl IntoView {
    let i18n = use_i18n();
    let toasts = use_toast().expect("Toast context not found");
    let (is_exiting, set_is_exiting) = signal(false);

    let base_class = "flex items-center gap-3 w-full max-w-sm p-4 rounded-lg shadow-lg border text-sm animate-in slide-in-from-bottom-2 fade-in duration-300";
    let color_class = toast_color_class(&toast.level);
    let icon = toast_icon(&toast.level);

    let message = toast.message.clone();
    let id = toast.id;
    #[cfg(feature = "hydrate")]
    let previous = StoredValue::new_local(None::<web_sys::HtmlElement>);

    view! {
        <div
            class=format!("{} {}", base_class, color_class)
            class=("animate-out", move || is_exiting())
            class=("slide-out-to-right", move || is_exiting())
            class=("fade-out", move || is_exiting())
            class=("duration-300", move || is_exiting())
            role=if toast.level == ToastLevel::Error { "alert" } else { "status" }
            aria-atomic="true"
            on:mouseenter=move |_| toasts.persist(id)
            on:focusin=move |_event: web_sys::FocusEvent| {
                toasts.persist(id);
                #[cfg(feature = "hydrate")]
                previous.set_value(_event.related_target().and_then(|el| el.dyn_into().ok()));
            }
        >
            <Icon icon width="1.2em" height="1.2em" aria_hidden=true />
            <div class="flex-1">{message}</div>
            <button
                type="button"
                class="opacity-70 hover:opacity-100 transition-opacity focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--brand-ring)] rounded"
                aria-label=t_string!(i18n, close)
                on:click=move |_event: web_sys::MouseEvent| {
                    // Removing the focused button would leave focus on the body, outside
                    // the modal's Tab handler. Only restore it inside the same open dialog.
                    #[cfg(feature = "hydrate")]
                    if let Some(button) = _event.target()
                        .and_then(|el| el.dyn_into::<web_sys::Element>().ok())
                        .and_then(|el| el.closest("button:focus").ok().flatten())
                        && let Ok(Some(panel)) = button.closest("dialog[open]")
                        && let Ok(panel) = panel.dyn_into::<web_sys::HtmlElement>()
                    {
                        if let Some(target) = previous.get_value().filter(|el| panel.contains(Some(el))) {
                            let _ = target.focus();
                        }
                        if button.matches(":focus").unwrap_or(false) {
                            let _ = panel.focus();
                        }
                    }
                    set_is_exiting(true);
                    set_timeout(move || {
                        toasts.remove(id);
                    }, std::time::Duration::from_millis(300));
                }
            >
                <Icon icon=i::BsX width="1.2em" height="1.2em" aria_hidden=true />
            </button>
        </div>
    }
}

#[component]
pub fn ToastContainer() -> impl IntoView {
    let toasts = use_toast();

    view! {
        <div class="toast-container fixed bottom-0 right-0 p-4 sm:p-6 z-[100] flex flex-col gap-2 pointer-events-none">
            <div class="flex flex-col gap-2 items-end pointer-events-auto">
                <Show when=move || toasts.is_some()>
                    <For
                        each=move || toasts.unwrap().0.get()
                        key=|toast| toast.id
                        children=|toast| view! { <ToastItem toast /> }
                    />
                </Show>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_toast_color_class() {
        assert!(toast_color_class(&ToastLevel::Info).contains("var(--color-background-elevated)"));
        assert!(toast_color_class(&ToastLevel::Success).contains("success"));
        assert!(toast_color_class(&ToastLevel::Warning).contains("warning"));
        assert!(toast_color_class(&ToastLevel::Error).contains("error"));
    }

    #[test]
    fn test_toast_icon() {
        // We can check equality since icondata::Icon derives PartialEq, or we can check the name/SVG paths if needed.
        // It's easiest to verify they map to the exact constant references.
        assert_eq!(toast_icon(&ToastLevel::Info), i::BsInfoCircle);
        assert_eq!(toast_icon(&ToastLevel::Success), i::BsCheckCircle);
        assert_eq!(toast_icon(&ToastLevel::Warning), i::BsExclamationTriangle);
        assert_eq!(toast_icon(&ToastLevel::Error), i::BsExclamationCircle);
    }
}

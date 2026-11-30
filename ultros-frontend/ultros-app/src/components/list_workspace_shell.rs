//! The frame around a Lists 2.0 editor, shared by account lists
//! (`routes::list_view_sync`) and device lists (`routes::guest_lists`).
//!
//! Layout only. The name, status, actions, scope and travel state are all
//! passed in, so each route keeps its own document, sync and storage
//! lifecycles and the two pages cannot drift apart visually again. Top to
//! bottom: a back link, the inline-editable name with one status line and
//! the page's actions (one primary action plus a ⋮ menu), the caller's
//! notices, the Build / Shop toggle, one price row (scope picker, optional
//! refresh, travel limit) and then whatever the caller renders below.

use crate::components::icon::Icon;
use crate::components::list_travel_state::{ListTravelPanel, ListTravelState};
use crate::components::modal::Modal;
use crate::components::world_picker::WorldPicker;
use crate::i18n::*;
use crate::routes::list_view_sync::{ListWorkspaceModes, WorkspaceMode};
use leptos::prelude::*;
use leptos::reactive::wrappers::write::SignalSetter;
use ultros_api_types::world_helper::AnySelector;

#[component]
pub fn ListWorkspaceShell(
    /// The list's committed name; the input re-syncs to it on every change.
    #[prop(into)]
    name: Signal<String>,
    /// Whether the name input accepts edits. Read-only, it still renders
    /// the same way so both pages keep the same title.
    #[prop(into)]
    can_rename: Signal<bool>,
    /// Called with the raw input value on `change`; the caller trims and
    /// validates, and reports failures through its own feedback.
    #[prop(into)]
    on_rename: Callback<String>,
    /// One line under the name: where the document stands.
    #[prop(into)]
    status: Signal<String>,
    status_testid: &'static str,
    /// Optional second clause after the status (the account page's live
    /// connection label). Rendered after a separator when `status` is set.
    #[prop(optional, into)]
    status_detail: Option<Signal<String>>,
    /// The raw status keyword behind `status_detail` (`live`, `offline`,
    /// ...). Exposed as `data-status` on the detail span so the sync E2E
    /// scripts keep their `realtime-status-indicator` hook now that the
    /// badge component no longer renders on this page.
    #[prop(optional, into)]
    status_detail_key: Option<Signal<String>>,
    /// Buttons that belong to the status (retry a failed save, download a
    /// recovery copy). Rendered inline after the text.
    #[prop(optional, into)]
    status_actions: Option<ViewFn>,
    /// The page's one primary action, left of the ⋮ menu button.
    #[prop(optional, into)]
    primary: Option<ViewFn>,
    menu_testid: &'static str,
    /// Owned by the caller so it can close the menu from inside and count
    /// it as an open dialog for the undo keybindings.
    menu_open: RwSignal<bool>,
    /// The ⋮ menu's body, rendered inside a modal titled "More options".
    #[prop(into)]
    menu: ViewFn,
    /// Errors and hints, between the header and the mode toggle.
    #[prop(optional, into)]
    notices: Option<ViewFn>,
    /// False hides the mode toggle and the price row (the device page's
    /// recovery mode). The header and children stay.
    #[prop(into)]
    show_controls: Signal<bool>,
    #[prop(into)] mode: Signal<WorkspaceMode>,
    #[prop(into)] set_mode: Callback<WorkspaceMode>,
    #[prop(default = Signal::derive(|| false))] show_craft: Signal<bool>,
    #[prop(default = Signal::derive(|| None))] craft_badge: Signal<Option<String>>,
    #[prop(into)] scope: Signal<Option<AnySelector>>,
    #[prop(into)] set_scope: Callback<Option<AnySelector>>,
    /// False hides the scope picker only; the travel panel stays.
    #[prop(into)]
    can_set_scope: Signal<bool>,
    /// An explicit price refresh control, for a page without live prices.
    #[prop(optional, into)]
    refresh: Option<ViewFn>,
    /// Document undo/redo controls, shown alongside the location controls in Build.
    #[prop(into)]
    history: ViewFn,
    price_row_testid: &'static str,
    travel: ListTravelState,
    children: Children,
) -> impl IntoView {
    let i18n = use_i18n();
    // Read from inside two nested `Fn` closures (the `Show` and the modal's
    // children), which a moved `ViewFn` would turn into `FnOnce`.
    let menu = StoredValue::new(menu);
    let status_detail_text = move || {
        let Some(detail) = status_detail else {
            return String::new();
        };
        let detail = detail.get();
        if detail.is_empty() {
            String::new()
        } else if status.with(String::is_empty) {
            detail
        } else {
            format!("· {detail}")
        }
    };
    view! {
        <div class="space-y-3" data-testid="list-workspace-shell">
            <a class="inline-block text-sm text-[color:var(--color-text-muted)] hover:underline" href="/list">{t!(i18n, guest_workspace_back)}</a>
            <header class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
                <div class="min-w-0 flex-1 basis-56">
                    <h1 class="sr-only">{move || name.get()}</h1>
                    <input
                        class="list-title-input w-full min-w-0 bg-transparent text-2xl font-bold rounded-md border border-transparent hover:border-[color:var(--color-outline)] focus:border-[color:var(--color-outline)] read-only:hover:border-transparent read-only:focus:border-transparent px-1 py-0.5"
                        data-testid="list-name-input"
                        aria-label=move || t_string!(i18n, guest_workspace_name).to_string()
                        readonly=move || !can_rename.get()
                        prop:value=move || name.get()
                        data-committed=move || name.get()
                        maxlength="100"
                        on:keydown=move |ev| {
                            if ev.key() == "Escape" {
                                event_target::<web_sys::HtmlInputElement>(&ev).set_value(&name.get_untracked());
                                ev.stop_propagation();
                            } else if ev.key() == "Enter" {
                                let _ = event_target::<web_sys::HtmlInputElement>(&ev).blur();
                            }
                        }
                        on:change=move |ev| {
                            if can_rename.get_untracked() {
                                on_rename.run(event_target_value(&ev));
                            }
                        }
                    />
                    <p class="flex flex-wrap items-center gap-x-2 gap-y-1 px-1 text-xs text-[color:var(--color-text-muted)]">
                        <span data-testid=status_testid role="status" aria-live="polite">{move || status.get()}</span>
                        <span
                            data-testid=status_detail_key.map(|_| "realtime-status-indicator")
                            data-status=move || status_detail_key.map(|key| key.get())
                        >{status_detail_text}</span>
                        {status_actions.map(|actions| actions.run())}
                    </p>
                </div>
                <div class="flex flex-wrap items-center gap-2">
                    {primary.map(|primary| primary.run())}
                    <button
                        type="button"
                        class="btn-secondary inline-flex min-h-11 min-w-11 items-center justify-center !px-2"
                        data-testid=menu_testid
                        aria-label=move || t_string!(i18n, online_more).to_string()
                        title=move || t_string!(i18n, online_more).to_string()
                        aria-haspopup="dialog"
                        on:click=move |_| menu_open.set(true)
                    >
                        <Icon icon=icondata::BsThreeDotsVertical aria_hidden=true />
                    </button>
                </div>
            </header>
            {notices.map(|notices| notices.run())}
            <Show when=move || show_controls.get()>
                <ListWorkspaceModes mode set_mode show_craft craft_badge />
                <div class="flex items-start gap-3" data-testid=price_row_testid>
                    // Top-aligned so each label sits on the same line and the
                    // controls line up; anything a control stacks underneath
                    // (Exclude, a travel warning) hangs below instead of
                    // pushing its control up. Unlabelled controls get `pt-6`
                    // (one text-sm label + gap) to sit on the control line.
                    <div class="flex min-w-0 flex-1 flex-wrap items-start gap-3">
                    <Show when=move || can_set_scope.get()>
                        <div class="list-price-scope min-w-0 max-w-full space-y-1"><p class="text-sm text-[color:var(--color-text-muted)]">{t!(i18n, lists_price_scope)}</p><WorldPicker current_world=scope set_current_world=SignalSetter::map(move |value| set_scope.run(value)) /></div>
                    </Show>
                    <ListTravelPanel state=travel />
                    {refresh.clone().map(|refresh| view! { <div class="pt-6">{refresh.run()}</div> })}
                    </div>
                    <div class="shrink-0 pt-6" class:hidden=move || mode.get() == WorkspaceMode::Shop>{history.clone().run()}</div>
                </div>
            </Show>
            {children()}
            <Show when=move || menu_open.get()>
                <Modal set_visible=menu_open.write_only() aria_label=Signal::derive(move || t_string!(i18n, online_more).to_string())>
                    <h2 class="text-xl font-semibold">{t!(i18n, online_more)}</h2>
                    <div class="space-y-3 pt-3">{menu.get_value().run()}</div>
                </Modal>
            </Show>
        </div>
    }
}

/// Shared document history toolbar for both list storage modes.
#[component]
pub fn ListHistoryControls(
    source: crate::routes::list_view_sync::ListWorkspaceSource,
) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <Show when=move || source.can_write.get()>
            <div class="flex items-center gap-2" data-testid="list-history-controls">
                <button type="button" class="btn-ghost min-h-11 min-w-11 p-0 disabled:opacity-40 disabled:cursor-not-allowed" data-testid="list-undo" disabled=move || !source.can_undo.get() aria-label=t_string!(i18n, lists_workspace_undo) title=move || if source.can_undo.get() { t_string!(i18n, lists_workspace_undo).to_string() } else { t_string!(i18n, lists_workspace_nothing_to_undo).to_string() } on:click=move |_| source.undo.run(())><Icon icon=icondata::BiUndoRegular width="1.25rem" height="1.25rem" aria_hidden=true /></button>
                <button type="button" class="btn-ghost min-h-11 min-w-11 p-0 disabled:opacity-40 disabled:cursor-not-allowed" data-testid="list-redo" disabled=move || !source.can_redo.get() aria-label=t_string!(i18n, lists_workspace_redo) title=move || if source.can_redo.get() { t_string!(i18n, lists_workspace_redo).to_string() } else { t_string!(i18n, lists_workspace_nothing_to_redo).to_string() } on:click=move |_| source.redo.run(())><Icon icon=icondata::BiRedoRegular width="1.25rem" height="1.25rem" aria_hidden=true /></button>
            </div>
        </Show>
    }
}

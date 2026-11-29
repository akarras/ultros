use std::ops::Deref;

use crate::Cookies;
use crate::components::app_link::use_location_or_default;
use crate::components::dismissable::use_dismissable;
use crate::components::icon::Icon;
use crate::i18n::{t, t_string, use_i18n};
use icondata as i;
use leptos::{html, html::Ins, prelude::*};
use leptos_use::{
    UseElementSizeReturn, UseMutationObserverOptions, use_element_size,
    use_mutation_observer_with_options,
};
use log::info;
use ultros_ui::global_state::toasts::use_toast;

pub const AD_CLIENT: &str = "ca-pub-8789160460804755";
/// Full AdSense loader URL shared between the SSR `<link rel="preload">` hint
/// and the post-hydration `<script>` injector so both always match.
pub const ADSENSE_LOADER_URL: &str =
    "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js?client=ca-pub-8789160460804755";

/// Minimum time (ms) between SPA route-triggered ad remounts so rapid clicks
/// or redirects never spam AdSense with back-to-back requests.
pub const AD_REFRESH_COOLDOWN_MS: f64 = 30_000.0;

/// Named AdSense slot IDs per placement.
///
/// All placements start on the existing unit ID so current inventory keeps
/// filling immediately; creating dedicated AdSense display units and updating
/// these constants unlocks per-placement RPM/viewability reporting and auction
/// optimization.
pub mod slots {
    pub const DEFAULT: &str = "1163555858";
    pub const DESKTOP_RAIL: &str = "1163555858";
    pub const LAPTOP_ANCHOR: &str = "1163555858";
    pub const HOME_BANNER: &str = "1163555858";
    pub const HOME_SIDEBAR: &str = "1163555858";
    pub const ITEM_MID: &str = "1163555858";
    pub const ITEM_BOTTOM: &str = "1163555858";
    pub const CURRENCY_INLINE: &str = "1163555858";
    pub const CONTENT_INLINE: &str = "1163555858";
    pub const SETTINGS_PREVIEW: &str = "1163555858";
}

/// Bucket viewport widths to match Ultros's responsive ad breakpoints so GA4
/// telemetry can break down fill rate and opt-out rate per layout tier.
pub fn viewport_bucket(width_px: f64) -> &'static str {
    if !width_px.is_finite() || width_px < 1024.0 {
        "mobile"
    } else if width_px < 1536.0 {
        "laptop"
    } else {
        "wide"
    }
}

/// Pure decision helper for SPA route/entity ad refresh.
///
/// Returns `true` only when:
/// - a prior route key existed (`previous.is_some()`), so initial mount never
///   double-mounts;
/// - the key actually changed (query-param filter tweaks share the same key);
/// - the current slot has already been filled at least once (an un-requested
///   hidden or lazy slot has nothing stale to replace); and
/// - at least `cooldown_ms` have elapsed since the last fill.
pub fn should_refresh_ad(
    previous: Option<&str>,
    next: &str,
    has_filled: bool,
    elapsed_ms: f64,
    cooldown_ms: f64,
) -> bool {
    let Some(prev) = previous else {
        return false;
    };
    if !has_filled || next.is_empty() || prev == next {
        return false;
    }
    elapsed_ms.is_finite() && elapsed_ms >= cooldown_ms
}

/// Shared reactive state recording whether an ad blocker prevented ads from
/// loading during this session (network/DNS block, cosmetic hide, or no-op
/// surrogate script).
///
/// Provided once at `AppShell` root via [`provide_ad_block_state`] so any
/// mounted `<Ad>` slot can report blocking and `<AdBlockNotice />` can surface
/// a single polite prompt offering either allowlisting or one-click opt-out.
#[derive(Clone, Copy)]
pub struct AdBlockState {
    detected: RwSignal<bool>,
}

impl Default for AdBlockState {
    fn default() -> Self {
        Self::new()
    }
}

impl AdBlockState {
    pub fn new() -> Self {
        Self {
            detected: RwSignal::new(false),
        }
    }

    pub fn is_detected(&self) -> bool {
        self.detected.get()
    }

    pub fn mark_detected(&self) {
        let _ = self.detected.try_set(true);
    }
}

/// Provide a shared [`AdBlockState`] for `<Ad>` placements and
/// `<AdBlockNotice />` under this reactive owner.
pub fn provide_ad_block_state() -> AdBlockState {
    let state = AdBlockState::new();
    provide_context(state);
    state
}

/// Pure visibility predicate for `<AdBlockNotice />`.
///
/// Shown only when the visitor has not already opted out of ads, has not
/// dismissed the notice, and an ad blocker was detected.
pub fn should_show_ad_block_notice(hide_ads: bool, dismissed: bool, detected: bool) -> bool {
    !hide_ads && !dismissed && detected
}

/// Client-side AdSense glue.
///
/// AdSense mutates the DOM it fills (it injects an iframe into the `<ins>`),
/// which breaks Leptos hydration if it runs against server-rendered HTML
/// before the client has claimed it — the ad renders with the SSR payload and
/// then vanishes the moment hydration finishes. So neither the loader
/// `<script>` nor the `adsbygoogle.push({})` call may appear in the SSR
/// output; both run from an effect after the `<ins>` has mounted on the
/// client.
#[cfg(feature = "hydrate")]
mod adsense {
    use super::{ADSENSE_LOADER_URL, AdBlockState, viewport_bucket};
    use gloo_timers::callback::Timeout;
    use leptos::{html, html::Ins, prelude::*};
    use wasm_bindgen::{JsCast, JsValue, prelude::Closure};

    /// `id` of the loader `<script>` so remounting `Ad` components reuse it.
    /// AdSense wants the loader included once per page, in `<head>` —
    /// duplicating it per ad unit is flagged by Google's publisher audits.
    const LOADER_ID: &str = "ultros-adsbygoogle-loader";
    /// Set on the loader tag when it fails to load (ad blocker, offline) so
    /// ads mounted after the error can hide themselves immediately.
    const FAILED_ATTR: &str = "data-load-failed";
    /// Set on the loader tag once its `load` event fires so surrogate checks
    /// never race a slow network download.
    const LOADED_ATTR: &str = "data-loaded";
    const ANCHOR_DISMISSED_KEY: &str = "ultros_anchor_ad_dismissed";
    const HIDDEN_PREF_LOGGED_KEY: &str = "ultros_ad_hidden_pref_logged";
    const ADBLOCK_DISMISSED_KEY: &str = "ultros_adblock_notice_dismissed";
    const ADBLOCK_NOTICE_SHOWN_KEY: &str = "ultros_adblock_notice_shown";
    /// Short post-mount wait before checking whether a cosmetic blocker forced
    /// `display: none` onto `.ad` or `<ins class="adsbygoogle">`.
    const COSMETIC_CHECK_DELAY_MS: u32 = 600;
    /// Grace window after `adsbygoogle.js` finishes loading to confirm real
    /// AdSense populated `<ins>` (either an `<iframe>` or `data-ad-status`).
    const SURROGATE_CHECK_DELAY_MS: u32 = 3500;

    pub fn now_ms() -> f64 {
        js_sys::Date::now()
    }

    pub fn is_online() -> bool {
        web_sys::window()
            .map(|w| w.navigator().on_line())
            .unwrap_or(true)
    }

    pub fn loader_failed() -> bool {
        web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(LOADER_ID))
            .is_some_and(|script| script.has_attribute(FAILED_ATTR))
    }

    pub fn current_viewport_bucket() -> &'static str {
        let width = web_sys::window()
            .and_then(|w| w.inner_width().ok())
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        viewport_bucket(width)
    }

    /// Best-effort GA4 event emission. Silently no-ops when `window.gtag` is
    /// absent (e.g. blocked or `/plugin` pages).
    pub fn track_ad_event(event_name: &str, placement: &str, ad_slot: &str) {
        let global = js_sys::global();
        let Ok(gtag) = js_sys::Reflect::get(&global, &JsValue::from_str("gtag")) else {
            return;
        };
        let Some(gtag) = gtag.dyn_ref::<js_sys::Function>() else {
            return;
        };
        let params = js_sys::Object::new();
        let _ = js_sys::Reflect::set(
            &params,
            &JsValue::from_str("ad_placement"),
            &JsValue::from_str(placement),
        );
        let _ = js_sys::Reflect::set(
            &params,
            &JsValue::from_str("ad_slot"),
            &JsValue::from_str(ad_slot),
        );
        let _ = js_sys::Reflect::set(
            &params,
            &JsValue::from_str("viewport_bucket"),
            &JsValue::from_str(current_viewport_bucket()),
        );
        let _ = gtag.call3(
            &JsValue::NULL,
            &JsValue::from_str("event"),
            &JsValue::from_str(event_name),
            &params,
        );
    }

    pub fn track_hidden_pref_once() {
        let Ok(Some(storage)) = web_sys::window()
            .map(|w| w.session_storage())
            .unwrap_or(Ok(None))
        else {
            return;
        };
        if storage
            .get_item(HIDDEN_PREF_LOGGED_KEY)
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
        let _ = storage.set_item(HIDDEN_PREF_LOGGED_KEY, "1");
        track_ad_event("ad_hidden_pref", "global", "none");
    }

    pub fn track_adblock_notice_shown_once() {
        let Ok(Some(storage)) = web_sys::window()
            .map(|w| w.session_storage())
            .unwrap_or(Ok(None))
        else {
            return;
        };
        if storage
            .get_item(ADBLOCK_NOTICE_SHOWN_KEY)
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
        let _ = storage.set_item(ADBLOCK_NOTICE_SHOWN_KEY, "1");
        track_ad_event("ad_block_notice_shown", "notice", "none");
    }

    pub fn is_anchor_dismissed() -> bool {
        web_sys::window()
            .and_then(|w| w.session_storage().ok().flatten())
            .and_then(|s| s.get_item(ANCHOR_DISMISSED_KEY).ok().flatten())
            .is_some()
    }

    pub fn persist_anchor_dismissed() {
        if let Some(storage) = web_sys::window().and_then(|w| w.session_storage().ok().flatten()) {
            let _ = storage.set_item(ANCHOR_DISMISSED_KEY, "1");
        }
    }

    pub fn is_adblock_notice_dismissed() -> bool {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(ADBLOCK_DISMISSED_KEY).ok().flatten())
            .is_some()
    }

    pub fn persist_adblock_notice_dismissed() {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.set_item(ADBLOCK_DISMISSED_KEY, "1");
        }
    }

    fn computed_display_is_none(el: &web_sys::Element) -> bool {
        web_sys::window()
            .and_then(|w| w.get_computed_style(el).ok().flatten())
            .and_then(|style| style.get_property_value("display").ok())
            .is_some_and(|display| display == "none")
    }

    /// Returns `true` when the `<ins>` currently occupies non-zero layout box
    /// dimensions (i.e. neither it nor an ancestor is `display: none`).
    pub fn is_rendered_visible(node: &NodeRef<Ins>) -> bool {
        let Some(el) = node.get_untracked() else {
            return false;
        };
        let rect = el.get_bounding_client_rect();
        rect.width() > 0.0 && rect.height() > 0.0
    }

    /// Detect cosmetic ad blockers (e.g. EasyList `##.ad` / `##ins.adsbygoogle`
    /// setting `display: none !important`) shortly after mount. Neither `.ad`
    /// (when `!unfilled`) nor `<ins class="adsbygoogle block">` is ever given
    /// `display: none` by Ultros's own stylesheets.
    pub fn observe_cosmetic_block(
        ad_container: NodeRef<html::Div>,
        ins_node: NodeRef<Ins>,
        unfilled: RwSignal<bool>,
        ad_block: Option<AdBlockState>,
        placement: &'static str,
        ad_slot: &'static str,
    ) {
        let timer = StoredValue::new_local(None::<Timeout>);
        Effect::new(move |_| {
            if ins_node.get().is_none() || timer.with_value(Option::is_some) {
                return;
            }
            let handle = Timeout::new(COSMETIC_CHECK_DELAY_MS, move || {
                if !is_online() || unfilled.try_get_untracked().unwrap_or(true) {
                    return;
                }
                let container_hidden = ad_container
                    .get_untracked()
                    .is_some_and(|el| computed_display_is_none(el.unchecked_ref()));
                let ins_hidden = ins_node
                    .get_untracked()
                    .is_some_and(|el| computed_display_is_none(el.unchecked_ref()));
                if container_hidden || ins_hidden {
                    let _ = unfilled.try_set(true);
                    track_ad_event("ad_blocked", placement, ad_slot);
                    if let Some(state) = ad_block {
                        state.mark_detected();
                    }
                }
            });
            timer.set_value(Some(handle));
        });
        on_cleanup(move || {
            timer.set_value(None);
        });
    }

    type LoadListenerHandle = (web_sys::Element, Closure<dyn FnMut()>);

    /// Component-scoped cleanup guard for the post-load surrogate check.
    ///
    /// Keeps the pending timer and the optional script `load` listener in
    /// separate slots so arming the timer inside the `load` callback never
    /// drops the running closure.
    #[derive(Clone, Copy)]
    pub struct SurrogateCheckGuard {
        timeout: StoredValue<Option<Timeout>, LocalStorage>,
        load_listener: StoredValue<Option<LoadListenerHandle>, LocalStorage>,
    }

    impl SurrogateCheckGuard {
        pub fn new() -> Self {
            let timeout = StoredValue::new_local(None::<Timeout>);
            let load_listener = StoredValue::new_local(None::<LoadListenerHandle>);
            on_cleanup(move || {
                timeout.set_value(None);
                load_listener.update_value(|slot| {
                    if let Some((el, cb)) = slot.take() {
                        let _ = el.remove_event_listener_with_callback(
                            "load",
                            cb.as_ref().unchecked_ref(),
                        );
                    }
                });
            });
            Self {
                timeout,
                load_listener,
            }
        }

        /// After `request_fill`, wait until `adsbygoogle.js` finishes loading
        /// and verify that real AdSense populated `<ins>` with an `<iframe>`
        /// or a `data-ad-status` attribute. Surrogate scripts (like uBlock
        /// Origin's stub) fire `load` cleanly while leaving `<ins>` empty.
        pub fn schedule(
            self,
            node: NodeRef<Ins>,
            unfilled: RwSignal<bool>,
            ad_block: Option<AdBlockState>,
            placement: &'static str,
            ad_slot: &'static str,
        ) {
            let Some(script) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id(LOADER_ID))
            else {
                return;
            };
            if script.has_attribute(FAILED_ATTR) {
                return;
            }
            let arm_timer = move || {
                let handle = Timeout::new(SURROGATE_CHECK_DELAY_MS, move || {
                    if !is_online() || unfilled.try_get_untracked().unwrap_or(true) {
                        return;
                    }
                    let Some(el) = node.get_untracked() else {
                        return;
                    };
                    if !is_rendered_visible(&node) {
                        return;
                    }
                    let elem: &web_sys::Element = el.unchecked_ref();
                    let has_status = elem.get_attribute("data-ad-status").is_some();
                    let has_iframe = elem.query_selector("iframe").ok().flatten().is_some();
                    if !has_status && !has_iframe {
                        let _ = unfilled.try_set(true);
                        track_ad_event("ad_blocked", placement, ad_slot);
                        if let Some(state) = ad_block {
                            state.mark_detected();
                        }
                    }
                });
                let _ = self.timeout.try_set_value(Some(handle));
            };

            if script.has_attribute(LOADED_ATTR) {
                arm_timer();
            } else {
                self.load_listener.update_value(|slot| {
                    if let Some((el, cb)) = slot.take() {
                        let _ = el.remove_event_listener_with_callback(
                            "load",
                            cb.as_ref().unchecked_ref(),
                        );
                    }
                });
                let cb = Closure::<dyn FnMut()>::new(move || {
                    arm_timer();
                });
                if script
                    .add_event_listener_with_callback("load", cb.as_ref().unchecked_ref())
                    .is_ok()
                {
                    let _ = self.load_listener.try_set_value(Some((script, cb)));
                }
            }
        }
    }

    /// Observe `node` with a 300px vertical prefetch margin and flip
    /// `in_viewport` once it nears the viewport, disconnecting immediately on
    /// first intersection and on component cleanup.
    pub fn observe_near_viewport(node: NodeRef<Ins>, in_viewport: RwSignal<bool>) {
        type ObserverHandle = (
            web_sys::IntersectionObserver,
            Closure<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>,
        );
        let handle = StoredValue::new_local(None::<ObserverHandle>);

        Effect::new(move |_| {
            if in_viewport.get_untracked() {
                return;
            }
            let Some(el) = node.get() else {
                return;
            };
            handle.update_value(|slot| {
                if let Some((observer, _)) = slot.take() {
                    observer.disconnect();
                }
            });

            let cb = Closure::<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>::new(
                move |entries: js_sys::Array, observer: web_sys::IntersectionObserver| {
                    let hit = entries.iter().any(|entry| {
                        entry
                            .dyn_into::<web_sys::IntersectionObserverEntry>()
                            .map(|entry| entry.is_intersecting())
                            .unwrap_or(false)
                    });
                    if hit {
                        let _ = in_viewport.try_set(true);
                        observer.disconnect();
                    }
                },
            );
            let opts = web_sys::IntersectionObserverInit::new();
            opts.set_root_margin("300px 0px");
            match web_sys::IntersectionObserver::new_with_options(
                cb.as_ref().unchecked_ref(),
                &opts,
            ) {
                Ok(observer) => {
                    let element: &web_sys::Element = el.unchecked_ref();
                    observer.observe(element);
                    handle.set_value(Some((observer, cb)));
                }
                Err(_) => {
                    // Fallback when IntersectionObserver is unavailable.
                    let _ = in_viewport.try_set(true);
                }
            }
        });

        on_cleanup(move || {
            handle.update_value(|slot| {
                if let Some((observer, _)) = slot.take() {
                    observer.disconnect();
                }
            });
        });
    }

    /// Inject the AdSense loader `<script>` into `<head>`, exactly once per
    /// page. Marks `unfilled` when the loader can't load so the ad box hides,
    /// and notifies `ad_block` when the browser is online.
    pub fn ensure_loader(unfilled: RwSignal<bool>, ad_block: Option<AdBlockState>) {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let script = if let Some(existing) = document.get_element_by_id(LOADER_ID) {
            existing
        } else {
            let Some(head) = document.head() else {
                return;
            };
            let Ok(script) = document.create_element("script") else {
                unfilled.try_set(true);
                return;
            };
            script.set_id(LOADER_ID);
            let _ = script.set_attribute("async", "");
            let _ = script.set_attribute("crossorigin", "anonymous");
            let _ = script.set_attribute("src", ADSENSE_LOADER_URL);
            let on_load = Closure::<dyn FnMut()>::new({
                let script = script.clone();
                move || {
                    let _ = script.set_attribute(LOADED_ATTR, "");
                }
            });
            let _ =
                script.add_event_listener_with_callback("load", on_load.as_ref().unchecked_ref());
            on_load.forget();
            let on_error = Closure::<dyn FnMut()>::new({
                let script = script.clone();
                move || {
                    let _ = script.set_attribute(FAILED_ATTR, "");
                    track_ad_event("ad_blocked", "loader", "none");
                    // try_set: the Ad that injected the loader may have been
                    // unmounted (and its signal disposed) by the time the
                    // error fires.
                    unfilled.try_set(true);
                    if is_online()
                        && let Some(state) = ad_block
                    {
                        state.mark_detected();
                    }
                }
            });
            let _ =
                script.add_event_listener_with_callback("error", on_error.as_ref().unchecked_ref());
            on_error.forget();
            if head.append_child(&script).is_err() {
                unfilled.try_set(true);
                return;
            }
            script
        };
        if script.has_attribute(FAILED_ATTR) {
            unfilled.try_set(true);
            if is_online()
                && let Some(state) = ad_block
            {
                state.mark_detected();
            }
        }
    }

    /// `(adsbygoogle = window.adsbygoogle || []).push({})` — queue one fill
    /// for the most recently mounted unfilled `<ins class="adsbygoogle">`.
    /// Marks `unfilled` when AdSense rejects the request (it throws
    /// synchronously for e.g. zero-width slots).
    pub fn request_fill(unfilled: RwSignal<bool>) {
        let global = js_sys::global();
        let key = JsValue::from_str("adsbygoogle");
        let ads = match js_sys::Reflect::get(&global, &key) {
            Ok(v) if !v.is_undefined() && !v.is_null() => v,
            _ => {
                let queue = js_sys::Array::new();
                if js_sys::Reflect::set(&global, &key, &queue).is_err() {
                    unfilled.try_set(true);
                    return;
                }
                queue.into()
            }
        };
        let push = js_sys::Reflect::get(&ads, &JsValue::from_str("push"))
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
        match push {
            Some(push) => {
                // Ignore push() errors. AdSense throws `TagError: … already
                // have ads` when its loader (requested with ?client= page-level
                // auto ads) has already filled this <ins> before our explicit
                // push runs — which means the ad IS present, so setting
                // `unfilled` here would HIDE a real, rendered ad. The mutation
                // observer on `data-ad-status` is the authoritative
                // filled/unfilled signal and already drives `unfilled`.
                let _ = push.call1(&ads, &js_sys::Object::new());
            }
            None => {
                unfilled.try_set(true);
            }
        }
    }
}

#[cfg(not(feature = "hydrate"))]
mod adsense {
    use super::AdBlockState;
    use leptos::{html, html::Ins, prelude::*};

    /// SSR no-ops: the effects that call these never run on the server, but
    /// the component still has to compile without the wasm-only deps.
    pub fn now_ms() -> f64 {
        0.0
    }
    pub fn loader_failed() -> bool {
        false
    }
    pub fn track_ad_event(_event_name: &str, _placement: &str, _ad_slot: &str) {}
    pub fn track_hidden_pref_once() {}
    pub fn track_adblock_notice_shown_once() {}
    pub fn is_anchor_dismissed() -> bool {
        false
    }
    pub fn persist_anchor_dismissed() {}
    pub fn is_adblock_notice_dismissed() -> bool {
        false
    }
    pub fn persist_adblock_notice_dismissed() {}
    pub fn is_rendered_visible(_node: &NodeRef<Ins>) -> bool {
        false
    }
    pub fn observe_cosmetic_block(
        _ad_container: NodeRef<html::Div>,
        _ins_node: NodeRef<Ins>,
        _unfilled: RwSignal<bool>,
        _ad_block: Option<AdBlockState>,
        _placement: &'static str,
        _ad_slot: &'static str,
    ) {
    }
    #[derive(Clone, Copy)]
    pub struct SurrogateCheckGuard;
    impl SurrogateCheckGuard {
        pub fn new() -> Self {
            Self
        }
        pub fn schedule(
            self,
            _node: NodeRef<Ins>,
            _unfilled: RwSignal<bool>,
            _ad_block: Option<AdBlockState>,
            _placement: &'static str,
            _ad_slot: &'static str,
        ) {
        }
    }
    pub fn observe_near_viewport(_node: NodeRef<Ins>, _in_viewport: RwSignal<bool>) {}
    pub fn ensure_loader(_unfilled: RwSignal<bool>, _ad_block: Option<AdBlockState>) {}
    pub fn request_fill(_unfilled: RwSignal<bool>) {}
}

/// Single mounted `<ins class="adsbygoogle">` lifecycle. Remounted by `<Ad>`
/// whenever an SPA route/entity refresh triggers a new generation.
#[component]
fn AdUnit(
    ad_class: &'static str,
    ad_slot: &'static str,
    placement: &'static str,
    format: Option<&'static str>,
    responsive_attr: Option<&'static str>,
    lazy: bool,
    ad_container: NodeRef<html::Div>,
    unfilled: RwSignal<bool>,
    on_requested: Callback<()>,
) -> impl IntoView {
    let node = NodeRef::<Ins>::new();
    let ad_block = use_context::<AdBlockState>();
    let requested = RwSignal::new(false);
    let in_viewport = RwSignal::new(!lazy);
    let UseElementSizeReturn { width, height } = use_element_size(node);
    let has_layout_size = Signal::derive(move || width.get() > 0.0 && height.get() > 0.0);
    let surrogate_guard = adsense::SurrogateCheckGuard::new();

    if lazy {
        adsense::observe_near_viewport(node, in_viewport);
    }
    adsense::observe_cosmetic_block(ad_container, node, unfilled, ad_block, placement, ad_slot);

    let _mutation_observer = use_mutation_observer_with_options(
        node,
        move |mutations, _| {
            if mutations.into_iter().any(|record| {
                record
                    .attribute_name()
                    .map(|name| name == "data-ad-status")
                    .unwrap_or_default()
            }) && let Some(node) = node.get_untracked()
                && let Some(status) = node.deref().get_attribute("data-ad-status")
            {
                info!("ad status {status}");
                let is_unfilled = status == "unfilled";
                unfilled.set(is_unfilled);
                if status == "filled" {
                    adsense::track_ad_event("ad_filled", placement, ad_slot);
                } else if is_unfilled {
                    adsense::track_ad_event("ad_unfilled", placement, ad_slot);
                }
            }
        },
        UseMutationObserverOptions::default().attributes(true),
    );

    // Runs client-side only once `<ins>` has mounted, has non-zero rendered
    // dimensions (never firing into `display: none` responsive containers),
    // and — for `lazy=true` slots — has scrolled near the viewport. Each mount
    // triggers at most one `adsbygoogle.push({})`.
    Effect::new(move |_| {
        if requested.get_untracked() {
            return;
        }
        if node.get().is_none() || !has_layout_size.get() || !in_viewport.get() {
            return;
        }
        if !adsense::is_rendered_visible(&node) {
            return;
        }
        requested.set(true);
        on_requested.run(());
        adsense::ensure_loader(unfilled, ad_block);
        adsense::request_fill(unfilled);
        surrogate_guard.schedule(node, unfilled, ad_block, placement, ad_slot);
    });

    view! {
        <ins
            class=["adsbygoogle block ", ad_class].concat()
            data-ad-client=AD_CLIENT
            data-ad-slot=ad_slot
            data-ad-format=format
            data-full-width-responsive=responsive_attr
            node_ref=node
        ></ins>
    }
}

/// Clickable "Advertisements" badge paired with a popover explaining that ads
/// can be turned off in Settings or left enabled to support the site.
#[component]
fn AdBadge(#[prop(optional)] initial_open: bool) -> impl IntoView {
    let i18n = use_i18n();
    let open = RwSignal::new(initial_open);
    let root_ref = NodeRef::<html::Div>::new();
    let trigger_ref = NodeRef::<html::Button>::new();
    let token = use_dismissable(root_ref, move || open.set(false));

    let focus_trigger = move || {
        #[cfg(feature = "hydrate")]
        if let Some(el) = trigger_ref.get_untracked() {
            let _ = el.focus();
        }
    };

    view! {
        <div class="ad-badge-wrap" node_ref=root_ref>
            <button
                type="button"
                class="ad-badge-trigger"
                node_ref=trigger_ref
                aria-haspopup="dialog"
                aria-expanded=move || if open.get() { "true" } else { "false" }
                on:click=move |_| {
                    let opening = !open.get_untracked();
                    if opening {
                        token.opening();
                    }
                    open.set(opening);
                }
            >
                <span>{t!(i18n, ads_label)}</span>
                <Icon icon=i::BsInfoCircle width="0.95em" height="0.95em" aria_hidden=true />
            </button>
            <Show when=move || open.get()>
                <div
                    class="ad-disclaimer-popover"
                    role="dialog"
                    aria-label=t_string!(i18n, ad_settings)
                    on:keydown=move |ev| {
                        if ev.key() == "Escape" {
                            ev.stop_propagation();
                            open.set(false);
                            focus_trigger();
                        }
                    }
                >
                    <div class="ad-disclaimer-header">
                        <span class="ad-disclaimer-title">{t!(i18n, ads_label)}</span>
                        <button
                            type="button"
                            class="ad-disclaimer-close"
                            aria-label=t_string!(i18n, close).to_string()
                            on:click=move |_| {
                                open.set(false);
                                focus_trigger();
                            }
                        >
                            "×"
                        </button>
                    </div>
                    <p class="ad-disclaimer-body">{t!(i18n, ad_disclaimer_body)}</p>
                    <a
                        href="/settings#ad-settings"
                        class="ad-disclaimer-link"
                        on:click=move |_| open.set(false)
                    >
                        <Icon icon=i::IoSettingsSharp width="1em" height="1em" aria_hidden=true />
                        <span>{t!(i18n, ad_disclaimer_settings_cta)}</span>
                    </a>
                </div>
            </Show>
        </div>
    }
}

#[component]
pub fn Ad(
    #[prop(optional)] class: Option<&'static str>,
    #[prop(optional)] ad_slot: Option<&'static str>,
    #[prop(optional)] placement: Option<&'static str>,
    #[prop(optional)] format: Option<&'static str>,
    #[prop(optional)] full_width_responsive: Option<bool>,
    #[prop(optional)] lazy: bool,
    #[prop(optional, into)] refresh_key: Option<Signal<String>>,
) -> impl IntoView {
    let ad_class = class.unwrap_or("ad-banner-ins");
    let ad_slot = ad_slot.unwrap_or(slots::DEFAULT);
    let placement = placement.unwrap_or("inline");
    let responsive_attr = full_width_responsive.map(|v| if v { "true" } else { "false" });
    let cookies = use_context::<Cookies>().unwrap();
    let (hide_ads, _) = cookies.use_cookie_typed::<_, bool>("HIDE_ADS");
    let ad_block = use_context::<AdBlockState>();
    let ad_container = NodeRef::<html::Div>::new();
    let unfilled = RwSignal::new(false);
    let generation = RwSignal::new(0u32);
    let last_fill_ms = RwSignal::new(None::<f64>);

    Effect::new(move |_| {
        if hide_ads.get().unwrap_or_default() {
            adsense::track_hidden_pref_once();
        }
    });

    // If the shared AdSense loader fails after another slot triggered it,
    // collapse this slot too so empty rails/anchors never linger on screen.
    Effect::new(move |_| {
        if ad_block.is_some_and(|state| state.is_detected()) && adsense::loader_failed() {
            unfilled.set(true);
        }
    });

    let on_requested = Callback::new(move |()| {
        last_fill_ms.set(Some(adsense::now_ms()));
    });

    if let Some(refresh_key) = refresh_key {
        Effect::new(move |previous: Option<String>| {
            let next = refresh_key.get();
            let last_ms = last_fill_ms.get_untracked();
            let elapsed = last_ms.map(|ts| adsense::now_ms() - ts).unwrap_or_default();
            if should_refresh_ad(
                previous.as_deref(),
                &next,
                last_ms.is_some(),
                elapsed,
                AD_REFRESH_COOLDOWN_MS,
            ) {
                unfilled.set(false);
                last_fill_ms.set(None);
                generation.update(|g| *g = g.wrapping_add(1));
            }
            next
        });
    }

    let ads_visible = Signal::derive(move || !hide_ads.get().unwrap_or_default());
    view! {
        <Show when=ads_visible>
            <div class:hidden=unfilled class="ad" node_ref=ad_container>
                <div class="flex flex-col items-start gap-1 h-full">
                    <AdBadge />
                    <For
                        each=move || [generation.get()]
                        key=|gen_id| *gen_id
                        children=move |_| {
                            view! {
                                <AdUnit
                                    ad_class
                                    ad_slot
                                    placement
                                    format
                                    responsive_attr
                                    lazy
                                    ad_container
                                    unfilled
                                    on_requested
                                />
                            }
                        }
                    />
                </div>
            </div>
        </Show>
    }
    .into_any()
}

#[component]
pub fn DesktopAdRail() -> impl IntoView {
    let i18n = use_i18n();
    let cookies = use_context::<Cookies>().unwrap();
    let (hide_ads, _) = cookies.use_cookie_typed::<_, bool>("HIDE_ADS");
    let ads_visible = Signal::derive(move || !hide_ads.get().unwrap_or_default());
    let location = use_location_or_default();
    let route_key = Signal::derive(move || location.pathname.get());

    view! {
        <Show when=ads_visible>
            <aside class="app-ad-rail" aria-label=t_string!(i18n, ad_aria_label)>
                <div class="ad-rail-slot sticky top-4">
                    // Sized in tailwind.css (.ad-rail-ins): 300x600, or
                    // 300x1050 on viewports tall enough to fit it.
                    <Ad
                        class="ad-rail-ins"
                        ad_slot=slots::DESKTOP_RAIL
                        placement="desktop_rail"
                        refresh_key=route_key
                    />
                </div>
            </aside>
        </Show>
    }
}

/// Dismissible 728x90 sticky bottom leaderboard for medium desktop/laptop
/// viewports (1024px–1535px, or 1024px–1351px when the sidebar is collapsed),
/// where neither `<MobileBar />` nor `<DesktopAdRail />` is displayed.
///
/// Dismissal is remembered in `sessionStorage` and read inside a post-hydration
/// `Effect` so SSR and initial hydration trees always agree.
#[component]
pub fn LaptopBottomAnchorAd() -> impl IntoView {
    let i18n = use_i18n();
    let cookies = use_context::<Cookies>().unwrap();
    let (hide_ads, _) = cookies.use_cookie_typed::<_, bool>("HIDE_ADS");
    let dismissed = RwSignal::new(false);
    Effect::new(move |_| {
        if adsense::is_anchor_dismissed() {
            dismissed.set(true);
        }
    });
    let visible = Signal::derive(move || !hide_ads.get().unwrap_or_default() && !dismissed.get());
    let location = use_location_or_default();
    let route_key = Signal::derive(move || location.pathname.get());

    view! {
        <Show when=visible>
            <aside class="app-bottom-anchor-ad" aria-label=t_string!(i18n, ad_aria_label)>
                <div class="app-bottom-anchor-inner">
                    <Ad
                        class="ad-anchor-ins"
                        ad_slot=slots::LAPTOP_ANCHOR
                        placement="laptop_anchor"
                        refresh_key=route_key
                    />
                    <button
                        type="button"
                        class="app-bottom-anchor-dismiss"
                        aria-label=t_string!(i18n, close).to_string()
                        on:click=move |_| {
                            adsense::persist_anchor_dismissed();
                            dismissed.set(true);
                        }
                    >
                        "×"
                    </button>
                </div>
            </aside>
        </Show>
    }
}

/// Polite, non-blocking notice shown once when an ad blocker is detected and
/// the visitor has not already opted out of ads via `HIDE_ADS`.
///
/// Offers two equal paths: keep supporting Ultros by allowlisting the site
/// (dismisses permanently in `localStorage`), or turn ads off directly via
/// `HIDE_ADS=true` so future SSR responses skip AdSense preloads and ad slots
/// altogether.
#[component]
pub fn AdBlockNotice() -> impl IntoView {
    let i18n = use_i18n();
    let cookies = use_context::<Cookies>().unwrap();
    let (hide_ads, set_hide_ads) = cookies.use_cookie_typed::<_, bool>("HIDE_ADS");
    let ad_block = use_context::<AdBlockState>();
    let toasts = use_toast();
    let dismissed = RwSignal::new(false);

    Effect::new(move |_| {
        if adsense::is_adblock_notice_dismissed() {
            dismissed.set(true);
        }
    });

    let visible = Signal::derive(move || {
        should_show_ad_block_notice(
            hide_ads.get().unwrap_or_default(),
            dismissed.get(),
            ad_block.is_some_and(|state| state.is_detected()),
        )
    });

    Effect::new(move |_| {
        if visible.get() {
            adsense::track_adblock_notice_shown_once();
        }
    });

    let on_dismiss = move |_| {
        adsense::persist_adblock_notice_dismissed();
        dismissed.set(true);
        adsense::track_ad_event("ad_block_notice_dismiss", "notice", "none");
    };

    let on_disable_ads = move |_| {
        set_hide_ads(Some(true));
        adsense::persist_adblock_notice_dismissed();
        dismissed.set(true);
        adsense::track_ad_event("ad_block_notice_opt_out", "notice", "none");
        if let Some(toasts) = toasts {
            toasts.info(t_string!(i18n, ad_block_notice_disabled_toast));
        }
    };

    view! {
        <Show when=visible>
            <aside
                class="ad-block-notice"
                role="status"
                aria-live="polite"
                aria-label=t_string!(i18n, ad_block_notice_title)
            >
                <div class="ad-block-notice-header">
                    <div class="ad-block-notice-title-row">
                        <Icon icon=i::BsInfoCircle width="1.05em" height="1.05em" aria_hidden=true />
                        <span class="ad-block-notice-title">{t!(i18n, ad_block_notice_title)}</span>
                    </div>
                    <button
                        type="button"
                        class="ad-disclaimer-close"
                        aria-label=t_string!(i18n, close).to_string()
                        on:click=on_dismiss
                    >
                        "×"
                    </button>
                </div>
                <p class="ad-block-notice-body">{t!(i18n, ad_block_notice_body)}</p>
                <div class="ad-block-notice-actions">
                    <button
                        type="button"
                        class="btn-secondary ad-block-notice-btn"
                        on:click=on_disable_ads
                    >
                        {t!(i18n, ad_block_notice_disable_cta)}
                    </button>
                    <button
                        type="button"
                        class="btn-ghost ad-block-notice-btn"
                        on:click=on_dismiss
                    >
                        {t!(i18n, ad_block_notice_dismiss)}
                    </button>
                </div>
            </aside>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AD_REFRESH_COOLDOWN_MS, AdBadge, should_refresh_ad, should_show_ad_block_notice,
        viewport_bucket,
    };
    use leptos::prelude::*;

    #[test]
    fn ad_block_notice_visibility_truth_table() {
        assert!(should_show_ad_block_notice(false, false, true));
        assert!(!should_show_ad_block_notice(false, false, false));
        assert!(!should_show_ad_block_notice(true, false, true));
        assert!(!should_show_ad_block_notice(false, true, true));
        assert!(!should_show_ad_block_notice(true, true, true));
    }

    #[test]
    fn ad_badge_starts_closed_and_opens_settings_disclaimer_popover() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<
                ultros_i18n::i18n::Locale,
            >());

            let closed_html = view! { <AdBadge /> }.to_html();
            assert!(closed_html.contains("ad-badge-trigger"), "{closed_html}");
            assert!(
                closed_html.contains("aria-haspopup=\"dialog\""),
                "{closed_html}"
            );
            assert!(
                closed_html.contains("aria-expanded=\"false\""),
                "{closed_html}"
            );
            assert!(
                !closed_html.contains("ad-disclaimer-popover"),
                "popover should stay closed by default: {closed_html}"
            );
            assert!(
                !closed_html.contains("/settings"),
                "settings link must only render when the badge popover is open: {closed_html}"
            );

            let open_html = view! { <AdBadge initial_open=true /> }.to_html();
            assert!(open_html.contains("aria-expanded=\"true\""), "{open_html}");
            assert!(open_html.contains("ad-disclaimer-popover"), "{open_html}");
            assert!(open_html.contains("role=\"dialog\""), "{open_html}");
            assert!(
                open_html.contains("href=\"/settings#ad-settings\""),
                "{open_html}"
            );
            assert!(
                open_html.contains("You can disable ads anytime on the Settings page"),
                "{open_html}"
            );
            assert!(open_html.contains("Open ad settings"), "{open_html}");
        });
    }

    #[test]
    fn viewport_buckets_match_ad_layout_breakpoints() {
        assert_eq!(viewport_bucket(375.0), "mobile");
        assert_eq!(viewport_bucket(1023.0), "mobile");
        assert_eq!(viewport_bucket(1024.0), "laptop");
        assert_eq!(viewport_bucket(1440.0), "laptop");
        assert_eq!(viewport_bucket(1536.0), "wide");
        assert_eq!(viewport_bucket(2560.0), "wide");
        assert_eq!(viewport_bucket(f64::NAN), "mobile");
    }

    #[test]
    fn refresh_skips_initial_mount_and_unchanged_routes() {
        assert!(!should_refresh_ad(
            None,
            "/item/123",
            true,
            60_000.0,
            AD_REFRESH_COOLDOWN_MS,
        ));
        assert!(!should_refresh_ad(
            Some("/item/123"),
            "/item/123",
            true,
            60_000.0,
            AD_REFRESH_COOLDOWN_MS,
        ));
    }

    #[test]
    fn refresh_waits_for_fill_and_cooldown() {
        // Hidden or not-yet-scrolled slot never filled: nothing stale to replace.
        assert!(!should_refresh_ad(
            Some("/item/123"),
            "/item/456",
            false,
            60_000.0,
            AD_REFRESH_COOLDOWN_MS,
        ));
        // Rapid click under cooldown does not spam ad requests.
        assert!(!should_refresh_ad(
            Some("/item/123"),
            "/item/456",
            true,
            10_000.0,
            AD_REFRESH_COOLDOWN_MS,
        ));
        // Route change after cooldown remounts cleanly.
        assert!(should_refresh_ad(
            Some("/item/123"),
            "/item/456",
            true,
            AD_REFRESH_COOLDOWN_MS,
            AD_REFRESH_COOLDOWN_MS,
        ));
    }
}

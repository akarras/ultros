use leptos::prelude::*;
use ultros_api_types::websocket::{FilterPredicate, ServerClient, SocketMessageType};

#[cfg(not(feature = "ssr"))]
mod client {
    use super::*;
    use chrono::{DateTime, Utc};
    use gloo_timers::callback::Timeout;
    use send_wrapper::SendWrapper;
    use std::{
        cell::{Cell, RefCell},
        collections::{HashMap, HashSet},
        rc::{Rc, Weak},
    };
    use ultros_api_types::websocket::ClientMessage;
    use wasm_bindgen::{JsCast, closure::Closure};
    use web_sys::{CloseEvent, Event, MessageEvent, WebSocket};

    type Handler = Box<dyn Fn(ServerClient)>;
    type EventClosure<E> = RefCell<Option<Closure<dyn FnMut(E)>>>;

    /// One entry in `subscription_messages`. Most subscriptions (market
    /// filters, legacy list subscriptions) send the same JSON on every
    /// reconnect, so the serialized text is captured once. A list document
    /// subscription's version changes as the local document advances, so
    /// its replay message must be rebuilt at send time from a factory
    /// rather than replayed verbatim (spec section 5: a stale version in
    /// the replayed handshake would make the server's diff miss whatever
    /// the client committed since the original subscribe).
    enum SubscriptionEntry {
        Static(String),
        Dynamic(Rc<dyn Fn() -> ClientMessage>),
    }

    #[derive(Clone)]
    pub struct RealtimeClient {
        pub status: Signal<String>,
        pub last_update: Signal<Option<DateTime<Utc>>>,
        inner: SendWrapper<Rc<RealtimeInner>>,
    }

    pub struct RealtimeSubscription {
        client: RealtimeClient,
        subscription_id: u64,
    }

    struct RealtimeInner {
        socket: RefCell<Option<WebSocket>>,
        handlers: RefCell<HashMap<u64, Handler>>,
        subscription_messages: RefCell<HashMap<u64, SubscriptionEntry>>,
        /// Subscription ids created by `subscribe_list_doc`, so the bare
        /// `ServerClient::Error` broadcast arm in `dispatch_message` can
        /// skip them: a list-doc handler must only ever see an `Error` that
        /// was scoped to it (wrapped in `SubscriptionEvent` by the server),
        /// never one meant for some other subscription attempt on the same
        /// socket. Legacy (market/list) handlers are unaffected and keep
        /// receiving every broadcast `Error` as before.
        list_doc_subscriptions: RefCell<HashSet<u64>>,
        pending_messages: RefCell<Vec<String>>,
        next_subscription_id: Cell<u64>,
        suspended: Cell<bool>,
        reconnect_attempt: Cell<u32>,
        connection_generation: Cell<u64>,
        reconnect_timer: RefCell<Option<Timeout>>,
        status: Signal<String>,
        last_update: Signal<Option<DateTime<Utc>>>,
        set_status: WriteSignal<String>,
        set_last_update: WriteSignal<Option<DateTime<Utc>>>,
        onopen: EventClosure<Event>,
        onmessage: EventClosure<MessageEvent>,
        onclose: EventClosure<CloseEvent>,
        onerror: EventClosure<Event>,
    }

    impl RealtimeInner {
        /// Browser event targets must release their references before the Rust
        /// closures are destroyed. CLOSING can still deliver a close event
        /// after a replacement connection has already opened.
        fn retire_socket(&self) {
            self.connection_generation
                .set(self.connection_generation.get().wrapping_add(1));
            self.reconnect_timer.borrow_mut().take();
            if let Some(socket) = self.socket.borrow_mut().take() {
                socket.set_onopen(None);
                socket.set_onmessage(None);
                socket.set_onclose(None);
                socket.set_onerror(None);
                let _ = socket.close();
            }
            self.onopen.borrow_mut().take();
            self.onmessage.borrow_mut().take();
            self.onclose.borrow_mut().take();
            self.onerror.borrow_mut().take();
        }
    }

    impl Drop for RealtimeInner {
        fn drop(&mut self) {
            self.retire_socket();
        }
    }

    impl RealtimeClient {
        pub fn new() -> Self {
            let (status, set_status) = signal("connecting".to_string());
            let (last_update, set_last_update) = signal(None);
            let client = Self {
                status: status.into(),
                last_update: last_update.into(),
                inner: SendWrapper::new(Rc::new(RealtimeInner {
                    socket: RefCell::new(None),
                    handlers: RefCell::new(HashMap::new()),
                    subscription_messages: RefCell::new(HashMap::new()),
                    list_doc_subscriptions: RefCell::new(HashSet::new()),
                    pending_messages: RefCell::new(Vec::new()),
                    next_subscription_id: Cell::new(1),
                    suspended: Cell::new(false),
                    reconnect_attempt: Cell::new(0),
                    connection_generation: Cell::new(0),
                    reconnect_timer: RefCell::new(None),
                    status: status.into(),
                    last_update: last_update.into(),
                    set_status,
                    set_last_update,
                    onopen: RefCell::new(None),
                    onmessage: RefCell::new(None),
                    onclose: RefCell::new(None),
                    onerror: RefCell::new(None),
                })),
            };
            client.watch_page_lifecycle();
            client.connect();
            client
        }

        // A background tab can freeze without a navigation. A cached
        // document can receive both pairs of events. Retire the connection
        // once, preserving subscriptions for the normal onopen replay.
        fn watch_page_lifecycle(&self) {
            use leptos::ev::Custom;
            use leptos_use::{use_document, use_event_listener, use_window};

            let client = self.clone();
            let suspend = move |_: Event| {
                if !client.inner.suspended.replace(true) {
                    client.inner.retire_socket();
                }
            };
            let client = self.clone();
            let resume = move |_: Event| {
                if client.inner.suspended.replace(false) {
                    client.inner.set_status.set("connecting".to_string());
                    client.connect();
                }
            };

            let _ = use_event_listener(use_window(), Custom::new("pagehide"), suspend.clone());
            let _ = use_event_listener(use_window(), Custom::new("pageshow"), resume.clone());
            let _ = use_event_listener(use_document(), Custom::new("freeze"), suspend);
            let _ = use_event_listener(use_document(), Custom::new("resume"), resume);
        }

        pub fn subscribe_market(
            &self,
            filter: FilterPredicate,
            msg_type: SocketMessageType,
            handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            let subscription_id = self.next_subscription_id();
            self.inner
                .handlers
                .borrow_mut()
                .insert(subscription_id, Box::new(handler));
            self.send_subscription(
                subscription_id,
                ClientMessage::AddSubscribe {
                    subscription_id: Some(subscription_id),
                    filter,
                    msg_type,
                },
            );
            RealtimeSubscription {
                client: self.clone(),
                subscription_id,
            }
        }

        pub fn subscribe_list(
            &self,
            list_id: i32,
            handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            let subscription_id = self.next_subscription_id();
            self.inner
                .handlers
                .borrow_mut()
                .insert(subscription_id, Box::new(handler));
            self.send_subscription(
                subscription_id,
                ClientMessage::SubscribeList {
                    subscription_id: Some(subscription_id),
                    list_id,
                },
            );
            RealtimeSubscription {
                client: self.clone(),
                subscription_id,
            }
        }

        /// Subscribe to the caller's notification inbox: fired alerts arrive
        /// as `ServerClient::Notification` wrapped in `SubscriptionEvent`.
        /// The subscribe message is stored as a `Static` entry so it replays
        /// verbatim on reconnect, same as `subscribe_list`.
        pub fn subscribe_notifications(
            &self,
            handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            let subscription_id = self.next_subscription_id();
            self.inner
                .handlers
                .borrow_mut()
                .insert(subscription_id, Box::new(handler));
            self.send_subscription(
                subscription_id,
                ClientMessage::SubscribeNotifications {
                    subscription_id: Some(subscription_id),
                    expected_user_id: None,
                },
            );
            RealtimeSubscription {
                client: self.clone(),
                subscription_id,
            }
        }

        /// Spec section 5: subscribe to a list's document. `version` is
        /// called both for the immediate handshake and, if the socket
        /// reconnects, again at replay time — so it must read the *current*
        /// local version (typically `move || handle.version()`), not a
        /// value captured once at subscribe time. The server treats every
        /// reply on this subscription id as a (re)handshake: a fresh
        /// `ListDocSubscribed` also arrives after a `MissingHistory` resync
        /// on the update path, not only on the first reply.
        pub fn subscribe_list_doc(
            &self,
            list_id: i32,
            expected_user_id: i64,
            version: impl Fn() -> Vec<u8> + 'static,
            handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            let subscription_id = self.next_subscription_id();
            self.inner
                .handlers
                .borrow_mut()
                .insert(subscription_id, Box::new(handler));
            self.inner
                .list_doc_subscriptions
                .borrow_mut()
                .insert(subscription_id);
            let factory: Rc<dyn Fn() -> ClientMessage> =
                Rc::new(move || ClientMessage::SubscribeListDoc {
                    subscription_id: Some(subscription_id),
                    list_id,
                    expected_user_id: Some(expected_user_id),
                    version: version(),
                });
            self.send_dynamic_subscription(subscription_id, factory);
            RealtimeSubscription {
                client: self.clone(),
                subscription_id,
            }
        }

        /// One local commit. Sent only if the socket is open right now;
        /// returns whether it went out. Never queued into
        /// `pending_messages` on failure — an offline edit is not lost, it
        /// just waits in the document itself, and the next handshake's
        /// `export_since` diff covers it along with everything else the
        /// server lacks (spec section 5's "no offline queue").
        pub fn send_list_doc_update(
            &self,
            list_id: i32,
            expected_user_id: i64,
            update: Vec<u8>,
        ) -> bool {
            let Ok(text) = serde_json::to_string(&ClientMessage::ListDocUpdate {
                list_id,
                expected_user_id: Some(expected_user_id),
                update,
            }) else {
                return false;
            };
            self.send_text(&text)
        }

        fn next_subscription_id(&self) -> u64 {
            let id = self.inner.next_subscription_id.get();
            self.inner.next_subscription_id.set(id + 1);
            id
        }

        fn send_subscription(&self, subscription_id: u64, message: ClientMessage) {
            let Ok(text) = serde_json::to_string(&message) else {
                return;
            };
            self.inner
                .subscription_messages
                .borrow_mut()
                .insert(subscription_id, SubscriptionEntry::Static(text.clone()));
            if !self.send_text(&text) {
                self.connect();
            }
        }

        fn send_dynamic_subscription(
            &self,
            subscription_id: u64,
            factory: Rc<dyn Fn() -> ClientMessage>,
        ) {
            let message = factory();
            self.inner
                .subscription_messages
                .borrow_mut()
                .insert(subscription_id, SubscriptionEntry::Dynamic(factory));
            let Ok(text) = serde_json::to_string(&message) else {
                return;
            };
            if !self.send_text(&text) {
                self.connect();
            }
        }

        fn send_control(&self, message: ClientMessage) {
            let Ok(text) = serde_json::to_string(&message) else {
                return;
            };
            if !self.send_text(&text) {
                self.inner.pending_messages.borrow_mut().push(text);
                self.connect();
            }
        }

        fn send_text(&self, text: &str) -> bool {
            let Some(socket) = self.inner.socket.borrow().as_ref().cloned() else {
                return false;
            };
            if socket.ready_state() == WebSocket::OPEN {
                socket.send_with_str(text).is_ok()
            } else {
                false
            }
        }

        fn connect(&self) {
            if self.inner.suspended.get() {
                return;
            }
            if let Some(socket) = self.inner.socket.borrow().as_ref() {
                let ready_state = socket.ready_state();
                if ready_state == WebSocket::OPEN || ready_state == WebSocket::CONNECTING {
                    return;
                }
            }

            self.inner.retire_socket();
            let generation = self.inner.connection_generation.get();
            let Some(url) = websocket_url() else {
                return;
            };
            let Ok(socket) = WebSocket::new(&url) else {
                self.schedule_reconnect();
                return;
            };

            let weak = Rc::downgrade(&self.inner);
            let onopen = Closure::wrap(Box::new(move |_event: Event| {
                if let Some(inner) = current_connection(&weak, generation) {
                    inner.reconnect_timer.borrow_mut().take();
                    inner.reconnect_attempt.set(0);
                    inner.set_status.set("live".to_string());
                    if let Some(socket) = inner.socket.borrow().as_ref().cloned() {
                        for entry in inner.subscription_messages.borrow().values() {
                            let text = match entry {
                                SubscriptionEntry::Static(text) => Some(text.clone()),
                                // Rebuilt now, not replayed verbatim: a
                                // list-doc subscription's version may have
                                // moved since it was first sent.
                                SubscriptionEntry::Dynamic(factory) => {
                                    serde_json::to_string(&factory()).ok()
                                }
                            };
                            if let Some(text) = text {
                                let _ = socket.send_with_str(&text);
                            }
                        }
                        for message in inner.pending_messages.borrow_mut().drain(..) {
                            let _ = socket.send_with_str(&message);
                        }
                    }
                }
            }) as Box<dyn FnMut(_)>);
            socket.set_onopen(Some(onopen.as_ref().unchecked_ref()));
            *self.inner.onopen.borrow_mut() = Some(onopen);

            let weak = Rc::downgrade(&self.inner);
            let onmessage = Closure::wrap(Box::new(move |event: MessageEvent| {
                if current_connection(&weak, generation).is_none() {
                    return;
                }
                let Some(text) = event.data().as_string() else {
                    return;
                };
                let Ok(message) = serde_json::from_str::<ServerClient>(&text) else {
                    return;
                };
                dispatch_message(&weak, message);
            }) as Box<dyn FnMut(_)>);
            socket.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
            *self.inner.onmessage.borrow_mut() = Some(onmessage);

            let weak = Rc::downgrade(&self.inner);
            let onclose = Closure::wrap(Box::new(move |_event: CloseEvent| {
                if current_connection(&weak, generation).is_some() {
                    schedule_reconnect(&weak);
                }
            }) as Box<dyn FnMut(_)>);
            socket.set_onclose(Some(onclose.as_ref().unchecked_ref()));
            *self.inner.onclose.borrow_mut() = Some(onclose);

            let weak = Rc::downgrade(&self.inner);
            let onerror = Closure::wrap(Box::new(move |_event: Event| {
                if current_connection(&weak, generation).is_some() {
                    schedule_reconnect(&weak);
                }
            }) as Box<dyn FnMut(_)>);
            socket.set_onerror(Some(onerror.as_ref().unchecked_ref()));
            *self.inner.onerror.borrow_mut() = Some(onerror);

            *self.inner.socket.borrow_mut() = Some(socket);
        }

        fn schedule_reconnect(&self) {
            schedule_reconnect(&Rc::downgrade(&self.inner));
        }

        fn unsubscribe(&self, subscription_id: u64) {
            self.inner.handlers.borrow_mut().remove(&subscription_id);
            self.inner
                .subscription_messages
                .borrow_mut()
                .remove(&subscription_id);
            self.inner
                .list_doc_subscriptions
                .borrow_mut()
                .remove(&subscription_id);
            self.send_control(ClientMessage::Unsubscribe { subscription_id });
        }
    }

    impl RealtimeSubscription {
        /// Re-send this subscription's message, rebuilding a dynamic one
        /// from its factory (so a list-doc handshake goes out with the
        /// *current* local version). Used when the server says the
        /// subscription went `Stale`: spec section 5 wants a fresh
        /// handshake, not just a status change.
        ///
        /// Takes only `subscription_messages.borrow()`, and drops it before
        /// running the factory or touching the socket, so this is safe to
        /// call from anywhere a handler's own callbacks run — but not from
        /// inside `dispatch_message` itself, which holds
        /// `handlers.borrow()` (callers defer it; see `list_doc::sync`).
        ///
        /// Returns whether the message actually went out over an open
        /// socket. The factory runs (and, for a list-doc subscription,
        /// consumes any one-shot "ask for a snapshot" flag it reads) even
        /// when this returns `false` — a caller that armed such a flag
        /// before calling this needs the return value to know whether to
        /// re-arm it (M2), since a failed send here means the flag's effect
        /// never reached the server.
        pub fn resubscribe(&self) -> bool {
            let entry = self
                .client
                .inner
                .subscription_messages
                .borrow()
                .get(&self.subscription_id)
                .map(|entry| match entry {
                    SubscriptionEntry::Static(text) => Ok(text.clone()),
                    SubscriptionEntry::Dynamic(factory) => Err(factory.clone()),
                });
            let text = match entry {
                Some(Ok(text)) => text,
                Some(Err(factory)) => {
                    let Ok(text) = serde_json::to_string(&factory()) else {
                        return false;
                    };
                    text
                }
                None => return false,
            };
            if self.client.send_text(&text) {
                true
            } else {
                self.client.connect();
                false
            }
        }
    }

    impl Drop for RealtimeSubscription {
        fn drop(&mut self) {
            self.client.unsubscribe(self.subscription_id);
        }
    }

    fn dispatch_message(weak: &Weak<RealtimeInner>, message: ServerClient) {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        match &message {
            ServerClient::Sales(_)
            | ServerClient::Listings(_)
            | ServerClient::ListUpdate(_)
            | ServerClient::ListDocUpdate { .. } => {
                inner.set_last_update.set(Some(Utc::now()));
            }
            _ => {}
        }
        match message {
            ServerClient::SubscriptionEvent {
                subscription_id,
                event,
            } => {
                if let Some(handler) = inner.handlers.borrow().get(&subscription_id) {
                    handler(*event);
                }
            }
            ServerClient::Stale { subscription_id } => {
                if let Some(handler) = inner.handlers.borrow().get(&subscription_id) {
                    handler(ServerClient::Stale { subscription_id });
                }
            }
            ServerClient::Subscribed { subscription_id } => {
                if let Some(handler) = inner.handlers.borrow().get(&subscription_id) {
                    handler(ServerClient::Subscribed { subscription_id });
                }
            }
            ServerClient::Unsubscribed { subscription_id } => {
                if let Some(handler) = inner.handlers.borrow().get(&subscription_id) {
                    handler(ServerClient::Unsubscribed { subscription_id });
                }
            }
            ServerClient::Error { .. } => {
                // A bare Error is a broadcast: every handler on the socket
                // normally sees it, matching legacy behaviour. List-doc
                // handlers are the exception (see `list_doc_subscriptions`
                // above) — they only ever get an Error that the server
                // scoped to them via SubscriptionEvent, so a broadcast
                // meant for some other subscription attempt on the socket
                // is not confused for one about their own list.
                let list_doc_ids = inner.list_doc_subscriptions.borrow();
                for (subscription_id, handler) in inner.handlers.borrow().iter() {
                    if !list_doc_ids.contains(subscription_id) {
                        handler(message.clone());
                    }
                }
            }
            ServerClient::ListDocSubscribed {
                subscription_id, ..
            } => {
                if let Some(handler) = inner.handlers.borrow().get(&subscription_id) {
                    handler(message.clone());
                }
            }
            ServerClient::ListDocUpdate { .. } => {
                // Relayed updates normally arrive wrapped in SubscriptionEvent;
                // an unwrapped one goes to every handler like ListUpdate does.
                for handler in inner.handlers.borrow().values() {
                    handler(message.clone());
                }
            }
            ServerClient::SocketConnected
            | ServerClient::SubscriptionCreated
            | ServerClient::Notification(_) => {}
            ServerClient::Sales(_) | ServerClient::Listings(_) | ServerClient::ListUpdate(_) => {
                for handler in inner.handlers.borrow().values() {
                    handler(message.clone());
                }
            }
        }
    }

    fn current_connection(
        weak: &Weak<RealtimeInner>,
        generation: u64,
    ) -> Option<Rc<RealtimeInner>> {
        weak.upgrade()
            .filter(|inner| inner.connection_generation.get() == generation)
    }

    fn schedule_reconnect(weak: &Weak<RealtimeInner>) {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        inner.set_status.set("reconnecting".to_string());
        if inner.subscription_messages.borrow().is_empty()
            && inner.pending_messages.borrow().is_empty()
        {
            inner.set_status.set("offline".to_string());
            return;
        }
        // Browsers commonly emit error followed by close for one failure.
        // Keep one owned timer instead of accumulating forgotten callbacks.
        if inner.reconnect_timer.borrow().is_some() {
            return;
        }
        let generation = inner.connection_generation.get();
        let attempt = inner.reconnect_attempt.get().saturating_add(1).min(6);
        inner.reconnect_attempt.set(attempt);
        let delay_ms = 500_u32.saturating_mul(2_u32.saturating_pow(attempt));
        let weak = Rc::downgrade(&inner);
        let timer = Timeout::new(delay_ms, move || {
            if let Some(inner) = current_connection(&weak, generation) {
                inner.reconnect_timer.borrow_mut().take();
                let status = inner.status;
                let last_update = inner.last_update;
                RealtimeClient {
                    status,
                    last_update,
                    inner: SendWrapper::new(inner),
                }
                .connect();
            }
        });
        *inner.reconnect_timer.borrow_mut() = Some(timer);
    }

    fn websocket_url() -> Option<String> {
        let window = web_sys::window()?;
        let location = window.location();
        let protocol = location.protocol().ok()?;
        let host = location.host().ok()?;
        let ws_protocol = if protocol == "https:" { "wss" } else { "ws" };
        Some(format!("{ws_protocol}://{host}/api/v1/realtime/events"))
    }
}

#[cfg(feature = "ssr")]
mod client {
    use super::*;
    use chrono::{DateTime, Utc};

    #[derive(Clone)]
    pub struct RealtimeClient {
        pub status: Signal<String>,
        pub last_update: Signal<Option<DateTime<Utc>>>,
    }

    pub struct RealtimeSubscription;

    impl RealtimeSubscription {
        /// No socket on this half, so nothing to re-send. `false` matches
        /// the client half's "didn't go out" return for a closed socket —
        /// harmless here since SSR never really drives this state machine.
        pub fn resubscribe(&self) -> bool {
            false
        }
    }

    impl RealtimeClient {
        pub fn new() -> Self {
            Self {
                status: Signal::derive(|| "connecting".to_string()),
                last_update: Signal::derive(|| None),
            }
        }

        pub fn subscribe_market(
            &self,
            _filter: FilterPredicate,
            _msg_type: SocketMessageType,
            _handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            RealtimeSubscription
        }

        pub fn subscribe_list(
            &self,
            _list_id: i32,
            _handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            RealtimeSubscription
        }

        pub fn subscribe_notifications(
            &self,
            _handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            RealtimeSubscription
        }

        pub fn subscribe_list_doc(
            &self,
            _list_id: i32,
            _expected_user_id: i64,
            _version: impl Fn() -> Vec<u8> + 'static,
            _handler: impl Fn(ServerClient) + 'static,
        ) -> RealtimeSubscription {
            RealtimeSubscription
        }

        pub fn send_list_doc_update(
            &self,
            _list_id: i32,
            _expected_user_id: i64,
            _update: Vec<u8>,
        ) -> bool {
            false
        }
    }
}

pub use client::{RealtimeClient, RealtimeSubscription};

impl Default for RealtimeClient {
    fn default() -> Self {
        Self::new()
    }
}

pub fn provide_realtime_context() {
    provide_context(RealtimeClient::new());
}

pub fn use_realtime() -> Option<RealtimeClient> {
    use_context::<RealtimeClient>()
}

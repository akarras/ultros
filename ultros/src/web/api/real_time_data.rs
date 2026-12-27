use std::{
    collections::HashMap,
    error::Error,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    response::Response,
};
use axum_extra::extract::PrivateCookieJar;

use futures::{
    SinkExt, Stream, StreamExt,
    future::{Either, select},
    stream::BoxStream,
};

use tokio_stream::{StreamMap, wrappers::BroadcastStream};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use ultros_api_types::websocket::{
    ClientMessage, FilterPredicate, ListEventData, ListingEventData, SaleEventData, ServerClient,
    SocketMessageType,
};
use ultros_api_types::{websocket::EventType as WEvent, world_helper::WorldHelper};

use crate::event::{
    AuthRevocationSignal, EventReceivers, EventType, ListDocEvent, NotificationEvent,
};
use crate::lists::{ListSync, Origin};
use crate::web::error::ApiError;
use crate::web::oauth::{AuthDiscordUser, DISCORD_AUTH_COOKIE, cookie_issued_at};
use ultros_api_types::list::ListPermission;
use ultros_db::UltrosDb;
use ultros_db::list_doc::ListDocError;

const MAX_SUBSCRIPTIONS_PER_SOCKET: usize = 64;
const WS_SESSION_RECHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Clone, Debug)]
struct SocketSession {
    user: AuthDiscordUser,
    token_hash: [u8; 32],
    issued_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RevocationAction {
    Ignore,
    Recheck,
    Close,
}

fn classify_revocation_signal(
    session: &SocketSession,
    signal: AuthRevocationSignal,
) -> RevocationAction {
    match signal {
        AuthRevocationSignal::TokenHash(hash) if hash == session.token_hash => {
            RevocationAction::Close
        }
        AuthRevocationSignal::User(uid) if uid == session.user.id => RevocationAction::Close,
        AuthRevocationSignal::ClearAll => RevocationAction::Recheck,
        _ => RevocationAction::Ignore,
    }
}

fn socket_revocation_from_check(result: anyhow::Result<bool>, user_id: u64) -> bool {
    match result {
        Ok(revoked) => revoked,
        Err(error) => {
            // Fail closed on durable revocation check errors so an authenticated
            // WebSocket cannot keep delivering private notifications or edits
            // when verification fails; clients reconnect once Postgres recovers.
            warn!(
                ?error,
                user_id,
                "failed to re-verify websocket session revocation; closing authenticated socket"
            );
            true
        }
    }
}

async fn is_socket_session_revoked(db: &UltrosDb, session: &SocketSession) -> bool {
    let result = db
        .is_auth_session_revoked(
            &session.token_hash,
            session.user.id as i64,
            session.issued_at,
        )
        .await;
    socket_revocation_from_check(result, session.user.id)
}

/// Bind a cached document to the authenticated socket, including reconnects.
fn list_document_identity_error(
    expected: Option<i64>,
    actual: Option<i64>,
) -> Option<&'static str> {
    match actual {
        None => Some("sign in to edit lists"),
        Some(actual) if expected.is_some_and(|expected| expected != actual) => {
            Some("signed-in account changed; reload to continue")
        }
        Some(_) => None,
    }
}

/// Distinguishes sockets so a relay never echoes an update to its sender.
static NEXT_SOCKET_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, PartialEq, Eq)]
enum ListDocRelayItem {
    Update(Vec<u8>),
    RemoteWake,
}

/// Which relay-stream subscribers should forward this document update: every
/// subscriber of the same list except the socket that sent it (spec section 5).
fn relay_for(event: &ListDocEvent, list_id: i32, socket_id: u64) -> Option<ListDocRelayItem> {
    if event.list_id != list_id || event.origin_socket == Some(socket_id) {
        return None;
    }
    if event.remote_wake {
        return Some(ListDocRelayItem::RemoteWake);
    }
    Some(ListDocRelayItem::Update(event.update.clone()))
}

/// Relays fired alerts to the socket that owns them: `Err(_)` (lag) or a
/// `PgListener` reconnect `wakeup_resync` maps to `Stale`, `Ok(e)` for a
/// different owner is dropped, and `Ok(e)` for this owner is wrapped in its
/// subscription's `SubscriptionEvent`.
fn notification_relay(
    receiver: tokio::sync::broadcast::Receiver<EventType<Arc<NotificationEvent>>>,
    wakeup_resync: tokio::sync::broadcast::Receiver<()>,
    subscription_id: u64,
    owner: i64,
) -> BoxStream<'static, ServerClient> {
    let events = BroadcastStream::new(receiver).filter_map(move |event| {
        let result = match event {
            Err(_) => Some(ServerClient::Stale { subscription_id }),
            Ok(event) if event.as_ref().owner == owner => Some(scoped_event(
                subscription_id,
                ServerClient::Notification(event.as_ref().event.clone()),
            )),
            Ok(_) => None,
        };
        async move { result }
    });
    let resyncs =
        BroadcastStream::new(wakeup_resync).map(move |_| ServerClient::Stale { subscription_id });
    Box::pin(futures::stream::select(events, resyncs))
}

/// A roster change or capture invalidates the whole private report, even if
/// it had no market subscriptions yet. Recover from lag and listener gaps by
/// requesting the same authenticated read, without putting listings on the bus.
fn retainer_relay(
    roster: crate::event::EventBus<ultros_api_types::user::OwnedRetainer>,
    snapshots: tokio::sync::broadcast::Receiver<i64>,
    wakeup_resync: tokio::sync::broadcast::Receiver<()>,
    subscription_id: u64,
    owner: i64,
) -> BoxStream<'static, ServerClient> {
    let roster = BroadcastStream::new(roster).map(|event| event.map(|e| e.as_ref().discord_id));
    let changes = futures::stream::select(roster, BroadcastStream::new(snapshots)).filter_map(
        move |event| async move {
            match event {
                Ok(id) if id != owner => None,
                _ => Some(ServerClient::Stale { subscription_id }),
            }
        },
    );
    let resyncs =
        BroadcastStream::new(wakeup_resync).map(move |_| ServerClient::Stale { subscription_id });
    Box::pin(futures::stream::select(changes, resyncs))
}

fn list_doc_relay<F, A>(
    receiver: tokio::sync::broadcast::Receiver<EventType<Arc<ListDocEvent>>>,
    wakeup_resync: tokio::sync::broadcast::Receiver<()>,
    subscription_id: u64,
    list_id: i32,
    socket_id: u64,
    mut authorize: A,
) -> BoxStream<'static, ServerClient>
where
    A: FnMut(ServerClient) -> F + Send + 'static,
    F: std::future::Future<Output = Option<ServerClient>> + Send + 'static,
{
    let events = BroadcastStream::new(receiver).filter_map(move |event| {
        let lagged = event.is_err();
        let authorization = event.ok().and_then(|event| {
            relay_for(event.as_ref(), list_id, socket_id).map(|item| match item {
                ListDocRelayItem::Update(update) => {
                    authorize(ServerClient::ListDocUpdate { list_id, update })
                }
                ListDocRelayItem::RemoteWake => authorize(ServerClient::Stale { subscription_id }),
            })
        });
        async move {
            if lagged {
                Some(ServerClient::Stale { subscription_id })
            } else if let Some(authorization) = authorization {
                authorization.await
            } else {
                None
            }
        }
    });
    let resyncs =
        BroadcastStream::new(wakeup_resync).map(move |_| ServerClient::Stale { subscription_id });
    Box::pin(futures::stream::select(events, resyncs))
}

/// A `SubscribeList` for a list that does not exist is answered on that one
/// subscription; the socket stays up for everything else it carries (market
/// feeds, notifications, other lists). Propagating the lookup error instead
/// closed the whole socket and logged a fatal "List not found" for what is
/// ordinary client state: a page still subscribed to a list deleted from
/// another tab, or a stale id replayed on reconnect. Other lookup failures
/// (database down) are still fatal for the socket.
fn list_lookup_rejection(error: &anyhow::Error, list_id: i32) -> Option<String> {
    use ultros_db::lists::ListError;
    match error.downcast_ref::<ListError>() {
        Some(ListError::NotFound) => Some(format!("list {list_id}: {}", ListError::NotFound)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn real_time_data(
    ws: WebSocketUpgrade,
    cookie_jar: PrivateCookieJar,
    user: Result<AuthDiscordUser, ApiError>,
    State(events): State<EventReceivers>,
    State(worlds): State<Arc<WorldHelper>>,
    State(db): State<UltrosDb>,
    State(token): State<CancellationToken>,
    State(list_sync): State<ListSync>,
) -> Response {
    let session = user.ok().and_then(|user| {
        let cookie = cookie_jar.get(DISCORD_AUTH_COOKIE)?;
        let token_hash = ultros_db::auth_revocation::hash_auth_token(cookie.value());
        let issued_at = cookie_issued_at(&cookie_jar, &token_hash);
        Some(SocketSession {
            user,
            token_hash,
            issued_at,
        })
    });
    info!("Handling websocket");
    // A base64 snapshot/update and wide causal version share one list-sync
    // envelope. Bound both the aggregate message and an unfragmented browser
    // frame; document input/decompression limits still apply after decoding.
    const MAX_SYNC_MESSAGE_BYTES: usize = 24 * 1024 * 1024;
    ws.max_message_size(MAX_SYNC_MESSAGE_BYTES)
        .max_frame_size(MAX_SYNC_MESSAGE_BYTES)
        .on_upgrade(move |websocket| async move {
            info!("Upgrading websocket");
            if let Err(e) =
                handle_socket(websocket, events, worlds, db, session, token, list_sync).await
            {
                error!("{e:?}");
            }
        })
}

fn janky_map_event_type<T, Y>(e: EventType<T>, data: Y) -> WEvent<Y> {
    match e {
        EventType::Remove(_) => WEvent::Removed(data),
        EventType::Add(_) => WEvent::Added(data),
        EventType::Update(_) => WEvent::Updated(data),
    }
}

fn process_listings(
    l: Option<EventType<Arc<ListingEventData>>>,
    filter: &FilterPredicate,
    worlds: &WorldHelper,
) -> Option<ServerClient> {
    let l = l?;
    let world_id = l.as_ref().world_id;
    let item_id = l.as_ref().item_id;
    let listings: Vec<_> = l
        .as_ref()
        .listings
        .iter()
        .filter(|data| filter.filter(worlds, *data))
        .cloned()
        .collect();
    if listings.is_empty() {
        return None;
    }
    Some(ServerClient::Listings(janky_map_event_type(
        l,
        ListingEventData {
            item_id,
            world_id,
            listings,
        },
    )))
}

fn process_sales(
    l: Option<EventType<Arc<SaleEventData>>>,
    filter: &FilterPredicate,
    worlds: &WorldHelper,
) -> Option<ServerClient> {
    let l = l?;

    let sales: Vec<_> = l
        .as_ref()
        .sales
        .iter()
        .filter(|sale| filter.filter(worlds, *sale))
        .cloned()
        .collect();
    if sales.is_empty() {
        return None;
    }
    Some(ServerClient::Sales(janky_map_event_type(
        l,
        SaleEventData { sales },
    )))
}

async fn handle_socket(
    socket: WebSocket,
    events: EventReceivers,
    world_cache: Arc<WorldHelper>,
    db: UltrosDb,
    session: Option<SocketSession>,
    token: CancellationToken,
    list_sync: ListSync,
) -> Result<(), Box<dyn Error>> {
    let EventReceivers {
        retainers,
        retainer_snapshots,
        listings,
        alerts: _,
        retainer_undercut: _,
        history,
        lists,
        list_docs,
        notifications,
        wakeup_resync,
        market_resync,
        mut auth_revocations,
    } = events;
    let user = session.as_ref().map(|s| s.user.clone());
    let socket_id = NEXT_SOCKET_ID.fetch_add(1, Ordering::Relaxed);
    let (mut sender, mut receiver) = socket.split();
    let mut subscriptions = SocketSubscriptions::default();
    let mut next_subscription_id = 1u64;
    if let Some(session) = session.as_ref()
        && is_socket_session_revoked(&db, session).await
    {
        let _ = sender.send(Message::Close(None)).await;
        return Ok(());
    }
    sender
        .send(Message::Text(
            serde_json::to_string(&ServerClient::SocketConnected)?.into(),
        ))
        .await?;
    // sender.send(Message::Ping(vec![1, 2, 3, 4])).await?;

    info!("socket upgraded, starting.");
    let mut revocation_recheck = tokio::time::interval(WS_SESSION_RECHECK_INTERVAL);
    revocation_recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    revocation_recheck.tick().await;
    // Set when the loop exits for shutdown or session revocation rather than
    // client disconnect; the close frame goes out after the loop, once borrows end.
    let mut close_socket = false;
    loop {
        let selected = tokio::select! {
            _ = token.cancelled() => {
                close_socket = true;
                break;
            }
            signal = auth_revocations.recv(), if session.is_some() => {
                let session = session.as_ref().expect("guarded by is_some");
                let action = match signal {
                    Ok(sig) => classify_revocation_signal(session, sig),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        RevocationAction::Recheck
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        RevocationAction::Ignore
                    }
                };
                match action {
                    RevocationAction::Close => {
                        info!(user_id = session.user.id, "closing websocket after session revocation");
                        close_socket = true;
                        break;
                    }
                    RevocationAction::Recheck => {
                        if is_socket_session_revoked(&db, session).await {
                            info!(user_id = session.user.id, "closing websocket after durable revocation recheck");
                            close_socket = true;
                            break;
                        }
                    }
                    RevocationAction::Ignore => {}
                }
                continue;
            }
            _ = revocation_recheck.tick(), if session.is_some() => {
                let session = session.as_ref().expect("guarded by is_some");
                if is_socket_session_revoked(&db, session).await {
                    info!(user_id = session.user.id, "closing websocket after periodic revocation check");
                    close_socket = true;
                    break;
                }
                continue;
            }
            io = select(receiver.next(), subscriptions.next()) => io,
        };
        match selected {
            Either::Left((Some(msg), _b)) => {
                info!("Received message {msg:?}");
                if let Ok(msg) = msg {
                    match msg {
                        Message::Text(text) => {
                            let msg: ClientMessage = serde_json::from_str(&text)?;
                            match msg {
                                ClientMessage::AddSubscribe {
                                    subscription_id,
                                    filter,
                                    msg_type,
                                } => {
                                    let subscription_id = subscription_id.unwrap_or_else(|| {
                                        let id = next_subscription_id;
                                        next_subscription_id += 1;
                                        id
                                    });
                                    if !subscriptions.begin(subscription_id) {
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&ServerClient::Error {
                                                    message: format!(
                                                        "too many active subscriptions, max is {MAX_SUBSCRIPTIONS_PER_SOCKET}"
                                                    ),
                                                })?
                                                .into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    match msg_type {
                                        SocketMessageType::Listings => {
                                            let l_worlds = world_cache.clone();
                                            let events =
                                                BroadcastStream::new(listings.resubscribe())
                                                    .map(move |map| match map {
                                                        Ok(map) => {
                                                            let filter = &filter;
                                                            let worlds = &l_worlds;
                                                            wrap_subscription_event(
                                                                subscription_id,
                                                                process_listings(
                                                                    Some(map),
                                                                    filter,
                                                                    worlds,
                                                                ),
                                                            )
                                                        }
                                                        Err(_) => Some(ServerClient::Stale {
                                                            subscription_id,
                                                        }),
                                                    })
                                                    .filter_map(move |f| async move { f });
                                            let resync =
                                                BroadcastStream::new(market_resync.resubscribe())
                                                    .map(move |_| ServerClient::Stale {
                                                        subscription_id,
                                                    });
                                            let stream = futures::stream::select(events, resync);

                                            subscriptions.insert(subscription_id, Box::pin(stream));
                                        }
                                        SocketMessageType::Sales => {
                                            let s_worlds = world_cache.clone();
                                            info!(
                                                "Adding sales subscription with filter {filter:?}"
                                            );
                                            let events =
                                                BroadcastStream::new(history.resubscribe())
                                                    .map(move |map| match map {
                                                        Ok(map) => {
                                                            let filter = &filter;
                                                            let worlds = &s_worlds;
                                                            wrap_subscription_event(
                                                                subscription_id,
                                                                process_sales(
                                                                    Some(map),
                                                                    filter,
                                                                    worlds,
                                                                ),
                                                            )
                                                        }
                                                        Err(_) => Some(ServerClient::Stale {
                                                            subscription_id,
                                                        }),
                                                    })
                                                    .filter_map(move |l| async move { l });
                                            let resync =
                                                BroadcastStream::new(market_resync.resubscribe())
                                                    .map(move |_| ServerClient::Stale {
                                                        subscription_id,
                                                    });
                                            let stream = futures::stream::select(events, resync);

                                            subscriptions.insert(subscription_id, Box::pin(stream));
                                        }
                                    }
                                    sender
                                        .send(Message::Text(
                                            serde_json::to_string(&ServerClient::Subscribed {
                                                subscription_id,
                                            })?
                                            .into(),
                                        ))
                                        .await?;
                                }
                                ClientMessage::Unsubscribe { subscription_id } => {
                                    subscriptions.remove(subscription_id);
                                    sender
                                        .send(Message::Text(
                                            serde_json::to_string(&ServerClient::Unsubscribed {
                                                subscription_id,
                                            })?
                                            .into(),
                                        ))
                                        .await?;
                                }
                                ClientMessage::SubscribeList {
                                    subscription_id,
                                    list_id,
                                } => {
                                    let subscription_id = subscription_id.unwrap_or_else(|| {
                                        let id = next_subscription_id;
                                        next_subscription_id += 1;
                                        id
                                    });
                                    if !subscriptions.begin(subscription_id) {
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&ServerClient::Error {
                                                    message: format!(
                                                        "too many active subscriptions, max is {MAX_SUBSCRIPTIONS_PER_SOCKET}"
                                                    ),
                                                })?
                                                .into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    let user_id = user.as_ref().map(|u| u.id as i64).unwrap_or(0);
                                    let permission = match db.get_permission(list_id, user_id).await
                                    {
                                        Ok(permission) => permission,
                                        Err(error) => {
                                            let Some(message) =
                                                list_lookup_rejection(&error, list_id)
                                            else {
                                                return Err(error.into());
                                            };
                                            info!(list_id, "rejecting list subscription");
                                            subscriptions.remove(subscription_id);
                                            sender
                                                .send(Message::Text(
                                                    serde_json::to_string(&ServerClient::Error {
                                                        message,
                                                    })?
                                                    .into(),
                                                ))
                                                .await?;
                                            continue;
                                        }
                                    };
                                    if permission >= ListPermission::Read {
                                        let relay_db = db.clone();
                                        let stream =
                                            BroadcastStream::new(lists.resubscribe()).filter_map(
                                                move |l| {
                                                    let db = relay_db.clone();
                                                    async move {
                                                        let l = match l {
                                                            Ok(l) => l,
                                                            Err(_) => {
                                                                return Some(ServerClient::Stale {
                                                                    subscription_id,
                                                                });
                                                            }
                                                        };
                                                        let id = match &l {
                                                            crate::event::EventType::Add(inner)
                                                            | crate::event::EventType::Remove(
                                                                inner,
                                                            )
                                                            | crate::event::EventType::Update(
                                                                inner,
                                                            ) => match inner.as_ref() {
                                                                ListEventData::List(l) => l.id,
                                                                ListEventData::ListItem(l) => {
                                                                    l.list_id
                                                                }
                                                                ListEventData::Activity(a) => {
                                                                    a.list_id
                                                                }
                                                            },
                                                        };
                                                        if id == list_id {
                                                            let event = match l {
                                                                EventType::Add(a) => {
                                                                    WEvent::Added((*a).clone())
                                                                }
                                                                EventType::Remove(r) => {
                                                                    WEvent::Removed((*r).clone())
                                                                }
                                                                EventType::Update(u) => {
                                                                    WEvent::Updated((*u).clone())
                                                                }
                                                            };
                                                            authorize_list_event(
                                                                &db,
                                                                subscription_id,
                                                                list_id,
                                                                user_id,
                                                                ServerClient::ListUpdate(event),
                                                            )
                                                            .await
                                                        } else {
                                                            None
                                                        }
                                                    }
                                                },
                                            );
                                        let resyncs = BroadcastStream::new(
                                            wakeup_resync.resubscribe(),
                                        )
                                        .map(move |_| ServerClient::Stale { subscription_id });
                                        subscriptions.insert(
                                            subscription_id,
                                            Box::pin(futures::stream::select(stream, resyncs)),
                                        );
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&ServerClient::Subscribed {
                                                    subscription_id,
                                                })?
                                                .into(),
                                            ))
                                            .await?;
                                    } else {
                                        subscriptions.remove(subscription_id);
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&ServerClient::Error {
                                                    message: "not authorized to subscribe to list"
                                                        .to_string(),
                                                })?
                                                .into(),
                                            ))
                                            .await?;
                                    }
                                }
                                ClientMessage::SubscribeListDoc {
                                    subscription_id,
                                    list_id,
                                    expected_user_id,
                                    version,
                                } => {
                                    let subscription_id = subscription_id.unwrap_or_else(|| {
                                        let id = next_subscription_id;
                                        next_subscription_id += 1;
                                        id
                                    });
                                    if let Some(message) = list_document_identity_error(
                                        expected_user_id,
                                        user.as_ref().map(|user| user.id as i64),
                                    ) {
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&scoped_event(
                                                    subscription_id,
                                                    ServerClient::Error {
                                                        message: message.into(),
                                                    },
                                                ))?
                                                .into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    // Kill-switch (`ULTROS_LISTS_READONLY`):
                                    // refuse the handshake so a page loaded
                                    // before the flip cannot resubscribe and
                                    // keep merging updates after the restart
                                    // that turned the switch on. The scoped
                                    // Error surfaces as this subscription's
                                    // failure only.
                                    if ultros_server_core::lists_readonly::lists_readonly() {
                                        sender
                                                .send(Message::Text(
                                                    serde_json::to_string(&scoped_event(
                                                        subscription_id,
                                                        ServerClient::Error {
                                                            message: format!(
                                                                "list {list_id}: lists are temporarily read-only"
                                                            ),
                                                        },
                                                    ))?
                                                    .into(),
                                                ))
                                                .await?;
                                        continue;
                                    }
                                    if !subscriptions.begin(subscription_id) {
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&ServerClient::Error {
                                                    message: format!(
                                                        "too many active subscriptions, max is {MAX_SUBSCRIPTIONS_PER_SOCKET}"
                                                    ),
                                                })?
                                                .into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    let user_id = user.as_ref().map(|u| u.id as i64).unwrap_or(0);
                                    // Take the relay receiver BEFORE computing the
                                    // snapshot: subscribe_payload's await can yield
                                    // to another socket's merge in between. If we
                                    // resubscribed only after the snapshot came
                                    // back, an update merged during that await
                                    // would be missing from both the snapshot and
                                    // the relay — silently lost forever. Taking the
                                    // receiver first means the worst case is a
                                    // duplicate: an update already reflected in the
                                    // snapshot also arrives over the relay, which is
                                    // harmless because merging a CRDT update twice
                                    // is idempotent.
                                    let doc_relay = list_docs.resubscribe();
                                    let doc_resync = wakeup_resync.resubscribe();
                                    match list_sync
                                        .subscribe_payload(list_id, user_id, &version)
                                        .await
                                    {
                                        Ok((server_version, payload)) => {
                                            subscriptions
                                                .list_docs
                                                .insert(list_id, subscription_id);
                                            let relay_db = db.clone();
                                            let stream = list_doc_relay(
                                                doc_relay,
                                                doc_resync,
                                                subscription_id,
                                                list_id,
                                                socket_id,
                                                move |event| {
                                                    let db = relay_db.clone();
                                                    async move {
                                                        authorize_list_event(
                                                            &db,
                                                            subscription_id,
                                                            list_id,
                                                            user_id,
                                                            event,
                                                        )
                                                        .await
                                                    }
                                                },
                                            );
                                            subscriptions.insert(subscription_id, stream);
                                            sender
                                                .send(Message::Text(
                                                    serde_json::to_string(
                                                        &ServerClient::ListDocSubscribed {
                                                            subscription_id,
                                                            list_id,
                                                            version: server_version,
                                                            payload,
                                                        },
                                                    )?
                                                    .into(),
                                                ))
                                                .await?;
                                        }
                                        Err(e) => {
                                            subscriptions.remove(subscription_id);
                                            sender
                                                .send(Message::Text(
                                                    serde_json::to_string(&scoped_event(
                                                        subscription_id,
                                                        ServerClient::Error {
                                                            message: format!("list {list_id}: {e}"),
                                                        },
                                                    ))?
                                                    .into(),
                                                ))
                                                .await?;
                                        }
                                    }
                                }
                                ClientMessage::ListDocUpdate {
                                    list_id,
                                    expected_user_id,
                                    update,
                                } => {
                                    // Errors for a list-doc update are wrapped in
                                    // the SubscriptionEvent of whichever
                                    // SubscribeListDoc subscription this socket
                                    // has for the list (spec section 5), so only
                                    // that subscription's handler sees them — a
                                    // bare Error fans out to every handler on the
                                    // socket (see dispatch_message in the
                                    // frontend). If this socket has no such
                                    // subscription, fall back to a bare Error.
                                    let resync_subscription_id =
                                        subscriptions.list_docs.get(&list_id).copied();
                                    if let Some(message) = list_document_identity_error(
                                        expected_user_id,
                                        user.as_ref().map(|user| user.id as i64),
                                    ) {
                                        let error = ServerClient::Error {
                                            message: message.into(),
                                        };
                                        let payload = match resync_subscription_id {
                                            Some(subscription_id) => {
                                                scoped_event(subscription_id, error)
                                            }
                                            None => error,
                                        };
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&payload)?.into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    // Kill-switch (`ULTROS_LISTS_READONLY`):
                                    // never merge a client update while it is
                                    // on, even on a socket that subscribed
                                    // before the flip.
                                    if ultros_server_core::lists_readonly::lists_readonly() {
                                        let error = ServerClient::Error {
                                            message: format!(
                                                "list {list_id}: lists are temporarily read-only"
                                            ),
                                        };
                                        let payload = match resync_subscription_id {
                                            Some(subscription_id) => {
                                                scoped_event(subscription_id, error)
                                            }
                                            None => error,
                                        };
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&payload)?.into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    let (Some(user), Some(active_session)) =
                                        (user.as_ref(), session.as_ref())
                                    else {
                                        let error = ServerClient::Error {
                                            message: "sign in to edit lists".to_string(),
                                        };
                                        let payload = match resync_subscription_id {
                                            Some(subscription_id) => {
                                                scoped_event(subscription_id, error)
                                            }
                                            None => error,
                                        };
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&payload)?.into(),
                                            ))
                                            .await?;
                                        continue;
                                    };
                                    // Re-verify durable revocation before any mutation so a
                                    // missed wake-up cannot let a logged-out or deleted
                                    // session keep editing lists.
                                    if db
                                        .is_auth_session_revoked(
                                            &active_session.token_hash,
                                            active_session.user.id as i64,
                                            active_session.issued_at,
                                        )
                                        .await
                                        .unwrap_or(true)
                                    {
                                        let error = ServerClient::Error {
                                            message: "sign in to edit lists".to_string(),
                                        };
                                        let payload = match resync_subscription_id {
                                            Some(subscription_id) => {
                                                scoped_event(subscription_id, error)
                                            }
                                            None => error,
                                        };
                                        let _ = sender
                                            .send(Message::Text(
                                                serde_json::to_string(&payload)?.into(),
                                            ))
                                            .await;
                                        close_socket = true;
                                        break;
                                    }
                                    let actor = user.actor(Origin::Socket(socket_id));
                                    if let Err(e) =
                                        list_sync.apply_update(list_id, &actor, &update).await
                                    {
                                        match e {
                                            ListDocError::MissingHistory => {
                                                let user_id = user.id as i64;
                                                // Only compute a resync snapshot
                                                // when we actually have a
                                                // subscription id to route it to
                                                // (M1) — otherwise the snapshot
                                                // would be built and discarded.
                                                match resync_subscription_id {
                                                    Some(subscription_id) => {
                                                        match list_sync
                                                            .subscribe_payload(
                                                                list_id,
                                                                user_id,
                                                                &[],
                                                            )
                                                            .await
                                                        {
                                                            Ok((server_version, payload)) => {
                                                                sender
                                                                    .send(Message::Text(
                                                                        serde_json::to_string(
                                                                            &ServerClient::ListDocSubscribed {
                                                                                subscription_id,
                                                                                list_id,
                                                                                version: server_version,
                                                                                payload,
                                                                            },
                                                                        )?
                                                                        .into(),
                                                                    ))
                                                                    .await?;
                                                            }
                                                            Err(e) => {
                                                                sender
                                                                    .send(Message::Text(
                                                                        serde_json::to_string(
                                                                            &scoped_event(
                                                                                subscription_id,
                                                                                ServerClient::Error {
                                                                                    message: format!(
                                                                                        "list {list_id}: {e}"
                                                                                    ),
                                                                                },
                                                                            ),
                                                                        )?
                                                                        .into(),
                                                                    ))
                                                                    .await?;
                                                            }
                                                        }
                                                    }
                                                    None => {
                                                        // No active SubscribeListDoc for this
                                                        // list on this socket to route the
                                                        // resync to; report the merge failure
                                                        // bare, as before.
                                                        sender
                                                            .send(Message::Text(
                                                                serde_json::to_string(
                                                                    &ServerClient::Error {
                                                                        message: format!(
                                                                            "list {list_id}: {}",
                                                                            ListDocError::MissingHistory
                                                                        ),
                                                                    },
                                                                )?
                                                                .into(),
                                                            ))
                                                            .await?;
                                                    }
                                                }
                                            }
                                            e => {
                                                let error = ServerClient::Error {
                                                    message: format!("list {list_id}: {e}"),
                                                };
                                                let payload = match resync_subscription_id {
                                                    Some(subscription_id) => {
                                                        scoped_event(subscription_id, error)
                                                    }
                                                    None => error,
                                                };
                                                sender
                                                    .send(Message::Text(
                                                        serde_json::to_string(&payload)?.into(),
                                                    ))
                                                    .await?;
                                            }
                                        }
                                    }
                                }
                                ClientMessage::SubscribeNotifications {
                                    subscription_id,
                                    ref expected_user_id,
                                }
                                | ClientMessage::SubscribeRetainers {
                                    subscription_id,
                                    ref expected_user_id,
                                } => {
                                    let subscription_id = subscription_id.unwrap_or_else(|| {
                                        let id = next_subscription_id;
                                        next_subscription_id += 1;
                                        id
                                    });
                                    if !subscriptions.begin(subscription_id) {
                                        sender
                                            .send(Message::Text(
                                                serde_json::to_string(&ServerClient::Error {
                                                    message: format!(
                                                        "too many active subscriptions, max is {MAX_SUBSCRIPTIONS_PER_SOCKET}"
                                                    ),
                                                })?
                                                .into(),
                                            ))
                                            .await?;
                                        continue;
                                    }
                                    if let Some(active_session) = session.as_ref()
                                        && db
                                            .is_auth_session_revoked(
                                                &active_session.token_hash,
                                                active_session.user.id as i64,
                                                active_session.issued_at,
                                            )
                                            .await
                                            .unwrap_or(true)
                                    {
                                        subscriptions.remove(subscription_id);
                                        close_socket = true;
                                        break;
                                    }
                                    match authorize_account_subscription(
                                        user.as_ref(),
                                        subscription_id,
                                        expected_user_id.as_deref(),
                                    ) {
                                        Ok(owner) => {
                                            let stream = if matches!(
                                                msg,
                                                ClientMessage::SubscribeRetainers { .. }
                                            ) {
                                                retainer_relay(
                                                    retainers.resubscribe(),
                                                    retainer_snapshots.resubscribe(),
                                                    wakeup_resync.resubscribe(),
                                                    subscription_id,
                                                    owner,
                                                )
                                            } else {
                                                notification_relay(
                                                    notifications.resubscribe(),
                                                    wakeup_resync.resubscribe(),
                                                    subscription_id,
                                                    owner,
                                                )
                                            };
                                            subscriptions.insert(subscription_id, stream);
                                            sender
                                                .send(Message::Text(
                                                    serde_json::to_string(
                                                        &ServerClient::Subscribed {
                                                            subscription_id,
                                                        },
                                                    )?
                                                    .into(),
                                                ))
                                                .await?;
                                        }
                                        Err(error) => {
                                            subscriptions.remove(subscription_id);
                                            sender
                                                .send(Message::Text(
                                                    serde_json::to_string(&error)?.into(),
                                                ))
                                                .await?;
                                        }
                                    }
                                }
                            }
                        }
                        Message::Binary(_) => {
                            info!("binary data received");
                        }
                        Message::Ping(ping) => {
                            info!("{ping:?}");
                            sender.send(Message::Pong(ping)).await?;
                        }
                        Message::Pong(pong) => {
                            info!("{pong:?}");
                        }
                        Message::Close(_close) => {
                            info!("real time socket closed");
                            break;
                        }
                    }
                } else {
                    // client disconnected
                    info!("websocket disconnect");
                    return Ok(());
                };
            }
            Either::Right((Some(right), _l)) => {
                info!("Sending websocket message {right:?}");
                sender
                    .send(Message::Text(serde_json::to_string(&right)?.into()))
                    .await?;
            }
            Either::Left((left, _l)) => {
                info!("Received none: {left:?}");
                break;
            }
            Either::Right((right, _r)) => {
                info!("Right {right:?}");
                break;
            }
        }
    }

    if close_socket {
        info!("closing real time socket");
        let _ = sender.send(Message::Close(None)).await;
    }

    Ok(())
}

/// A socket owns exactly one stream (and any pending authorization future) per
/// subscription ID. There are no detached tasks or shared ID-based active flags:
/// replacing/removing an ID drops that generation synchronously, so its pending
/// database result can neither emit data nor retire a later generation.
#[derive(Default)]
struct SocketSubscriptions {
    streams: StreamMap<u64, BoxStream<'static, ServerClient>>,
    // Route unsolicited document resync replies to the current handler only.
    list_docs: HashMap<i32, u64>,
}

impl SocketSubscriptions {
    /// Retire the previous generation before even starting the new handshake.
    /// A failed handshake therefore cannot leave the old relay or route alive.
    fn begin(&mut self, id: u64) -> bool {
        if !self.streams.contains_key(&id) && self.streams.len() >= MAX_SUBSCRIPTIONS_PER_SOCKET {
            return false;
        }
        self.remove(id);
        true
    }

    fn insert(&mut self, id: u64, stream: BoxStream<'static, ServerClient>) {
        self.streams.insert(id, stream);
    }

    fn remove(&mut self, id: u64) {
        self.streams.remove(&id);
        self.list_docs
            .retain(|_, subscription_id| *subscription_id != id);
    }
}

impl Stream for SocketSubscriptions {
    type Item = ServerClient;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.streams).poll_next(cx);
        // StreamMap also removes exhausted/closed sources during polling.
        this.list_docs.retain(|_, id| this.streams.contains_key(id));
        match result {
            Poll::Ready(Some((id, event))) => {
                // A relay's scoped error is a terminal authorization failure.
                // Drop its receiver and future before sending the error frame.
                if matches!(&event, ServerClient::SubscriptionEvent { event, .. }
                    if matches!(event.as_ref(), ServerClient::Error { .. }))
                {
                    this.remove(id);
                }
                Poll::Ready(Some(event))
            }
            // An empty subscription collection must not close the socket. The
            // client receiver remains polled and can install the next stream.
            Poll::Ready(None) | Poll::Pending => Poll::Pending,
        }
    }
}

/// A successful handshake is not a permanent grant. This future is owned by
/// its relay stream and is canceled on replacement, unsubscribe or socket close.
async fn authorize_list_event(
    db: &UltrosDb,
    subscription_id: u64,
    list_id: i32,
    user_id: i64,
    event: ServerClient,
) -> Option<ServerClient> {
    let permission = db.get_permission(list_id, user_id).await;
    Some(finish_list_authorization(
        subscription_id,
        list_id,
        permission,
        event,
    ))
}

fn finish_list_authorization(
    subscription_id: u64,
    list_id: i32,
    permission: anyhow::Result<ListPermission>,
    event: ServerClient,
) -> ServerClient {
    if matches!(permission, Ok(value) if value >= ListPermission::Read) {
        return match event {
            ServerClient::Stale { .. } => event,
            other => scoped_event(subscription_id, other),
        };
    }
    // Fail closed on lookup errors too. The owner drops only this relay when
    // it polls the error; unrelated lists and market subscriptions remain live.
    scoped_event(
        subscription_id,
        ServerClient::Error {
            message: format!("forbidden: no verified read access to list {list_id}"),
        },
    )
}

/// Account relays always use the authenticated socket's owner. Reject an
/// old page reconnecting with another account's cookie before subscribing.
///
/// The error is boxed because `ServerClient` is large (its `ListDocSubscribed`
/// variant carries a version vector and a document payload); clippy's
/// `result_large_err` flags returning it by value.
fn authorize_account_subscription(
    user: Option<&AuthDiscordUser>,
    subscription_id: u64,
    expected: Option<&str>,
) -> Result<i64, Box<ServerClient>> {
    user.filter(|user| expected.is_none_or(|id| id == user.id.to_string()))
        .map(|u| u.id as i64)
        .ok_or_else(|| {
            Box::new(scoped_event(
                subscription_id,
                ServerClient::Error {
                    message: "sign in to receive account updates".to_string(),
                },
            ))
        })
}

fn wrap_subscription_event(
    subscription_id: u64,
    event: Option<ServerClient>,
) -> Option<ServerClient> {
    event.map(|event| ServerClient::SubscriptionEvent {
        subscription_id,
        event: Box::new(event),
    })
}

/// Wraps a single `ServerClient` (never `None`) in its subscription's
/// `SubscriptionEvent`, for call sites that always have a value to send —
/// mainly error replies scoped to one list-doc subscription (spec section 5).
fn scoped_event(subscription_id: u64, event: ServerClient) -> ServerClient {
    ServerClient::SubscriptionEvent {
        subscription_id,
        event: Box::new(event),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_reconnects_bind_the_snapshot_account_and_distinguish_session_lapse() {
        assert_eq!(list_document_identity_error(Some(1), Some(1)), None);
        assert_eq!(
            list_document_identity_error(None, Some(2)),
            None,
            "legacy clients remain compatible"
        );
        assert_eq!(
            list_document_identity_error(Some(1), None),
            Some("sign in to edit lists")
        );
        assert_eq!(
            list_document_identity_error(None, None),
            Some("sign in to edit lists")
        );
        assert_eq!(
            list_document_identity_error(Some(1), Some(2)),
            Some("signed-in account changed; reload to continue")
        );
    }
    use crate::event::ListDocEvent;
    use futures::FutureExt;
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::{broadcast, oneshot};
    use ultros_api_types::alert::AlertEvent;

    #[tokio::test]
    async fn retainer_relay_invalidates_only_the_owner_and_recovers_after_gaps() {
        let (roster, _) = broadcast::channel(4);
        let (snapshots, _) = broadcast::channel(1);
        let (resync, _) = broadcast::channel(4);
        let mut relay = retainer_relay(
            roster.subscribe(),
            snapshots.subscribe(),
            resync.subscribe(),
            2,
            42,
        );
        let change = |discord_id| {
            EventType::updated(ultros_api_types::user::OwnedRetainer {
                id: 0,
                retainer_id: 0,
                discord_id,
                character_id: None,
                weight: None,
            })
        };
        snapshots.send(41).unwrap();
        roster.send(change(41)).unwrap();
        assert!(relay.next().now_or_never().is_none());

        snapshots.send(42).unwrap();
        let stale = relay.next().now_or_never().unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(stale).unwrap(),
            serde_json::json!({"Stale": {"subscription_id": 2}})
        );
        roster.send(change(42)).unwrap();
        assert!(matches!(
            relay.next().now_or_never(),
            Some(Some(ServerClient::Stale { subscription_id: 2 }))
        ));

        // The owner's wake was overwritten by an unrelated upload.
        snapshots.send(42).unwrap();
        snapshots.send(41).unwrap();
        assert!(matches!(
            relay.next().now_or_never(),
            Some(Some(ServerClient::Stale { subscription_id: 2 }))
        ));
        assert!(relay.next().now_or_never().is_none());
        resync.send(()).unwrap();
        assert!(matches!(
            relay.next().now_or_never(),
            Some(Some(ServerClient::Stale { subscription_id: 2 }))
        ));
    }

    /// The reply uses the wording the client's `classify_error` already
    /// recognises as NotFound, so a still-subscribed page treats it like a
    /// deleted list rather than a lost connection.
    #[test]
    fn missing_list_subscription_is_answered_instead_of_closing_the_socket() {
        let missing = anyhow::Error::from(ultros_db::lists::ListError::NotFound);
        assert_eq!(
            list_lookup_rejection(&missing, 9).as_deref(),
            Some("list 9: List not found")
        );
        let outage = anyhow::anyhow!("connection reset by peer");
        assert!(list_lookup_rejection(&outage, 9).is_none());
    }

    fn notification_event(owner: i64, alert_id: i32) -> EventType<Arc<NotificationEvent>> {
        EventType::added(NotificationEvent {
            owner,
            event: AlertEvent {
                id: 1,
                alert_id,
                fired_at: chrono::DateTime::<chrono::Utc>::default(),
                item_id: 42,
                matched_listing_id: None,
                matched_price: Some(100),
                delivered: true,
                accepted_at: None,
                pending_destinations: 0,
                delivery_error: None,
                read_at: None,
                title: Some("Title".to_string()),
                body: Some("Body".to_string()),
                click_url: Some("/item/42".to_string()),
            },
        })
    }

    #[tokio::test]
    async fn notification_relay_delivers_only_the_owners_events() {
        let (bus, _) = broadcast::channel(16);
        let (resync, _) = broadcast::channel(4);
        let mut relay = notification_relay(bus.subscribe(), resync.subscribe(), 11, 1);
        bus.send(notification_event(2, 99)).unwrap();
        bus.send(notification_event(1, 7)).unwrap();

        match relay.next().await {
            Some(ServerClient::SubscriptionEvent {
                subscription_id: 11,
                event,
            }) => match *event {
                ServerClient::Notification(e) => assert_eq!(e.alert_id, 7),
                other => panic!("expected Notification, got {other:?}"),
            },
            other => panic!("expected SubscriptionEvent, got {other:?}"),
        }
        assert!(
            relay.next().now_or_never().is_none(),
            "the other owner's event was dropped, not merely delayed"
        );

        // Reconnect resync emits top-level Stale so the client refetches.
        resync.send(()).unwrap();
        assert!(matches!(
            relay.next().await,
            Some(ServerClient::Stale {
                subscription_id: 11
            })
        ));
    }

    #[tokio::test]
    async fn notification_relay_reports_lag_as_stale_then_resumes() {
        let (bus, _) = broadcast::channel(2);
        let (resync, _) = broadcast::channel(4);
        let mut relay = notification_relay(bus.subscribe(), resync.subscribe(), 11, 1);
        for i in 0..5 {
            bus.send(notification_event(1, i)).unwrap();
        }
        assert!(matches!(
            relay.next().await,
            Some(ServerClient::Stale {
                subscription_id: 11
            })
        ));
        // Whatever survived the ring after the lag keeps flowing.
        match relay.next().await {
            Some(ServerClient::SubscriptionEvent {
                subscription_id: 11,
                ..
            }) => {}
            other => panic!("expected the relay to resume, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn notification_relay_closed_bus_releases_stream_without_closing_socket() {
        let (bus, _) = broadcast::channel::<EventType<Arc<NotificationEvent>>>(16);
        let (resync, _) = broadcast::channel::<()>(4);
        let mut relay = notification_relay(bus.subscribe(), resync.subscribe(), 11, 1);
        drop(bus);
        drop(resync);
        assert!(
            relay.next().await.is_none(),
            "a closed bus ends the relay stream"
        );

        // An empty subscription map must not look like EOF to the socket loop.
        let mut subscriptions = SocketSubscriptions::default();
        assert!(subscriptions.next().now_or_never().is_none());
    }

    #[test]
    fn anonymous_account_subscribe_gets_scoped_error() {
        let error = match authorize_account_subscription(None, 11, None) {
            Err(error) => *error,
            Ok(owner) => panic!("anonymous socket should not be authorized, got owner {owner}"),
        };
        match error {
            ServerClient::SubscriptionEvent {
                subscription_id: 11,
                event,
            } => match *event {
                ServerClient::Error { message } => {
                    assert_eq!(message, "sign in to receive account updates")
                }
                other => panic!("expected Error, got {other:?}"),
            },
            other => panic!("expected a scoped SubscriptionEvent, got {other:?}"),
        }

        let user = AuthDiscordUser {
            id: 42,
            name: "someone".to_string(),
            avatar_url: String::new(),
        };
        assert!(authorize_account_subscription(Some(&user), 11, Some("41")).is_err());
        assert_eq!(
            authorize_account_subscription(Some(&user), 11, Some("42")).unwrap(),
            42
        );
        match authorize_account_subscription(Some(&user), 11, None) {
            Ok(owner) => assert_eq!(owner, 42),
            Err(e) => panic!("an authenticated user should be authorized, got {e:?}"),
        }
    }

    #[test]
    fn notification_relay_respects_subscription_limit() {
        let (bus, _) = broadcast::channel(16);
        let (resync, _) = broadcast::channel(4);
        let mut subscriptions = SocketSubscriptions::default();
        for id in 0..MAX_SUBSCRIPTIONS_PER_SOCKET as u64 {
            assert!(subscriptions.begin(id));
            subscriptions.insert(
                id,
                notification_relay(bus.subscribe(), resync.subscribe(), id, 1),
            );
        }
        assert_eq!(subscriptions.streams.len(), MAX_SUBSCRIPTIONS_PER_SOCKET);
        assert!(
            !subscriptions.begin(MAX_SUBSCRIPTIONS_PER_SOCKET as u64),
            "at the cap, a brand new id is refused"
        );
        // Replacing an id already held is still allowed at the cap.
        assert!(subscriptions.begin(0));
        subscriptions.insert(
            0,
            notification_relay(bus.subscribe(), resync.subscribe(), 0, 1),
        );
        assert_eq!(subscriptions.streams.len(), MAX_SUBSCRIPTIONS_PER_SOCKET);
    }

    fn update(list_id: i32) -> EventType<Arc<ListDocEvent>> {
        EventType::Update(Arc::new(ListDocEvent::local_update(
            list_id,
            vec![99],
            Some(2),
        )))
    }

    fn install(
        subscriptions: &mut SocketSubscriptions,
        bus: &broadcast::Sender<EventType<Arc<ListDocEvent>>>,
        id: u64,
        calls: &Arc<AtomicUsize>,
    ) {
        assert!(subscriptions.begin(id));
        let calls = calls.clone();
        let (_resync_tx, resync_rx) = broadcast::channel(4);
        subscriptions.insert(
            id,
            list_doc_relay(bus.subscribe(), resync_rx, id, 7, 1, move |event| {
                calls.fetch_add(1, Ordering::Relaxed);
                futures::future::ready(Some(finish_list_authorization(
                    id,
                    7,
                    Ok(ListPermission::Read),
                    event,
                )))
            }),
        );
        subscriptions.list_docs.insert(7, id);
    }

    #[tokio::test]
    async fn repeated_resubscribe_and_navigation_keep_one_receiver_and_authorization() {
        let (bus, _) = broadcast::channel(16);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut subscriptions = SocketSubscriptions::default();
        for _ in 0..200 {
            install(&mut subscriptions, &bus, 11, &calls);
            assert_eq!(subscriptions.streams.len(), 1);
            assert_eq!(bus.receiver_count(), 1, "retirement needs no polling");
        }
        bus.send(update(7)).unwrap();
        assert!(matches!(subscriptions.next().await,
            Some(ServerClient::SubscriptionEvent { subscription_id: 11, event })
                if matches!(*event, ServerClient::ListDocUpdate { .. })));
        assert!(subscriptions.next().now_or_never().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        for id in 100..300 {
            subscriptions.remove(11);
            install(&mut subscriptions, &bus, id, &calls);
            subscriptions.remove(id);
            assert!(subscriptions.streams.is_empty());
            assert!(subscriptions.list_docs.is_empty());
            assert_eq!(bus.receiver_count(), 0);
        }
        // No subscriptions means idle, not EOF. A later navigation still works.
        assert!(subscriptions.next().now_or_never().is_none());
        install(&mut subscriptions, &bus, 11, &calls);
        bus.send(update(7)).unwrap();
        assert!(subscriptions.next().await.is_some());
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn replacement_cancels_pending_authorization_before_id_reuse() {
        for permission in [
            Ok(ListPermission::Read),
            Ok(ListPermission::None),
            Err(anyhow::anyhow!("lookup failed")),
        ] {
            let (bus, _) = broadcast::channel(16);
            let (_resync_tx, resync_rx) = broadcast::channel(4);
            let (reply, response) = oneshot::channel();
            let mut response = Some(response);
            let mut subscriptions = SocketSubscriptions::default();
            assert!(subscriptions.begin(11));
            subscriptions.insert(
                11,
                list_doc_relay(bus.subscribe(), resync_rx, 11, 7, 1, move |event| {
                    let response = response.take().unwrap();
                    async move {
                        Some(finish_list_authorization(
                            11,
                            7,
                            response.await.unwrap(),
                            event,
                        ))
                    }
                }),
            );
            bus.send(update(7)).unwrap();
            assert!(subscriptions.next().now_or_never().is_none());
            let calls = Arc::new(AtomicUsize::new(0));
            install(&mut subscriptions, &bus, 11, &calls);
            assert!(
                reply.send(permission).is_err(),
                "old lookup future was dropped"
            );
            assert_eq!(bus.receiver_count(), 1);
            bus.send(update(7)).unwrap();
            assert!(matches!(subscriptions.next().await,
                Some(ServerClient::SubscriptionEvent { event, .. })
                    if matches!(*event, ServerClient::ListDocUpdate { .. })));
            assert_eq!(calls.load(Ordering::Relaxed), 1);
            assert_eq!(subscriptions.streams.len(), 1);
        }
    }

    #[tokio::test]
    async fn denial_and_lookup_failure_drop_only_the_affected_relay() {
        for permission in [
            Ok(ListPermission::None),
            Err(anyhow::anyhow!("lookup failed")),
        ] {
            let (bus, _) = broadcast::channel(16);
            let (_resync_tx, resync_rx) = broadcast::channel(4);
            let mut subscriptions = SocketSubscriptions::default();
            let mut permission = Some(permission);
            subscriptions.insert(
                11,
                list_doc_relay(bus.subscribe(), resync_rx, 11, 7, 1, move |event| {
                    futures::future::ready(Some(finish_list_authorization(
                        11,
                        7,
                        permission.take().unwrap(),
                        event,
                    )))
                }),
            );
            subscriptions.list_docs.insert(7, 11);
            subscriptions.insert(22, Box::pin(futures::stream::pending()));
            bus.send(update(7)).unwrap();
            assert!(matches!(subscriptions.next().await,
                Some(ServerClient::SubscriptionEvent { subscription_id: 11, event })
                    if matches!(*event, ServerClient::Error { .. })));
            assert_eq!(bus.receiver_count(), 0);
            assert!(subscriptions.list_docs.is_empty());
            assert!(subscriptions.streams.contains_key(&22));
            assert!(!subscriptions.streams.contains_key(&11));
        }
    }

    #[tokio::test]
    async fn lag_resync_replaces_receiver_and_preserves_updates_during_handshake() {
        let (bus, _) = broadcast::channel(2);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut subscriptions = SocketSubscriptions::default();
        install(&mut subscriptions, &bus, 11, &calls);
        for _ in 0..5 {
            bus.send(update(7)).unwrap();
        }
        assert!(matches!(
            subscriptions.next().await,
            Some(ServerClient::Stale {
                subscription_id: 11
            })
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert!(subscriptions.begin(11));
        let receiver = bus.subscribe();
        // The actual handshake acquires its receiver before awaiting a snapshot.
        bus.send(update(7)).unwrap();
        let relay_calls = calls.clone();
        let (_resync_tx, resync_rx) = broadcast::channel(4);
        subscriptions.insert(
            11,
            list_doc_relay(receiver, resync_rx, 11, 7, 1, move |event| {
                relay_calls.fetch_add(1, Ordering::Relaxed);
                futures::future::ready(Some(scoped_event(11, event)))
            }),
        );
        assert_eq!(bus.receiver_count(), 1);
        assert!(subscriptions.next().await.is_some());
        assert!(subscriptions.next().now_or_never().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn failed_handshake_id_reuse_and_limit_retire_routes_and_bound_streams() {
        let (bus, _) = broadcast::channel(16);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut subscriptions = SocketSubscriptions::default();
        install(&mut subscriptions, &bus, 11, &calls);
        assert!(subscriptions.begin(11));
        // A denied/failed handshake adds no replacement; the old one is gone.
        assert_eq!(bus.receiver_count(), 0);
        assert!(subscriptions.list_docs.is_empty());
        install(&mut subscriptions, &bus, 11, &calls);
        assert!(subscriptions.begin(11));
        subscriptions.insert(11, Box::pin(futures::stream::pending()));
        assert!(
            subscriptions.list_docs.is_empty(),
            "reuse for market data clears doc routing"
        );
        for id in 100..163 {
            install(&mut subscriptions, &bus, id, &calls);
        }
        assert_eq!(subscriptions.streams.len(), MAX_SUBSCRIPTIONS_PER_SOCKET);
        assert!(!subscriptions.begin(999));
        install(&mut subscriptions, &bus, 100, &calls);
        assert_eq!(subscriptions.streams.len(), MAX_SUBSCRIPTIONS_PER_SOCKET);
        drop(subscriptions);
        assert_eq!(bus.receiver_count(), 0, "socket close drops every relay");
    }

    #[test]
    fn socket_close_cancels_pending_permission_lookup() {
        let (bus, _) = broadcast::channel(16);
        let (_resync_tx, resync_rx) = broadcast::channel(4);
        let (reply, response) = oneshot::channel::<()>();
        let mut response = Some(response);
        let mut subscriptions = SocketSubscriptions::default();
        subscriptions.insert(
            11,
            list_doc_relay(bus.subscribe(), resync_rx, 11, 7, 1, move |_| {
                let response = response.take().unwrap();
                async move {
                    response.await.unwrap();
                    None
                }
            }),
        );
        bus.send(update(7)).unwrap();
        assert!(subscriptions.next().now_or_never().is_none());
        drop(subscriptions);
        assert!(reply.send(()).is_err());
        assert_eq!(bus.receiver_count(), 0);
    }

    #[test]
    fn closed_source_releases_its_route_without_closing_the_socket() {
        let (bus, _) = broadcast::channel(16);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut subscriptions = SocketSubscriptions::default();
        install(&mut subscriptions, &bus, 11, &calls);
        drop(bus);
        assert!(subscriptions.next().now_or_never().is_none());
        assert!(subscriptions.streams.is_empty());
        assert!(subscriptions.list_docs.is_empty());
    }

    #[test]
    fn relay_skips_other_lists_and_the_sending_socket() {
        let event = ListDocEvent::local_update(9, vec![1, 2, 3], Some(7));
        assert_eq!(
            relay_for(&event, 9, 8),
            Some(ListDocRelayItem::Update(vec![1, 2, 3]))
        );
        assert_eq!(relay_for(&event, 9, 7), None, "the sender already has it");
        assert_eq!(relay_for(&event, 10, 8), None, "another list");
        let server_side = ListDocEvent::local_update(9, vec![4], None);
        assert_eq!(
            relay_for(&server_side, 9, 7),
            Some(ListDocRelayItem::Update(vec![4]))
        );
        let remote = ListDocEvent::remote_wake(9);
        assert_eq!(relay_for(&remote, 9, 7), Some(ListDocRelayItem::RemoteWake));
        assert_eq!(relay_for(&remote, 10, 7), None);
    }

    #[tokio::test]
    async fn list_doc_relay_emits_stale_for_remote_wake_and_enforces_auth() {
        let (bus, _) = broadcast::channel(16);
        let (resync, _) = broadcast::channel(4);
        let mut authorized =
            list_doc_relay(bus.subscribe(), resync.subscribe(), 11, 7, 1, |event| {
                futures::future::ready(Some(finish_list_authorization(
                    11,
                    7,
                    Ok(ListPermission::Read),
                    event,
                )))
            });
        let mut revoked = list_doc_relay(bus.subscribe(), resync.subscribe(), 12, 7, 1, |event| {
            futures::future::ready(Some(finish_list_authorization(
                12,
                7,
                Ok(ListPermission::None),
                event,
            )))
        });

        bus.send(EventType::Update(Arc::new(ListDocEvent::remote_wake(7))))
            .unwrap();
        assert!(matches!(
            authorized.next().await,
            Some(ServerClient::Stale {
                subscription_id: 11
            })
        ));
        assert!(matches!(
            revoked.next().await,
            Some(ServerClient::SubscriptionEvent {
                subscription_id: 12,
                ..
            })
        ));

        resync.send(()).unwrap();
        assert!(matches!(
            authorized.next().await,
            Some(ServerClient::Stale {
                subscription_id: 11
            })
        ));
    }

    #[test]
    fn classify_revocation_signal_matches_token_user_and_clear_all() {
        let hash = ultros_db::auth_revocation::hash_auth_token("ws-token");
        let other_hash = ultros_db::auth_revocation::hash_auth_token("other-token");
        let session = SocketSession {
            user: AuthDiscordUser {
                id: 42,
                name: "tester".into(),
                avatar_url: String::new(),
            },
            token_hash: hash,
            issued_at: chrono::Utc::now(),
        };
        assert_eq!(
            classify_revocation_signal(&session, AuthRevocationSignal::TokenHash(hash)),
            RevocationAction::Close
        );
        assert_eq!(
            classify_revocation_signal(&session, AuthRevocationSignal::TokenHash(other_hash)),
            RevocationAction::Ignore
        );
        assert_eq!(
            classify_revocation_signal(&session, AuthRevocationSignal::User(42)),
            RevocationAction::Close
        );
        assert_eq!(
            classify_revocation_signal(&session, AuthRevocationSignal::User(99)),
            RevocationAction::Ignore
        );
        assert_eq!(
            classify_revocation_signal(&session, AuthRevocationSignal::ClearAll),
            RevocationAction::Recheck
        );
        assert!(!socket_revocation_from_check(Ok(false), 42));
        assert!(socket_revocation_from_check(Ok(true), 42));
        assert!(
            socket_revocation_from_check(Err(anyhow::anyhow!("db unavailable")), 42),
            "durable revocation rechecks must fail closed on DB errors"
        );
    }
}

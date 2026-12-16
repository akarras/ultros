//! Form changes share account authorization, validation and delivery with
//! the public API. Never carry endpoint secrets in redirects or error text.
use super::*;
use crate::web::{api::push, oauth::AuthDiscordUser};
use axum::{
    Form, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};

fn verify(headers: &HeaderMap, viewer: u64, user: &AuthDiscordUser) -> Result<(), StatusCode> {
    if !Rollout::configured().selected(headers) {
        return Err(StatusCode::NOT_FOUND);
    }
    if preferences::save::from_site(headers).is_none() {
        return Err(StatusCode::FORBIDDEN);
    }
    if viewer != user.id {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}

struct Input(Vec<(String, String)>);

impl Input {
    fn field(&self, key: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.trim())
            .unwrap_or_default()
    }
    fn positive<T: std::str::FromStr + Default + PartialOrd>(&self, key: &str) -> Option<T> {
        self.field(key).parse().ok().filter(|v| *v > T::default())
    }
    fn targets(&self) -> Option<Vec<i32>> {
        let mut ids = self
            .0
            .iter()
            .filter(|(key, _)| key == "endpoint")
            .map(|(_, id)| id.parse::<i32>().ok().filter(|n| *n > 0))
            .collect::<Option<Vec<_>>>()?;
        ids.sort_unstable();
        ids.dedup();
        (!ids.is_empty()).then_some(ids)
    }
    fn trigger(&self, state: &WebState) -> Option<AlertTrigger> {
        let kind = self.field("kind");
        match kind {
            "list" => {
                return Some(AlertTrigger::ListItemThreshold {
                    list_id: self.positive("list")?,
                });
            }
            "update" => {
                return Some(AlertTrigger::ListUpdate {
                    list_id: self.positive("list")?,
                });
            }
            "sale" => return Some(AlertTrigger::RetainerSold {}),
            "undercut" => {
                return Some(AlertTrigger::RetainerUndercut {
                    margin_percent: self.field("percent").parse().ok()?,
                });
            }
            _ => {}
        }
        let item_id = self.positive("item")?;
        let item = xiv_gen_db::data().items.get(&xiv_gen::ItemId(item_id))?;
        let hq_only = self.field("hq") == "1";
        if hq_only && !item.can_be_hq {
            return None;
        }
        let world_selector = AnySelector::from(
            &state
                .world_helper
                .lookup_world_by_name(self.field("market"))?,
        );
        Some(match kind {
            "price" => AlertTrigger::BelowThreshold {
                item_id,
                world_selector,
                hq_only,
                price_threshold: self.positive("price")?,
            },
            "median" => AlertTrigger::BelowMedian {
                item_id,
                world_selector,
                hq_only,
                percent_below: self.positive("percent")?,
            },
            "stock" => AlertTrigger::BackInStock {
                item_id,
                world_selector,
                hq_only,
            },
            _ => return None,
        })
    }
    fn name(&self) -> Option<String> {
        let name = self.field("name");
        (!name.is_empty() && name.chars().count() <= 100 && !name.contains(char::is_control))
            .then(|| name.to_owned())
    }

    async fn perform(
        &self,
        state: WebState,
        user: AuthDiscordUser,
        headers: &HeaderMap,
    ) -> Option<Response> {
        let db = State(state.db.clone());
        let events = State(state.event_senders.clone());
        let bot = State(state.bot_admin.clone());
        let id = || self.positive::<i32>("id");
        let event = || self.positive::<i64>("event");
        let action = self.field("action");
        let status = match action {
            "create" => {
                let req = CreateAlertRequest {
                    trigger: self.trigger(&state)?,
                    delivery: None,
                    endpoint_ids: self.targets()?,
                    cooldown_seconds: Some(self.positive("cooldown")?),
                };
                let _ =
                    rules_api::create_alert(db, events, State(state.world_helper), user, Json(req))
                        .await
                        .ok()?;
                "created"
            }
            "update" | "pause" | "resume" => {
                let edit = action == "update";
                let req = UpdateAlertRequest {
                    enabled: (!edit).then_some(action == "resume"),
                    price_threshold: if edit && !self.field("price").is_empty() {
                        Some(self.positive("price")?)
                    } else {
                        None
                    },
                    cooldown_seconds: if edit {
                        Some(self.positive("cooldown")?)
                    } else {
                        None
                    },
                    endpoint_ids: if edit { Some(self.targets()?) } else { None },
                };
                let _ = rules_api::update_alert(db, events, user, Path(id()?), Json(req))
                    .await
                    .ok()?;
                "rule"
            }
            "delete" => {
                let _ = rules_api::delete_alert(db, events, user, Path(id()?))
                    .await
                    .ok()?;
                "deleted"
            }
            "clear" => {
                let _ = rules_api::clear_alert_events(
                    db,
                    user,
                    Json(ClearAlertEventsRequest {
                        up_to_id: Some(event()?),
                    }),
                )
                .await
                .ok()?;
                "cleared"
            }
            "read" | "read-all" => {
                let request = if action == "read" {
                    MarkAlertEventsReadRequest {
                        ids: vec![event()?],
                        up_to_id: None,
                    }
                } else {
                    MarkAlertEventsReadRequest {
                        ids: Vec::new(),
                        up_to_id: Some(event()?),
                    }
                };
                let _ = rules_api::mark_alert_events_read(db, user, Json(request))
                    .await
                    .ok()?;
                "read"
            }
            "resend" => outcome(
                rules_api::resend_alert_event(db, bot, user, Path(event()?))
                    .await
                    .ok()?
                    .0,
            ),
            "test" => outcome(
                endpoints::test_endpoint(db, bot, user, Path(id()?))
                    .await
                    .ok()?
                    .0,
            ),
            "dm" | "channel" | "webhook" => {
                let (name, method) = match action {
                    "dm" => (
                        "Discord DM".into(),
                        EndpointMethod::DiscordDm {
                            user_id: user.id as i64,
                        },
                    ),
                    "channel" => (
                        String::new(),
                        EndpointMethod::DiscordChannel {
                            channel_id: self.positive("channel")?,
                            channel_name: None,
                            guild_id: None,
                            guild_name: None,
                        },
                    ),
                    _ => (
                        self.name()?,
                        EndpointMethod::Webhook {
                            url: self.field("webhook").into(),
                        },
                    ),
                };
                let _ = endpoints::create_endpoint(
                    db,
                    bot,
                    user,
                    Json(CreateEndpointRequest { name, method }),
                )
                .await
                .ok()?;
                "saved"
            }
            "rename" => {
                let _ = endpoints::update_endpoint(
                    db,
                    user,
                    Path(id()?),
                    Json(UpdateEndpointRequest {
                        name: Some(self.name()?),
                        method: None,
                    }),
                )
                .await
                .ok()?;
                "saved"
            }
            "remove" => {
                let json = headers
                    .get("x-ultros-unsubscribe")
                    .is_some_and(|v| v == "1");
                let deleted = endpoints::delete_endpoint(db, user, Path(id()?), headers.clone())
                    .await
                    .ok()?;
                if json {
                    return Some(deleted.into_response());
                }
                "removed"
            }
            _ => return None,
        };
        Some(self.redirect(status))
    }

    fn redirect(&self, status: &str) -> Response {
        let tab = match self.field("action") {
            "delete" | "resume" | "update" | "pause" | "create" => "rules",
            "test" | "dm" | "channel" | "webhook" | "rename" | "remove" => "destinations",
            _ => "inbox",
        };
        Redirect::to(&format!("/alerts?tab={tab}&status={status}")).into_response()
    }
}

fn outcome(result: ResendResult) -> &'static str {
    if result.queued {
        "queued"
    } else if result.delivered {
        "sent"
    } else {
        "unavailable"
    }
}

pub(crate) async fn update(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    headers: HeaderMap,
    Form(data): Form<Vec<(String, String)>>,
) -> Response {
    let input = Input(data);
    let Some(viewer) = input.positive::<u64>("viewer") else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Err(status) = verify(&headers, viewer, &user) {
        if status == StatusCode::CONFLICT {
            return input.redirect("changed");
        }
        return status.into_response();
    }
    let response = input
        .perform(state, user, &headers)
        .await
        .unwrap_or_else(|| input.redirect("failed"));
    ([(header::CACHE_CONTROL, "private, no-store")], response).into_response()
}

/// Guest adoption binds only to this account's built-in inbox, even if the
/// account or selected destinations changed after the page was opened.
pub(crate) async fn adopt(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    Path(viewer): Path<u64>,
    headers: HeaderMap,
    Json(mut rule): Json<CreateAlertRequest>,
) -> Response {
    if let Err(status) = verify(&headers, viewer, &user) {
        return status.into_response();
    }
    let AlertTrigger::BelowThreshold { item_id, .. } = rule.trigger else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !xiv_gen_db::data()
        .items
        .contains_key(&xiv_gen::ItemId(item_id))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(target) = state
        .db
        .get_or_create_inapp_endpoint(user.id as i64, "This site")
        .await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    rule.delivery = None;
    rule.endpoint_ids = vec![target];
    match rules_api::create_alert(
        State(state.db),
        State(state.event_senders),
        State(state.world_helper),
        user,
        Json(rule),
    )
    .await
    {
        Ok(Json(alert)) => Json(serde_json::json!({"alert_id":alert.id})).into_response(),
        Err(error) => error.into_response(),
    }
}

pub(crate) async fn subscribe(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    Path(viewer): Path<u64>,
    headers: HeaderMap,
    Json(req): Json<CreatePushSubscriptionRequest>,
) -> Response {
    if let Err(status) = verify(&headers, viewer, &user) {
        return status.into_response();
    }
    push::create_push_subscription(State(state.db), user, Json(req))
        .await
        .into_response()
}

pub(crate) async fn badge(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    Path(viewer): Path<u64>,
    headers: HeaderMap,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if viewer != user.id {
        return StatusCode::CONFLICT.into_response();
    }
    let Ok((unread, active)) = state.db.notification_badge(viewer as i64).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(serde_json::json!({"unread":unread,"active":active})),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn form_requires_a_real_destination_and_keeps_every_checkbox() {
        let fields = |ids: &[&str]| {
            Input(
                ids.iter()
                    .map(|id| ("endpoint".to_owned(), id.to_string()))
                    .collect(),
            )
        };
        assert_eq!(fields(&[]).targets(), None);
        assert_eq!(fields(&["5", "0"]).targets(), None);
        assert_eq!(fields(&["5", "6", "5"]).targets(), Some(vec![5, 6]));
    }
}

//! Form changes share account authorization, validation and delivery with
//! the public API. Never carry endpoint secrets in redirects or error text.
use super::*;
use crate::web::{api::push, oauth::AuthDiscordUser};
use axum::{
    Form, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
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
            "list" | "update" => {
                return Some(ListSubscription::parse(kind, self.field("list"))?.trigger());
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
            "create" | "subscribe" => {
                let endpoint_ids = self.targets()?;
                let subscription = action == "subscribe" || self.field("kind") == "update";
                if subscription {
                    let target = ListSubscription::parse(self.field("kind"), self.field("list"))?;
                    let owner = user.id as i64;
                    // A stale form must neither replace another rule's destinations
                    // nor recreate a subscription the player has since removed.
                    if let Some(rule) = target.existing(&db, owner).await.ok()? {
                        if db.get_permission(target.list_id, owner).await.ok()?
                            < ultros_api_types::list::ListPermission::Read
                        {
                            return None;
                        }
                        // List changes are unique per owner and list. The create API
                        // would overwrite this rule, so show its settings first.
                        if action == "create" && self.field("id").is_empty() {
                            let path =
                                format!("/alerts?tab=new&kind=update&list={}", target.list_id);
                            return Some(
                                shell::form_redirect(&path, Some(self.field("lang")))
                                    .into_response(),
                            );
                        }
                        if action != "subscribe" || rule.id != id()? {
                            return None;
                        }
                        let req = UpdateAlertRequest {
                            enabled: Some(true),
                            price_threshold: None,
                            endpoint_ids: Some(endpoint_ids),
                            cooldown_seconds: None,
                        };
                        let _ = rules_api::update_alert(db, events, user, Path(rule.id), Json(req))
                            .await
                            .ok()?;
                        return Some(self.redirect("rule"));
                    }
                    if !self.field("id").is_empty() {
                        return None;
                    }
                }
                let req = CreateAlertRequest {
                    trigger: self.trigger(&state)?,
                    delivery: None,
                    endpoint_ids,
                    cooldown_seconds: Some(self.positive("cooldown")?),
                };
                if subscription {
                    // Another tab may have created it since the lookup above.
                    let _ = rules_api::create_list_alert_handler(
                        &db,
                        &events,
                        user.id as i64,
                        &req,
                        rules_api::ListAlertCreation::RequireAbsent,
                    )
                    .await
                    .ok()?;
                } else {
                    let _ = rules_api::create_alert(
                        db,
                        events,
                        State(state.world_helper),
                        user,
                        Json(req),
                    )
                    .await
                    .ok()?;
                }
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
        let action = self.field("action");
        let tab = match action {
            "delete" | "resume" | "update" | "pause" | "create" | "subscribe" => "rules",
            "test" | "dm" | "channel" | "webhook" | "rename" | "remove" => "destinations",
            _ => "inbox",
        };
        let target = match (action, status, self.positive::<i64>("before")) {
            ("resend", "failed" | "unavailable", Some(before)) => {
                format!("/alerts?tab=inbox&status={status}&before={before}")
            }
            _ => format!("/alerts?tab={tab}&status={status}"),
        };
        shell::form_redirect(&target, Some(self.field("lang"))).into_response()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failed_resend_returns_to_the_older_inbox_page() {
        for (action, status, before, cursor) in [
            ("resend", "failed", "100", "&before=100"),
            ("resend", "unavailable", "100", "&before=100"),
            ("resend", "failed", "0", ""),
            ("resend", "failed", "-1", ""),
            ("resend", "failed", "100&tab=rules", ""),
            ("resend", "failed", "9223372036854775808", ""),
            ("resend", "sent", "100", ""),
            ("resend", "queued", "100", ""),
            ("resend", "changed", "100", ""),
            ("read", "failed", "100", ""),
        ] {
            let response = Input(vec![
                ("action".into(), action.into()),
                ("before".into(), before.into()),
                ("lang".into(), "ja".into()),
            ])
            .redirect(status);
            assert_eq!(
                response.headers()[header::LOCATION].to_str().unwrap(),
                format!("/alerts?tab=inbox&status={status}{cursor}&lang=ja")
            );
        }
    }

    #[test]
    fn alert_returns_only_carry_a_supported_language() {
        for (lang, suffix) in [
            ("ja", "&lang=ja"),
            ("en", "&lang=en"),
            ("ja&url=//other", ""),
            ("", ""),
        ] {
            let response = Input(vec![
                ("action".into(), "webhook".into()),
                ("url".into(), "https://example.org/secret".into()),
                ("lang".into(), lang.into()),
            ])
            .redirect("saved");
            assert_eq!(
                response.headers()[header::LOCATION].to_str().unwrap(),
                format!("/alerts?tab=destinations&status=saved{suffix}")
            );
        }
    }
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

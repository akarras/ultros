//! Assignment is a rendering preference only. Use the existing shared cookie
//! key to authenticate an independent random nonce per study and tool. Never
//! derive a bucket from a player, session, IP address, language or device.
use super::super::{Query, eligible_language, live_list, live_market, navigation as updates};
use super::policy::{self, Mode, Rule};
use crate::web::country_code_decoder::Region;
use axum::http::{HeaderMap, HeaderValue, Uri, header};
use cookie::{Cookie, CookieJar, Key, SameSite, time::Duration};
use sha2::{Digest, Sha256};
use ultros_api_types::world_helper::WorldHelper;
use uuid::Uuid;

pub(super) fn navigation(headers: &HeaderMap) -> bool {
    let matches = |k: &'static str, v: &str| headers.get(k).is_some_and(|h| h == v);
    matches("sec-fetch-dest", "document")
        && matches("sec-fetch-mode", "navigate")
        && !headers.contains_key("purpose")
        && !headers.contains_key("sec-purpose")
        && headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.split(',').any(|t| t.trim().starts_with("text/html")))
        && headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ua| {
                matches!(
                    crate::web_metrics::user_agent_family(ua),
                    "chrome" | "edge" | "safari" | "firefox" | "opera"
                ) && !ua.to_ascii_lowercase().contains("headless")
            })
}

pub(super) fn private_visit(headers: &HeaderMap) -> bool {
    ["sec-gpc", "dnt"]
        .iter()
        .any(|k| headers.get_all(*k).iter().any(|v| v == "1"))
}

pub(super) fn english(uri: &Uri, headers: &HeaderMap) -> bool {
    let region = Region::from_headers(headers).unwrap_or(Region::NorthAmerica);
    eligible_language(&Query::parse(uri), headers, region.as_ref())
}

/// Check a potential first visit against the same in-memory catalog as the
/// renderer. Do not query market data or fetch account resources to qualify.
pub(crate) struct Landing<'a> {
    pub worlds: &'a WorldHelper,
    pub signed_in: bool,
}

impl Landing<'_> {
    pub(super) fn entrance(&self, uri: &Uri, tool: &str) -> bool {
        if uri
            .query()
            .is_some_and(|q| url::form_urlencoded::parse(q.as_bytes()).any(|(k, _)| k != "lang"))
        {
            return false;
        }
        // policy::document has already validated the number of components.
        let mut path = uri.path().trim_matches('/').split('/').skip(1);
        let second = path.next();
        let third = path.next();
        match (tool, second, third) {
            ("item", Some(first), id) => {
                if id.is_some() && self.worlds.lookup_world_by_name(first).is_none() {
                    return false;
                }
                id.unwrap_or(first)
                    .parse::<i32>()
                    .ok()
                    .and_then(|id| xiv_gen_db::data().items.get(&xiv_gen::ItemId(id)))
                    .is_some_and(|entry| !entry.name.trim().is_empty())
            }
            ("explorer", Some("category"), Some(slug)) => {
                ultros_app::resolve_category_param(xiv_gen_db::data(), slug).is_some()
            }
            ("lists", Some(_), _) => self.signed_in,
            ("retainers", _, _) => true,
            (_, Some(world), None) => self
                .worlds
                .lookup_world_by_name(world)
                .is_some_and(|w| w.as_world().is_some()),
            _ => true,
        }
    }
}

pub(super) fn fragment(path: &str, headers: &HeaderMap) -> bool {
    live_market::requested(path, headers)
        || live_list::requested(path, headers)
        || updates::requested(path, headers)
}

/// Auxiliary requests can reuse a treatment but never enroll or change arms.
/// They still go through the normal authentication, CSRF and ownership checks.
pub(super) fn auxiliary(path: &str, tool: &str) -> bool {
    let Some(suffix) = path.strip_prefix("/market-beta/") else {
        return false;
    };
    if let Some(export) = suffix.strip_suffix("/export.csv") {
        return export == tool;
    }
    match suffix {
        "list/versions" | "device-items" | "device-recipes" | "device-stacks" => true,
        // The unread counter is shared by all signed-in workspaces.
        s if s.starts_with("alerts/") && s.ends_with("/badge") => true,
        s if s.starts_with("list/") => tool == "lists",
        s if s.starts_with("sales/") => tool == "home",
        s if s.starts_with("retainers/") && s.ends_with("/report") => tool == "retainers",
        "inventory/craft" | "inventory/basket" => tool == "item",
        "inventory/recipe-analyzer" | "inventory/recipe-analyzer.csv" => tool == "recipe-analyzer",
        "inventory/fc-crafting-analyzer" | "inventory/fc-crafting-analyzer.csv" => {
            tool == "fc-crafting-analyzer"
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Outside,
    Control,
    Variant,
}

impl Group {
    pub fn selected(self, mode: Mode) -> bool {
        self == Self::Variant && mode != Mode::Aa
    }

    pub fn arm(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Variant => "variant",
            Self::Outside => "outside",
        }
    }
}

pub(super) struct Ticket {
    nonce: Uuid,
    pub hash: [u8; 32],
    pub group: Group,
}

fn name(rule: &Rule) -> String {
    format!("__Host-ultros-study-{}", rule.tool)
}

impl Ticket {
    pub fn fresh(rule: &Rule) -> Self {
        Self::from_nonce(rule, Uuid::new_v4())
    }

    fn from_nonce(rule: &Rule, nonce: Uuid) -> Self {
        let mut h = Sha256::new();
        h.update(b"ultros.topcoat.v1/");
        h.update(rule.study.as_bytes());
        h.update(nonce.as_bytes());
        let hash: [u8; 32] = h.finalize().into();
        // Independent bits for entry and arm. A percentage change is monotone
        // and does not reshuffle returning browsers or switch their arm.
        let bucket = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
        let group = if u64::from(bucket) * 100 >= (u64::from(rule.percent) << 32) {
            Group::Outside
        } else if rule.mode == Mode::Rollout || hash[4] < 128 {
            Group::Variant
        } else {
            Group::Control
        };
        Self { nonce, hash, group }
    }

    pub fn issue(&self, rule: &Rule, key: &Key, now: i64) -> Option<HeaderValue> {
        let mut jar = CookieJar::new();
        let name = name(rule);
        let cookie = Cookie::build((name.clone(), format!("{}:{}", rule.study, self.nonce)))
            .path("/")
            .secure(true)
            .http_only(true)
            .same_site(SameSite::Lax)
            .max_age(Duration::seconds(rule.end.checked_sub(now)?))
            .build();
        jar.private_mut(key).add(cookie);
        HeaderValue::from_str(&jar.get(&name)?.to_string()).ok()
    }

    /// None is a missing or expired study. Reject tampered or ambiguous cookies
    /// instead of silently creating a new randomization.
    pub fn read(rule: &Rule, headers: &HeaderMap, key: &Key) -> Result<Option<Self>, ()> {
        let name = name(rule);
        let mut found = None;
        for field in headers.get_all(header::COOKIE) {
            for pair in field.to_str().map_err(|_| ())?.split(';').map(str::trim) {
                if pair.split('=').next().map(str::trim) != Some(name.as_str()) {
                    continue;
                }
                if found.is_some() {
                    return Err(());
                }
                let value = pair.split_once('=').ok_or(())?.1;
                let cookie = Cookie::new(name.clone(), value.to_owned());
                found = Some(CookieJar::new().private(key).decrypt(cookie).ok_or(())?);
            }
        }
        let Some(cookie) = found else { return Ok(None) };
        let (study, nonce) = cookie.value().split_once(':').ok_or(())?;
        if study != rule.study {
            return Ok(None);
        }
        Ok(Some(Self::from_nonce(
            rule,
            Uuid::try_parse(nonce).map_err(|_| ())?,
        )))
    }
}

pub(super) fn remove_tickets(headers: &HeaderMap) -> Vec<HeaderValue> {
    policy::tools()
        .filter_map(|(tool, _)| {
            let name = format!("__Host-ultros-study-{tool}");
            headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|h| h.to_str().ok())
                .flat_map(|s| s.split(';'))
                .any(|p| p.trim().split('=').next() == Some(name.as_str()))
                .then(|| {
                    HeaderValue::from_str(&format!(
                        "{name}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0"
                    ))
                    .ok()
                })
                .flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::policy::{Edit, Gate, Plan, Sizing};
    use super::*;
    use crate::topcoat::Rollout;

    #[test]
    fn an_expansion_keeps_early_browsers_and_randomizes_arms_independently() {
        let mut plan = Plan::default();
        plan.edit(
            Edit::Start {
                tool: "item".into(),
                mode: Mode::Ab,
                sizing: Some(Sizing {
                    baseline_tenths: 800,
                    gain_tenths: 50,
                }),
                percent: 10,
                days: 7,
            },
            Gate {
                host: Rollout::Cookie,
                release: Some("fixture"),
            },
            100,
        )
        .unwrap();
        let mut rule = plan.rules.remove(0);
        rule.study = "565ca573-d3b3-4202-a45e-3f9ac33fc859".into();
        let mut larger = rule.clone();
        larger.percent = 50;
        let mut control = 0;
        let mut variant = 0;
        for i in 0..10000 {
            let nonce = Uuid::from_u128(i);
            let ticket = Ticket::from_nonce(&rule, nonce);
            let expanded = Ticket::from_nonce(&larger, nonce);
            match ticket.group {
                Group::Outside => continue,
                Group::Control => control += 1,
                Group::Variant => variant += 1,
            }
            assert_eq!(ticket.group, expanded.group);
            assert!(!ticket.group.selected(Mode::Aa));
            assert_eq!(
                ticket.group.selected(Mode::Ab),
                ticket.group == Group::Variant
            );
        }
        assert!((400..600).contains(&control));
        assert!((400..600).contains(&variant));
    }
}

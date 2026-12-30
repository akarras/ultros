//! Travel belongs to the current viewer's URL. Never change the list's
//! shared price zone or widen the set of worlds it permits.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use leptos_i18n::Locale as _;
use std::borrow::Cow;
use std::collections::BTreeSet;
use ultros_api_types::world_helper::{AnyResult, AnySelector, WorldHelper};
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::list_travel::{TravelBlocked, TravelLimit, TravelPolicy};

#[derive(Clone)]
pub(super) struct Travel {
    pub(super) policy: TravelPolicy,
    centers: BTreeSet<String>,
    params: Vec<(&'static str, String)>,
    pub suffix: String,
    pub(super) lang: Option<Locale>,
}

// The home world and the list's market are always resolved on the server.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(in crate::topcoat) struct TravelProposal {
    travel: String,
    excluded_worlds: String,
    excluded_datacenters: String,
}

impl TravelProposal {
    pub(super) fn resolve(&self, worlds: &WorldHelper, home: Option<&str>) -> Option<Travel> {
        Travel::read(
            worlds,
            home,
            &self.travel,
            &self.excluded_worlds,
            &self.excluded_datacenters,
        )
    }
}

fn csv<T: std::fmt::Display>(values: &BTreeSet<T>) -> String {
    values
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn segments(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(',').map(str::trim).filter(|v| !v.is_empty())
}

impl Travel {
    pub fn read(
        worlds: &WorldHelper,
        home: Option<&str>,
        limit: &str,
        excluded: &str,
        centers: &str,
    ) -> Option<Self> {
        if excluded.len() > 2048 || centers.len() > 1024 {
            return None;
        }
        let limit = if limit.is_empty() {
            TravelLimit::Scope
        } else {
            limit.parse().ok()?
        };
        let ids = segments(excluded)
            .map(|s| s.parse::<i32>().ok().filter(|id| *id > 0))
            .collect::<Option<BTreeSet<_>>>()?;
        let centers = segments(centers)
            .map(|s| (s.len() <= 80 && !s.chars().any(char::is_control)).then(|| s.to_owned()))
            .collect::<Option<BTreeSet<_>>>()?;
        if ids.len() > 256 || centers.len() > 64 {
            return None;
        }
        let home = home.and_then(|n| worlds.lookup_world_by_name(n)?.as_world().map(|w| w.id));
        let policy = TravelPolicy::from_world_helper(limit, home, worlds, ids, &centers);
        let mut params = Vec::new();
        if limit != TravelLimit::Scope {
            params.push(("travel", limit.to_string()));
        }
        if !policy.excluded_worlds.is_empty() {
            params.push(("excluded-worlds", csv(&policy.excluded_worlds)));
        }
        if !centers.is_empty() {
            params.push(("excluded-datacenters", csv(&centers)));
        }
        let mut encoded = form_urlencoded::Serializer::new(String::new());
        for (key, value) in &params {
            encoded.append_pair(key, value);
        }
        let suffix = if params.is_empty() {
            String::new()
        } else {
            format!("&{}", encoded.finish())
        };
        Some(Self {
            policy,
            centers,
            params,
            suffix,
            lang: None,
        })
    }

    // A locale is part of the viewer's links and forms. Keep it out of the
    // travel policy, list version and the key for a locked itinerary.
    pub(super) fn for_view(mut self, query: &Query) -> Self {
        self.lang = query.explicit_lang();
        self
    }

    pub(super) fn link_suffix(&self) -> Cow<'_, str> {
        match self.lang {
            Some(lang) => Cow::Owned(format!("{}&lang={}", self.suffix, lang.as_str())),
            None => Cow::Borrowed(&self.suffix),
        }
    }

    pub(super) fn nav(&self, href: String) -> String {
        shell::nav_href(href, self.lang).into_owned()
    }

    pub fn worlds(&self, scope: AnyResult<'_>) -> Vec<i32> {
        scope
            .all_worlds()
            .map(|w| w.id)
            .filter(|id| self.policy.allows_world(*id))
            .collect()
    }

    // The socket should invalidate a quote only for worlds where this
    // viewer can shop. Collapse entire data centers to a single predicate.
    pub fn live_markets(&self, market: AnySelector, allowed: &[i32]) -> Vec<AnySelector> {
        match allowed {
            [] => return Vec::new(),
            [world] => return vec![AnySelector::World(*world)],
            _ if !self.policy.narrows() => return vec![market],
            _ => {}
        }
        let ids = allowed.iter().copied().collect::<BTreeSet<_>>();
        let incomplete = self
            .policy
            .datacenters
            .iter()
            .filter_map(|(world, center)| (!ids.contains(world)).then_some(*center))
            .collect::<BTreeSet<_>>();
        ids.into_iter()
            .map(|id| match self.policy.datacenters.get(&id) {
                Some(center) if !incomplete.contains(center) => AnySelector::Datacenter(*center),
                _ => AnySelector::World(id),
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    // Item URLs use explicit exclusions. Expand the selected travel area
    // only within the list's price zone, never the player's home region.
    pub fn item_query(&self, scope: AnyResult<'_>) -> String {
        let excluded = scope
            .all_worlds()
            .map(|w| w.id)
            .filter(|id| !self.policy.allows_world(*id))
            .collect::<BTreeSet<_>>();
        if excluded.is_empty() {
            String::new()
        } else {
            format!("&exclude-worlds={}", csv(&excluded))
        }
    }
}

#[component]
pub(super) async fn travel_fields(cx: &Cx, trip: &Travel) -> ::topcoat::Result<impl View> {
    Ok(view! {
        if let Some(lang) = trip.lang {
            <input type="hidden" name="lang" value=(lang.as_str())>
        }
        for (key,value) in &trip.params {
            <input type="hidden" name=(*key) value=(value)>
        }
    })
}

#[component]
pub(super) async fn travel_controls(
    cx: &Cx,
    site: &Site<'_>,
    trip: &Travel,
    market: &str,
) -> ::topcoat::Result<impl View> {
    let helper = &site.state.world_helper;
    let all = helper
        .lookup_world_by_name(market)
        .map(|scope| scope.all_worlds().map(|w| w.id).collect::<BTreeSet<_>>())
        .unwrap_or_default();
    let policy = &trip.policy;
    let visible = all.iter().filter(|id| policy.allows_world(**id)).count();
    let groups = helper
        .world_data()
        .regions
        .iter()
        .flat_map(|r| &r.datacenters)
        .filter(|d| d.worlds.iter().any(|w| all.contains(&w.id)))
        .collect::<Vec<_>>();
    let home_dc = policy
        .home_world
        .and_then(|id| policy.datacenters.get(&id))
        .and_then(|id| helper.lookup_selector(AnySelector::Datacenter(*id)));
    let reset = site.query.url(&[
        ("travel", ""),
        ("excluded-worlds", ""),
        ("excluded-datacenters", ""),
        ("page", ""),
        ("status", ""),
    ]);
    let locale = site.locale;
    let limit = policy.limit;
    let home_world_label = if locale == Locale::en {
        "Home world"
    } else {
        td_string!(locale, list_shop_home_label)
    };
    let home_dc_label = if locale == Locale::en {
        "Home data center"
    } else {
        td_string!(locale, list_travel_datacenter_unset)
    };
    let title = match limit {
        TravelLimit::Scope => market,
        TravelLimit::World => site.home.unwrap_or(home_world_label),
        TravelLimit::Datacenter => home_dc
            .and_then(|dc| dc.as_datacenter())
            .map(|dc| dc.name.as_str())
            .unwrap_or(home_dc_label),
    };
    let warning = match policy.blocked() {
        Some(TravelBlocked::UnknownDatacenter) => Some(if locale == Locale::en {
            "Unknown data center. Remove it below to resume market pricing."
        } else {
            td_string!(locale, list_travel_unknown_datacenter)
        }),
        Some(TravelBlocked::HomeWorld | TravelBlocked::HomeDatacenter) => {
            Some(if locale == Locale::en {
                "Set a home world or choose the full list market to see prices."
            } else {
                td_string!(locale, list_travel_missing_world)
            })
        }
        Some(TravelBlocked::WorldData) => Some(if locale == Locale::en {
            "World information is unavailable. Retry before shopping."
        } else {
            td_string!(locale, list_travel_missing_metadata)
        }),
        None if visible == 0 => Some(if locale == Locale::en {
            "No worlds in this list’s market match your travel settings."
        } else {
            td_string!(locale, list_view_no_worlds_left)
        }),
        None => None,
    };
    let travel_prefix = if locale == Locale::en {
        "Travel"
    } else {
        td_string!(locale, list_travel_label)
    };
    let world_count = if locale == Locale::en {
        if visible == all.len() {
            format!(
                "{visible}{}",
                if visible == 1 { " world" } else { " worlds" }
            )
        } else {
            format!(
                "{visible} / {}{}",
                all.len(),
                if all.len() == 1 { " world" } else { " worlds" }
            )
        }
    } else if visible == all.len() {
        format!(
            "{} {}",
            site.gil(visible as u64),
            if visible == 1 {
                td_string!(locale, world)
            } else {
                td_string!(locale, worlds)
            }
        )
    } else {
        format!(
            "{} / {} {}",
            site.gil(visible as u64),
            site.gil(all.len() as u64),
            if all.len() == 1 {
                td_string!(locale, world)
            } else {
                td_string!(locale, worlds)
            }
        )
    };
    let exclusions_on = if locale == Locale::en {
        "Exclusions on"
    } else {
        td_string!(locale, list_view_exclusions_label)
    };
    let buy_within = if locale == Locale::en {
        "Buy within"
    } else {
        td_string!(locale, list_travel_label)
    };
    let scope_prefix = if locale == Locale::en {
        "List market"
    } else {
        td_string!(locale, list_travel_scope)
    };
    let apply_label = if locale == Locale::en {
        "Apply travel"
    } else {
        td_string!(locale, grid_filter_apply)
    };
    let clear_label = if locale == Locale::en {
        "Clear restrictions"
    } else {
        td_string!(locale, list_view_clear_world_exclusions)
    };
    let skip_hint = if locale == Locale::en {
        "Check places to skip. This changes the prices in this view only. Your list’s market stays the same."
    } else {
        td_string!(locale, list_travel_changed)
    };
    let outside_legend = if locale == Locale::en {
        "Outside this market"
    } else {
        td_string!(locale, list_view_exclude_worlds)
    };
    let set_home = if locale == Locale::en {
        "Set home world"
    } else {
        td_string!(locale, set_home_world)
    };
    let hidden = policy
        .excluded_worlds
        .difference(&all)
        .copied()
        .collect::<Vec<_>>();
    let other = trip
        .centers
        .iter()
        .filter(|name| !groups.iter().any(|d| d.name.as_str() == name.as_str()))
        .collect::<Vec<_>>();
    Ok(view! {
        <div class="tc-trip">
            <details id="tc-travel">
                <summary>(travel_prefix)" · "(title)<span>(world_count)</span>
                    if !policy.excluded_worlds.is_empty() || !trip.centers.is_empty(){
                        <span>(exclusions_on)</span>
                    }
                </summary>
                <form method="get" action="#tc-travel">
                    for (k,v) in &site.query.0 {
                        if !matches!(k.as_str(), "travel"|"excluded-worlds"|"excluded-datacenters"|"status"|"page"|"full") && !v.is_empty(){
                            <input type="hidden" name=(k) value=(v)>
                        }
                    }
                    <div class="tc-controls">
                        <label>(buy_within)
                            <select name="travel">
                                <option value="scope" selected=(limit==TravelLimit::Scope)>(scope_prefix)" · "(market)</option>
                                <option value="dc" selected=(limit==TravelLimit::Datacenter)>(home_dc_label)
                                    if let Some(dc)=home_dc {" · "(dc.get_name())}
                                </option>
                                <option value="world" selected=(limit==TravelLimit::World)>(home_world_label)
                                    if let Some(name)=site.home {" · "(name)}
                                </option>
                            </select>
                        </label>
                        <button type="submit">(apply_label)</button>
                        if policy.narrows(){<a data-clear-travel="" href=(&reset)>(clear_label)</a>}
                    </div>
                    <p class="tc-dim">(skip_hint)</p>
                    <div class="tc-trip-stops">
                        for dc in &groups {
                            <fieldset>
                                <legend>(if locale == Locale::en {
                                    format!("Exclude from {}", dc.name)
                                } else {
                                    td_string!(locale, item_view_exclude_datacenter_aria, datacenter = dc.name.as_str())
                                })</legend>
                                <label><input type="checkbox" name="excluded-datacenters" value=(&dc.name) checked=(trip.centers.contains(&dc.name))>(if locale == Locale::en {
                                    format!("All of {}", dc.name)
                                } else {
                                    td_string!(locale, list_travel_datacenter, name = dc.name.as_str())
                                })</label>
                                for w in &dc.worlds {
                                    if all.contains(&w.id) {
                                        <label><input type="checkbox" name="excluded-worlds" value=(w.id) checked=(policy.excluded_worlds.contains(&w.id))>(&w.name)</label>
                                    }
                                }
                            </fieldset>
                        }
                        if !hidden.is_empty() || !other.is_empty() {
                            <fieldset><legend>(outside_legend)</legend>
                                for name in &other {
                                    <label><input type="checkbox" name="excluded-datacenters" value=(*name) checked="checked">(*name)</label>
                                }
                                for id in &hidden {
                                    <label><input type="checkbox" name="excluded-worlds" value=(*id) checked="checked">(site.world(*id))" #"(id)</label>
                                }
                            </fieldset>
                        }
                    </div>
                </form>
            </details>
            if let Some(message)=warning{
                <p class="tc-note" role="status">(message)" "<a data-clear-travel="" href=(&reset)>(clear_label)</a>
                    if policy.home_world.is_none(){ " · "<a href=(site.query.nav("/settings"))>(set_home)</a> }
                </p>
            }
        </div>
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::world::{Datacenter, Region, World, WorldData};

    fn markets() -> WorldHelper {
        let center = |id, name: &str, worlds: &[(i32, &str)]| Datacenter {
            id,
            name: name.into(),
            region_id: 1,
            worlds: worlds
                .iter()
                .map(|(world, name)| World {
                    id: *world,
                    datacenter_id: id,
                    name: (*name).into(),
                })
                .collect(),
        };
        WorldHelper::new(WorldData {
            regions: vec![Region {
                name: "North-America".into(),
                id: 1,
                datacenters: vec![
                    center(2, "Aether", &[(4, "Gilgamesh"), (5, "Cactuar")]),
                    center(3, "Crystal", &[(6, "Mateus")]),
                ],
            }],
        })
    }

    #[test]
    fn proposed_travel_uses_the_authorized_market_and_server_home() {
        let data = markets();
        let area = data.lookup_selector(AnySelector::Region(1)).unwrap();
        let mut fields = serde_json::json!({
            "travel": "world", "excluded-worlds": "4", "excluded-datacenters": "Crystal"
        });
        let proposal = serde_json::from_value::<TravelProposal>(fields.clone()).unwrap();
        let trip = proposal.resolve(&data, Some("Cactuar")).unwrap();
        assert_eq!(trip.worlds(area), [5]);
        let outside = data.lookup_selector(AnySelector::Datacenter(3)).unwrap();
        assert!(trip.worlds(outside).is_empty());
        assert!(
            proposal
                .resolve(&data, None)
                .unwrap()
                .worlds(area)
                .is_empty()
        );
        fields["excluded-worlds"] = "4,bad".into();
        let malformed = serde_json::from_value::<TravelProposal>(fields.clone()).unwrap();
        assert!(malformed.resolve(&data, Some("Cactuar")).is_none());
        fields["home"] = "Mateus".into();
        assert!(serde_json::from_value::<TravelProposal>(fields).is_err());
    }

    #[tokio::test]
    async fn list_forms_and_links_carry_only_the_supported_locale_alongside_travel() {
        let data = markets();
        let trip = Travel::read(&data, Some("Cactuar"), "dc", "4", "").unwrap();
        for (value, suffix) in [("ja", "&lang=ja"), ("en", "&lang=en"), ("ja%26x%3D1", "")] {
            let q = Query::parse(
                &format!("/list/7?find=private&lang={value}")
                    .parse()
                    .unwrap(),
            );
            let trip = trip.clone().for_view(&q);
            assert_eq!(trip.suffix, "&travel=dc&excluded-worlds=4");
            assert_eq!(trip.link_suffix(), format!("{}{suffix}", trip.suffix));
            assert_eq!(
                trip.nav("/item/7?quality=hq#listings".to_owned()),
                format!("/item/7?quality=hq{suffix}#listings")
            );
            let cx = &Cx::new();
            let fields = view! { travel_fields(trip:&trip) }
                .single()
                .await
                .unwrap()
                .render(cx);
            assert_eq!(
                fields.matches(r#"name="lang""#).count(),
                usize::from(!suffix.is_empty())
            );
            assert!(fields.contains(r#"name="travel" value="dc""#));
            assert!(!fields.contains("private"));
        }
    }

    #[test]
    fn narrow_home_and_exclusions_within_the_shared_price_zone() {
        let data = markets();
        let region = AnySelector::Region(1);
        let area = data.lookup_selector(region).unwrap();
        let dc = data.lookup_selector(AnySelector::Datacenter(3)).unwrap();
        let home = Travel::read(&data, Some("Cactuar"), "dc", "", "").unwrap();
        assert_eq!(home.worlds(area), [4, 5]);
        assert_eq!(
            home.live_markets(region, &home.worlds(area)),
            [AnySelector::Datacenter(2)]
        );
        assert_eq!(home.item_query(area), "&exclude-worlds=6");
        assert!(home.worlds(dc).is_empty());
        assert_eq!(home.item_query(dc), "&exclude-worlds=6");
        let trip = Travel::read(&data, Some("Cactuar"), "dc", "4", "").unwrap();
        assert_eq!(trip.worlds(area), [5]);
        assert_eq!(
            trip.live_markets(region, &trip.worlds(area)),
            [AnySelector::World(5)]
        );
        assert_eq!(trip.item_query(area), "&exclude-worlds=4,6");
        assert_eq!(trip.suffix, "&travel=dc&excluded-worlds=4");
        let partial = Travel::read(&data, None, "scope", "4", "").unwrap();
        let subscriptions = partial.live_markets(region, &partial.worlds(area));
        assert_eq!(subscriptions.len(), 2);
        assert!(subscriptions.contains(&AnySelector::World(5)));
        assert!(subscriptions.contains(&AnySelector::Datacenter(3)));
    }

    #[test]
    fn repeated_world_checkboxes_and_legacy_csv_share_one_bookmark() {
        let data = markets();
        let scope = data.lookup_selector(AnySelector::Region(1)).unwrap();
        let q=Query::parse(&"/list/7?excluded-worlds=6%2C4&excluded-worlds=6&excluded-datacenters=Crystal&excluded-datacenters=Crystal".parse().unwrap());
        let trip = Travel::read(
            &data,
            None,
            q.get("travel"),
            q.get("excluded-worlds"),
            q.get("excluded-datacenters"),
        )
        .unwrap();
        assert_eq!(
            trip.suffix,
            "&excluded-worlds=4%2C6&excluded-datacenters=Crystal"
        );
        assert_eq!(trip.worlds(scope), [5]);
        let plain = Travel::read(&data, None, "scope", "", "").unwrap();
        assert!(plain.suffix.is_empty());
        assert!(plain.item_query(scope).is_empty());
        assert_eq!(plain.worlds(scope).len(), 3);
        assert_eq!(
            plain.live_markets(AnySelector::Region(1), &plain.worlds(scope)),
            [AnySelector::Region(1)]
        );
    }

    #[test]
    fn missing_home_or_unresolved_center_cannot_expand_supply() {
        let data = markets();
        let scope = AnySelector::Region(1);
        for (home, limit, centers) in [
            (None, "world", ""),
            (Some("Unknown"), "dc", ""),
            (Some("Cactuar"), "world", "Aether"),
            (None, "scope", "Unknown & old"),
            (Some("Cactuar"), "dc", "Crystal,Aether"),
        ] {
            let travel = Travel::read(&data, home, limit, "", centers).unwrap();
            let area = data.lookup_selector(scope).unwrap();
            assert_eq!(travel.item_query(area), "&exclude-worlds=4,5,6");
            assert!(travel.worlds(area).is_empty());
            assert!(travel.live_markets(scope, &travel.worlds(area)).is_empty());
        }
        for (limit, skip, dc) in [
            ("all", "", ""),
            ("", "1,oops", ""),
            ("", "-1", ""),
            ("", "", "A\rB"),
        ] {
            assert!(Travel::read(&data, None, limit, skip, dc).is_none());
        }
    }
}

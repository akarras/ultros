//! The same local-first document is the source of truth for Build, Craft and
//! Shop. Read the projection and its inputs together. Never write a combined
//! shopping quantity back as the user's manual demand.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use ultros_app::craft_project::{self as engine, CraftProjectState};
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::recipe_planner::{OptimizePlan, StepReadiness};
use ultros_db::list_doc::StoredDoc;
use ultros_list_doc::{
    CraftChoiceSnapshot, CraftMode, CraftOptionsSnapshot, ListDocument, RowKey, RowSnapshot,
    TargetSnapshot,
};
pub(in crate::topcoat) mod actions;
mod batch;
mod views;
use crate::web::agent::{recipes_by_output, shared_heavy_semaphore};
use xiv_gen::ItemId;

pub(super) fn stamp(value: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(value))
}

pub(super) struct Project {
    trip: Travel,
    id: i32,
    viewer: u64,
    pub(super) version: String,
    pub(super) targets: Vec<TargetSnapshot>,
    choices: Vec<CraftChoiceSnapshot>,
    pub(super) rows: Vec<RowSnapshot>,
    pub(super) options: CraftOptionsSnapshot,
}

type Revisions = Vec<(i32, CraftMode, Option<i32>)>;
struct Proposal {
    plan: OptimizePlan,
    revisions: Revisions,
    key: String,
}

impl Proposal {
    fn new(plan: OptimizePlan, choices: &[CraftChoiceSnapshot]) -> Self {
        let revisions = engine::apply_optimize_choices(choices, &plan);
        let mut bytes = Vec::with_capacity(revisions.len() * 9 + 16);
        bytes.extend(plan.total_cost.to_le_bytes());
        bytes.extend(plan.total_missing.to_le_bytes());
        for (item, mode, recipe) in &revisions {
            bytes.extend(item.to_le_bytes());
            bytes.push(u8::from(*mode == CraftMode::Buy));
            bytes.extend(recipe.unwrap_or(0).to_le_bytes());
        }
        Self {
            plan,
            revisions,
            key: stamp(&bytes),
        }
    }
}

impl Project {
    pub(super) async fn read(
        stored: StoredDoc,
        id: i32,
        viewer: u64,
        trip: Travel,
    ) -> Option<Self> {
        tokio::task::spawn_blocking(move || {
            let doc = ListDocument::from_snapshot(&stored.snapshot).ok()?;
            Some(Self {
                trip,
                id,
                viewer,
                version: stamp(&doc.version()),
                targets: doc.targets(),
                rows: doc.rows(),
                choices: doc.craft_choices(),
                options: doc.craft_options(),
            })
        })
        .await
        .ok()?
    }

    fn estimate(&self, books: &HashMap<i32, Vec<ActiveListing>>) -> CraftProjectState {
        engine::build_craft_project(
            self.id,
            &self.rows,
            &self.targets,
            &self.choices,
            self.options,
            books,
        )
    }

    async fn price(
        self,
        state: &WebState,
        worlds: Vec<i32>,
        optimize: bool,
    ) -> Option<(Self, CraftProjectState, Option<Proposal>)> {
        let permit = shared_heavy_semaphore()
            .clone()
            .acquire_owned()
            .await
            .ok()?;
        // Ask the shared model for its reachable recipe graph before requesting
        // any listings. Restrict the book to the graph, including alternatives.
        let (this, ids) = tokio::task::spawn_blocking(move || {
            let ids = engine::project_price_ids(
                &self.targets,
                &self.choices,
                self.options,
                &engine::XivCraftDataSource,
            );
            (self, ids.into_iter().collect::<Vec<_>>())
        })
        .await
        .ok()?;
        if ids.is_empty() || worlds.is_empty() {
            let view = this.estimate(&HashMap::new());
            return Some((this, view, None));
        }
        let listings = state
            .db
            .get_listings_for_items_in_worlds(&worlds, &ids)
            .await
            .ok()?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut books = HashMap::<i32, Vec<ActiveListing>>::new();
            for listing in listings {
                if listing.price_per_unit > 0 && listing.quantity > 0 {
                    books
                        .entry(listing.item_id)
                        .or_default()
                        .push(listing.into());
                }
            }
            let mut view = this.estimate(&books);
            // Drop offer books before returning to the async renderer.
            view.manual_rows.clear();
            view.consolidated_rows.clear();
            let suggestion = if optimize {
                engine::compute_optimize_plan(&this.targets, &this.choices, this.options, &books)
                    .ok()
                    .map(|proposal| Proposal::new(proposal, &this.choices))
            } else {
                None
            };
            (this, view, suggestion)
        })
        .await
        .ok()
    }
}

pub(super) fn status_in(locale: Locale, key: &str) -> &'static str {
    if locale == Locale::en {
        return match key {
            "saved" => "List updated.",
            "changed" => {
                "This list or the signed-in account changed. Check the latest values before saving again."
            }
            "requote" => {
                "Prices or choices changed. Review the new suggestions before applying them."
            }
            "invalid" => "Check the quantities and recipe choices. No changes were saved.",
            "failed" => "Couldn’t save these changes. Check your list permissions and try again.",
            _ => "",
        };
    }
    match key {
        "saved" => td_string!(locale, recipe_save_project_saved),
        "changed" => td_string!(locale, list_account_changed_help),
        "requote" => td_string!(locale, list_travel_review_updated),
        "invalid" => td_string!(locale, error),
        "failed" => td_string!(locale, list_shop_update_failed),
        _ => "",
    }
}

pub(in crate::topcoat) fn mode(q: &Query) -> Option<&'static str> {
    match q.get("buy") {
        "true" | "1" => return Some(if trip_requested(q) { "routes" } else { "shop" }),
        "" | "false" | "0" => {}
        _ => return None,
    }
    let name = match q.get("mode") {
        "" | "shop" => "shop",
        "build" => "build",
        "craft" => "craft",
        "optimize" => "optimize",
        "activity" => "activity",
        "routes" => "routes",
        _ => return None,
    };
    Some(name)
}

pub(super) async fn render(
    site: &Site<'_>,
    entry: ListWithPermission,
    project: Project,
    worlds: Vec<i32>,
    market: &str,
    editable: bool,
    mode: &'static str,
) -> Option<Page> {
    let locale = site.locale;
    let title_suffix = if mode == "activity" {
        if locale == Locale::en {
            "Activity"
        } else {
            td_string!(locale, list_view_activity_heading)
        }
    } else if locale == Locale::en {
        "Crafting project"
    } else {
        td_string!(locale, craft_targets_heading)
    };
    let desc = if locale == Locale::en {
        "Manage recipe targets, purchases and crafting progress.".into()
    } else {
        td_string!(locale, lists_tool_help).into()
    };
    let mut page = site.page(
        format!("{} · {title_suffix}", entry.list.name),
        desc,
        String::new(),
    );
    page.styles = &["project"];
    let header = views::header(
        site,
        &entry,
        &project,
        market,
        mode,
        editable,
        site.query.get("status"),
    )
    .await?;
    if mode == "activity" {
        let body = views::activity(site, &project).await?;
        page.content = format!("{header}{body}").into();
        return Some(page);
    }
    let term = site.query.get("q").trim();
    if term.chars().count() > 160 {
        return None;
    }
    let search = if mode == "build" && editable {
        views::search(site, &project, term).await?
    } else {
        String::new()
    };
    page.content = format!("{header}{search}").into();
    let state = site.state.clone();
    let selected = site.query.get("filter").to_owned();
    if !matches!(selected.as_str(), "" | "open" | "ready" | "buy") {
        return None;
    }
    page.deferred = Some(
        async move {
            let Some((project, view, suggestion)) =
                project.price(&state, worlds, mode == "optimize").await
            else {
                return if locale == Locale::en {
                    "<p role=\"alert\">Couldn’t load this project. <a href=\"\">Retry</a></p>"
                        .to_string()
                } else {
                    format!(
                        "<p role=\"alert\">{} <a href=\"\">{}</a></p>",
                        td_string!(locale, guest_workspace_prices_failed),
                        td_string!(locale, connected_regions_retry)
                    )
                };
            };
            views::body(
                &project,
                &view,
                suggestion.as_ref(),
                editable,
                mode,
                &selected,
                locale,
            )
            .await
            .unwrap_or_else(|| {
                if locale == Locale::en {
                    "<p role=\"alert\">Couldn’t display this project. Reload to retry.</p>"
                        .to_string()
                } else {
                    format!(
                        "<p role=\"alert\">{} · {}</p>",
                        td_string!(locale, error),
                        td_string!(locale, list_account_reload)
                    )
                }
            })
        }
        .boxed()
        .shared(),
    );
    Some(page)
}

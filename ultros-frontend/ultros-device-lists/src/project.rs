//! Project quantities never leave the browser. Recipe data is cached apart
//! from list snapshots and can always be rebuilt from public recipe IDs.
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use ultros_api_types::ActiveListing;
use ultros_calc::{
    project::{self as model, portable::Catalog},
    recipe_planner::StepReadiness,
};
use ultros_list_doc::{CraftMode, ListDocument};

type Stack = (String, i32, i32, i32, i32, bool);

#[derive(Deserialize)]
struct Input {
    catalog: Catalog,
    #[serde(default)]
    listings: Vec<Stack>,
    #[serde(default)]
    optimize: bool,
}

fn readiness(state: &StepReadiness) -> String {
    match state {
        StepReadiness::Ready { craftable_now } => format!("Ready × {craftable_now}"),
        StepReadiness::Done => "Done".into(),
        StepReadiness::NeedMaterials { missing_kinds: 1 } => "Need 1 material".into(),
        StepReadiness::NeedMaterials { missing_kinds: n } => format!("Need {n} materials"),
        StepReadiness::Buying => "Buy".into(),
    }
}

pub(super) fn build(doc: &ListDocument, input: &str) -> Result<String, String> {
    let Input {
        catalog,
        listings,
        optimize,
    } = serde_json::from_str(input).map_err(|_| "Invalid recipe data")?;
    let targets = doc.targets();
    let choices = doc.craft_choices();
    let options = doc.craft_options();
    if targets
        .iter()
        .any(|t| !catalog.recipes.contains_key(&t.key.recipe_id))
    {
        return Err("Reconnect to load missing recipe data".into());
    }
    let mut books = HashMap::<i32, Vec<ActiveListing>>::new();
    for (key, world_id, item_id, price_per_unit, quantity, hq) in listings {
        if price_per_unit <= 0 || quantity <= 0 {
            continue;
        }
        let Ok(id) = key.parse::<i64>() else { continue };
        books.entry(item_id).or_default().push(ActiveListing {
            id,
            world_id,
            item_id,
            price_per_unit,
            quantity,
            hq,
            retainer_id: 0,
            timestamp: Default::default(),
        });
    }
    let view = model::build_craft_project_with(
        0,
        &doc.rows(),
        &targets,
        &choices,
        options,
        &books,
        &catalog,
    );
    if let Some(error) = view.error {
        return Err(error);
    }
    let suggestion = if optimize {
        model::compute_optimize_plan_with(&targets,&choices,options,&books,&catalog).ok().map(|p|{
            let revisions=model::apply_optimize_choices(&choices,&p).into_iter().map(|(id,_,r)|(id,r)).collect::<Vec<_>>();
            json!({"revisions":revisions,"cost":p.total_cost,"missing":p.total_missing,"craft":p.craft_all_cost,
                "craftMissing":p.craft_all_missing,"buy":p.buy_all_cost,"buyMissing":p.buy_all_missing})
        })
    } else {
        None
    };
    let summary = &view.summary;
    Ok(json!({
        "items":view.consolidated_rows.into_iter().map(|(row,_)|row).collect::<Vec<_>>(),
        "prices":view.all_price_item_ids,
        "exclude":options.exclude_crystals,"vendors":options.include_vendors,
        "summary":{"cost":summary.materials_cost,"finished":summary.buy_finished_cost,"unpriced":summary.unpriced_leaves,
            "done":summary.steps_done,"steps":summary.steps_total,"acquired":summary.leaves_acquired,"need":summary.leaves_needed},
        "targets":view.targets.iter().map(|t|json!({
            "id":t.recipe_id,"item":t.item_id,"name":t.item_name,"count":t.count,"completed":t.completed,
            "yield":t.yield_amount,"crafts":t.crafts,"job":t.craft_type_abbr,"level":t.recipe_level,
            "readiness":readiness(&t.readiness),"buy":t.buy_finished_cost
        })).collect::<Vec<_>>(),
        "steps":view.steps.iter().map(|s|json!({
            "id":s.recipe_id,"item":s.item_id,"name":s.item_name,"needed":s.needed,"owned":s.on_hand,"remaining":s.remaining,
            "crafts":s.crafts,"crafted":s.crafted,"yield":s.yield_amount,"job":s.craft_type_abbr,"level":s.recipe_level,
            "mode":if s.mode==CraftMode::Buy{"buy"}else{"craft"},"readiness":readiness(&s.readiness),
            "buy":s.buy_cost,"craft":s.craft_cost,"surplus":s.surplus,
            "ingredients":s.ingredients.iter().filter(|r|r.needed_total>0).map(|r|json!([r.item_id,r.name,r.needed_total,r.available])).collect::<Vec<_>>()
        })).collect::<Vec<_>>(),
        "suggestion":suggestion,
    }).to_string())
}

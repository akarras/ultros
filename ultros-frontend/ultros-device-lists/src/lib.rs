//! Isolated, on-demand device-list document support. IndexedDB and the UI
//! live in the host page. This module never accesses the network or game pack.
mod online;
mod project;
use serde::Deserialize;
use ultros_api_types::list::AddCraftTargetsRequest;
use ultros_api_types::{list::ListItem, world_helper::AnySelector};
use ultros_list_doc::{CraftMode, TargetKey};
use ultros_list_doc::{
    ListDocument, ListUndo,
    editor::{self, Edit},
};
use wasm_bindgen::prelude::*;

/// Prove that the server already has every operation in a classic account
/// snapshot. A missing or undecodable version and a broken snapshot both
/// require the recovery editor. This check never imports into a live list.
#[wasm_bindgen]
pub fn account_copy_synced(snapshot: &[u8], server_version: &[u8]) -> bool {
    ListDocument::from_snapshot(snapshot).is_ok_and(|doc| !doc.is_ahead_of(server_version))
}

#[wasm_bindgen]
pub struct DeviceList {
    doc: ListDocument,
    undo: ListUndo,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Add {
        items: Vec<ListItem>,
    },
    Remove {
        ids: Vec<i32>,
    },
    Edit {
        item: ListItem,
    },
    Acquired {
        ids: Vec<i32>,
        acquired: bool,
    },
    AddTargets {
        request: AddCraftTargetsRequest,
    },
    Target {
        recipe: i32,
        count: i64,
        completed: i64,
    },
    RemoveTarget {
        recipe: i32,
    },
    Source {
        item: i32,
        recipe: Option<i32>,
        owned: i64,
        crafted: i64,
    },
    Options {
        exclude: bool,
        vendors: bool,
    },
    Progress {
        rows: Vec<(i32, i64)>,
    },
    Optimize {
        choices: Vec<(i32, Option<i32>)>,
    },
    Reset,
    Rename {
        name: String,
    },
    Scope {
        scope: AnySelector,
    },
    Undo,
    Redo,
}

fn validate(item: &ListItem) -> bool {
    item.item_id > 0
        && item.quantity.is_some_and(|n| n > 0)
        && item.acquired.is_none_or(|n| n >= 0)
        && item.target_price.is_none_or(|n| n >= 0)
}

impl DeviceList {
    fn from_doc(doc: ListDocument) -> Self {
        let undo = ListUndo::new(&doc);
        Self { doc, undo }
    }
}

#[wasm_bindgen]
impl DeviceList {
    pub fn create(name: &str) -> Result<DeviceList, String> {
        let doc = ListDocument::new();
        doc.rename(name.trim()).map_err(|e| e.to_string())?;
        Ok(Self::from_doc(doc))
    }
    pub fn open(bytes: &[u8]) -> Result<DeviceList, String> {
        ListDocument::from_snapshot(bytes)
            .map(Self::from_doc)
            .map_err(|e| e.to_string())
    }
    pub fn snapshot(&self) -> Result<Vec<u8>, String> {
        self.doc.export_snapshot().map_err(|e| e.to_string())
    }
    /// Merge a newer IndexedDB revision into the live peer, keeping local undo.
    /// Both branches must still contain the last committed snapshot. A valid
    /// but unrelated replacement document must stay separate.
    pub fn merge(&self, base: &[u8], incoming: &[u8]) -> Result<(), String> {
        let version = ListDocument::from_snapshot(incoming)
            .map_err(|e| e.to_string())?
            .version();
        let previous = ListDocument::from_snapshot(base).map_err(|e| e.to_string())?;
        if previous.is_ahead_of(&version) || previous.is_ahead_of(&self.doc.version()) {
            return Err("The saved list has incompatible history".into());
        }
        drop(previous);
        let report = self.doc.import(incoming).map_err(|e| e.to_string())?;
        if report.pending {
            return Err("The saved list is missing history".into());
        }
        Ok(())
    }

    pub fn read(&self) -> Result<String, String> {
        let meta = self.doc.meta();
        let items = self
            .doc
            .rows()
            .iter()
            .map(|r| editor::to_list_item(0, r))
            .collect::<Option<Vec<_>>>()
            .ok_or("Unrecognized row")?;
        let targets = self
            .doc
            .targets()
            .into_iter()
            .map(|t| (t.key.recipe_id, t.count, t.completed))
            .collect::<Vec<_>>();
        let sources = self
            .doc
            .craft_choices()
            .into_iter()
            .filter_map(|c| c.recipe_id)
            .collect::<Vec<_>>();
        Ok(serde_json::json!({
            "name":meta.name,"scope":meta.scope,"items":items,
            "project":!targets.is_empty(),"targets":targets,"sources":sources,
            "canUndo":self.undo.can_undo(),"canRedo":self.undo.can_redo()
        })
        .to_string())
    }
    /// The host supplies only data for the recipes in this project.
    pub fn plan(&self, input: &str) -> Result<String, String> {
        project::build(&self.doc, input)
    }

    pub fn change(&mut self, input: &str) -> Result<(), String> {
        let action: Action = serde_json::from_str(input).map_err(|_| "Invalid edit")?;
        let exists = |id| editor::find_key(&self.doc, id).is_some();
        let edit = match action {
            Action::Add { items } if !items.is_empty() && items.iter().all(validate) => {
                Edit::AddMany(items)
            }
            Action::Edit { item } if validate(&item) && exists(item.id) => Edit::Edit(item),
            Action::Acquired { ids, acquired } if ids.iter().all(|id| exists(*id)) => {
                Edit::SetAcquiredMany { ids, acquired }
            }
            Action::Remove { ids } if ids.iter().all(|id| exists(*id)) => Edit::RemoveMany(ids),
            Action::AddTargets { request }
                if !request.targets.is_empty()
                    && request
                        .targets
                        .iter()
                        .all(|v| v.recipe_id > 0 && (1..=9999).contains(&v.count)) =>
            {
                Edit::AddTargets(request)
            }
            Action::Target {
                recipe,
                count,
                completed,
            } if (1..=1_000_000).contains(&count) && (0..=count).contains(&completed) => {
                let key = TargetKey::new(recipe);
                return self
                    .undo
                    .group(|doc| {
                        doc.set_target_count(&key, count)?;
                        doc.set_target_completed(&key, completed)
                    })
                    .map_err(|e| e.to_string());
            }
            Action::RemoveTarget { recipe } if recipe > 0 => Edit::RemoveTarget(recipe),
            Action::Source {
                item,
                recipe,
                owned,
                crafted,
            } if item > 0
                && recipe.is_none_or(|id| id > 0)
                && (0..=1_000_000).contains(&owned)
                && (0..=1_000_000_000).contains(&crafted) =>
            {
                return self
                    .undo
                    .group(|doc| {
                        doc.set_craft_choice(
                            item,
                            if recipe.is_some() {
                                CraftMode::Craft
                            } else {
                                CraftMode::Buy
                            },
                            recipe,
                        )?;
                        doc.set_intermediate_on_hand(item, owned)?;
                        doc.set_intermediate_crafted(item, crafted)
                    })
                    .map_err(|e| e.to_string());
            }
            Action::Options { exclude, vendors } => Edit::SetCraftOptions {
                exclude_crystals: exclude,
                include_vendors: vendors,
            },
            Action::Progress { rows }
                if rows.iter().all(|(id, n)| {
                    editor::key_of(*id).is_some_and(|k| k.item_id > 0)
                        && (0..=i64::from(i32::MAX)).contains(n)
                }) =>
            {
                return self
                    .undo
                    .group(|doc| {
                        for &(id, n) in &rows {
                            if let Some(key) = editor::key_of(id) {
                                let before = doc.row(&key).map_or(0, |r| r.acquired);
                                doc.add_acquired_or_create(key, n.saturating_sub(before))?;
                            }
                        }
                        Ok(())
                    })
                    .map_err(|e| e.to_string());
            }
            Action::Optimize { choices }
                if choices
                    .iter()
                    .all(|(id, rid)| *id > 0 && rid.is_none_or(|n| n > 0)) =>
            {
                Edit::ApplyOptimizedChoices(
                    choices
                        .into_iter()
                        .map(|(id, rid)| {
                            (
                                id,
                                if rid.is_some() {
                                    CraftMode::Craft
                                } else {
                                    CraftMode::Buy
                                },
                                rid,
                            )
                        })
                        .collect(),
                )
            }
            Action::Reset => Edit::ResetAllAcquired,
            Action::Scope { scope } => Edit::SetScope(scope),
            Action::Rename { name } if !name.trim().is_empty() => {
                return self
                    .undo
                    .group(|doc| doc.rename(name.trim()))
                    .map_err(|e| e.to_string());
            }
            Action::Undo => return self.undo.undo().map(|_| ()).map_err(|e| e.to_string()),
            Action::Redo => return self.undo.redo().map(|_| ()).map_err(|e| e.to_string()),
            _ => return Err("This edit is invalid or the row no longer exists".into()),
        };
        editor::apply(&self.doc, &mut self.undo, edit).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn progress_preserves_exact_price_targets_on_plain_lists() {
        for target in [0, 9_007_199_254_740_993_i64, i64::MAX] {
            let mut list = DeviceList::create("Shopping").unwrap();
            let item = json!({
                "id":0,"list_id":0,"item_id":5057,"quantity":2,"acquired":0,"target_price":target
            });
            list.change(&json!({"action":"add","items":[item]}).to_string())
                .unwrap();
            let id = editor::row_id(&list.doc.rows()[0].key).unwrap();
            list.change(&json!({"action":"progress","rows":[[id,1]]}).to_string())
                .unwrap();
            let saved = DeviceList::open(&list.snapshot().unwrap()).unwrap();
            let row = &saved.doc.rows()[0];
            assert_eq!((row.need, row.acquired, row.target), (2, 1, Some(target)));
        }
    }

    #[test]
    fn editing_a_zero_target_is_distinct_from_clearing_it() {
        let mut list = DeviceList::create("Shopping").unwrap();
        list.change(
            r#"{"action":"add","items":[{"id":0,"list_id":0,"item_id":5057,"quantity":2}]}"#,
        )
        .unwrap();
        let mut item = editor::to_list_item(0, &list.doc.rows()[0]).unwrap();
        for (target, accepted, expected) in [
            (Some(0), true, Some(0)),
            (Some(-1), false, Some(0)),
            (None, true, None),
        ] {
            item.target_price = target;
            let result = list.change(&json!({"action":"edit","item":item}).to_string());
            assert_eq!(result.is_ok(), accepted);
            assert_eq!(list.doc.rows()[0].target, expected);
        }
    }

    #[test]
    fn merging_twice_counts_each_purchase_once_and_undo_stays_local() {
        let mut list = DeviceList::create("Supplies").unwrap();
        list.change(r#"{"action":"add","items":[{"id":0,"list_id":0,"item_id":5,"quantity":8}]}"#)
            .unwrap();
        let base = list.snapshot().unwrap();
        let mut local = DeviceList::open(&base).unwrap();
        let mut other = DeviceList::open(&base).unwrap();
        let id = editor::row_id(&list.doc.rows()[0].key).unwrap();
        let tick = json!({"action":"progress","rows":[[id,1]]}).to_string();
        local.change(&tick).unwrap();
        other.change(&tick).unwrap();
        other.change(r#"{"action":"rename","name":"Ore"}"#).unwrap();
        let incoming = other.snapshot().unwrap();
        local.merge(&base, &incoming).unwrap();
        local.merge(&base, &incoming).unwrap();
        let saved = DeviceList::open(&local.snapshot().unwrap()).unwrap();
        assert_eq!(saved.doc.rows()[0].acquired, 2);
        local.change(r#"{"action":"undo"}"#).unwrap();
        assert_eq!(local.doc.rows()[0].acquired, 1);
        assert_eq!(local.doc.meta().name, "Ore");
    }

    #[test]
    fn rejecting_a_replaced_or_broken_snapshot_preserves_the_draft() {
        let mut local = DeviceList::create("Supplies").unwrap();
        let base = local.snapshot().unwrap();
        local
            .change(r#"{"action":"rename","name":"Draft"}"#)
            .unwrap();
        let version = local.doc.version();
        let unrelated = DeviceList::create("Supplies").unwrap().snapshot().unwrap();
        for bytes in [unrelated, vec![1, 2, 3]] {
            assert!(local.merge(&base, &bytes).is_err());
            assert_eq!(local.doc.version(), version);
            assert!(local.undo.can_undo());
        }
    }

    #[test]
    fn account_copy_requires_every_local_operation_on_the_server() {
        let mut server = DeviceList::create("Shared").unwrap();
        let copy = server.snapshot().unwrap();
        let mut local = DeviceList::open(&copy).unwrap();
        assert!(account_copy_synced(&copy, &server.doc.version()));
        assert!(!account_copy_synced(&copy, &[]));
        assert!(!account_copy_synced(&[1, 2], &server.doc.version()));
        server
            .change(r#"{"action":"rename","name":"Newer online"}"#)
            .unwrap();
        assert!(account_copy_synced(&copy, &server.doc.version()));
        local
            .change(r#"{"action":"rename","name":"Offline"}"#)
            .unwrap();
        assert!(!account_copy_synced(
            &local.snapshot().unwrap(),
            &server.doc.version()
        ));
    }

    #[test]
    fn device_project_combines_manual_demand_and_tracks_purchases_across_undo_and_reload() {
        let mut list = DeviceList::create("Practice").unwrap();
        list.change(
            r#"{"action":"add_targets","request":{"targets":[{"recipe_id":43,"count":2}]}}"#,
        )
        .unwrap();
        let fragment=json!({
            "catalog":{
                "recipes":{"43":{"recipe":{"id":43,"output":5057,"yield_amount":1,"ingredients":[[5111,3]]},"level":16,"job":1}},
                "items":{
                    "5057":{"name":"Ingot","recipe":43,"vendor":68,"crystal":false,"hq":true},
                    "5111":{"name":"Ore","recipe":null,"vendor":18,"crystal":false,"hq":false}
                }
            },
            "listings":[["9007199254740993",63,5111,20,6,false]]
        }).to_string();
        let view =
            |l: &DeviceList| serde_json::from_str::<Value>(&l.plan(&fragment).unwrap()).unwrap();
        let first = view(&list);
        assert_eq!(first["summary"]["cost"], 120);
        assert_eq!(first["items"][0]["quantity"], 6);
        let id = first["items"][0]["id"].as_i64().unwrap();
        list.change(&json!({"action":"progress","rows":[[id,4]]}).to_string())
            .unwrap();
        assert_eq!(view(&list)["summary"]["acquired"], 4);
        list.change(r#"{"action":"undo"}"#).unwrap();
        assert_eq!(view(&list)["summary"]["acquired"], 0);
        list.change(r#"{"action":"redo"}"#).unwrap();
        list.change(r#"{"action":"add","items":[{"id":0,"list_id":0,"item_id":5111,"quantity":3,"acquired":0}]}"#).unwrap();
        let saved = DeviceList::open(&list.snapshot().unwrap()).unwrap();
        let result = view(&saved);
        assert_eq!(result["items"][0]["quantity"], 9);
        assert_eq!(result["items"][0]["acquired"], 4);
        assert_eq!(result["targets"][0]["job"], "BSM");
    }
}

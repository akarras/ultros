//! Native item reference panel. Avoid loading a second copy of game data.
use super::super::{gil, icon};
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use xiv_gen::{ClassJobCategoryId, Item};

#[component]
pub(in crate::topcoat) async fn item_stats(
    cx: &Cx,
    entry: &'static Item,
) -> ::topcoat::Result<impl View> {
    let data = xiv_gen_db::data();
    let params = ultros_app::item_params(data, entry.key_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| {
            s.base_param.key_id.0 != 0
                && !s.base_param.name.is_empty()
                && (s.normal_value != 0 || s.special_value.unwrap_or(0) != 0)
        })
        .collect::<Vec<_>>();
    let job = data
        .class_job_categorys
        .get(&ClassJobCategoryId(entry.class_job_category))
        .filter(|c| !c.name.is_empty());
    let id = entry.key_id.0;
    let hq = entry.can_be_hq;
    Ok(view! {
        <div id="tc-item-details" popover="auto" role="dialog" aria-labelledby="tc-item-name">
            <div class="tc-title">
                <img src=(icon(id)) alt="" width="36" height="36" loading="lazy">
                <div><small>"Item level "(entry.level_item)" · #"(id)</small><h2 id="tc-item-name">(&entry.name)</h2></div>
                <button type="button" class="tc-view-button" popovertarget="tc-item-details" popovertargetaction="hide" autofocus="autofocus">"Close"</button>
            </div>
            if let Some(category)=job {
                <p>(&category.name) if entry.level_equip>0 { " · Level "(entry.level_equip) }</p>
            }
            if !entry.description.trim().is_empty() {<p class="tc-dim">(&entry.description)</p>}
            <dl class="tc-reference-values">
                <div><dt>"Stack size"</dt><dd>(gil(entry.stack_size))</dd></div>
                <div><dt>"Sells for"</dt><dd class="tc-gil">(gil(entry.price_low))</dd></div>
                <div><dt>"Quality"</dt><dd>(if entry.is_collectable{"Collectable"}else if hq{"NQ / HQ"}else{"NQ"})</dd></div>
            </dl>
            if !params.is_empty(){
                <table aria-label="Equipment attributes">
                    <thead><tr><th scope="col">"Attribute"</th><th scope="col">(if hq{"NQ"}else{"Value"})</th>
                        if hq { <th scope="col">"HQ"</th> }
                    </tr></thead>
                    <tbody>
                        for stat in params{
                            <tr>
                                <th scope="row">
                                    if stat.base_param.description.trim().is_empty(){(&stat.base_param.name)}
                                    else{
                                        <details>
                                            <summary>(&stat.base_param.name)</summary>
                                            <p class="tc-dim">(&stat.base_param.description)</p>
                                        </details>
                                    }
                                </th>
                                <td>(stat.normal_value)</td>
                                if hq {
                                    <td class=(if stat.special_value.unwrap_or(0)>0{"tc-gain"}else{""})>
                                        (i32::from(stat.normal_value)+i32::from(stat.special_value.unwrap_or(0)))
                                    </td>
                                }
                            </tr>
                        }
                    </tbody>
                </table>
            }
            <nav class="tc-links" aria-label="Item references">
                <a target="_blank" rel="noopener noreferrer" href=(format!("https://universalis.app/market/{id}"))>"Universalis →"</a>
                <a target="_blank" rel="noopener noreferrer" href=(format!("https://garlandtools.org/db/#item/{id}"))>"Garland Tools →"</a>
            </nav>
        </div>
    })
}

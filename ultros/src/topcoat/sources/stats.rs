//! Native item reference panel. Avoid loading a second copy of game data.
use super::super::{i18n, icon};
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_app::i18n::{Locale, td_string};
use xiv_gen::{ClassJobCategoryId, Item};

#[component]
pub(in crate::topcoat) async fn item_stats(
    cx: &Cx,
    locale: Locale,
    data: &'static xiv_gen::Data,
    entry: &'static Item,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let en = xiv_gen_db::data();
    let params = ultros_app::item_params(data, entry.key_id)
        .or_else(|| ultros_app::item_params(en, entry.key_id))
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
        .filter(|c| !c.name.is_empty())
        .or_else(|| {
            en.class_job_categorys
                .get(&ClassJobCategoryId(entry.class_job_category))
                .filter(|c| !c.name.is_empty())
        });
    let id = entry.key_id.0;
    let hq = entry.can_be_hq;
    let ilvl_prefix = if is_en {
        "Item level ".to_owned()
    } else {
        format!("{} ", td_string!(locale, item_level))
    };
    let close_label = td_string!(locale, close);
    let sells_for_label = if is_en {
        "Sells for"
    } else {
        td_string!(locale, sells_for)
    };
    let quality_label = td_string!(locale, lists_workspace_quality);
    let nq_label = td_string!(locale, lists_workspace_nq);
    let hq_label = td_string!(locale, lists_workspace_hq);
    let quality_val = if entry.is_collectable {
        "Collectable".to_owned()
    } else if hq {
        format!("{nq_label} / {hq_label}")
    } else {
        nq_label.to_owned()
    };
    let value_label = td_string!(locale, grid_query_value);
    let equip_prefix = if is_en {
        " · Level ".to_owned()
    } else {
        format!(" · {} ", td_string!(locale, related_leve_lvl_prefix))
    };
    Ok(view! {
        <div id="tc-item-details" popover="auto" role="dialog" aria-labelledby="tc-item-name">
            <div class="tc-title">
                <img src=(icon(id)) alt="" width="36" height="36" loading="lazy">
                <div><small>(&ilvl_prefix)(entry.level_item)</small><h2 id="tc-item-name">(&entry.name)</h2></div>
                <button type="button" class="tc-view-button" popovertarget="tc-item-details" popovertargetaction="hide" autofocus="autofocus">(close_label)</button>
            </div>
            if let Some(category)=job {
                <p>(&category.name) if entry.level_equip>0 { (&equip_prefix)(entry.level_equip) }</p>
            }
            if !entry.description.trim().is_empty() {<p class="tc-dim">(&entry.description)</p>}
            <dl class="tc-reference-values">
                <div><dt>"Stack size"</dt><dd>(i18n::gil_in(locale, entry.stack_size))</dd></div>
                <div><dt>(sells_for_label)</dt><dd class="tc-gil">(i18n::gil_in(locale, entry.price_low))</dd></div>
                <div><dt>(quality_label)</dt><dd>(quality_val)</dd></div>
            </dl>
            if !params.is_empty(){
                <table aria-label="Equipment attributes">
                    <thead><tr><th scope="col">"Attribute"</th><th scope="col">(if hq{nq_label}else{value_label})</th>
                        if hq { <th scope="col">(hq_label)</th> }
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

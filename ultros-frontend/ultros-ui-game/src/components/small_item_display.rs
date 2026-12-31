use crate::components::app_link::AppLink;
use leptos::{either::Either, prelude::*};
use xiv_gen::Item;

use crate::global_state::home_world::{use_item_link, use_price_zone_name};

use super::item_icon::*;
use super::item_tooltip::ItemTooltip;

#[component]
fn ItemDetails(item: &'static Item) -> impl IntoView {
    view! {
        <div class="flex flex-row items-center gap-2 min-w-0">
            <div class="shrink-0">
                <ItemIcon item_id=item.key_id.0 icon_size=IconSize::Small />
            </div>
            <span class="flex-1 min-w-0 truncate">{item.name.as_str()}</span>
            <span class="w-10 text-[color:var(--color-text-muted)] text-right shrink-0">{item.level_item}</span>
        </div>
    }
    .into_any()
}

#[component]
pub fn SmallItemDisplay(item: &'static Item) -> impl IntoView {
    let price_zone = use_price_zone_name();
    let item_link = use_item_link();
    view! {
        <ItemTooltip
            item_id=item.key_id.0
            class="flex flex-row items-center gap-2 min-w-0"
        >
            // If the item isn't marketable then do not display a market link
            {if item.item_search_category == 0 {
                Either::Left(view! { <ItemDetails item /> })
            } else {
                Either::Right(
                    view! {
                        <AppLink
                            attr:class="flex flex-row items-center gap-2 min-w-0"
                            exact=true
                            href=move || item_link(&price_zone(), item.key_id.0)
                        >
                            <ItemDetails item />
                        </AppLink>
                    },
                )
            }}

        </ItemTooltip>
    }
    .into_any()
}

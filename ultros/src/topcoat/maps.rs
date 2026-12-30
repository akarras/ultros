//! Native maps with fixed-size pins. Panning and zooming load on first open.
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_app::i18n::{Locale, td_string};
use xiv_gen::{MapId, NpcPlacement};

pub(super) struct NpcMap {
    map: MapId,
    pins: Vec<(f32, f32)>,
    pub(super) area: String,
}

pub(super) fn grouped_locations(
    locale: Locale,
    data: &xiv_gen::Data,
    places: &[NpcPlacement],
) -> (Vec<NpcMap>, Vec<String>) {
    let mut maps = Vec::new();
    let mut off_map = Vec::new();
    for (map, group) in ultros_app::placements_by_map(places) {
        let mut pins = Vec::new();
        let mut labels = Vec::new();
        for place in group {
            let label = super::sources::location_in(locale, data, &place);
            if let Some(pin) = super::sources::pin(data, &place) {
                pins.push(pin);
                labels.push(label);
            } else {
                off_map.push(label);
            }
        }
        if !pins.is_empty() {
            maps.push(NpcMap {
                map,
                pins,
                area: labels.join(" / "),
            });
        }
    }
    (maps, off_map)
}

#[component]
pub(super) async fn npc_maps(
    cx: &Cx,
    locale: Locale,
    data: &'static xiv_gen::Data,
    places: &[NpcPlacement],
    name: &str,
) -> ::topcoat::Result<impl View> {
    let (maps, off_map) = grouped_locations(locale, data, places);
    Ok(view! {
        for group in &maps {
            <details class="tc-map">
                <summary>(&group.area)<span>(if locale == Locale::en { "Map" } else { td_string!(locale, npc_location_title) })</span></summary>
                map_view(locale:locale,group:group,name:name)
            </details>
        }
        for label in off_map {<p class="tc-dim">(label)</p>}
    })
}

#[component]
pub(super) async fn map_view(
    cx: &Cx,
    locale: Locale,
    group: &NpcMap,
    name: &str,
) -> ::topcoat::Result<impl View> {
    let area = &group.area;
    let alt = if locale == Locale::en {
        format!("Map showing {name} at {area}")
    } else {
        format!("{name} · {area}")
    };
    Ok(view! {
        <div class="tc-map-view">
            <figure data-zoom-in=(td_string!(locale, npc_map_zoom_in)) data-zoom-out=(td_string!(locale, npc_map_zoom_out))
                data-reset=(td_string!(locale, npc_map_reset))>
                <img src=(format!("/static/map/{}.webp",group.map.0)) width="1024" height="1024" alt=(alt) loading="lazy" decoding="async" draggable="false">
                for (x, y) in &group.pins {
                    <span class="tc-pin" aria-hidden="true" data-x=(format!("{x:.4}")) data-y=(format!("{y:.4}"))
                        style=(format!("left:{x:.4}%;top:{y:.4}%"))></span>
                }
            </figure>
        </div>
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::topcoat::view::ViewExt;
    use xiv_gen::ENpcResidentId;

    #[test]
    fn vendor_groups_keep_real_duplicate_map_placements_and_skip_invalid_coordinates() {
        let data = xiv_gen_db::data();
        let pair = &data.npc_placements[&ENpcResidentId(1005159)];
        let mut places = pair.clone();
        places.push(NpcPlacement {
            y: f32::INFINITY,
            ..pair[0]
        });
        let (groups, labels) = grouped_locations(Locale::ja, data, &places);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].pins.len(), 2);
        assert_ne!(groups[0].pins[0], groups[0].pins[1]);
        assert_eq!(labels.len(), 1);
        assert!(!labels[0].contains("Y:"));
    }

    #[tokio::test]
    async fn maps_keep_all_valid_pins_and_label_off_map_placements() {
        let data = xiv_gen_db::data();
        let first = data.npc_placements[&ENpcResidentId(1000216)][0];
        let second = NpcPlacement { x: 5., ..first };
        let off_map = NpcPlacement { x: -3., ..first };
        let other = data.npc_placements[&ENpcResidentId(1000101)][0];
        let places = [first, other, off_map, second];
        let cx = &Cx::new();
        let html = view! {
            npc_maps(locale:Locale::en,data:data,places:places.as_slice(),name:"Vendor")
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert_eq!(html.matches("<figure").count(), 2);
        assert_eq!(html.matches("/static/map/3.webp").count(), 1);
        assert_eq!(html.matches(r#"class="tc-pin""#).count(), 3);
        assert!(html.contains(r#"<p class="tc-dim">Old Gridania"#));
        assert!(!html.contains("-3."));
        for place in [first, second, other] {
            let (x, y) = super::super::sources::pin(data, &place).unwrap();
            assert!(html.contains(&format!("left:{x:.4}%;top:{y:.4}%")));
        }
    }
}

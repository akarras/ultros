//! A native map with a fixed-size pin. Panning and zooming load on first open.
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_app::i18n::Locale;

#[component]
pub(super) async fn map_view(
    cx: &Cx,
    locale: Locale,
    data: &'static xiv_gen::Data,
    place: &xiv_gen::NpcPlacement,
    coords: (f32, f32),
    name: &str,
) -> ::topcoat::Result<impl View> {
    let (x, y) = coords;
    let area = super::sources::location_in(locale, data, place);
    let alt = if locale == Locale::en {
        format!("Map showing {name} at {area}")
    } else {
        format!("{name} · {area}")
    };
    Ok(view! {
        <div class="tc-map-view">
            <figure data-x=(format!("{x:.4}")) data-y=(format!("{y:.4}"))>
                <img src=(format!("/static/map/{}.webp",place.map.0)) width="1024" height="1024" alt=(alt) loading="lazy" decoding="async" draggable="false">
                <span class="tc-pin" aria-hidden="true" style=(format!("left:{x:.4}%;top:{y:.4}%"))></span>
            </figure>
        </div>
    })
}

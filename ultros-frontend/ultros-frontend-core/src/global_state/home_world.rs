use cookie::{Cookie, SameSite, time::Duration};
use leptos::{
    prelude::*,
    reactive::wrappers::write::{IntoSignalSetter, SignalSetter},
};
use ultros_api_types::{
    world::World,
    world_helper::{AnyResult, AnySelector, OwnedResult},
};

use super::{
    cookies::{Cookies, get_now},
    use_world_helper,
};

const HOMEWORLD_COOKIE_NAME: &str = "HOME_WORLD";
const DEFAULT_PRICE_ZONE: &str = "PRICE_ZONE";

/// Maps a UI locale to the FFXIV region (by name) that locale's players are most
/// likely to care about. Used to reorder region/world pickers so the relevant
/// region appears first. Returns `None` if there's no strong region preference
/// for that locale (e.g. English — falls back to the existing region order).
pub fn locale_preferred_region(locale: crate::i18n::Locale) -> Option<&'static str> {
    use crate::i18n::Locale;
    match locale {
        Locale::ja => Some("Japan"),
        Locale::de | Locale::fr => Some("Europe"),
        Locale::cn => Some("中国"),
        Locale::ko => Some("한국"),
        // English and Traditional Chinese have no single canonical region; leave
        // the original order alone.
        Locale::en | Locale::tc => None,
    }
}

/// The region `/item/ID` and `/recipe/ID` show somebody who has not picked one.
///
/// Search engines keep one address per page, so everybody who asks for it in the
/// same language has to see the same place. Following the visitor's connection
/// instead ([`GuessedRegion`]) put seven different pages behind one address.
pub fn language_region(locale: crate::i18n::Locale) -> &'static str {
    use crate::i18n::Locale;
    match locale {
        Locale::en => "North-America",
        Locale::tc => "繁中服",
        Locale::ja | Locale::de | Locale::fr | Locale::cn | Locale::ko => {
            locale_preferred_region(locale).unwrap_or("North-America")
        }
    }
}

#[derive(Clone)]
pub struct GuessedRegion(pub String);

/// `Some(region)` while the visitor has picked neither a price zone nor a home
/// world: the region `/item/ID` then shows them, see [`language_region`].
/// Provided once at the app root, because every item link on the site reads it.
#[derive(Clone, Copy)]
pub struct UnpickedRegion(pub Memo<Option<&'static str>>);

pub fn provide_unpicked_region() {
    let i18n = crate::i18n::use_i18n();
    let cookies = use_context::<Cookies>().unwrap();
    let (zone, _) = cookies.get_cookie(DEFAULT_PRICE_ZONE);
    let (home, _) = cookies.get_cookie(HOMEWORLD_COOKIE_NAME);
    provide_context(UnpickedRegion(Memo::new(move |_| {
        (zone.get().is_none() && home.get().is_none()).then(|| language_region(i18n.get_locale()))
    })));
}

/// Builds item links: `/item/ID` where that page already shows `zone` to this
/// visitor, `/item/zone/ID` everywhere else. Visitors who picked a zone keep the
/// zone in their links, so what they copy from the address bar is what they see.
pub fn use_item_link() -> impl Fn(&str, i32) -> String + Copy + Send + Sync + 'static {
    let unpicked = use_context::<UnpickedRegion>();
    move |zone, item_id| {
        // `try_get`: links render inside streamed fragments that can outlive the
        // app root's owner (see `create_slice_non_copy`).
        let plain = unpicked.and_then(|unpicked| unpicked.0.try_get().flatten());
        item_link(zone, item_id, plain)
    }
}

fn item_link(zone: &str, item_id: i32, plain_region: Option<&str>) -> String {
    if plain_region == Some(zone) {
        format!("/item/{item_id}")
    } else {
        format!("/item/{zone}/{item_id}")
    }
}

/// What a page falls back to instead of [`GuessedRegion`].
#[derive(Clone, Copy)]
struct PageRegion(Memo<String>);

/// Make [`get_price_zone`] below this page ignore where the visitor connects
/// from. Without a saved zone, prices come from the region of their home world,
/// or else from the region of the page's language.
pub fn provide_page_region() {
    let i18n = crate::i18n::use_i18n();
    let (home, _) = use_home_world();
    let worlds = use_world_helper().ok();
    provide_context(PageRegion(Memo::new(move |_| {
        home.with(|home| {
            let home = AnyResult::from(home.as_ref()?);
            Some(worlds.as_ref()?.get_region(home).name.clone())
        })
        .unwrap_or_else(|| language_region(i18n.get_locale()).to_string())
    })));
}

pub fn use_home_world() -> (Signal<Option<World>>, SignalSetter<Option<World>>) {
    let cookies = use_context::<Cookies>().unwrap();
    let (cookie, set_cookie) = cookies.get_cookie(HOMEWORLD_COOKIE_NAME);
    // `None` when the world list never loaded. The `and_then` below and the `is_some()`
    // guard in `set_world` were already written for that case; the `.unwrap()`s made it
    // unreachable and turned a failed `/api/v1/world_data` fetch into a hard panic instead.
    let world_1 = use_world_helper().ok();
    let world_2 = world_1.clone();
    let world = Memo::new(move |_| {
        let cookie = cookie();
        world_1.as_ref().and_then(|w| {
            cookie.and_then(|cookie| {
                w.lookup_world_by_name(cookie.value())
                    .and_then(|w| w.as_world().map(|w| w.to_owned()))
            })
        })
    });
    let set_world = move |world: Option<World>| {
        // only set the world cookie once the worlds are populated
        if world_2.is_some() {
            let world = world.map(|w| {
                let mut cookie = Cookie::new(HOMEWORLD_COOKIE_NAME, w.name);
                cookie.set_same_site(SameSite::Lax);
                cookie.set_secure(Some(true));
                cookie.set_path("/");
                cookie.set_expires(get_now() + Duration::days(365));
                cookie
            });
            set_cookie(world);
        }
    };
    (world.into(), set_world.into_signal_setter())
}

pub fn result_to_selector_read(
    selector: Signal<Option<OwnedResult>>,
) -> Signal<Option<AnySelector>> {
    let signal = Memo::new(move |_| selector().map(|w| w.into()));
    signal.into()
}

pub fn selector_to_setter_signal(
    setter: SignalSetter<Option<OwnedResult>>,
) -> SignalSetter<Option<AnySelector>> {
    let signal = move |signal: Option<AnySelector>| {
        let world_data = use_world_helper().ok();
        if let Some(worlds) = signal.and_then(|signal| {
            world_data.and_then(|worlds| worlds.lookup_selector(signal).map(OwnedResult::from))
        }) {
            setter(Some(worlds))
        }
    };
    signal.into_signal_setter()
}

pub fn get_price_zone() -> (
    Signal<Option<OwnedResult>>,
    SignalSetter<Option<OwnedResult>>,
) {
    let cookies = use_context::<Cookies>().unwrap();
    let (cookie, set_cookie) = cookies.get_cookie(DEFAULT_PRICE_ZONE);
    let worlds = use_world_helper().ok();
    let page_region = use_context::<PageRegion>().map(|r| r.0);
    let guessed_region = use_context::<GuessedRegion>().map(|r| r.0);
    let world = Memo::new(move |_| {
        worlds.clone().and_then(|w| {
            cookie()
                .map(|cookie| cookie.value().to_string())
                .or_else(|| page_region.map(|region| region.get()))
                .or_else(|| guessed_region.clone())
                .and_then(move |cookie| w.lookup_world_by_name(&cookie).map(|w| w.into()))
        })
    });

    let set_world = move |world: Option<OwnedResult>| {
        // only set the world cookie once the worlds are populated
        if use_world_helper().is_ok() {
            let world = world.map(|w| {
                let mut cookie = Cookie::new(DEFAULT_PRICE_ZONE, w.get_name().to_string());
                cookie.set_same_site(SameSite::Strict);
                cookie.set_secure(Some(true));
                cookie.set_path("/");
                cookie.set_expires(get_now() + Duration::days(365));
                cookie
            });
            set_cookie(world);
        }
    };
    (world.into(), set_world.into_signal_setter())
}

/// [`get_price_zone`] by name, for the requests and links that need one.
pub fn use_price_zone_name() -> Signal<String> {
    let (zone, _) = get_price_zone();
    Memo::new(move |_| {
        zone.with(|zone| {
            zone.as_ref()
                .map_or("North-America", |zone| zone.get_name())
                .to_string()
        })
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_one_region_for_plain_pages() {
        use crate::i18n::Locale;
        for (locale, region) in [
            (Locale::en, "North-America"),
            (Locale::ja, "Japan"),
            (Locale::de, "Europe"),
            (Locale::fr, "Europe"),
            (Locale::cn, "中国"),
            (Locale::ko, "한국"),
            (Locale::tc, "繁中服"),
        ] {
            assert_eq!(language_region(locale), region, "{locale:?}");
        }
    }

    #[test]
    fn item_links_name_a_zone_only_when_the_plain_page_would_differ() {
        assert_eq!(
            item_link("North-America", 5057, Some("North-America")),
            "/item/5057"
        );
        assert_eq!(
            item_link("Europe", 5057, Some("North-America")),
            "/item/Europe/5057"
        );
        // Picked a zone: keep it in the address.
        assert_eq!(
            item_link("North-America", 5057, None),
            "/item/North-America/5057"
        );
    }

    #[test]
    fn test_locale_preferred_region_mappings() {
        assert_eq!(
            locale_preferred_region(crate::i18n::Locale::ja),
            Some("Japan")
        );
        assert_eq!(
            locale_preferred_region(crate::i18n::Locale::de),
            Some("Europe")
        );
        assert_eq!(
            locale_preferred_region(crate::i18n::Locale::fr),
            Some("Europe")
        );
        assert_eq!(
            locale_preferred_region(crate::i18n::Locale::cn),
            Some("中国")
        );
        assert_eq!(
            locale_preferred_region(crate::i18n::Locale::ko),
            Some("한국")
        );
        assert_eq!(locale_preferred_region(crate::i18n::Locale::en), None);
        assert_eq!(locale_preferred_region(crate::i18n::Locale::tc), None);
    }
}

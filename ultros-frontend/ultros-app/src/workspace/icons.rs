//! Cache the navigation and footer artwork across server-rendered pages.
//! Everything in the sprite is trusted, compile-time icondata. Keep names
//! stable so a browser can fetch it from either replica during a rollout.
use icondata_core::Icon;
use std::{fmt::Write, sync::LazyLock};

macro_rules! icons {
    ($($icon:ident),+ $(,)?) => {
        const SYMBOLS: &[(&str, Icon, &str)] = &[$((
            stringify!($icon),
            icondata::$icon,
            concat!("/static/workspace-icons.svg?v=", env!("GIT_HASH"), "#", stringify!($icon)),
        )),+];
    }
}

icons!(
    MdiJellyfish,
    BiChevronLeftSolid,
    AiMenuOutlined,
    AiSearchOutlined,
    AiHomeFilled,
    FaCompassSolid,
    FaArrowRightSolid,
    FaMoneyBillTrendUpSolid,
    FaShopSolid,
    FaCashRegisterSolid,
    FaHammerSolid,
    MdiSubmarine,
    FaScrollSolid,
    FaChartLineSolid,
    FaCoinsSolid,
    FaBriefcaseSolid,
    BsArrowLeftRight,
    BsArrowLeftCircle,
    AiOrderedListOutlined,
    BiGroupSolid,
    FaUserTieSolid,
    BsController,
    BsDiscord,
    BsBook,
    BsMegaphone,
    BsBell,
    BsPerson,
    BsGear,
    IoLogoGithub,
    BsCodeSlash,
    BsInfoCircle,
    FaSpaghettiMonsterFlyingSolid,
);

pub(crate) fn reference(icon: Icon) -> Option<&'static str> {
    // icondata exports constants, not guaranteed unique pointers. The viewBox,
    // color and stroke remain on the outer SVG, so only compare its contents.
    SYMBOLS
        .iter()
        .find(|(_, symbol, _)| symbol.data == icon.data)
        .map(|(_, _, href)| *href)
}

pub fn sheet() -> &'static str {
    static SPRITE: LazyLock<String> = LazyLock::new(|| {
        let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><defs>"#);
        for (name, icon, _) in SYMBOLS {
            write!(svg, r#"<g id="{name}">{}</g>"#, icon.data).unwrap();
        }
        svg.push_str("</defs></svg>");
        svg
    });
    &SPRITE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_reference_has_one_definition() {
        for (_, icon, _) in SYMBOLS {
            let (_, id) = reference(icon).unwrap().split_once('#').unwrap();
            assert_eq!(sheet().matches(&format!(r#"<g id="{id}">"#)).count(), 1);
        }
    }
}

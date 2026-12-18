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

/// Render a shell sprite `<svg>` directly without allocating a Leptos view.
pub fn svg(name: &str, width: Option<&str>, height: Option<&str>, class: Option<&str>) -> String {
    let Some((_, icon, href)) = SYMBOLS.iter().find(|(id, _, _)| *id == name) else {
        return String::new();
    };
    let mut out = String::with_capacity(192);
    out.push_str("<svg");
    if let Some(style) = icon.style {
        let _ = write!(out, r#" style="{style}""#);
    }
    if let Some(class) = class {
        let _ = write!(out, r#" class="{class}""#);
    }
    if let Some(x) = icon.x {
        let _ = write!(out, r#" x="{x}""#);
    }
    if let Some(y) = icon.y {
        let _ = write!(out, r#" y="{y}""#);
    }
    let _ = write!(
        out,
        r#" width="{}" height="{}""#,
        width.unwrap_or("1em"),
        height.unwrap_or("1em")
    );
    if let Some(view_box) = icon.view_box {
        let _ = write!(out, r#" viewBox="{view_box}""#);
    }
    if let Some(cap) = icon.stroke_linecap {
        let _ = write!(out, r#" stroke-linecap="{cap}""#);
    }
    if let Some(join) = icon.stroke_linejoin {
        let _ = write!(out, r#" stroke-linejoin="{join}""#);
    }
    if let Some(sw) = icon.stroke_width {
        let _ = write!(out, r#" stroke-width="{sw}""#);
    }
    if let Some(stroke) = icon.stroke {
        let _ = write!(out, r#" stroke="{stroke}""#);
    }
    let fill = icon.fill.unwrap_or("currentColor");
    let _ = write!(
        out,
        r#" fill="{fill}" role="graphics-symbol" aria-hidden="true"><use href="{href}"></use></svg>"#
    );
    out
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

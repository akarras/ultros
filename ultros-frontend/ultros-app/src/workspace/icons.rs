//! Cache the navigation and footer artwork across server-rendered pages.
//! Everything in the sprite is trusted, compile-time icondata. Keep names
//! stable so a browser can fetch it from either replica during a rollout.
use icondata_core::Icon;
use std::{
    fmt::{self, Write},
    sync::LazyLock,
};

macro_rules! icons {
    ($($icon:ident),+ $(,)?) => {
        const SYMBOLS: &[(&str, Icon, &str)] = &[$((
            stringify!($icon),
            icondata::$icon,
            concat!("/static/workspace-icons.svg?v=", env!("GIT_HASH"), "#", stringify!($icon)),
        )),+];

        #[repr(usize)]
        #[allow(clippy::enum_variant_names)]
        enum SymbolId {
            $($icon),+
        }

        fn symbol_index(name: &str) -> Option<usize> {
            match name {
                $(stringify!($icon) => Some(SymbolId::$icon as usize),)+
                _ => None,
            }
        }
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
        let capacity: usize = SYMBOLS
            .iter()
            .map(|(name, icon, _)| name.len() + icon.data.len() + 16)
            .sum::<usize>()
            + 64;
        let mut svg = String::with_capacity(capacity);
        svg.push_str(r#"<svg xmlns="http://www.w3.org/2000/svg"><defs>"#);
        for (name, icon, _) in SYMBOLS {
            write!(svg, r#"<g id="{name}">{}</g>"#, icon.data).unwrap();
        }
        svg.push_str("</defs></svg>");
        svg
    });
    &SPRITE
}

#[derive(Debug)]
struct PreRendered {
    /// Complete `<svg ... width="1em" height="1em" ...><use href="..."></use></svg>`
    /// for the common default size without a class.
    default_svg: String,
    /// `<svg` plus any icon-intrinsic ` style="..."`.
    before_class: String,
    /// Any icon-intrinsic ` x="..."` and ` y="..."`.
    before_size: String,
    /// Everything after ` width="..." height="..."`, including `viewBox`,
    /// stroke attributes, `fill`, accessibility attributes and `<use>`.
    after_size: String,
}

fn pre_rendered() -> &'static [PreRendered] {
    static PARTS: LazyLock<Vec<PreRendered>> = LazyLock::new(|| {
        SYMBOLS
            .iter()
            .map(|&(_, icon, href)| {
                let mut before_class = String::from("<svg");
                if let Some(style) = icon.style {
                    let _ = write!(before_class, r#" style="{style}""#);
                }
                let mut before_size = String::new();
                if let Some(x) = icon.x {
                    let _ = write!(before_size, r#" x="{x}""#);
                }
                if let Some(y) = icon.y {
                    let _ = write!(before_size, r#" y="{y}""#);
                }
                let mut after_size = String::with_capacity(160);
                if let Some(view_box) = icon.view_box {
                    let _ = write!(after_size, r#" viewBox="{view_box}""#);
                }
                if let Some(cap) = icon.stroke_linecap {
                    let _ = write!(after_size, r#" stroke-linecap="{cap}""#);
                }
                if let Some(join) = icon.stroke_linejoin {
                    let _ = write!(after_size, r#" stroke-linejoin="{join}""#);
                }
                if let Some(sw) = icon.stroke_width {
                    let _ = write!(after_size, r#" stroke-width="{sw}""#);
                }
                if let Some(stroke) = icon.stroke {
                    let _ = write!(after_size, r#" stroke="{stroke}""#);
                }
                let fill = icon.fill.unwrap_or("currentColor");
                let _ = write!(
                    after_size,
                    r#" fill="{fill}" role="graphics-symbol" aria-hidden="true"><use href="{href}"></use></svg>"#
                );
                let mut default_svg = String::with_capacity(
                    before_class.len() + before_size.len() + 24 + after_size.len(),
                );
                default_svg.push_str(&before_class);
                default_svg.push_str(&before_size);
                default_svg.push_str(r#" width="1em" height="1em""#);
                default_svg.push_str(&after_size);
                PreRendered {
                    default_svg,
                    before_class,
                    before_size,
                    after_size,
                }
            })
            .collect()
    });
    &PARTS
}

/// Zero-allocation [`fmt::Display`] handle for a shell sprite `<svg>`.
///
/// Formatting into an existing HTML buffer (e.g. `write!(out, "{}", icons::svg(...))`)
/// streams static slices directly without allocating a per-icon `String`.
#[derive(Clone, Copy, Debug)]
pub struct Svg<'a> {
    entry: Option<&'static PreRendered>,
    width: Option<&'a str>,
    height: Option<&'a str>,
    class: Option<&'a str>,
}

impl Svg<'_> {
    /// Returns `true` when the requested icon name is not in the sprite sheet.
    pub fn is_empty(&self) -> bool {
        self.entry.is_none()
    }

    /// Write the `<svg>` markup directly into `out` without allocating.
    pub fn write_to(&self, out: &mut (impl Write + ?Sized)) -> fmt::Result {
        let Some(entry) = self.entry else {
            return Ok(());
        };
        if matches!(self.width, None | Some("1em"))
            && matches!(self.height, None | Some("1em"))
            && self.class.is_none()
        {
            return out.write_str(&entry.default_svg);
        }
        out.write_str(&entry.before_class)?;
        if let Some(class) = self.class {
            out.write_str(r#" class=""#)?;
            out.write_str(class)?;
            out.write_str("\"")?;
        }
        out.write_str(&entry.before_size)?;
        out.write_str(r#" width=""#)?;
        out.write_str(self.width.unwrap_or("1em"))?;
        out.write_str(r#"" height=""#)?;
        out.write_str(self.height.unwrap_or("1em"))?;
        out.write_str("\"")?;
        out.write_str(&entry.after_size)
    }
}

impl fmt::Display for Svg<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_to(f)
    }
}

/// Return a zero-allocation shell sprite `<svg>` handle without allocating a
/// Leptos view or intermediate `String`.
pub fn svg<'a>(
    name: &str,
    width: Option<&'a str>,
    height: Option<&'a str>,
    class: Option<&'a str>,
) -> Svg<'a> {
    let entry = symbol_index(name).map(|idx| &pre_rendered()[idx]);
    Svg {
        entry,
        width,
        height,
        class,
    }
}

/// Write a shell sprite `<svg>` directly into `out` without heap allocation.
pub fn write_svg(
    out: &mut (impl Write + ?Sized),
    name: &str,
    width: Option<&str>,
    height: Option<&str>,
    class: Option<&str>,
) -> fmt::Result {
    svg(name, width, height, class).write_to(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_svg(
        name: &str,
        width: Option<&str>,
        height: Option<&str>,
        class: Option<&str>,
    ) -> String {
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

    #[test]
    fn every_shell_reference_has_one_definition() {
        for (_, icon, _) in SYMBOLS {
            let (_, id) = reference(icon).unwrap().split_once('#').unwrap();
            assert_eq!(sheet().matches(&format!(r#"<g id="{id}">"#)).count(), 1);
        }
    }

    #[test]
    fn zero_alloc_svg_matches_reference_output_for_all_symbols_and_options() {
        let mut buf = String::with_capacity(512);
        let initial_cap = buf.capacity();
        for &(name, _, _) in SYMBOLS {
            for (width, height, class) in [
                (None, None, None),
                (Some("1em"), Some("1em"), None),
                (Some("1.4em"), Some("1.4em"), None),
                (Some("1.2em"), Some("1.2em"), Some("inline mr-1")),
                (None, Some("2em"), Some("custom")),
            ] {
                let expected = reference_svg(name, width, height, class);
                let handle = svg(name, width, height, class);
                assert!(!handle.is_empty());
                assert_eq!(handle.to_string(), expected, "{name}");

                buf.clear();
                write_svg(&mut buf, name, width, height, class).unwrap();
                assert_eq!(buf, expected, "write_svg {name}");
                assert_eq!(buf.capacity(), initial_cap);
            }
        }

        let missing = svg("DoesNotExist", Some("1em"), Some("1em"), Some("x"));
        assert!(missing.is_empty());
        assert_eq!(missing.to_string(), "");
        buf.clear();
        write_svg(&mut buf, "DoesNotExist", None, None, None).unwrap();
        assert!(buf.is_empty());
    }
}

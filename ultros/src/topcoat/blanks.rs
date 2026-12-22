//! What a page shows before it has anything of its own: why it is empty and
//! the one step that fills it.
use super::shell::write_escaped;
use ::topcoat::view::Unescaped;
use std::fmt::Write as _;
use ultros_app::workspace::icons;

/// Plain text goes in and is escaped here, so this can sit inside `markup!`,
/// which cannot hold a component.
pub(super) fn blank(
    icon: &str,
    title: &str,
    detail: &str,
    href: &str,
    action: &str,
) -> Unescaped<String> {
    Unescaped::new_unchecked(render(icon, title, detail, href, action))
}

fn render(icon: &str, title: &str, detail: &str, href: &str, action: &str) -> String {
    let mut html = String::with_capacity(640);
    let _ = write!(
        html,
        r#"<div class="tc-blank"><span aria-hidden="true">{}</span><h2>"#,
        icons::svg(icon, None, None, None)
    );
    write_escaped(&mut html, title);
    html.push_str("</h2><p>");
    write_escaped(&mut html, detail);
    html.push_str(r#"</p><a class="tc-button" href=""#);
    write_escaped(&mut html, href);
    html.push_str(r#"">"#);
    write_escaped(&mut html, action);
    html.push_str("</a></div>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped() {
        let html = render("BsPerson", "<b>", "a & b", "/login?next=/a&b=\"", "Go");
        assert!(html.contains("&lt;b&gt;"));
        assert!(html.contains("a &amp; b"));
        assert!(html.contains(r#"href="/login?next=/a&amp;b=&quot;""#));
    }
}

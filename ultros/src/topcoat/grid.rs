//! The parts every ranking table shares: the nine analyzers, Item Explorer and
//! Currency Exchange.
//!
//! [`headings`] prints the first row, so sorting, the column menu and saved
//! widths work the same way in all of them. An analyzer's browser holds the
//! whole ranking and rearranges it without a request. Item Explorer and
//! Currency Exchange print forty rows on the server, so their table is a shard
//! that [`stream`] puts on the page. A new column list renders that table again
//! and leaves the filters, the picker and the scroll position alone.
use super::*;
use ::topcoat::{
    Result,
    context::{Cx, try_context},
    router::request,
    runtime::{Event, Signal, expr, shard, signal},
    view::{HoistView, Unescaped, View, ViewExt, component, view},
};
use fields::Column;
use futures::future::{BoxFuture, Shared};
use ultros_app::i18n::Locale;

/// Names the signals of one page's table. The page and each later answer
/// arrive as separate HTML and have to declare the same ones.
#[derive(Clone)]
pub(super) struct Live {
    id: String,
    /// The browser has the page already and only wants the table.
    redraw: bool,
}

impl Live {
    /// Topcoat keeps the value of a signal that two pages both declare. Each
    /// page names its own, or it would open with the last page's columns.
    pub(super) fn new(site: &Site<'_>) -> Self {
        match &site.redraw {
            Some(id) => Self {
                id: id.clone(),
                redraw: true,
            },
            None => Self {
                id: uuid::Uuid::new_v4().simple().to_string(),
                redraw: false,
            },
        }
    }

    fn cx(&self) -> Cx {
        Cx::new().keyed(self.id.as_str())
    }

    /// The keys on show as `,price,hq,`. The commas let a browser expression,
    /// which cannot split text, look for one whole key.
    fn shown<'k>(&self, keys: impl Iterator<Item = &'k str>) -> Signal<String> {
        signal(&self.cx(), || {
            keys.fold(String::from(","), |mut all, key| {
                all.push_str(key);
                all.push(',');
                all
            })
        })
    }

    /// The address the table shows. Empty until the browser asks for another.
    fn address(&self) -> Signal<String> {
        signal(&self.cx(), String::new)
    }
}

/// One heading of a ranking table.
pub(super) struct Heading {
    pub key: &'static str,
    pub label: &'static str,
    /// Where the label leads. A chart has no order to sort by.
    pub link: Option<String>,
    /// Whether the table ascends, if this is the column it is sorted by.
    pub ascending: Option<bool>,
    pub title: Option<String>,
}

impl Heading {
    /// A column of a table whose charts cover only the page on screen.
    pub(super) fn paged(
        locale: Locale,
        (key, label): Column,
        link: impl FnOnce() -> String,
        ascending: Option<bool>,
    ) -> Self {
        let chart = traces::is_chart(key);
        let title = if locale == Locale::en {
            "Charts use only the current page"
        } else {
            label
        };
        Self {
            key,
            label,
            link: (!chart).then(link),
            ascending,
            title: chart.then(|| title.to_owned()),
        }
    }
}

/// The heading row. The item comes first and always stays.
///
/// With a [`Live`] table a heading leaves as soon as the browser drops its key,
/// and the cells below follow it.
#[component]
pub(super) async fn headings(
    cx: &Cx,
    columns: Vec<Heading>,
    widths: &BTreeMap<String, f64>,
    live: Option<&Live>,
    details: Option<&'static str>,
) -> Result<impl View> {
    let shown = live.map(|live| live.shown(columns.iter().skip(1).map(|column| column.key)));
    let cells = shown.is_some().then(|| {
        let mut css = String::from("<style>");
        for n in 2..=columns.len() {
            css.push_str(&format!(
                "#tc-table-page:has(th:nth-child({n})[hidden]) tr>:nth-child({n}){{display:none!important}}"
            ));
        }
        css.push_str("</style>");
        Unescaped::new_unchecked(css)
    });
    let columns = columns
        .into_iter()
        .enumerate()
        .map(|(index, column)| {
            let key = format!(",{},", column.key);
            let key = key.as_str();
            let hidden = match &shown {
                Some(shown) if index > 0 => expr!(!shown.get().contains(key)),
                _ => expr!(false),
            };
            let width = widths
                .get(column.key)
                .map(|px| format!("min-width:{px:.0}px"));
            (index, column, hidden, width)
        })
        .collect::<Vec<_>>();
    Ok(view! {
        <thead role="rowgroup"><tr role="row">
            for (index, column, hidden, width) in columns {
                <th scope="col" role="columnheader" data-width-key=(column.key) data-rank-label=(column.label)
                    style=(width) aria-sort=(column.ascending.map(|up| if up {"ascending"} else {"descending"}))
                    draggable=((index > 0).then_some("true")) tabindex=(column.link.is_none().then_some("0"))
                    :hidden=$(hidden)>
                    if let Some(href) = column.link {
                        <a class=(column.ascending.is_none().then_some("tc-rank")) (intent(cx, href)) title=(column.title)>(column.label)</a>
                    } else {
                        <span title=(column.title)>(column.label)</span>
                    }
                </th>
            }
            if let Some(details) = details { <th scope="col" role="columnheader">(details)</th> }
        </tr></thead>
        (cells)
    })
}

/// A table that is already printed, for the shard's first render.
struct Drawn(String);

/// Finish `table` with the page. Its address and columns are signals, so the
/// browser can ask for the same table with other columns.
pub(super) fn stream(
    live: Live,
    columns: Vec<Column>,
    table: impl Future<Output = String> + Send + 'static,
) -> Shared<BoxFuture<'static, String>> {
    async move {
        let html = table.await;
        if live.redraw {
            return html;
        }
        let cx = &Cx::new().with(Drawn(html));
        let page = view! { host(live: live, columns: columns) }.single().await;
        page.map(|page| page.render(cx)).unwrap_or_default()
    }
    .boxed()
    .shared()
}

#[component]
async fn host(cx: &Cx, live: Live, columns: Vec<Column>) -> Result<impl View> {
    let shown = live.shown(columns.iter().map(|&(key, _)| key));
    let address = live.address();
    Ok(HoistView::new(view! {
        <div id="tc-grid" @shown=$(|e: Event| shown.set(e.data)) @address=$(|e: Event| address.set(e.data))>
            live_table(id: live.id.clone(), address: $(address.get()))
        </div>
    }))
}

/// The table for one address, as its own page would show it. `data-drawn`
/// tells the browser which request the rows answer.
#[shard("/market-beta/table")]
pub(super) async fn live_table(cx: &Cx, id: String, address: String) -> Result<impl View> {
    let html = if address.is_empty() {
        try_context::<Drawn>(cx).map(|drawn| drawn.0.clone())
    } else {
        Box::pin(draw(cx, id, &address)).await
    };
    Ok(view! {
        <div data-drawn=(address)>(Unescaped::new_unchecked(html.unwrap_or_default()))</div>
    })
}

/// Reads the address as a visit would, with this reader's cookies. Anything
/// else is refused here, and the browser opens the address instead.
async fn draw(cx: &Cx, id: String, address: &str) -> Option<String> {
    let uri = updates::address(address)?;
    let site = Site {
        redraw: Some(id),
        ..updates::site(cx, &uri, request::headers(cx))
    };
    let path = uri.path().trim_matches('/').split('/').collect::<Vec<_>>();
    let page = match path.as_slice() {
        ["items"] => explorer::browse(&site, None, &site.zone).await,
        ["items", "category", category] => {
            explorer::browse(&site, Some(category), &site.zone).await
        }
        ["items", "jobset", job] => catalog::gear(&site, site.user, job, None, &site.zone).await,
        ["currency-exchange", currency] => exchange::render(&site, currency).await,
        _ => None,
    };
    Some(page?.deferred?.await)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns() -> Vec<Heading> {
        let heading = |key, label, link: Option<&str>, ascending| Heading {
            key,
            label,
            link: link.map(str::to_owned),
            ascending,
            title: None,
        };
        vec![
            heading("item", "Item", Some("?sort=name"), None),
            heading("price", "NQ", Some("?sort=price&dir=asc"), Some(false)),
            heading("market-trend-7", "Sales trend", None, None),
        ]
    }

    async fn printed(live: Option<&Live>, details: Option<&'static str>) -> String {
        let cx = &Cx::new();
        let widths = &BTreeMap::from([("price".to_owned(), 120.0)]);
        view! { <table>headings(columns: columns(), widths: widths, live: live, details: details)</table> }
            .single()
            .await
            .unwrap()
            .render(cx)
    }

    fn live(id: &str) -> Live {
        Live {
            id: id.to_owned(),
            redraw: false,
        }
    }

    /// The ID in the declaration of the signal that holds the keys on show.
    fn signal_id(html: &str) -> &str {
        let start = html.find("::topcoat::signal(").expect("a signal");
        let end = start + html[start..].find("-->").unwrap();
        html[start..end]
            .split(|c: char| !c.is_ascii_hexdigit())
            .find(|part| part.len() == 32)
            .expect("a signal ID")
    }

    #[tokio::test]
    async fn headings_sort_size_and_move_the_same_way_in_every_table() {
        let html = printed(None, Some("Details")).await;
        assert_eq!(html.matches("aria-sort").count(), 1);
        assert!(html.contains("aria-sort=\"descending\""));
        assert!(html.contains("min-width:120px"));
        assert!(html.contains("?sort=price&amp;dir=asc"));
        // The item stays in place, and a chart has nothing to sort.
        assert_eq!(html.matches("draggable=\"true\"").count(), 2);
        assert_eq!(html.matches("<a ").count(), 2);
        assert_eq!(html.matches("tabindex=\"0\"").count(), 1);
        assert_eq!(html.matches("tc-rank").count(), 1);
        assert!(html.contains(">Details</th>"));
        // The board rearranges these itself.
        assert!(!html.contains("::topcoat::signal"));
        assert!(!html.contains("<style>"));
        assert!(!html.contains("data-topcoat-bind"));
    }

    #[tokio::test]
    async fn a_live_heading_follows_its_key_and_takes_its_cells_along() {
        let table = live("a");
        let html = printed(Some(&table), None).await;
        assert_eq!(html.matches("data-topcoat-bind:hidden").count(), 2);
        assert!(!html.contains(" hidden"), "every column starts on show");
        assert!(html.contains(",price,market-trend-7,"));
        for n in [2, 3] {
            assert!(html.contains(&format!("tr>:nth-child({n})")));
        }
        assert!(!html.contains(":nth-child(1)") && !html.contains(":nth-child(4)"));
        // A later answer names the same signal. Another page does not.
        let again = printed(Some(&table), None).await;
        assert_eq!(signal_id(&html), signal_id(&again));
        let other = printed(Some(&live("b")), None).await;
        assert_ne!(signal_id(&html), signal_id(&other));
    }

    #[tokio::test]
    async fn the_page_and_its_table_share_the_keys_on_show() {
        let table = live("a");
        let rows = printed(Some(&table), None).await;
        let id = signal_id(&rows).to_owned();
        let page = stream(
            table,
            vec![("price", "NQ"), ("market-trend-7", "Sales trend")],
            std::future::ready(rows.clone()),
        )
        .await;
        assert!(page.contains(&rows), "the finished table is on the page");
        assert!(page.contains("id=\"tc-grid\""));
        assert!(page.contains("::topcoat::shard::start("));
        assert!(page.contains("/market-beta/table"));
        let before = &page[..page.find("id=\"tc-grid\"").unwrap()];
        assert!(before.contains(&id), "the page declares the same signal");
    }

    #[tokio::test]
    async fn a_redraw_is_only_the_table() {
        let table = Live {
            id: "a".to_owned(),
            redraw: true,
        };
        let html = stream(table, Vec::new(), std::future::ready("<table>".to_owned())).await;
        assert_eq!(html, "<table>");
    }
}

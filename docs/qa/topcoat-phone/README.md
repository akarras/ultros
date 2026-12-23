# Topcoat on a phone

Flip Finder and retainer listings at 390 × 844. **Before** is the live site on 22 December 2026. The rest are a local server with an older copy of market data, so prices and match counts differ. The retainers belong to the made-up player from `/test/demo`. Ads are hidden.

![Flip Finder before, Flip Finder now, a tapped row with its details, and retainer listings](phone.webp)

| At 390px wide | Before | Now |
| --- | --- | --- |
| A Flip Finder row | 191px | 79px |
| Rows in the other analyzers | 149px, Trends 191px | 75–82px |
| A retainer listing | about 146px | 83px |
| Where Flip Finder results start | 505px | 353px |
| Layout shift on `/list` | 0.278 | 0 |

`integration/topcoat-phone-controls.cjs` opens the folded controls in the browser tests.

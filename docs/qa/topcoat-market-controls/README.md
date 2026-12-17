# Topcoat market controls

The screenshots use the same local market and a 390 × 844 Chromium viewport. Prices are simulated and ads are hidden. The first two screens compare the item page before and after the change. The last shows the world picker in FC Crafting.

| Earlier item page | Revised item page | Choosing a world |
| --- | --- | --- |
| ![Iron Ingot with one complete offer visible](item-before.png) | ![Iron Ingot with two offers and the lowest whole stack visible](item-after.png) | ![Gilgamesh selected under North America and Aether](world-picker.png) |

## What to try

1. In Labs, enable Topcoat. Set Gilgamesh as your home and open FC Crafting. Enter a name and a minimum profit. Open World. The picker starts at North America, Aether, Gilgamesh.
2. Choose Europe, Chaos and Moogle. Check that the other filters survive. Apply and use Back. Reopen the picker and search for an Aether world. On a touch screen, opening the picker should leave the keyboard closed.
3. On Iron Ingot, select HQ, open the market picker and choose All of Aether. Check that the heading stays in place, the market and prices update together, and Back restores Gilgamesh with HQ still selected.
4. Open Market defaults. Change a value, then close without saving. Reopen and check the original defaults. With a keyboard, Escape should dismiss the picker before the defaults dialog.
5. Disable JavaScript and reload. Verify that the grouped field can still submit. Turn scripting back on, use Classic view and return to the beta. Confirm that leaving Labs keeps account, theme and home world.

## Local release results

The [beta guide](../../architecture/topcoat-beta.md) covers the disposable market and browser commands. The [picker](../../../integration/topcoat-worlds.cjs) and [in-place navigation](../../../integration/topcoat-navigation.cjs) probes run with the beta suite.

- The 50 market controls checked across public and signed-in workflows retained their valid choices. The picker also passed browsing, searching and keyboard checks in emulated WebKit and Firefox viewports.
- In a five-action item comparison, Sales, HQ, Worlds, return to Gilgamesh and sorting by total opened five new documents on the previous build and zero on the revised build. Median first-party transfer for those actions fell from 77,579 to 33,750 bytes across five runs at phone width.
- In a separate cold-load comparison, Classic and Topcoat agreed on the visible 866 gil unit price. The median first-party transfer was 6,497,345 bytes for Classic and 82,840 for Topcoat. No WASM or game pack was requested on the Topcoat item page. Other tools can load additional code.
- The selected markets covered two worlds, one data center and a region. All 50 available price, estimate and median values agreed for five items across those four markets. The nine analyzers matched 22,651 ranked rows across 43 queries.
- Desktop, mobile and wide runs used 16 concurrent pages with strict console checks. Classic and Topcoat both resumed alert subscriptions after a tab freeze. The tests kept live editing, account changes and revocation separate from screenshot checks.

These results come from a local Windows release build with external requests blocked. They do not measure a physical phone or live ad delivery. A directly opened advanced history chart can still change the height reserved above the listings when comparison data is missing. Keep the [existing parity gate](../../architecture/topcoat-controls.md) in place.

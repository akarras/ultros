using System.Buffers.Binary;
using System.Net;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;
using Ultros.Client;

namespace Ultros.Lists.Smoke;

internal static class GilTrackingChecks
{
    private static void Require(bool value, string failure) { if (!value) throw new Exception(failure); }
    private static void Set(object target, string field, object value) =>
        target.GetType().GetField(field, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(target, value);

    private static async Task Until(Func<bool> ready)
    {
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        while (!ready()) await Task.Delay(10, limit.Token);
    }

    internal static async Task Run()
    {
        SaleDetails();
        TrackerCategorizationAndTransfers();
        SharedTracker();
        BellSummaries();
        LedgerDays();
        ServerFieldNames();
        OutboxDurabilityAndFencing();
        OfflineOutbox();
        await WorkerGilSyncAndConsent();
        await OfflineQueueAndLedger();
        Console.WriteLine("PASS: gil tracking categorization, retainer transfer collapsing, local store shared by two clients, bell summaries, ledger paging, outbox durability, offline queueing, and worker sync/consent.");
    }

    private static void SaleDetails()
    {
        var now = DateTimeOffset.FromUnixTimeSeconds(1_790_000_000);
        foreach (var text in new[] {
            "The 10 iron ingots you put up for sale in the Limsa Lominsa markets have sold for 1,900 gil (after fees).",
            "Dein Gehilfe hat 10 Eisenbarren auf dem Markt von Limsa Lominsa für 1.900 Gil verkauft.",
            "Un servant a vendu 10 lingots de fer pour 1 900 gils à Limsa Lominsa.",
            "マーケットに2,000ギルで出品したアイアンインゴット×10が売れ、1,900ギルを入手しました。",
        })
        {
            Require(GilSales.Notification(text, 5057, true, now) is
                { ItemId: 5057, Hq: true, NetGil: 1900, Quantity: 10, RetainerName: null },
                "Sale notice lost item, quality, stack size, or net proceeds.");
        }
        Require(GilSales.Notification("Received 2,000 gil.", 1, false, now) is null
            && GilSales.Notification("markets has sold for 0 gil", 1, false, now) is null
            && GilSales.Notification("markets has sold for 1,200 gil", 0, false, now) is null,
            "Unrelated or invalid chat created a receipt.");

        var data = new byte[GilSales.HistorySize];
        var row = data.AsSpan(8, 52);
        BinaryPrimitives.WriteUInt32LittleEndian(row, 5057);
        BinaryPrimitives.WriteUInt32LittleEndian(row[4..], 1900);
        BinaryPrimitives.WriteUInt32LittleEndian(row[8..], (uint)now.AddHours(-2).ToUnixTimeSeconds());
        BinaryPrimitives.WriteUInt32LittleEndian(row[12..], 10);
        row[16] = 1;
        Encoding.UTF8.GetBytes("Not Uploaded", row[19..]);
        row.CopyTo(data.AsSpan(60));
        var sales = GilSales.History(data, "Vault", now.AddDays(-1), now);
        Require(sales.Length == 2 && sales[0] == sales[1] && sales[0].SoldAt == now.AddHours(-2)
            && sales[0] is { ItemId: 5057, Hq: true, Quantity: 10, NetGil: 1900, RetainerName: "Vault" }
            && !JsonSerializer.Serialize(sales).Contains("Not Uploaded", StringComparison.Ordinal),
            "History lost identical stacks, exposed buyer data, or used the wrong timestamp.");
        Require(GilSales.History(data, "Vault", now.AddHours(-1), now).Length == 0
            && GilSales.History(data.AsSpan(1), "Vault", now.AddDays(-1), now).Length == 0,
            "History read before consent or accepted a short response.");
        row[18] = 1;
        Require(GilSales.History(data, "Vault", now.AddDays(-1), now).Length == 1, "Mannequin sale was counted.");
        row[16] = 9;
        Require(GilSales.History(data, "Vault", now.AddDays(-1), now).Length == 0, "Malformed history was used.");
    }

    private static void TrackerCategorizationAndTransfers()
    {
        var dir = Path.Combine(Path.GetTempPath(), "ultros-gil-tracker-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var localFile = Path.Combine(dir, "gil-local.json");
            var now = DateTimeOffset.UtcNow;
            var tracker = new GilTracker(localFile);

            // 1. Initial login establishes baseline without emitting fake income.
            var initial = tracker.Observe("char-1", "Warrior One", 63, 1_000_000, null, new GilUiContext(), [], now);
            Require(initial is not null && initial.Events.Length == 0 && initial.Snapshot.PocketGil == 1_000_000,
                "Initial login emitted unexpected events or wrong baseline.");
            Require(tracker.Snapshot().SessionNet == 0 && tracker.Snapshot().TodayNet == 0,
                "Initial login inflated session/today net.");

            // 2. First summoning bell discovery adjusts baselines so pre-existing retainer gil isn't counted as earnings.
            var firstBell = tracker.Observe("char-1", "Warrior One", 63, 1_000_000,
                [new("ret-1", "AlphaRet", 50_000_000)], new GilUiContext(SummoningBell: true), [], now.AddSeconds(10));
            Require(firstBell is not null && firstBell.Events.Length == 0,
                "First retainer discovery emitted fake retainer_sale events.");
            var afterFirstBell = tracker.Snapshot();
            Require(afterFirstBell.LocalTotalGil == 51_000_000 && afterFirstBell.SessionNet == 0 && afterFirstBell.TodayNet == 0,
                "First retainer discovery distorted net earnings.");

            // 3. Withdraw 2,000,000 gil from retainer while Bank dialog is open (before bell roster refreshes).
            var bankWithdraw = tracker.Observe("char-1", "Warrior One", 63, 3_000_000, null,
                new GilUiContext(SummoningBell: true, BankOpen: true), [], now.AddSeconds(20));
            Require(bankWithdraw is not null && bankWithdraw.Events.Length == 1
                && bankWithdraw.Events[0].Category == GilCategory.RetainerTransfer
                && bankWithdraw.Events[0].PocketDelta == 2_000_000
                && bankWithdraw.Events[0].RetainerDelta == -2_000_000,
                "Retainer bank withdrawal was not logged as a neutral retainer_transfer.");
            Require(tracker.Snapshot().LocalTotalGil == 51_000_000 && tracker.Snapshot().SessionNet == 0,
                "Retainer bank withdrawal changed total net worth.");

            // 4. Bell roster refreshes showing retainer down by 2,000,000 (absorbed, no duplicate event) + a 500,000 sale on retainer!
            // First test exact absorption of the -2,000,000 pending bank transfer:
            var bellRefresh = tracker.Observe("char-1", "Warrior One", 63, 3_000_000,
                [new("ret-1", "AlphaRet", 48_000_000)], new GilUiContext(SummoningBell: true), [], now.AddSeconds(25));
            Require(bellRefresh is not null && bellRefresh.Events.Length == 0,
                "Bell refresh double-counted a pending bank withdrawal.");

            // 5. Retainer sells an item for +750,000 gil.
            var sale = tracker.Observe("char-1", "Warrior One", 63, 3_000_000,
                [new("ret-1", "AlphaRet", 48_750_000)], new GilUiContext(SummoningBell: true), [], now.AddMinutes(1));
            Require(sale is not null && sale.Events.Length == 1
                && sale.Events[0].Category == GilCategory.RetainerSale
                && sale.Events[0].RetainerDelta == 750_000
                && sale.Events[0].RetainerName == "AlphaRet",
                "Retainer sale was not detected cleanly.");

            // 6. Market board purchase with matched item ID, HQ, and quantity.
            var mbBuy = tracker.Observe("char-1", "Warrior One", 63, 2_900_000, null,
                new GilUiContext(MarketBoardOpen: true), [new GilItemDelta(5056, true, 10)], now.AddMinutes(2));
            Require(mbBuy is not null && mbBuy.Events.Length == 1
                && mbBuy.Events[0].Category == GilCategory.MarketPurchase
                && mbBuy.Events[0].PocketDelta == -100_000
                && mbBuy.Events[0].ItemId == 5056 && mbBuy.Events[0].Hq == true && mbBuy.Events[0].Quantity == 10,
                "Market purchase failed to attach item context.");

            // 7. Teleport, repair, FC chest deposit, and quest reward categorization.
            var tp = tracker.Observe("char-1", "Warrior One", 63, 2_899_001, null,
                new GilUiContext(TeleportActive: true), [], now.AddMinutes(3));
            Require(tp?.Events.Single().Category == GilCategory.Teleport, "Teleport categorization failed.");

            var fcDep = tracker.Observe("char-1", "Warrior One", 63, 1_899_001, null,
                new GilUiContext(FcChestOpen: true), [], now.AddMinutes(4));
            Require(fcDep?.Events.Single().Category == GilCategory.FcChest && GilCategory.IsTransfer(GilCategory.FcChest),
                "FC chest categorization failed.");

            var duty = tracker.Observe("char-1", "Warrior One", 63, 1_919_001, null,
                new GilUiContext(QuestOrDuty: true), [], now.AddMinutes(5));
            Require(duty?.Events.Single().Category == GilCategory.QuestDuty && duty.Events[0].PocketDelta == 20_000,
                "Quest/duty reward categorization failed.");

            // 8. Local persistence survives reload and corrupt files are preserved untouched.
            var reloaded = new GilTracker(localFile);
            Require(reloaded.Snapshot().Characters.Single().PocketGil == 1_919_001
                && reloaded.Snapshot().RecentEvents.Length >= 6,
                "Local gil store failed to persist across reload.");

            var corruptPath = Path.Combine(dir, "corrupt.json");
            File.WriteAllText(corruptPath, "{not valid json");
            var corruptTracker = new GilTracker(corruptPath);
            corruptTracker.Observe("char-2", "Alt", 63, 500, null, new GilUiContext(), [], now);
            Require(File.ReadAllText(corruptPath) == "{not valid json",
                "Corrupt local gil store was overwritten instead of preserved.");
        }
        finally
        {
            Directory.Delete(dir, true);
        }
    }

    private static void SharedTracker()
    {
        var dir = Path.Combine(Path.GetTempPath(), "ultros-gil-shared-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var file = Path.Combine(dir, "gil-local.json");
            var now = DateTimeOffset.UtcNow;
            var first = new GilTracker(file);
            var second = new GilTracker(file);
            first.Observe("char-1", "Main", 63, 100, null, new GilUiContext(), [], now);
            second.Observe("char-2", "Alt", 63, 200, null, new GilUiContext(), [], now);
            first.Observe("char-1", "Main", 63, 150, null, new GilUiContext(), [], now.AddSeconds(1));
            second.Observe("char-2", "Alt", 63, 260, null, new GilUiContext(), [], now.AddSeconds(2));
            var stored = new GilTracker(file).Snapshot();
            Require(stored.LocalTotalGil == 410 && stored.RecentEvents.Length == 2 && stored.RecentEvents[0].CharacterName == "Alt",
                "Two game clients overwrote each other's gil history.");
            Require(second.Snapshot().Characters.Single(c => c.ContentId == "char-1").PocketGil == 150,
                "A client did not pick up the other's character.");
            Require(second.MarkBell("char-2", now) is null && second.MarkBell("char-2", now.AddHours(1)) == now
                && new GilTracker(file).MarkBell("char-2", now.AddHours(2)) == now.AddHours(1),
                "The previous summoning-bell visit was not remembered.");
            second.Observe("char-2", "Alt", 63, 300, null, new GilUiContext(), [], now.AddHours(3));
            Require(second.Snapshot().Characters.Single(c => c.ContentId == "char-2").LastBellAt is not null, "A later change forgot the bell visit.");
        }
        finally { Directory.Delete(dir, true); }
    }

    private static void BellSummaries()
    {
        var now = DateTimeOffset.UtcNow;
        static GilEventUpload Event(string category, long gil, string? retainer) => new(Guid.NewGuid().ToString("N"), DateTimeOffset.UtcNow, category, 0, gil, retainer);
        var visit = new BellVisit();
        visit.Observe([Event(GilCategory.RetainerSale, 5, "Early")]);
        Require(visit.Current is null && visit.End(now) is null, "Sales were counted away from a bell.");
        visit.Begin("1", now.AddHours(-3), now);
        visit.Observe([Event(GilCategory.RetainerTransfer, -100, "Alpha"), Event(GilCategory.Other, -20, "Alpha")]);
        Require(visit.Current is null, "A transfer was reported as a sale.");
        visit.Observe([Event(GilCategory.RetainerSale, 100, "Alpha"), Event(GilCategory.RetainerSale, 700, "Beta")]);
        visit.Observe([Event(GilCategory.RetainerSale, 50, "Alpha")]);
        Require(visit.Current is { Total: 850 } open && open.Since == now.AddHours(-3)
            && open.Sales.SequenceEqual([new("Beta", 700), new("Alpha", 150)]), "The bell summary was wrong.");
        Require(visit.End(now)?.Total == 850 && visit.Current is null, "Leaving the bell lost the summary.");
        visit.Begin("1", now, now.AddMinutes(1));
        Require(visit.Current?.Total == 850 && visit.Current.Since == now.AddHours(-3), "Reopening the bell cleared the summary.");
        Require(visit.End(now.AddMinutes(2)) is null, "The same sales were announced twice.");
        visit.Begin("1", now, now.AddMinutes(8));
        Require(visit.Current is null, "A new visit repeated old sales.");
        visit.Observe([Event(GilCategory.RetainerSale, 9, "Alpha")]);
        visit.Begin("2", null, now.AddMinutes(9));
        Require(visit.Current is null && visit.End(now.AddMinutes(9)) is null, "Sales crossed to another character.");
    }

    private static void LedgerDays()
    {
        var noon = new DateTimeOffset(2026, 12, 28, 12, 0, 0, TimeSpan.Zero);
        static GilLedgerEvent Row(string id, DateTimeOffset at, string category, long net) => new(id, "1", "Main", 63, at, category, net, 0, net);
        GilLedgerEvent[] rows =
        [
            Row("4", noon, GilCategory.RetainerSale, 500), Row("3", noon.AddHours(-1), GilCategory.FcChest, -90),
            Row("2", noon.AddHours(-2), GilCategory.Teleport, -30), Row("1", noon.AddDays(-1), GilCategory.QuestDuty, 10),
        ];
        var all = new GilLedgerView(new(), rows, true, false);
        var days = GilLedger.ByDay(all, TimeZoneInfo.Utc);
        Require(days.Length == 2 && days[0] is { Earned: 500, Spent: 30 } && days[0].Events.Length == 3, "A day's total was wrong or counted transfers.");
        Require(days[1].Earned is null, "A day that continues on the next page got a total.");
        Require(GilLedger.ByDay(all with { HasMore = false }, TimeZoneInfo.Utc)[1].Earned == 10, "The last day never got its total.");
        Require(GilLedger.ByDay(all with { Filter = new(Kind: GilLedgerKind.Sales) }, TimeZoneInfo.Utc).All(d => d.Earned is null), "Filtered rows were shown as the day's total.");
        var ahead = TimeZoneInfo.CreateCustomTimeZone("ahead", TimeSpan.FromHours(13), "ahead", "ahead");
        Require(GilLedger.ByDay(all, ahead)[0].Day == new DateTime(2026, 12, 29), "Days did not follow the player's time zone.");
        var more = GilLedger.Append(rows, [rows[3], Row("0", noon.AddDays(-2), GilCategory.Mail, 1)]);
        Require(more.Length == 5 && more[4].Id == "0", "Loading more repeated or lost rows.");

        GilLocalEvent[] local =
        [
            new("b", noon, "7", "Main", 63, GilCategory.RetainerTransfer, 5, -5),
            new("a", noon, "7", "Main", 63, GilCategory.VendorSell, 40, 0, ItemId: 8, Hq: true, Quantity: 2),
        ];
        Require(GilLedger.FromLocal(new(), local).Events.Single() is { Id: "a", NetDelta: 40, ItemId: 8, Quantity: 2 }
            && GilLedger.FromLocal(new(Transfers: true), local).Events.Length == 2
            && GilLedger.FromLocal(new("8"), local).Events.Length == 0
            && GilLedger.FromLocal(new(Kind: GilLedgerKind.Purchases), local).Events.Length == 0,
            "The local log ignored the ledger filter.");
        Require(Enum.GetValues<GilLedgerKind>().SelectMany(kind => GilCategory.For(kind, true)).Order()
            .SequenceEqual(new[] { "retainer_sale", "market_purchase", "vendor_buy", "vendor_sell", "teleport", "repair", "meld", "quest_duty", "trade", "mail", "retainer_transfer", "fc_chest", "other" }.Order()),
            "A gil category cannot be reached from any ledger filter.");
    }

    // Written by hand from the server's contract. Serializing the C# record here would
    // hide a naming difference, which is how the account totals were 0 in game for months.
    private static void ServerFieldNames()
    {
        var overview = JsonSerializer.Deserialize<GilOverview>(
            "{\"has_data\":true,\"total_gil\":9,\"pocket_gil\":4,\"retainer_gil\":5,\"net_24h\":1,\"net_7d\":2,\"net_30d\":3,\"characters\":[]}", Protocol.Json)!;
        Require(overview is { HasData: true, TotalGil: 9, Net24h: 1, Net7d: 2, Net30d: 3 }, "Account net gil was not read from the server.");
        var reply = JsonSerializer.Deserialize<GilLedgerReply>(
            "{\"events\":[{\"sale_source\":\"history\",\"sold_at\":\"2026-12-28T10:00:00Z\",\"id\":\"12-1\",\"character_id\":\"3\",\"character_name\":\"Main\",\"home_world\":63,\"observed_at\":\"2026-12-28T12:00:00Z\",\"category\":\"retainer_sale\",\"pocket_delta\":0,\"retainer_delta\":1900,\"net_delta\":1900,\"retainer_name\":\"Alpha\",\"item_id\":5057,\"hq\":true,\"quantity\":10}],\"has_more\":true}", Protocol.Json)!;
        Require(reply is { HasMore: true, Events: [{ Id: "12-1", CharacterId: "3", NetDelta: 1900, RetainerName: "Alpha", ItemId: 5057, Hq: true, Quantity: 10, SaleSource: "history", SoldAt: not null }] },
            "A ledger row was not read from the server.");
        var query = JsonSerializer.Serialize(new GilLedgerQuery(50, 0, null, ["retainer_sale"], false), Protocol.Json);
        Require(query == "{\"limit\":50,\"offset\":0,\"categories\":[\"retainer_sale\"],\"include_transfers\":false}", "The ledger request does not match the server's contract.");
    }

    private static void OfflineOutbox()
    {
        var dir = Path.Combine(Path.GetTempPath(), "ultros-gil-offline-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var path = Path.Combine(dir, "gil-outbox.json");
            File.WriteAllText(path, "{\"characters\":[]}");
            var outbox = new GilOutbox(path);
            var now = DateTimeOffset.UtcNow;
            GilObservationOutput Seen(string id) => new("char-1", "Main", 63, new GilSnapshotUpload("snap" + id, now, 1), [new GilEventUpload("event" + id, now, GilCategory.Other, 1, 0)]);
            Require(outbox.Synced("Main", 63) is null, "A character was known before it ever synced.");
            outbox.Remember([new("Main", 63, 2)]);
            outbox.Enqueue(Seen("a"), 2);
            Require(new GilOutbox(path).Synced("Main", 63)?.GilEpoch == 2 && new GilOutbox(path).PendingEventIds.Single() == "eventa",
                "A restart forgot which characters may be queued offline.");
            outbox.Enqueue(Seen("b"), 3);
            Require(outbox.PeekNextBatch() is { GilEpoch: 3, Events: [{ EventId: "eventb" }] }, "Observations from before a pause were sent under the new consent.");
            outbox.Acknowledge(outbox.PeekNextBatch()!, 4);
            Require(outbox.PendingCount == 0 && outbox.Synced("Main", 63)?.GilEpoch == 4, "Syncing did not update the remembered consent.");
            outbox.Forget("Main", 63);
            Require(outbox.Synced("Main", 63) is null && new GilOutbox(path).Synced("Main", 63) is null, "A paused character could still be queued offline.");
        }
        finally { Directory.Delete(dir, true); }
    }

    private static void OutboxDurabilityAndFencing()
    {
        var dir = Path.Combine(Path.GetTempPath(), "ultros-gil-outbox-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var path = Path.Combine(dir, "gil-outbox.json");
            var now = DateTimeOffset.UtcNow;
            var outbox = new GilOutbox(path);
            var obs = new GilObservationOutput("char-1", "Warrior One", 63,
                new GilSnapshotUpload("snap0123456789abcdef", now, 2_000_000,
                    Sales: [new(now, 5057, true, 10, 1900, null)]),
                [new GilEventUpload("evnt0123456789abcdef", now, GilCategory.QuestDuty, 5_000, 0)]);
            outbox.Enqueue(obs, 0);
            Require(outbox.PendingCount == 2, "Outbox did not count snapshot + event.");

            var firstBatch = outbox.PeekNextBatch()!;
            var retryBatch = outbox.PeekNextBatch()!;
            Require(firstBatch.OperationId == retryBatch.OperationId,
                "Retrying an unacknowledged batch changed its idempotency OperationId.");

            // Reopen from disk to prove durable persistence across crashes/restarts.
            var reopened = new GilOutbox(path);
            Require(reopened.PendingCount == 2 && reopened.PeekNextBatch()!.OperationId == firstBatch.OperationId,
                "Outbox lost pending items or operation ID across reload.");

            Require(reopened.PeekNextBatch()!.Snapshots[0].Sales?.Single() == obs.Snapshot.Sales!.Single(),
                "Pending sale evidence was lost on restart.");
            reopened.Acknowledge(firstBatch, 1);
            Require(reopened.PendingCount == 0, "Acknowledged items stayed in outbox.");

            reopened.Enqueue(obs, 1);
            reopened.DropCharacter("char-1");
            Require(reopened.PendingCount == 0, "DropCharacter did not fence queued items.");
        }
        finally
        {
            Directory.Delete(dir, true);
        }
    }

    private sealed class GilHandler : HttpMessageHandler
    {
        internal readonly List<GilSyncBatch> SyncBatches = [];
        internal readonly List<string> ConsentCalls = [];
        internal readonly List<string[]> ReauthScopes = [];
        internal HttpStatusCode SyncStatus = HttpStatusCode.OK;
        internal string SyncError = "gil_consent_paused";
        internal GilOverview Summary = new(false, 0, 0, 0, 0, 0, 0, []);
        internal string[] Features = ["gil-tracking"];
        internal readonly List<JsonElement> LedgerCalls = [];
        internal GilLedgerEvent[] Ledger = [];
        internal bool LedgerDown;

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellation)
        {
            var route = request.RequestUri!.AbsolutePath;
            if (route == "/api/v1/plugin/capabilities")
                return JsonOk(new { protocol = 1, features = Features });
            if (route == "/api/v1/plugin/gil/ledger")
            {
                using var doc = JsonDocument.Parse(await request.Content!.ReadAsStringAsync(cancellation));
                LedgerCalls.Add(doc.RootElement.Clone());
                if (LedgerDown) return new HttpResponseMessage(HttpStatusCode.ServiceUnavailable) { Content = new StringContent("{}") };
                var (offset, limit) = (doc.RootElement.GetProperty("offset").GetInt32(), doc.RootElement.GetProperty("limit").GetInt32());
                return JsonOk(new { events = Ledger.Skip(offset).Take(limit), has_more = Ledger.Length > offset + limit });
            }
            if (route == "/api/v1/plugin/lists")
                return JsonOk(Array.Empty<ListAccess>());
            if (route == "/api/v1/plugin/gil/summary")
                return JsonOk(Summary);
            if (route == "/api/v1/plugin/gil/sync")
            {
                var body = await request.Content!.ReadAsStringAsync(cancellation);
                var batch = JsonSerializer.Deserialize<GilSyncBatch>(body, Protocol.Json)!;
                SyncBatches.Add(batch);
                if (SyncStatus != HttpStatusCode.OK)
                    return new HttpResponseMessage(SyncStatus) { Content = new StringContent($"{{\"error\":\"{SyncError}\"}}", Encoding.UTF8, "application/json") };
                var pocket = batch.Snapshots.LastOrDefault()?.PocketGil ?? 0;
                Summary = new(true, pocket, pocket, 0, 0, 0, 0,
                    [new("10", batch.CharacterName, batch.HomeWorld, null, true, 0, pocket, 0, pocket, [], 0, 0, 0, DateTimeOffset.UtcNow)]);
                return JsonOk(new GilSyncReceipt("10", 0, batch.Snapshots.Length, batch.Events.Length, pocket, 0, pocket));
            }
            if (route.StartsWith("/api/v1/plugin/gil/characters/", StringComparison.Ordinal) && route.EndsWith("/consent", StringComparison.Ordinal))
            {
                ConsentCalls.Add(await request.Content!.ReadAsStringAsync(cancellation));
                Summary = Summary with { Characters = Summary.Characters.Select(c => c with { GilEnabled = false, GilEpoch = c.GilEpoch + 1 }).ToArray() };
                return JsonOk(Summary);
            }
            if (route == "/api/v1/plugin/session/reauthorize")
            {
                using var doc = JsonDocument.Parse(await request.Content!.ReadAsStringAsync(cancellation));
                ReauthScopes.Add(doc.RootElement.GetProperty("scopes").EnumerateArray().Select(s => s.GetString()!).ToArray());
                return JsonOk(new { device_code = new string('B', 43), user_code = "BBBB-BBBB", verification_uri = "https://ultros.app/plugin/verify", expires_in = 300, interval = 5 });
            }
            return new HttpResponseMessage(HttpStatusCode.NotFound);
        }

        private static HttpResponseMessage JsonOk(object payload) =>
            new(HttpStatusCode.OK) { Content = new StringContent(JsonSerializer.Serialize(payload, Protocol.Json), Encoding.UTF8, "application/json") };
    }

    private static async Task WorkerGilSyncAndConsent()
    {
        var root = Path.Combine(Path.GetTempPath(), "ultros-gil-worker-" + Guid.NewGuid().ToString("N"));
        var handler = new GilHandler();
        using var worker = new ClientWorker(root, new UltrosEndpoint(false), "gilworker");
        try
        {
            await Until(() => worker.View.Status == "Disconnected");
            var queue = (Channel<Func<Task>>)typeof(ClientWorker).GetField("commands", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(worker)!;
            async Task OnWorker(Action action)
            {
                var done = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                Require(queue.Writer.TryWrite(() => { action(); done.SetResult(); return Task.CompletedTask; }), "Queue full.");
                await done.Task.WaitAsync(TimeSpan.FromSeconds(10));
            }

            var now = DateTimeOffset.UtcNow;
            var legacySession = new DeviceSession("dev-1", "Desktop", "777", "Player", ["lists:read"], now, now, now.AddDays(1), null);
            Connection conn = null!;
            await OnWorker(() =>
            {
                ((Connection)typeof(ClientWorker).GetField("connection", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(worker)!).Dispose();
                conn = new Connection(root, new UltrosEndpoint(false), "connected", handler);
                Set(conn, "access", "synthetic-token");
                Set(conn, "accessExpires", now.AddMinutes(10));
                Set(conn, "<Session>k__BackingField", legacySession);
                Set(worker, "connection", conn);
                foreach (var f in new[] { "nextLists", "nextNotifications", "nextCart" }) Set(worker, f, now.AddDays(1));
            });
            await Until(() => worker.View.Connected);

            // Without gil:write, observations are rejected immediately.
            var obs = new GilObservationOutput("char-1", "Warrior One", 63,
                new GilSnapshotUpload("snap0123456789abcdef", now, 4_500_000), []);
            Require(!worker.EnqueueGilObservation(obs), "Unauthorized connection accepted a gil upload.");

            // Asking for gil keeps the scopes that were already approved.
            Require(worker.Authorize(["gil:read", "gil:write"]), "Gil permission request did not queue.");
            await Until(() => worker.View.HumanCode == "BBBB-BBBB");
            Require(handler.ReauthScopes.Single().Contains("lists:read")
                && handler.ReauthScopes.Single().Contains("gil:read")
                && handler.ReauthScopes.Single().Contains("gil:write"),
                "The gil permission request dropped existing scopes or missed gil scopes.");
            worker.CancelPairing();
            await Until(() => worker.View.HumanCode is null);

            // Grant gil:read + gil:write and sync.
            var gilSession = legacySession with { Id = "dev-2", Scopes = ["lists:read", "gil:read", "gil:write"] };
            await OnWorker(() => Set(conn, "<Session>k__BackingField", gilSession));
            await Until(() => worker.View.Scopes.Contains("gil:write") && worker.View.GilTrackingSupported);

            var withSale = obs with { Snapshot = obs.Snapshot with {
                Sales = [new(now, 5057, true, 10, 1900, null)] } };
            Require(worker.EnqueueGilObservation(withSale), "Authorized gil observation was not queued.");
            await Until(() => handler.SyncBatches.Count == 1 && worker.View.PendingGilUploads == 0 && worker.View.GilSummary?.TotalGil == 4_500_000);

            Require(handler.SyncBatches.Single().Snapshots.Single().Sales is null,
                "A legacy server received an unsupported receipt field.");

            // Pause consent via worker and ensure subsequent observations are skipped.
            Require(worker.SetGilConsent("10", false, true), "SetGilConsent did not queue.");
            await Until(() => handler.ConsentCalls.Count == 1 && worker.View.GilSummary?.Characters.Single().GilEnabled == false);
            var obs2 = new GilObservationOutput("char-1", "Warrior One", 63,
                new GilSnapshotUpload("snap9999999999abcdef", now.AddMinutes(1), 5_000_000), []);
            Require(worker.EnqueueGilObservation(obs2), "Worker rejected command.");
            await OnWorker(() => { });
            Require(worker.View.PendingGilUploads == 0 && handler.SyncBatches.Count == 1,
                "Paused character still queued a gil upload.");

            // A permanently invalid batch (e.g. PC clock far ahead) is dropped instead of
            // being retried forever and wedging the outbox.
            handler.SyncStatus = HttpStatusCode.BadRequest;
            handler.SyncError = "invalid_gil_timestamp";
            var obs3 = new GilObservationOutput("char-2", "Warrior Two", 63,
                new GilSnapshotUpload("snapbad0123456789ab", now, 1_000), []);
            Require(worker.EnqueueGilObservation(obs3), "Second character observation was not queued.");
            await Until(() => handler.SyncBatches.Count == 2 && worker.View.PendingGilUploads == 0
                && worker.View.GilStatus.Contains("invalid_gil_timestamp", StringComparison.Ordinal));
        }
        finally
        {
            worker.Dispose();
            if (Directory.Exists(root)) Directory.Delete(root, true);
        }
    }

    private static async Task OfflineQueueAndLedger()
    {
        var root = Path.Combine(Path.GetTempPath(), "ultros-gil-offline-worker-" + Guid.NewGuid().ToString("N"));
        var handler = new GilHandler { Features = ["gil-tracking", "gil-ledger", "gil-sale-details"] };
        using var worker = new ClientWorker(root, new UltrosEndpoint(false), "gilworker");
        try
        {
            await Until(() => worker.View.Status == "Disconnected");
            var queue = (Channel<Func<Task>>)typeof(ClientWorker).GetField("commands", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(worker)!;
            async Task OnWorker(Action action)
            {
                var done = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                Require(queue.Writer.TryWrite(() => { action(); done.SetResult(); return Task.CompletedTask; }), "Queue full.");
                await done.Task.WaitAsync(TimeSpan.FromSeconds(10));
            }
            var now = DateTimeOffset.UtcNow;
            var session = new DeviceSession("dev-1", "Desktop", "777", "Player", ["gil:read", "gil:write"], now, now, now.AddDays(1), null);
            Connection conn = null!;
            void Online(DeviceSession next)
            {
                Set(conn, "access", "synthetic-token");
                Set(conn, "accessExpires", now.AddMinutes(10));
                Set(conn, "<Session>k__BackingField", next);
            }
            await OnWorker(() =>
            {
                ((Connection)typeof(ClientWorker).GetField("connection", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(worker)!).Dispose();
                conn = new Connection(root, new UltrosEndpoint(false), "connected", handler);
                Online(session);
                Set(worker, "connection", conn);
            });
            GilObservationOutput Seen(string id, string content, string name, long gil) => new(content, name, 63,
                new GilSnapshotUpload("snapshot-" + id, now, gil), [new GilEventUpload("event-" + id, now, GilCategory.RetainerSale, 0, 5, "Alpha")]);
            await Until(() => worker.View.GilLedgerSupported);
            Require(worker.EnqueueGilObservation(Seen("a", "1", "Main", 10)), "Online observation was refused.");
            await Until(() => handler.SyncBatches.Count == 1 && worker.View.PendingGilUploads == 0 && worker.SyncedGilEpoch("Main", 63) == 0);

            // The sign-in is lost, but the account and its approval are still known.
            await OnWorker(() => conn.GetType().GetField("access", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(conn, null));
            await Until(() => worker.View.State == ConnectionState.NeedsReconnect);
            Require(worker.EnqueueGilObservation(Seen("b", "1", "Main", 20)) && worker.EnqueueGilObservation(Seen("c", "2", "Never synced", 30)), "Offline observations were refused.");
            await Until(() => worker.View.PendingGilUploads == 2);
            await OnWorker(() => { });
            Require(worker.View.PendingGilEventIds!.Single() == "event-b", "An offline character without known consent was queued.");
            Require(handler.SyncBatches.Count == 1, "An offline client sent something.");

            // Reconnecting makes a new device for the same account. What was found meanwhile follows.
            await OnWorker(() => Online(session with { Id = "dev-2" }));
            await Until(() => handler.SyncBatches.Count == 2 && worker.View.PendingGilUploads == 0);
            Require(handler.SyncBatches[1] is { GilEpoch: 0, Events: [{ EventId: "event-b" }], Snapshots: [{ PocketGil: 20 }] }, "Offline sales were not synced after reconnecting.");

            // Nothing is requested until the ledger is on screen.
            handler.Ledger = [.. Enumerable.Range(0, 120).Select(i => new GilLedgerEvent($"{i}", "10", "Main", 63, now.AddMinutes(-i), GilCategory.RetainerSale, 0, 5, 5))];
            await OnWorker(() => { });
            Require(handler.LedgerCalls.Count == 0 && worker.View.GilLedger is null, "The ledger was loaded without anyone looking.");
            async Task Watch(GilLedgerFilter filter, Func<GilLedgerView?, bool> ready) => await Until(() => { worker.WatchGilLedger(filter); return ready(worker.View.GilLedger); });
            var sales = new GilLedgerFilter("10", GilLedgerKind.Sales);
            await Watch(sales, l => l is { Loading: false, HasMore: true, Events.Length: 50 });
            var first = handler.LedgerCalls.Single();
            Require(first.GetProperty("character_id").GetString() == "10" && first.GetProperty("categories").EnumerateArray().Select(c => c.GetString()).SequenceEqual(["retainer_sale", "vendor_sell"]), "The ledger filter was not sent.");
            handler.Ledger = [new("new", "10", "Main", 63, now, GilCategory.RetainerSale, 0, 1, 1), .. handler.Ledger];
            worker.MoreGilLedger();
            await Watch(sales, l => l is { Loading: false, Events.Length: 99 });
            Require(worker.View.GilLedger!.Events.Select(e => e.Id).Distinct().Count() == 99 && handler.LedgerCalls[1].GetProperty("offset").GetInt32() == 50, "Loading more repeated a row or asked for the wrong page.");
            // A sync brings new rows, without shrinking the list the player scrolled through.
            Require(worker.EnqueueGilObservation(Seen("d", "1", "Main", 25)), "Observation was refused.");
            await Watch(sales, l => l is { Loading: false } && l.Events[0].Id == "new");
            Require(worker.View.GilLedger!.Events.Length == 99, "Refreshing the ledger dropped loaded rows.");
            handler.LedgerDown = true;
            await Watch(new(), l => l is { Error: not null, Loading: false, Events.Length: 0 });
            var calls = handler.LedgerCalls.Count;
            for (var i = 0; i < 30; i++) { worker.WatchGilLedger(new()); await Task.Delay(20); }
            Require(handler.LedgerCalls.Count == calls, "A failing ledger was requested again immediately.");
        }
        finally
        {
            worker.Dispose();
            if (Directory.Exists(root)) Directory.Delete(root, true);
        }
    }
}

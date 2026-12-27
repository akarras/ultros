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
        OutboxDurabilityAndFencing();
        await WorkerGilSyncAndConsent();
        Console.WriteLine("PASS: gil tracking categorization, retainer transfer collapsing, local store, outbox durability, and worker sync/consent.");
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

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellation)
        {
            var route = request.RequestUri!.AbsolutePath;
            if (route == "/api/v1/plugin/capabilities")
                return JsonOk(new { protocol = 1, features = new[] { "gil-tracking" } });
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

            // AuthorizeGil preserves existing scopes and adds gil:read + gil:write.
            Require(worker.AuthorizeGil(), "AuthorizeGil did not queue.");
            await Until(() => worker.View.HumanCode == "BBBB-BBBB");
            Require(handler.ReauthScopes.Single().Contains("lists:read")
                && handler.ReauthScopes.Single().Contains("gil:read")
                && handler.ReauthScopes.Single().Contains("gil:write"),
                "AuthorizeGil dropped existing scopes or missed gil scopes.");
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
}

using System.Collections.Concurrent;
using System.Net;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;
using Ultros.Client;

namespace Ultros.Lists.Smoke;

/// <summary>What the player types, reads and sees compared in the game window.</summary>
internal static class InGameChecks
{
    private static void Require(bool condition, string failure) { if (!condition) throw new Exception(failure); }

    internal static async Task Run()
    {
        Permissions();
        PairingCode();
        GameUpdates();
        Commands();
        await RetainerPrices();
        Console.WriteLine("PASS: permission summary, partial pairing code, one question per game update, /ultros commands and competitor prices.");
    }

    private static void Permissions()
    {
        string Summary(params string[] scopes) => string.Join(" | ", ConnectionAccess.Describe(scopes).Select(g => $"{g.Title}: {g.Access}"));
        Require(Summary() == "Lists: Off | Retainers: Off | Gil: Off | Alerts: Off", "No permissions should read as off.");
        Require(Summary("lists:read", "lists:write", "retainers:read", "retainers:register", "retainers:upload", "gil:read", "gil:write", "notifications:read", "notifications:ack", "notifications:mark-read")
            == "Lists: View and edit | Retainers: Save retainers and upload listings | Gil: Sync and view | Alerts: Receive in game", "Full permissions are described wrong.");
        Require(Summary("lists:read", "retainers:read", "gil:read") == "Lists: View only | Retainers: View only | Gil: View only | Alerts: Off", "Read-only permissions are described wrong.");
        Require(Summary("retainers:read", "retainers:upload").Contains("Retainers: Upload listings", StringComparison.Ordinal), "Partial retainer permissions are described wrong.");
        Require(ConnectionAccess.Describe(["gil:read"]).Single(g => g.Allowed).Title == "Gil", "An allowed group is not marked.");
    }

    private static void PairingCode()
    {
        Require(ConnectionAccess.PartialCode("ABCD-EFGH") == "ABCD-••••", "The code no longer shows its first half.");
        // Anything unexpected must hide everything, not reveal more.
        foreach (var odd in new[] { "", "ABCDEFGH", "ABCD-EFGH-IJKL" })
            Require(ConnectionAccess.PartialCode(odd) == "••••-••••", "An unexpected code format was shown.");
    }

    private static void GameUpdates()
    {
        const string now = "2026.12.01", old = "2026.10.01";
        Require(GameBuild.Confirmed(now, []) == now, "A new installation was asked about a game update.");
        Require(GameBuild.Confirmed(now, [(true, now), (true, now)]) == now, "An up-to-date player was asked again.");
        Require(GameBuild.Confirmed(now, [(true, now), (true, old)]) == old, "A feature confirmed for the old game version kept running.");
        Require(GameBuild.Confirmed(now, [(false, old), (true, null)]) == now, "A feature that is off or was never set up caused a question.");
    }

    private static void Commands()
    {
        Require(ChatCommand.Parse("  ").Target == CommandTarget.Toggle, "/ultros alone does not toggle the window.");
        Require(ChatCommand.Parse("Gil").Target == CommandTarget.Gil && ChatCommand.Parse(" ledger ").Target == CommandTarget.Gil, "/ultros gil does not open the ledger.");
        Require(ChatCommand.Parse("settings").Target == CommandTarget.Settings && ChatCommand.Parse("alerts").Target == CommandTarget.Notifications, "A page name was not recognised.");
        Require(ChatCommand.Parse(" Grade 8 Dark Matter ") == new ChatCommand(CommandTarget.Search, "Grade 8 Dark Matter"), "An item name was not searched as typed.");
        Require(ChatCommand.Parse("retainer fold").Target == CommandTarget.Search, "An item starting with a page name opened the page.");
        Require(ChatCommand.Parse(new string('x', 500)).Search.Length == 100, "A long search was not limited.");
        Require(ChatCommand.Pick("iron ore", [(1, "Iron Ore"), (2, "Iron Ore Sand")]) == 1, "An exact name was not opened.");
        Require(ChatCommand.Pick("darksteel n", [(3, "Darksteel Nugget")]) == 3, "A single match was not opened.");
        Require(ChatCommand.Pick("iron", [(1, "Iron Ore"), (4, "Iron Ingot")]) is null && ChatCommand.Pick("zz", []) is null, "An unclear search opened an item by itself.");
    }

    private sealed class Server : HttpMessageHandler
    {
        internal readonly ConcurrentQueue<string> Priced = new();
        internal readonly ConcurrentDictionary<string, bool> Down = new();

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellation)
        {
            static HttpResponseMessage Json(object body) => new(HttpStatusCode.OK) { Content = new StringContent(JsonSerializer.Serialize(body, Protocol.Json), Encoding.UTF8, "application/json") };
            var now = DateTimeOffset.UtcNow;
            var route = request.RequestUri!.AbsolutePath;
            if (route == "/api/v1/plugin/capabilities") return Task.FromResult(Json(new { protocol = ClientBuild.ServerProtocol, features = Array.Empty<string>() }));
            if (route == "/api/v1/plugin/characters")
                return Task.FromResult(Json(new[] { new UnverifiedCharacter("1", "Mira Example", 63, true, false, true, 1, now,
                [
                    new("11", "Copper Finch", 1, true, 1, now, false), new("12", "Silver Wren", 1, true, 1, now, false),
                    new("13", "Off Retainer", 1, true, 1, now, false, Disabled: true), new("14", "Empty Retainer", 1, true, 1, now, false),
                ]) }));
            if (route == "/api/v1/plugin/retainers/snapshots")
                return Task.FromResult(Json(new[] { "11", "12", "13", "14" }.Select(id => new RetainerSnapshot(id, 1, now, now, id == "14" ? [] : [new(0, 8, false, 99, 45)]))));
            if (route.StartsWith("/api/v1/plugin/retainers/", StringComparison.Ordinal) && route.EndsWith("/prices", StringComparison.Ordinal))
            {
                var id = route.Split('/')[5];
                Priced.Enqueue(id);
                if (Down.ContainsKey(id)) return Task.FromResult(new HttpResponseMessage(HttpStatusCode.NotFound) { Content = new StringContent("{\"error\":\"not_found\"}", Encoding.UTF8, "application/json") });
                return Task.FromResult(Json(new RetainerPriceLookup(id, "Fixture", 63, "Gilgamesh", "capture", now, now, [new(0, 8, false, 99, 45, 40, now, 39, "fresh")])));
            }
            if (route == "/api/v1/plugin/lists") return Task.FromResult(Json(Array.Empty<ListAccess>()));
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.NotFound) { Content = new StringContent("{}") });
        }
    }

    /// <summary>Prices are only read while the page is open, one retainer at a time, and one failure does not stop the rest.</summary>
    private static async Task RetainerPrices()
    {
        const BindingFlags hidden = BindingFlags.Instance | BindingFlags.NonPublic;
        static void Set(object target, string field, object value) => target.GetType().GetField(field, hidden)!.SetValue(target, value);
        static async Task Until(Func<bool> ready)
        {
            using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            while (!ready()) await Task.Delay(10, limit.Token);
        }
        var root = Path.Combine(Path.GetTempPath(), "ultros-prices-" + Guid.NewGuid().ToString("N"));
        var server = new Server();
        using var worker = new ClientWorker(root, new UltrosEndpoint(false), "prices");
        try
        {
            await Until(() => worker.View.Status == "Disconnected");
            var queue = (Channel<Func<Task>>)typeof(ClientWorker).GetField("commands", hidden)!.GetValue(worker)!;
            async Task OnWorker(Action action)
            {
                var done = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                Require(queue.Writer.TryWrite(() => { action(); done.SetResult(); return Task.CompletedTask; }), "Queue full.");
                await done.Task.WaitAsync(TimeSpan.FromSeconds(10));
            }
            var now = DateTimeOffset.UtcNow;
            await OnWorker(() =>
            {
                ((Connection)typeof(ClientWorker).GetField("connection", hidden)!.GetValue(worker)!).Dispose();
                var connection = new Connection(root, new UltrosEndpoint(false), "connected", server);
                Set(connection, "access", "synthetic-token");
                Set(connection, "accessExpires", now.AddMinutes(10));
                Set(connection, "<Session>k__BackingField", new DeviceSession("dev-1", "Desktop", "777", "Player", ["retainers:read"], now, now, now.AddDays(1), null));
                Set(worker, "connection", connection);
            });
            await Until(() => worker.View.RetainerSnapshots?.Length == 4);
            await Task.Delay(300);
            Require(server.Priced.IsEmpty, "Competitor prices were read while nobody was looking.");

            server.Down["11"] = true;
            worker.WatchRetainerPrices();
            await Until(() => server.Priced.Count == 1);
            Require(server.Priced.Single() == "11" && worker.View.RetainerPrices is null, "The first retainer was not read first.");
            // The wait after a failure is real time, so skip it here.
            await OnWorker(() => Set(worker, "nextPrices", DateTimeOffset.MinValue));
            worker.WatchRetainerPrices();
            await Until(() => worker.View.RetainerPrices?.ContainsKey("12") == true);
            Require(worker.View.RetainerPrices!["12"].Listings.Single().CompetitorPrice == 40, "The competitor price was not kept.");
            await OnWorker(() => Set(worker, "nextPrices", DateTimeOffset.MinValue));
            worker.WatchRetainerPrices();
            await Task.Delay(300);
            Require(server.Priced.SequenceEqual(["11", "12"]), "A retainer that is off, empty or just read was read anyway.");
        }
        finally
        {
            worker.Dispose();
            if (Directory.Exists(root)) Directory.Delete(root, true);
        }
    }
}

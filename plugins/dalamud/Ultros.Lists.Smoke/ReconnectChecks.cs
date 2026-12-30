using System.Net;
using System.Text;
using System.Text.Json;
using Ultros.Client;

namespace Ultros.Lists.Smoke;

/// <summary>Losing a sign-in, getting it back, and what follows the player to the new one.</summary>
internal static class ReconnectChecks
{
    private static readonly UltrosEndpoint Endpoint = new(false);
    private static void Require(bool condition, string failure) { if (!condition) throw new Exception(failure); }

    private static async Task Until(Func<bool> ready, int seconds = 10)
    {
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(seconds));
        while (!ready()) await Task.Delay(20, limit.Token);
    }

    private static TokenPair Pair(int generation, string device) => new()
    {
        TokenType = "Bearer", AccessToken = $"ult_a1.fixture.{generation}", RefreshToken = $"ult_r1.fixture.{generation}",
        DeviceId = device, AccountId = "123", AccountName = "Fixture", ExpiresIn = 900, Scopes = ["lists:read"],
    };

    private sealed class Server : HttpMessageHandler
    {
        internal string[] Features = ["refresh-recovery", "previous-device"];
        internal Func<HttpResponseMessage>? Refresh, Poll;
        internal string Device = "device-1";
        internal int Generation = 1;
        internal readonly List<string> Refreshed = [], Revoked = [];
        internal readonly List<JsonElement> Pairings = [];

        private static HttpResponseMessage Json(object body) => new(HttpStatusCode.OK) { Content = new StringContent(JsonSerializer.Serialize(body, Protocol.Json), Encoding.UTF8, "application/json") };
        internal static HttpResponseMessage Failure(int status, string code = "service_unavailable") => new((HttpStatusCode)status) { Content = new StringContent($"{{\"error\":\"{code}\"}}", Encoding.UTF8, "application/json") };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellation)
        {
            async Task<JsonElement> Body() => JsonDocument.Parse(await request.Content!.ReadAsStringAsync(cancellation)).RootElement.Clone();
            switch (request.RequestUri!.AbsolutePath)
            {
                case "/api/v1/plugin/capabilities":
                    return Json(new { protocol = ClientBuild.ServerProtocol, features = Features });
                case "/api/v1/plugin/session/refresh":
                    Refreshed.Add((await Body()).GetProperty("refresh_token").GetString()!);
                    return Refresh?.Invoke() ?? Json(Pair(++Generation, Device));
                case "/api/v1/plugin/session/revoke":
                    Revoked.Add((await Body()).GetProperty("refresh_token").GetString()!);
                    return new(HttpStatusCode.NoContent);
                case "/api/v1/plugin/session":
                    var now = DateTimeOffset.UtcNow;
                    return Json(new DeviceSession(Device, "My game client", "123", "Fixture", ["lists:read"], now, now, now.AddDays(1), null));
                case "/api/v1/plugin/pairings":
                    Pairings.Add(await Body());
                    return Json(new { device_code = new string('A', 43), user_code = "AAAA-AAAA", verification_uri = "https://ultros.app/plugin/verify", expires_in = 300, interval = 5 });
                case "/api/v1/plugin/pairings/poll":
                    return Poll?.Invoke() ?? Json(Pair(++Generation, Device));
                default:
                    throw new Exception("Unexpected fixture request.");
            }
        }
    }

    private static void SkipPollDelay(Connection connection) => typeof(Connection)
        .GetField("nextPoll", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.SetValue(connection, DateTimeOffset.MinValue);

    internal static async Task Run()
    {
        var root = Path.GetFullPath(Path.Combine(Path.GetTempPath(), "ultros-reconnect-checks-" + Guid.NewGuid().ToString("N")));
        Directory.CreateDirectory(root);
        try
        {
            await Recovery(root);
            await PreviousConnection(root);
            await StaySignedIn(root);
            await SecondClient(root);
            Console.WriteLine("PASS: refresh recovery, reconnecting with the previous device, opt-in saved sign-in and a second game client.");
        }
        finally
        {
            Require(Path.GetDirectoryName(root) == Path.GetFullPath(Path.GetTempPath()).TrimEnd(Path.DirectorySeparatorChar), "Refusing unexpected temporary directory cleanup.");
            Directory.Delete(root, true);
        }
    }

    private static async Task Recovery(string root)
    {
        using var server = new Server();
        using var connection = new Connection(root, Endpoint, "recovery", server);
        await connection.StoreIssued(Pair(1, server.Device), null, CancellationToken.None);
        Func<HttpResponseMessage>[] uncertain =
        [
            () => throw new HttpRequestException("Synthetic lost response"),
            () => throw new TaskCanceledException("Synthetic timeout"),
            () => throw new IOException("Synthetic dropped body"),
            () => new(HttpStatusCode.OK) { Content = new StringContent("<html>") },
            () => Server.Failure(503),
            () => Server.Failure(429, "rate_limited"),
        ];
        foreach (var failure in uncertain)
        {
            server.Refresh = failure;
            try { await connection.Renew(CancellationToken.None); throw new Exception("A failed refresh succeeded."); }
            catch (Exception error) when (error is HttpRequestException or OperationCanceledException or IOException or JsonException or ApiFailure) { }
            Require(connection.CanRestore && !connection.Connected && !connection.NeedsReconnect, "An uncertain refresh signed the player out.");
        }
        Require(server.Revoked.Count == 0, "An uncertain refresh revoked the connection.");
        server.Refresh = null;
        Require(await connection.Restore(CancellationToken.None, true), "The connection did not come back with the server.");
        Require(server.Refreshed.Count == uncertain.Length + 1 && server.Refreshed.All(t => t == "ult_r1.fixture.1"), "Recovery did not repeat the original token.");

        server.Refresh = () => Server.Failure(401, "refresh_reuse");
        try { await connection.Renew(CancellationToken.None); throw new Exception("A rejected refresh succeeded."); }
        catch (ApiFailure error) when (error.Status == 401) { }
        Require(connection.NeedsReconnect && !connection.CanRestore && connection.Session?.AccountId == "123", "A rejected sign-in did not ask the player to reconnect.");
    }

    private static async Task PreviousConnection(string root)
    {
        using var server = new Server();
        using var connection = new Connection(root, Endpoint, "previous", server);
        string? Previous() => server.Pairings.Last().TryGetProperty("previous_device", out var id) ? id.GetString() : null;
        async Task Approve(string device)
        {
            server.Device = device;
            SkipPollDelay(connection);
            Require(await connection.PollPairing(CancellationToken.None), "Approval was not picked up.");
        }

        await connection.BeginPairing("My game client", ["lists:read"], CancellationToken.None);
        Require(Previous() is null, "A first connection named a previous one.");
        server.Poll = () => Server.Failure(503);
        SkipPollDelay(connection);
        Require(!await connection.PollPairing(CancellationToken.None) && connection.HumanCode is not null, "A server restart cancelled the approval request.");
        server.Poll = null;
        await Approve("device-1");
        Require(connection.Session?.Id == "device-1" && server.Revoked.Count == 0, "The first approval did not connect.");

        server.Refresh = () => Server.Failure(401, "invalid_refresh");
        try { await connection.Renew(CancellationToken.None); } catch (ApiFailure) { }
        server.Refresh = null;
        var revoked = server.Revoked.Count;
        await connection.BeginPairing("My game client", ["lists:read"], CancellationToken.None);
        Require(Previous() == "device-1" && !connection.NeedsReconnect, "Reconnecting did not name the lost connection.");
        await Approve("device-2");
        Require(server.Revoked.Count == revoked, "Reconnecting revoked something twice.");

        // Connecting again while the old sign-in only waits for the server replaces it.
        server.Refresh = () => Server.Failure(503);
        try { await connection.Renew(CancellationToken.None); } catch (ApiFailure) { }
        server.Refresh = null;
        await connection.BeginPairing("My game client", ["lists:read"], CancellationToken.None);
        await Approve("device-3");
        Require(Previous() == "device-2" && server.Revoked.Count == revoked + 1, "A replaced sign-in stayed active.");

        await connection.Disconnect();
        Require(connection.Session is null && !connection.NeedsReconnect, "Disconnecting kept the account.");
        await connection.BeginPairing("My game client", ["lists:read"], CancellationToken.None);
        Require(Previous() == "device-3", "Connecting after a disconnect lost its alert rules.");
        connection.CancelPairing();
        server.Features = [];
        await connection.BeginPairing("My game client", ["lists:read"], CancellationToken.None);
        Require(Previous() is null, "An older server received an unsupported field.");
        server.Features = ["previous-device"];
        connection.CancelPairing();
        await connection.BeginPairing("My game client", ["lists:read"], CancellationToken.None);
        await Approve("device-4");
        Require(!File.Exists(Path.Combine(connection.Directory, "last-device.json")), "The old connection was remembered after it was replaced.");
    }

    private static async Task StaySignedIn(string root)
    {
        string path;
        using (var server = new Server())
        using (var connection = new Connection(root, Endpoint, "saved", server))
        {
            path = Path.Combine(connection.Directory, "refresh.saved.json");
            await connection.StoreIssued(Pair(1, server.Device), null, CancellationToken.None);
            Require(!File.Exists(path), "A sign-in was written to an ordinary file without permission.");
            if (!connection.CanStaySignedIn)
            {
                connection.SetStaySignedIn(true);
                Require(!File.Exists(path), "Windows used an ordinary file instead of protected storage.");
                return;
            }
            await connection.RevokeMemoryOnlyOnExit();
            Require(server.Revoked.Count == 1, "Closing the game left a sign-in nobody can use.");
            await connection.StoreIssued(Pair(2, server.Device), null, CancellationToken.None);
            connection.SetStaySignedIn(true);
            Require(File.ReadAllText(path).Contains("ult_r1.fixture.2", StringComparison.Ordinal), "Opting in did not save the current sign-in.");
            if (!OperatingSystem.IsWindows())
                Require(File.GetUnixFileMode(path) == (UnixFileMode.UserRead | UnixFileMode.UserWrite), "Other users can read the saved sign-in.");
            await connection.RevokeMemoryOnlyOnExit();
            Require(server.Revoked.Count == 1, "Closing the game revoked a saved sign-in.");
        }
        using (var server = new Server { Generation = 2 })
        using (var connection = new Connection(root, Endpoint, "saved", server, staySignedIn: true))
        {
            await connection.Initialize(CancellationToken.None);
            Require(connection.Connected && server.Refreshed.Single() == "ult_r1.fixture.2", "The saved sign-in was not used after a restart.");
            Require(File.ReadAllText(path).Contains("ult_r1.fixture.3", StringComparison.Ordinal), "The saved sign-in was not replaced after its one use.");
            connection.SetStaySignedIn(false);
            Require(!File.Exists(path) && connection.Connected, "Opting out kept the file or ended the session.");
            connection.SetStaySignedIn(true);
        }
        using (var server = new Server())
        using (var connection = new Connection(root, Endpoint, "saved", server))
        {
            Require(!File.Exists(path), "A saved sign-in survived with the setting off.");
            await connection.Initialize(CancellationToken.None);
            Require(connection.NeedsReconnect && connection.Session?.Id == server.Device, "A restart forgot which account to reconnect.");
        }
    }

    private static async Task SecondClient(string root)
    {
        using var first = new Connection(root, Endpoint, "main");
        using var second = new ClientWorker(root, Endpoint, "main");
        await Until(() => second.View.State == ConnectionState.InUse, 20);
        Require(!second.Refresh() && !second.Connect(), "Clicks were queued for a connection this client does not have.");
        second.UseSeparateConnection();
        await Until(() => second.View.State == ConnectionState.NotConnected);
        Require(second.View.SeparateConnection && second.View.Session is null, "The second client did not get its own connection.");
        await Until(() => second.CancelPairing());
    }
}

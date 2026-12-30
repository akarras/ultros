using System.Text.Json;
namespace Ultros.Client;

/// <summary>Another running game client holds this profile.</summary>
internal sealed class ProfileBusyException(IOException inner) : IOException("This connection is in use by another game client.", inner);

/// <summary>Owned by one serialized worker and one exclusively locked profile.</summary>
internal sealed class Connection : IDisposable
{
    private readonly FileStream profileLock;
    private readonly ProtectedCredentials credentials;
    private readonly string metadataPath;
    private readonly string lastDevicePath;
    private readonly Transport transport;
    private string? refresh;
    private string? access;
    private DateTimeOffset accessExpires;
    private TokenPair? pendingVerification;
    private DateTimeOffset nextRestore;
    private PairingChallenge? pairing;
    private DateTimeOffset nextPoll;
    private DateTimeOffset pairingExpires;
    private string? replacementAccount;
    private HashSet<string>? features;
    private DateTimeOffset featuresReadAt;
    internal string Directory { get; }
    internal UltrosEndpoint Endpoint => transport.Endpoint;
    internal DeviceSession? Session { get; private set; }
    internal bool Connected => access is not null;
    internal bool CanRestore => refresh is not null;
    /// <summary>An account is remembered, but only the player can sign it in again.</summary>
    internal bool NeedsReconnect => Session is not null && !Connected && refresh is null && pairing is null;
    internal bool UpdateRequired { get; private set; }
    internal string Status { get; private set; } = "Disconnected";
    internal string StorageMode => credentials.Mode;
    internal bool CanStaySignedIn => credentials.CanUsePlainFile;
    internal void SetStaySignedIn(bool allowed) => credentials.SetPlainFile(allowed, refresh);
    internal string? HumanCode => pairing?.UserCode;
    internal string VerificationUrl => Endpoint.At("/plugin/verify").AbsoluteUri;
    internal string ApprovalUrl => pairing?.VerificationUriComplete ?? VerificationUrl;
    internal bool HasScope(string scope) => Session?.Scopes.Contains(scope) == true;
    private sealed record Metadata(string Origin, DeviceSession Session);
    private sealed record LastDevice(string Origin, string Id);

    internal Connection(string root, UltrosEndpoint endpoint, string profile, HttpMessageHandler? handler = null, bool staySignedIn = false)
    {
        profile = AtomicFile.Profile(profile);
        Directory = Path.Combine(Path.GetFullPath(root), endpoint.Namespace, profile);
        System.IO.Directory.CreateDirectory(Directory);
        // Take the lock before touching credentials: they may belong to a running client.
        try { profileLock = new FileStream(Path.Combine(Directory, "owner.lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None); }
        catch (IOException error) when (error.GetType() == typeof(IOException)
            && (!OperatingSystem.IsWindows() || (error.HResult & 0xFFFF) is 32 or 33)) { throw new ProfileBusyException(error); }
        try { credentials = new ProtectedCredentials(Directory, endpoint, profile, staySignedIn); }
        catch { profileLock.Dispose(); throw; }
        metadataPath = Path.Combine(Directory, "session.json");
        lastDevicePath = Path.Combine(Directory, "last-device.json");
        transport = new Transport(endpoint, handler);
        try
        {
            if (File.Exists(metadataPath) && new FileInfo(metadataPath).Length <= 32 * 1024)
            {
                var saved = JsonSerializer.Deserialize<Metadata>(File.ReadAllBytes(metadataPath), Protocol.Json);
                if (saved?.Origin == endpoint.Origin.AbsoluteUri && ValidAccount(saved.Session.AccountId))
                    Session = saved.Session;
            }
        }
        catch { Status = "Remembered account metadata could not be loaded."; }
    }

    internal async Task Initialize(CancellationToken cancellation)
    {
        try
        {
            refresh = credentials.Load();
            if (refresh is not null) await Renew(cancellation).ConfigureAwait(false);
            else if (Session is not null) Status = "Reconnect to continue.";
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { throw; }
        catch (ApiFailure e) when(e.Status==426) { access=null;Status=e.Message; }
        catch { access = null; Status = CanRestore ? "Waiting for Ultros to restore this connection…" : "Your saved sign-in could not be restored. Reconnect to continue."; }
    }

    internal async Task<bool> Restore(CancellationToken cancellation, bool force = false)
    {
        if (Connected || !CanRestore || pairing is not null || !force && DateTimeOffset.UtcNow < nextRestore) return false;
        try { await Renew(cancellation).ConfigureAwait(false); }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { throw; }
        catch (ApiFailure e) when (e.Status == 426) { Status = e.Message; }
        catch { if (CanRestore) Status = "Waiting for Ultros to restore this connection…"; }
        return Connected;
    }

    internal async Task BeginPairing(string label, string[] scopes, CancellationToken cancellation)
    {
        await CheckServer(cancellation).ConfigureAwait(false);
        var replace = Connected;
        replacementAccount = replace ? Session?.AccountId : null;
        // Alert rules on the website point at the old connection. Naming it lets the
        // server move them, once the same account approves this one.
        var previous = !replace && Offers("previous-device") ? Session?.Id ?? RememberedDevice() : null;
        pairing = replace
            ? await Send<PairingChallenge>(HttpMethod.Post, "/api/v1/plugin/session/reauthorize", new { label, scopes }, cancellation).ConfigureAwait(false)
            : await transport.Send<PairingChallenge>(HttpMethod.Post, "/api/v1/plugin/pairings",
                previous is null ? new { label, scopes } : new { label, scopes, previous_device = previous }, null, cancellation).ConfigureAwait(false);
        if (pairing.VerificationUri != VerificationUrl || pairing.DeviceCode.Length != 43
            || pairing.UserCode.Length != 9 || pairing.ExpiresIn is < 1 or > 300 || pairing.Interval < 5
            || (pairing.VerificationUriComplete is { } complete && !ValidApprovalLink(complete, VerificationUrl, pairing.DeviceCode)))
        { pairing = null; throw new InvalidOperationException("The server returned an invalid pairing challenge."); }
        pairingExpires = DateTimeOffset.UtcNow.AddSeconds(pairing.ExpiresIn);
        nextPoll = DateTimeOffset.UtcNow.AddSeconds(pairing.Interval);
        Status = "Approve this connection in your browser.";
    }
    internal static bool ValidApprovalLink(string complete, string verificationUrl, string deviceCode)
    {
        if (!Uri.TryCreate(complete, UriKind.Absolute, out var uri) || uri.GetLeftPart(UriPartial.Path) != verificationUrl
            || uri.Query.Length != 0 || !uri.Fragment.StartsWith("#pair=", StringComparison.Ordinal)) return false;
        var token = uri.Fragment[6..];
        if (token.Length != 43 || token == deviceCode || token.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not '-' and not '_')) return false;
        try
        {
            var decoded = Convert.FromBase64String(token.Replace('-', '+').Replace('_', '/') + "=");
            return decoded.Length == 32 && Convert.ToBase64String(decoded).TrimEnd('=').Replace('+', '-').Replace('/', '_') == token;
        }
        catch (FormatException) { return false; }
    }
    internal void CancelPairing() { pairing = null; replacementAccount = null; Status = Connected ? "Connected" : "Disconnected"; }

    internal async Task<bool> PollPairing(CancellationToken cancellation)
    {
        if (pairing is null || DateTimeOffset.UtcNow < nextPoll) return false;
        if (DateTimeOffset.UtcNow >= pairingExpires) { CancelPairing(); Status = "The approval request expired. Connect again."; return false; }
        var pending = pairing;
        var abandoned = replacementAccount is null ? refresh : null;
        try
        {
            var pair = await transport.Send<TokenPair>(HttpMethod.Post, "/api/v1/plugin/pairings/poll",
                new { device_code = pending.DeviceCode }, null, cancellation).ConfigureAwait(false);
            pairing = null;
            await StoreIssued(pair, replacementAccount, cancellation).ConfigureAwait(false);
            pairing = null; replacementAccount = null;
            if (abandoned is not null) await TryRevoke(abandoned).ConfigureAwait(false);
            try { if (File.Exists(lastDevicePath)) File.Delete(lastDevicePath); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
            return true;
        }
        catch (ApiFailure error) when (error.Code is "authorization_pending" or "slow_down" || error.Status == 429)
        {
            nextPoll = DateTimeOffset.UtcNow.AddSeconds(Math.Max(pending.Interval, error.RetryAfter > 0 ? error.RetryAfter : 5));
        }
        catch (Exception error) when (error is HttpRequestException or ApiFailure { Status: >= 500 })
        {
            nextPoll = DateTimeOffset.UtcNow.AddSeconds(Math.Max(10, pending.Interval));
            if (pendingVerification is null) Status = "Waiting for Ultros. Your approval request is still open.";
        }
        catch (OperationCanceledException) when (!cancellation.IsCancellationRequested)
        {
            nextPoll = DateTimeOffset.UtcNow.AddSeconds(10);
            if (pendingVerification is null) Status = "Waiting for Ultros. Your approval request is still open.";
        }
        catch
        {
            pairing = null; replacementAccount = null;
            Status = "The connection was denied or expired. Connect again.";
            throw;
        }
        return false;
    }

    internal async Task StoreIssued(TokenPair pair, string? expectedAccount, CancellationToken cancellation)
    {
        if (pair.TokenType != "Bearer" || pair.AccessToken.Length > 128 || pair.RefreshToken.Length > 128
            || !pair.AccessToken.StartsWith("ult_a1.") || !pair.RefreshToken.StartsWith("ult_r1.")
            || pair.ExpiresIn is < 1 or > 900 || !ValidAccount(pair.AccountId)
            || expectedAccount is not null && pair.AccountId != expectedAccount)
        {
            await Forget(pair.RefreshToken).ConfigureAwait(false);
            throw new InvalidOperationException("Ultros returned an invalid or different-account grant.");
        }
        try
        {
            credentials.Save(pair.RefreshToken);
            refresh = pair.RefreshToken;
            access = null;
            accessExpires = DateTimeOffset.UtcNow.AddSeconds(pair.ExpiresIn);
            pendingVerification = pair;
        }
        catch
        {
            await Forget(pair.RefreshToken).ConfigureAwait(false);
            throw new InvalidOperationException("The issued session could not be verified and saved. Reconnect.");
        }
        await VerifyIssued(cancellation).ConfigureAwait(false);
    }

    private async Task VerifyIssued(CancellationToken cancellation)
    {
        var pair = pendingVerification ?? throw new InvalidOperationException("No issued session to verify.");
        DeviceSession actual;
        try { actual = await transport.Send<DeviceSession>(HttpMethod.Get, "/api/v1/plugin/session", null, pair.AccessToken, cancellation).ConfigureAwait(false); }
        catch (Exception error) when (error is HttpRequestException or OperationCanceledException || error is ApiFailure { Status: >= 500 or 429 })
        {
            // The rotation result is known and its NEW credential is saved.
            // A read outage must not revoke its family or retry the old token.
            nextRestore = DateTimeOffset.UtcNow.AddSeconds(15);
            Status = "Waiting for Ultros to verify the saved connection…";
            throw;
        }
        catch { await Forget(pair.RefreshToken).ConfigureAwait(false); throw; }
        try
        {
            if (actual.AccountId != pair.AccountId || actual.Id != pair.DeviceId)
                throw new InvalidOperationException("The authenticated device identity changed.");
            AtomicFile.Write(metadataPath, JsonSerializer.SerializeToUtf8Bytes(new Metadata(Endpoint.Origin.AbsoluteUri, actual), Protocol.Json));
            Session = actual; access = pair.AccessToken; pendingVerification = null; Status = "Connected";
        }
        catch { await Forget(pair.RefreshToken).ConfigureAwait(false); throw; }
    }

    private async Task Forget(string token)
    {
        access = null; refresh = null; pendingVerification = null;
        await TryRevoke(token).ConfigureAwait(false);
        try { credentials.Clear(); } catch { }
        Status = "This sign-in is no longer valid. Reconnect to continue.";
    }

    internal async Task Renew(CancellationToken cancellation)
    {
        nextRestore = DateTimeOffset.UtcNow.AddSeconds(15);
        if (pendingVerification is not null && DateTimeOffset.UtcNow < accessExpires.AddSeconds(-45))
        {
            await VerifyIssued(cancellation).ConfigureAwait(false); return;
        }
        pendingVerification = null;
        access = null;
        var old = refresh ?? throw new InvalidOperationException("Connect this game profile first.");
        // No rotation has been sent yet: an offline server or maintenance
        // response here leaves the original credential safe to restore later.
        await CheckServer(cancellation).ConfigureAwait(false);
        cancellation.ThrowIfCancellationRequested();
        TokenPair pair;
        try
        {
            pair = await transport.Send<TokenPair>(HttpMethod.Post, "/api/v1/plugin/session/refresh",
                new { refresh_token = old }, null, cancellation).ConfigureAwait(false);
        }
        catch (ApiFailure error) when(error.Status==426)
        {
            // Compatibility rejected the POST before it consumed the old token.
            // A successful preflight does not prevent a minimum-version change.
            access=null;UpdateRequired=true;Status=error.Message;throw;
        }
        catch (Exception error) when (Offers("refresh-recovery") && Uncertain(error))
        {
            // The server may have used this token already. For an hour it accepts the
            // same token again, provided nothing ever used the replacement it issued.
            var wait = error is ApiFailure failure ? Math.Max(15, failure.RetryAfter) : 15;
            nextRestore = DateTimeOffset.UtcNow.AddSeconds(wait);
            Status = "Waiting for Ultros to restore this connection…";
            throw;
        }
        catch
        {
            await Forget(old).ConfigureAwait(false);
            throw;
        }
        // Once a usable pair arrives, only its new generation may be retained
        // or revoked. Verification failures must never revoke the old token.
        await StoreIssued(pair, Session?.AccountId, cancellation).ConfigureAwait(false);
    }

    internal async Task<T> Send<T>(HttpMethod method, string path, object? body, CancellationToken cancellation)
    {
        if (access is null || DateTimeOffset.UtcNow >= accessExpires.AddSeconds(-45))
            await Renew(cancellation).ConfigureAwait(false);
        try { return await transport.Send<T>(method, path, body, access, cancellation).ConfigureAwait(false); }
        catch (ApiFailure error) when (error.Status == 401)
        {
            await Renew(cancellation).ConfigureAwait(false);
            return await transport.Send<T>(method, path, body, access, cancellation).ConfigureAwait(false);
        }
    }
    internal Task<T> Public<T>(string path, CancellationToken cancellation) => transport.Send<T>(HttpMethod.Get, path, null, null, cancellation);
    private static bool Uncertain(Exception error) => error is HttpRequestException or OperationCanceledException or IOException or JsonException
        or ApiFailure { Status: 408 or 429 or >= 500 };

    /// <summary>Refuse an incompatible server, and note which optional features this one offers.</summary>
    private async Task CheckServer(CancellationToken cancellation)
    {
        try
        {
            using var capabilities = await Public<JsonDocument>("/api/v1/plugin/capabilities", cancellation).ConfigureAwait(false);
            ReadFeatures(capabilities.RootElement);
            ClientBuild.CheckCapabilities(capabilities.RootElement);
            UpdateRequired = false;
        }
        catch (ApiFailure error) when (error.Status == 426) { UpdateRequired = true; throw; }
    }
    private void ReadFeatures(JsonElement root)
    {
        features = root.TryGetProperty("features", out var list) && list.ValueKind == JsonValueKind.Array
            ? list.EnumerateArray().Where(feature => feature.ValueKind == JsonValueKind.String).Select(feature => feature.GetString()!).ToHashSet(StringComparer.Ordinal)
            : [];
        featuresReadAt = DateTimeOffset.UtcNow;
    }
    private bool Offers(string feature) => features?.Contains(feature) == true;

    /// <summary>A missing feature is checked again sooner, because a server upgrade can add it at any time.</summary>
    internal async Task<bool> Supports(string feature, CancellationToken cancellation)
    {
        var age = DateTimeOffset.UtcNow - featuresReadAt;
        if (features is null || age >= TimeSpan.FromSeconds(Offers(feature) ? 300 : 60))
        {
            using var capabilities = await Public<JsonDocument>("/api/v1/plugin/capabilities", cancellation).ConfigureAwait(false);
            ReadFeatures(capabilities.RootElement);
        }
        return Offers(feature);
    }
    private async Task<string> CurrentAccess(CancellationToken cancellation)
    {
        if (access is null || DateTimeOffset.UtcNow >= accessExpires.AddSeconds(-45)) await Renew(cancellation).ConfigureAwait(false);
        return access!;
    }
    internal async Task<ListFeed?> SubscribeList(int list, Action wake, CancellationToken cancellation) =>
        await Supports("list-stream", cancellation).ConfigureAwait(false)
            ? new ListFeed(transport, await CurrentAccess(cancellation).ConfigureAwait(false), list, wake, cancellation) : null;
    internal async Task<NotificationFeed?> SubscribeNotifications(Action wake, CancellationToken cancellation) =>
        await Supports("notification-stream", cancellation).ConfigureAwait(false)
            ? new NotificationFeed(transport, await CurrentAccess(cancellation).ConfigureAwait(false), wake, cancellation) : null;

    private string? RememberedDevice()
    {
        try
        {
            if (!File.Exists(lastDevicePath) || new FileInfo(lastDevicePath).Length > 1024) return null;
            var last = JsonSerializer.Deserialize<LastDevice>(File.ReadAllBytes(lastDevicePath), Protocol.Json);
            return last?.Origin == Endpoint.Origin.AbsoluteUri && last.Id is { Length: > 0 and <= 128 } ? last.Id : null;
        }
        catch (Exception error) when (error is IOException or JsonException or UnauthorizedAccessException) { return null; }
    }
    private void RememberDevice(string id)
    {
        // An identifier only, no account or credential. Failing to save it costs the player nothing else.
        try { AtomicFile.Write(lastDevicePath, JsonSerializer.SerializeToUtf8Bytes(new LastDevice(Endpoint.Origin.AbsoluteUri, id), Protocol.Json)); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }
    internal async Task Disconnect()
    {
        pairing = null;
        if (refresh is not null) await TryRevoke(refresh).ConfigureAwait(false);
        if (Session is { } ended) RememberDevice(ended.Id);
        access = null; refresh = null; pendingVerification = null; Session = null;
        credentials.Clear();
        if (File.Exists(metadataPath)) File.Delete(metadataPath);
        Status = "Disconnected";
    }
    internal async Task RevokeMemoryOnlyOnExit()
    {
        pairing = null;
        if (!credentials.CanPersist && refresh is not null) await TryRevoke(refresh).ConfigureAwait(false);
    }
    private async Task TryRevoke(string token)
    {
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(3));
        try { _ = await transport.Send<bool>(HttpMethod.Post, "/api/v1/plugin/session/revoke", new { refresh_token = token }, null, timeout.Token).ConfigureAwait(false); }
        catch { }
    }
    private static bool ValidAccount(string value) => ulong.TryParse(value, out var id) && id > 0 && id.ToString() == value;
    public void Dispose() { access = null; refresh = null; pendingVerification = null; pairing = null; transport.Dispose(); profileLock.Dispose(); }
}

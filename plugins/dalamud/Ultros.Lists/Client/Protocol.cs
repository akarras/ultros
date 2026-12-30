using System.Text.Json;
using System.Text.Json.Serialization;
namespace Ultros.Client;

internal static class Protocol
{
    internal static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        PropertyNameCaseInsensitive = false,
        MaxDepth = 64,
    };
    internal static readonly string[] NotificationScopes = ["notifications:read", "notifications:ack", "notifications:mark-read"];
    internal static readonly string[] DefaultScopes = [.. NotificationScopes, "lists:read", "lists:write", "retainers:read", "retainers:register", "retainers:upload", "gil:read", "gil:write"];
}

internal sealed class PairingChallenge
{
    public string DeviceCode { get; init; } = "";
    public string UserCode { get; init; } = "";
    public string VerificationUri { get; init; } = "";
    public string? VerificationUriComplete { get; init; }
    public int ExpiresIn { get; init; }
    public int Interval { get; init; }
    public override string ToString() => "[Pairing credentials redacted]";
}
internal sealed class TokenPair
{
    public string AccessToken { get; init; } = "";
    public string RefreshToken { get; init; } = "";
    public string TokenType { get; init; } = "";
    public int ExpiresIn { get; init; }
    public string DeviceId { get; init; } = "";
    public string AccountId { get; init; } = "";
    public string AccountName { get; init; } = "";
    public string[] Scopes { get; init; } = [];
    public override string ToString() => "[Device credentials redacted]";
}
public sealed record DeviceSession(string Id, string Label, string AccountId, string AccountName, string[] Scopes,
    DateTimeOffset CreatedAt, DateTimeOffset LastSeenAt, DateTimeOffset ExpiresAt, int? EndpointId);
public sealed record ObservedRetainer(string ContentId, string Name, int? City,
    [property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)] int? GameOrder = null,
    [property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)] bool? Available = null);
public sealed record ObservedCharacter(string ContentId, string Name, int HomeWorld, ObservedRetainer[] Retainers);
public sealed record PrivateRetainer(string Id, string Name, int? City, bool Registered, long Revision, DateTimeOffset ObservedAt, bool GroupingConflict, int? PublicRetainerId = null,
    int? GameOrder = null, bool? Available = null, bool Disabled = false);
public sealed record UnverifiedCharacter(string Id, string Name, int HomeWorld, bool Registered, bool Verified,
    bool UploadEnabled, long CaptureEpoch, DateTimeOffset ObservedAt, PrivateRetainer[] Retainers);
public sealed record PrivateListing(byte Slot, int ItemId, bool Hq, int Quantity, long UnitPrice);
public sealed record ListingCapture(string CaptureId, long BaseRevision, long CaptureEpoch, DateTimeOffset ObservedAt, bool Complete, PrivateListing[] Listings);
public sealed record CaptureReceipt(long Revision, string Hash);
public sealed record RetainerSnapshot(string RetainerId, long Revision, DateTimeOffset ReceivedAt, DateTimeOffset ObservedAt, PrivateListing[] Listings);
public sealed record RetainerPriceLookup(string RetainerId, string Name, int WorldId, string WorldName, string Source,
    DateTimeOffset? ObservedAt, DateTimeOffset FetchedAt, RetainerPriceQuote[] Listings);
public sealed record RetainerPriceQuote(byte Slot, int ItemId, bool Hq, int Quantity, long CurrentPrice,
    long? CompetitorPrice, DateTimeOffset? MarketCheckedAt, long? SuggestedPrice, string Status)
{
    // A window left open cannot keep offering a once-fresh cached suggestion.
    public bool CanSuggest(DateTimeOffset now)=>Status=="fresh"&&SuggestedPrice is >=1 and <=999_999_999
        &&CompetitorPrice is >=1 and <=999_999_999&&MarketCheckedAt is { } checkedAt
        &&checkedAt>=now.AddMinutes(-30)&&checkedAt<=now.AddMinutes(1);
}
public sealed record GameAction(string Kind, int? ItemId, int? ListId);
public sealed record GameDelivery(string Id, long? EventId, string Kind, string Title, string Body, GameAction Action, DateTimeOffset ExpiresAt);
internal sealed record DeliveryBatch(GameDelivery[] Deliveries, int PollAfterMs);
public sealed record RemoteList(int Id, long Owner, string Name, JsonElement WdrFilter);
public sealed record ListAccess(RemoteList List, string Permission, string? OwnerName)
{
    public bool CanWrite => Permission is "Write" or "Owner";
}
public sealed record MarketRow(int WorldId, string Retainer, bool Hq, int Quantity, long UnitPrice);
public sealed record MarketView(int ItemId, string Scope, MarketRow[] Listings, string Status, DateTimeOffset? FetchedAt = null);
public sealed record SaleRow(bool Hq, int Quantity, long UnitPrice, string SoldAt, int WorldId = 0);

public static class GilCategory
{
    public const string RetainerSale = "retainer_sale";
    public const string MarketPurchase = "market_purchase";
    public const string VendorBuy = "vendor_buy";
    public const string VendorSell = "vendor_sell";
    public const string Teleport = "teleport";
    public const string Repair = "repair";
    public const string Meld = "meld";
    public const string QuestDuty = "quest_duty";
    public const string Trade = "trade";
    public const string Mail = "mail";
    public const string RetainerTransfer = "retainer_transfer";
    public const string FcChest = "fc_chest";
    public const string Other = "other";

    public static bool IsTransfer(string category) => category is RetainerTransfer or FcChest;

    /// <summary>The ledger filters players think in, rather than thirteen separate categories.</summary>
    public static string[] For(GilLedgerKind kind, bool transfers) => kind switch
    {
        GilLedgerKind.Sales => [RetainerSale, VendorSell],
        GilLedgerKind.Purchases => [MarketPurchase, VendorBuy],
        GilLedgerKind.Upkeep => [Teleport, Repair, Meld],
        GilLedgerKind.Other => transfers
            ? [QuestDuty, Trade, Mail, Other, RetainerTransfer, FcChest]
            : [QuestDuty, Trade, Mail, Other],
        _ => [],
    };

    public static string Label(string category) => category switch
    {
        RetainerSale => "Retainer Sale",
        MarketPurchase => "Market Purchase",
        VendorBuy => "Vendor Buy",
        VendorSell => "Vendor Sell",
        Teleport => "Teleport",
        Repair => "Repair",
        Meld => "Materia Meld",
        QuestDuty => "Quest / Duty",
        Trade => "Trade",
        Mail => "Moogle Mail",
        RetainerTransfer => "Retainer Transfer",
        FcChest => "FC Chest",
        _ => "Other",
    };
}

public sealed record ObservedRetainerGil(string ContentId, string Name, long Gil);
public sealed record GilSnapshotUpload(string SnapshotId, DateTimeOffset ObservedAt, long PocketGil,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] ObservedRetainerGil[]? Retainers = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] GilSaleReceipt[]? Sales = null);
public sealed record GilEventUpload(string EventId, DateTimeOffset ObservedAt, string Category, long PocketDelta, long RetainerDelta,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? RetainerName = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? ItemId = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Hq = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? Quantity = null);
public sealed record GilSyncBatch(string OperationId, string CharacterContentId, string CharacterName, int HomeWorld,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? GilEpoch,
    GilSnapshotUpload[] Snapshots, GilEventUpload[] Events);
public sealed record GilSyncReceipt(string CharacterId, long GilEpoch, int AcceptedSnapshots, int AcceptedEvents,
    long PocketGil, long RetainerGil, long TotalGil);
public sealed record GilRetainerSummary(string Id, string Name, long Gil, DateTimeOffset ObservedAt);
public sealed record GilCharacterSummary(string Id, string Name, int HomeWorld, int? ClaimedCharacterId,
    bool GilEnabled, long GilEpoch, long PocketGil, long RetainerGil, long TotalGil,
    GilRetainerSummary[] Retainers, long PeriodNet, long PeriodEarned, long PeriodSpent, DateTimeOffset? LastObservedAt);
// The snake_case policy does not separate digits ("net24h"), but the server does.
public sealed record GilOverview(bool HasData, long TotalGil, long PocketGil, long RetainerGil,
    [property: JsonPropertyName("net_24h")] long Net24h,
    [property: JsonPropertyName("net_7d")] long Net7d,
    [property: JsonPropertyName("net_30d")] long Net30d,
    GilCharacterSummary[] Characters);

/// <summary>One row of the synced account ledger. SoldAt is the actual sale time, when a sale receipt had one.</summary>
public sealed record GilLedgerEvent(string Id, string CharacterId, string CharacterName, int HomeWorld,
    DateTimeOffset ObservedAt, string Category, long PocketDelta, long RetainerDelta, long NetDelta,
    string? RetainerName = null, int? ItemId = null, bool? Hq = null, int? Quantity = null,
    DateTimeOffset? SoldAt = null, string? SaleSource = null);
internal sealed record GilLedgerReply(GilLedgerEvent[] Events, bool HasMore);
internal sealed record GilLedgerQuery(int Limit, int Offset,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? CharacterId,
    string[] Categories, bool IncludeTransfers);

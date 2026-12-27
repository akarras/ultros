using System.Buffers.Binary;
using System.Text.RegularExpressions;

namespace Ultros.Client;

/// <summary>Private, structured evidence only. The game does not name a retainer in live notices.</summary>
public sealed record GilSaleReceipt(DateTimeOffset SoldAt, int ItemId, bool Hq, int? Quantity,
    long NetGil, string? RetainerName);

public static partial class GilSales
{
    // LogMessage 745/748. Require a separate game item link and the proceeds
    // phrase. In Japanese the earlier gil figure is the asking price.
    [GeneratedRegex(@"(?:markets? (?:has|have) sold for |pour |für |verkauft und |が売れ、)([0-9]{1,3}(?:[,. \u00a0\u202f][0-9]{3}){1,2}|[0-9]{1,9})\s*(?:gils?\b|ギル)", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
    private static partial Regex Proceeds();

    [GeneratedRegex(@"(?:^(?:The |Un servant a vendu |Dein Gehilfe hat )?|×)([1-9][0-9]{0,2})(?:\s|が売れ)")]
    private static partial Regex StackSize();

    public static GilSaleReceipt? Notification(string text, int itemId, bool hq, DateTimeOffset now)
    {
        if (text.Length is 0 or > 1024 || itemId <= 0) return null;
        var match = Proceeds().Match(text);
        if (!match.Success || match.NextMatch().Success) return null;
        var digits = string.Concat(match.Groups[1].Value.Where(char.IsAsciiDigit));
        if (!long.TryParse(digits, out var net) || net is <= 0 or > 999_999_999) return null;
        var size = StackSize().Match(text);
        int? quantity = size.Success ? int.Parse(size.Groups[1].Value) : null;
        return new GilSaleReceipt(now, itemId, hq, quantity, net, null);
    }

    public const int HistorySize = 8 + 20 * 52;

    // Retainer history contains the actual after-fee stack total. Read only the
    // numerical fields. The buyer string is deliberately never decoded.
    public static GilSaleReceipt[] History(ReadOnlySpan<byte> data, string retainer,
        DateTimeOffset since, DateTimeOffset now)
    {
        if (data.Length != HistorySize || retainer.Length is < 1 or > 64) return [];
        var sales = new List<GilSaleReceipt>(20);
        for (var offset = 8; offset < data.Length; offset += 52)
        {
            var row = data.Slice(offset, 19);
            var id = BinaryPrimitives.ReadUInt32LittleEndian(row);
            if (id == 0) break;
            var net = BinaryPrimitives.ReadUInt32LittleEndian(row[4..]);
            var sold = DateTimeOffset.FromUnixTimeSeconds(BinaryPrimitives.ReadUInt32LittleEndian(row[8..]));
            var quantity = BinaryPrimitives.ReadUInt32LittleEndian(row[12..]);
            if (id > int.MaxValue || net is 0 or > 999_999_999 || quantity is 0 or > 999
                || row[16] > 1 || row[18] > 1 || sold > now) return [];
            if (row[18] == 1 || sold < since || sold < now.AddDays(-30)) continue;
            sales.Add(new GilSaleReceipt(sold, (int)id, row[16] == 1, (int)quantity, net, retainer));
        }
        return [.. sales];
    }
}

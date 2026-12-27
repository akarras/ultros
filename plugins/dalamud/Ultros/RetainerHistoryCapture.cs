using Dalamud.Game.ClientState.Conditions;
using Dalamud.Hooking;
using FFXIVClientStructs.FFXIV.Client.Game;
using Ultros.Client;

namespace UltrosPlugin;

/// <summary>Passive observer for the player's own View sale history response.</summary>
internal sealed unsafe class RetainerHistoryCapture : IDisposable
{
    // This response is not described by FFXIVClientStructs. Pin *both* versions
    // after verifying the callback ABI, length and row layout in game. A new
    // package compatibility file alone must never turn this reader on.
    private static readonly HashSet<(string Build, string Structs)> Verified = [];
    private delegate nint ProcessHistory(nint agent, nint response);
    private readonly Hook<ProcessHistory>? hook;
    private readonly Func<bool> authorized;
    private readonly Action<string, ReadOnlySpan<byte>> observe;

    internal RetainerHistoryCapture(RetainerCapture reader, Func<bool> authorized,
        Action<string, ReadOnlySpan<byte>> observe)
    {
        this.authorized = authorized;
        this.observe = observe;
        if (!reader.Compatible || reader.GameBuild is not { } build || reader.ClientStructsHash is not { } hash
            || !Verified.Contains((build, hash))) return;
        try
        {
            hook = Plugin.Interop.HookFromSignature<ProcessHistory>("40 53 56 57 41 57 48 83 EC 38 48 8B F1", Receive);
            hook.Enable();
        }
        catch
        {
            hook?.Dispose();
            hook = null;
            Plugin.Log.Warning("Retainer history unavailable. Other gil capture remains active.");
        }
    }

    private nint Receive(nint agent, nint response)
    {
        try
        {
            if (response != 0 && Plugin.Framework.IsInFrameworkUpdateThread && authorized()
                && Plugin.Condition[ConditionFlag.OccupiedSummoningBell])
            {
                var manager = RetainerManager.Instance();
                if (manager != null && manager->IsReady && manager->RetainerObjectId != 0)
                {
                    var active = manager->GetActiveRetainer();
                    if (active != null && active->RetainerId != 0 && active->RetainerId == manager->LastSelectedRetainerId)
                        observe(active->NameString, new ReadOnlySpan<byte>((void*)response, GilSales.HistorySize));
                }
            }
        }
        catch { /* Do not interrupt game processing on a transient read. */ }
        return hook!.Original(agent, response);
    }

    public void Dispose() => hook?.Dispose();
}

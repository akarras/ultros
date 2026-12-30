using System.Collections.Concurrent;
using System.Text.Json;
using System.Threading.Channels;
using Ultros.Lists;
namespace Ultros.Client;

public sealed record EstimateAllocation(int WorldId, long PricePerUnit, bool Hq, int Units);
public sealed record EstimateWorldTotal(int WorldId, long Total, long Units, int Listings);
public sealed record CartEstimate(string Version, string Scope, DateTimeOffset ObservedAt, long Total, bool Incomplete, long UnpricedUnits, EstimateLine[] Lines,
    EstimateWorldTotal[]? WorldTotals = null);
public sealed record EstimateLine(int ItemId, bool? Hq, int Remaining, int PricedUnits, long Total, string Status,
    long? UnitPrice = null, EstimateAllocation[]? Allocations = null);
public sealed record ClientView(bool Connected, string Status, string StorageMode, string? HumanCode, string VerificationUrl,
    DeviceSession? Session, ListAccess[] Lists, int? SelectedList, CartView? Cart, bool CanEdit, UnverifiedCharacter[] Characters,
    GameDelivery[] Inbox, MarketView? Market, SaleRow[] Sales, CartEstimate? Estimate, string[] Scopes, string PriceRegion = "", string NotificationTransport = "Polling", string RosterStatus = "", bool Registering = false, string? ApprovalUrl = null,
    Guid? CartInstance = null, long RecoveryRevision = 0, string[]? ReadNotificationIds = null,
    RetainerSnapshot[]? RetainerSnapshots = null, bool RefreshingRetainers = false, string ListTransport = "Periodic refresh", bool RetainerPreferences = false,
    bool Estimating = false, IReadOnlyDictionary<string, DateTimeOffset>? NotificationReceivedAt = null,
    GilOverview? GilSummary = null, bool GilTrackingSupported = false, bool RefreshingGil = false, string GilStatus = "", int PendingGilUploads = 0,
    ConnectionState State = ConnectionState.Starting, bool CanStaySignedIn = false, bool StaySignedIn = false, bool SeparateConnection = false,
    GilLedgerView? GilLedger = null, bool GilLedgerSupported = false, string[]? PendingGilEventIds = null,
    IReadOnlyDictionary<string, RetainerPriceLookup>? RetainerPrices = null)
{
    public override string ToString() => $"ClientView {{ Connected = {Connected}, pairing credentials redacted }}";
}

/// <summary>What the player can do about the connection right now.</summary>
public enum ConnectionState
{
    Starting,
    /// <summary>Another running game client holds this connection.</summary>
    InUse,
    NotConnected,
    /// <summary>Waiting for the player to approve in the browser.</summary>
    Approving,
    /// <summary>Signed in, but the server cannot be reached. Retries on its own.</summary>
    Retrying,
    /// <summary>The account is remembered, but only the player can sign in again.</summary>
    NeedsReconnect,
    UpdateRequired,
    Connected,
}

/// <summary>One background owner of HTTP, disk and native documents. UI submits bounded commands.</summary>
public sealed class ClientWorker : IDisposable
{
    private readonly Channel<Func<Task>> commands = Channel.CreateBounded<Func<Task>>(64);
    private readonly ConcurrentQueue<GameDelivery> toasts = new();
    private readonly CancellationTokenSource stop = new();
    private readonly Task running;
    private readonly string root;
    private readonly UltrosEndpoint endpoint;
    private readonly string profile;
    private readonly ICraftRecipeSource? recipeSource;
    private Connection? connection;
    private ConnectedCart? cart;
    private ListAccess[] lists = [];
    private UnverifiedCharacter[] characters = [];
    private RetainerSnapshot[]? retainerSnapshots;
    private bool refreshingRetainers;
    private bool retainerPreferences;
    private GilOverview? gilSummary;
    private GilOutbox? gilOutbox;
    private string? gilOutboxAccount;
    private bool gilTrackingSupported;
    private GilLedgerView? gilLedger;
    private GilLedgerFilter? wantedLedger;
    private long ledgerWatchedAt;
    private int moreLedger;
    private bool gilLedgerSupported, ledgerStale;
    private DateTimeOffset nextLedger;
    private readonly Dictionary<string,(long Revision,DateTimeOffset At)> pricesRead=[];
    private IReadOnlyDictionary<string,RetainerPriceLookup>? retainerPrices;
    private long pricesWatchedAt;
    private DateTimeOffset nextPrices;
    private bool staySignedIn;
    private volatile bool separateConnection;
    private volatile bool inUse;
    private string? usedProfile;
    private ConnectionState lastState;
    private bool refreshingGil;
    private string gilStatus = "";
    private DateTimeOffset nextGilFlush;
    private NotificationHistory? history;
    private readonly HashSet<string> queuedToasts = [];
    private MarketView? market;
    private SaleRow[] sales = [];
    private CartEstimate? estimate;
    private WorldDirectory? worlds;
    private string priceRegion="";
    private NotificationFeed? notificationFeed;
    private ListFeed? listFeed;
    private sealed record ListFeedTarget(string Device,string Account,int List,Guid Instance);
    private ListFeedTarget? listFeedTarget;
    private int listFeedGeneration,listWake,listFeedReady,listFeedFailures;
    private DateTimeOffset nextListFeed;
    private DateTimeOffset nextFeed;
    private int notificationWake,feedReady;
    private string status = "Starting…";
    private string rosterStatus = "";
    private bool registering;
    private bool estimating;
    private DateTimeOffset nextNotifications, nextLists, nextCart;
    private DateTimeOffset nextEstimate = DateTimeOffset.MaxValue;
    private string? loadedDevice;
    private int queuedCaptures;
    private int captureGeneration;
    public void CancelQueuedCaptures()=>Interlocked.Increment(ref captureGeneration);
    private int inventoryGeneration;
    private int inventoryBatchReserved;
    private PendingInventory? pendingInventory;
    private DateTimeOffset nextInventory;
    private sealed record PendingInventory(ListEditTarget Target, int Generation, ProjectProgressBatch Batch);
    public int InventoryGeneration=>Volatile.Read(ref inventoryGeneration);
    public void CancelQueuedInventory()=>Interlocked.Increment(ref inventoryGeneration);
    private ClientView view;
    public ClientView View => Volatile.Read(ref view);
    public ClientWorker(string root, UltrosEndpoint endpoint, string profile, ICraftRecipeSource? recipeSource = null,
        bool staySignedIn = false, bool separateConnection = false)
    {
        this.root=root;this.endpoint=endpoint;this.profile=profile;this.recipeSource=recipeSource;
        this.staySignedIn=staySignedIn;this.separateConnection=separateConnection;
        view=new(false,status,"",null,endpoint.At("/plugin/verify").AbsoluteUri,null,[],null,null,false,[],[],null,[],null,[]);
        running=Task.Run(Run);
    }
    // Nothing can run until this client has a connection of its own. Refusing now is
    // better than doing old clicks when the other game client closes, hours later.
    private bool Offer(Func<Task> action) => !inUse && commands.Writer.TryWrite(action);
    /// <summary>
    /// Ask the server for an approval request and open it in the browser. Reconnecting keeps
    /// the name and permissions the player already chose. A first connection asks for every
    /// feature, and the approval page is where anything can be left out.
    /// </summary>
    public bool Connect(string? label = null, Action<string>? open = null) => RequestApproval(label, [], false, open);

    /// <summary>Ask for more permissions on the current connection, keeping the ones it has.</summary>
    public bool Authorize(string[] scopes, Action<string>? open = null) => RequestApproval(null, scopes, false, open);

    /// <summary>Open the approval page with every feature available to choose from.</summary>
    public bool ReviewPermissions(Action<string>? open = null) => RequestApproval(null, [], true, open);

    private bool RequestApproval(string? label, string[] additional, bool all, Action<string>? open)
    {
        CancelQueuedInventory();
        return Offer(async () => {
            var session=connection!.Session;
            var name=!string.IsNullOrWhiteSpace(label)?label.Trim():session?.Label is { Length: > 0 } existing?existing:DefaultLabel;
            var scopes=all||session?.Scopes is not { Length: > 0 } current?Protocol.DefaultScopes:[..current.Union(additional)];
            await connection.BeginPairing(name,scopes,stop.Token);
            // The server can offer a link that fills in the code. Show progress first: opening
            // a browser can take the focus away from the game.
            status=connection.Status;Publish();
            open?.Invoke(connection.ApprovalUrl);
        });
    }
    public const string DefaultLabel="My game client";

    /// <summary>Keep or stop keeping this sign-in in an ordinary file, where Windows protection does not exist.</summary>
    public bool SetStaySignedIn(bool allowed)=>Offer(()=>{
        staySignedIn=allowed;
        connection!.SetStaySignedIn(allowed);
        status=allowed?"You’ll stay signed in after restarting the game.":"The saved sign-in file was deleted. You’ll need to reconnect after restarting the game.";
        return Task.CompletedTask;
    });

    /// <summary>Stop waiting for the other game client and use a second connection on this one.</summary>
    public void UseSeparateConnection()=>separateConnection=true;
    public bool CancelPairing()=>Offer(()=>{connection!.CancelPairing();return Task.CompletedTask;});
    public bool Disconnect(){CancelQueuedInventory();return Offer(async()=>{
        try{CloseCart();}
        catch(Exception){status="Disconnect paused: unsaved list edits could not be saved. Retry saving, then disconnect. Your connection and edits are still available.";return;}
        await StopFeed();
        await StopListFeed();
        await connection!.Disconnect();lists=[];characters=[];history=null;loadedDevice=null;estimate=null;nextEstimate=DateTimeOffset.MaxValue;rosterStatus="";
        ClearRetainerState();
        ClearGilState();gilOutbox=null;gilOutboxAccount=null;
        while(toasts.TryDequeue(out _)){}queuedToasts.Clear();CancelQueuedCaptures();
        status="Disconnected. Saved cart work remains bound to its original account and server.";
    });}
    public bool Refresh()=>Offer(async()=>{await connection!.Restore(stop.Token,true);await RefreshAccount();nextNotifications=DateTimeOffset.MinValue;nextCart=DateTimeOffset.MinValue;});
    public bool SelectList(int id){CancelQueuedInventory();return Offer(()=>OpenList(id));}
    private void CloseCart()
    {
        // Keep the live document if its checkpoint cannot be written. This also
        // fences a new device/account from replacing unsaved work during pairing.
        if(cart?.Document.View.AwaitingPersist==true)cart.Save();
        Interlocked.Increment(ref listFeedGeneration);
        cart?.Dispose();cart=null;
    }
    private bool SessionReady()=>connection?.Connected==true&&loadedDevice==connection.Session?.Id;
    private async Task OpenList(int id)
    {
        CancelQueuedInventory();
        if(!lists.Any(l=>l.List.Id==id))throw new InvalidOperationException("Refresh the available lists first.");
        CloseCart();estimate=null;nextEstimate=DateTimeOffset.MaxValue;
        cart=new ConnectedCart(connection!,id);await SyncCart();nextCart=DateTimeOffset.UtcNow.AddSeconds(60);
        ScheduleEstimate(0);
        AtomicFile.Write(SelectionPath(),JsonSerializer.SerializeToUtf8Bytes(id));
    }
    private string SelectionPath()=>Path.Combine(connection!.Directory,"accounts",connection.Session!.AccountId,"selected-list.json");
    public bool SetCurrentWorld(int current,int home)=>Offer(async()=>{
        worlds??=await connection!.Public<WorldDirectory>("/api/v1/world_data",stop.Token);
        priceRegion=worlds.RegionFor(current,home);
    });
    private bool MatchesDestination(ListEditTarget? target) => connection?.Connected==true
        &&target?.MatchesDestination(connection.Session,cart?.Id,cart?.InstanceId)==true;
    private bool RejectChangedDestination()
    {
        status="The list or account changed. Choose the destination and try again.";
        return false;
    }
    public bool Edit(CartCommandTarget? target,object edit)=>target is not null&&Offer(()=>{
        if(!CartCommands.Edit(target,connection?.Session,cart,CanEdit(),edit)){RejectChangedDestination();return Task.CompletedTask;}
        nextCart=DateTimeOffset.MinValue;ScheduleEstimate(2);status="Saved locally; synchronizing…";return Task.CompletedTask;
    });
    public bool AddItem(ListEditTarget target,int item,string quality="any",int quantity=1)
    {
        if(!target.Matches(View)||item<=0||quantity is <1 or >1_000_000||quality is not ("any" or "nq" or "hq"))return false;
        return Offer(()=>{
            if(!target.Matches(connection?.Session,cart?.Id,CanEdit(),cart?.InstanceId)) {
                status="The list or account changed. Choose the destination and add the item again.";
                return Task.CompletedTask;
            }
            cart!.Edit(new{kind="add",item_id=item,quality,need=quantity});
            nextCart=DateTimeOffset.MinValue;ScheduleEstimate(2);
            status="Item added to the selected list. Saved locally; synchronizing…";
            return Task.CompletedTask;
        });
    }
    public bool AddTarget(ListEditTarget target,int recipeId,int count=1)
    {
        if(!target.Matches(View)||recipeId<=0||count is <1 or >1_000_000)return false;
        return Offer(()=>{
            if(!target.Matches(connection?.Session,cart?.Id,CanEdit(),cart?.InstanceId)) {
                status="The list or account changed. Choose the destination and add the recipe again.";
                return Task.CompletedTask;
            }
            cart!.Edit(new{kind="add_target",recipe_id=recipeId,count});
            nextCart=DateTimeOffset.MinValue;ScheduleEstimate(2);
            status="Recipe added to the selected list. Saved locally; synchronizing…";
            return Task.CompletedTask;
        });
    }
    public bool SyncBagStock(CartCommandTarget? target, IReadOnlyDictionary<InventoryKey, long> bagTotals)
    {
        if (target is null || bagTotals.Count > 4096 || bagTotals.Any(p => p.Key.ItemId <= 0 || p.Value < 0)) return false;
        var totalsCopy = new Dictionary<InventoryKey, long>(bagTotals);
        return Offer(() =>
        {
            if (!CanEdit() || !target.Matches(connection?.Session, cart))
            {
                RejectChangedDestination();
                return Task.CompletedTask;
            }
            var activeCart = cart!;
            var updatedIntermediates = 0;
            var updatedRows = 0;
            var plan = CraftProject.Build(activeCart.Document.View, recipeSource);
            if (plan.HasTargets)
            {
                foreach (var upd in InventoryProgress.PlanBagStockPhase1Intermediates(plan, totalsCopy))
                {
                    activeCart.Edit(new { kind = "set_intermediate_on_hand", item_id = upd.ItemId, on_hand = upd.OnHand });
                    updatedIntermediates++;
                }
                if (updatedIntermediates > 0)
                    plan = CraftProject.Build(activeCart.Document.View, recipeSource);
            }
            var rows = plan.HasTargets ? plan.ConsolidatedRows : activeCart.Document.View.Rows;
            foreach (var upd in InventoryProgress.PlanBagStockPhase2Rows(rows, plan.ConsumedByItem, totalsCopy))
            {
                activeCart.Edit(new { kind = "set_acquired_or_create", item_id = upd.ItemId, quality = upd.Quality, value = upd.Acquired });
                updatedRows++;
            }
            if (updatedIntermediates == 0 && updatedRows == 0)
            {
                status = "Bag stock already matches this list.";
            }
            else
            {
                nextCart = DateTimeOffset.MinValue;
                ScheduleEstimate(2);
                status = $"Synced bag stock ({updatedIntermediates} sub-craft{(updatedIntermediates == 1 ? "" : "s")}, {updatedRows} material{(updatedRows == 1 ? "" : "s")}). Saved locally; synchronizing…";
            }
            return Task.CompletedTask;
        });
    }
    public bool ApplyInventoryGains(ListEditTarget target,int generation,InventoryGain[] gains)
    {
        if(generation!=InventoryGeneration||!target.Matches(View)||gains.Length>4096
            ||Interlocked.CompareExchange(ref inventoryBatchReserved,1,0)!=0)return false;
        var gainsCopy=gains.ToArray();
        var accepted=Offer(()=>{
            if(generation!=InventoryGeneration||!MatchesDestination(target)||!CanTrackInventory()) {
                Interlocked.Exchange(ref inventoryBatchReserved,0);return Task.CompletedTask;
            }
            var currentView=cart!.Document.View;
            var plan=currentView.Targets.Length>0&&recipeSource is not null?CraftProject.Build(currentView,recipeSource):null;
            var deltas=InventoryProgress.AllocateProject(currentView,plan,gainsCopy);
            if(deltas.Length==0){
                Interlocked.Exchange(ref inventoryBatchReserved,0);return Task.CompletedTask;
            }
            pendingInventory=new(target,generation,new ProjectProgressBatch(deltas));
            ResumeInventory();
            return Task.CompletedTask;
        });
        if(!accepted)Interlocked.Exchange(ref inventoryBatchReserved,0);
        return accepted;
    }
    private void ResumeInventory()
    {
        if(pendingInventory is not { } pending)return;
        if(pending.Generation!=InventoryGeneration||!MatchesDestination(pending.Target)) {
            pendingInventory=null;Interlocked.Exchange(ref inventoryBatchReserved,0);return;
        }
        var activeCart=cart!;
        if(activeCart.Document.View.RecoveryReview)return;
        nextInventory=DateTimeOffset.UtcNow.AddSeconds(15);
        try {
            // A previously queued manual edit may also have failed to save.
            if(activeCart.Document.View.AwaitingPersist)activeCart.Save();
            // Persist an already-mutated delta before attempting any later delta.
            pending.Batch.Resume(
                delta=>{
                    object edit=delta.Kind switch{
                        ProgressDeltaKind.TargetCompleted=>new{kind="add_target_completed",recipe_id=delta.RecipeId,delta=delta.Quantity},
                        ProgressDeltaKind.IntermediateCrafted=>new{kind="add_intermediate_crafted",item_id=delta.ItemId,delta=delta.Quantity},
                        _=>new{kind="add_acquired_or_create",item_id=delta.ItemId,quality=delta.Quality,delta=delta.Quantity},
                    };
                    activeCart.Document.Edit(edit);
                },
                ()=>activeCart.Save(),
                ()=>pending.Generation==InventoryGeneration&&MatchesDestination(pending.Target)&&CanEdit(),
                delta=>{
                    var latest=activeCart.Document.View;
                    var latestPlan=latest.Targets.Length>0&&recipeSource is not null?CraftProject.Build(latest,recipeSource):null;
                    return InventoryProgress.ClampProjectDelta(latest,latestPlan,delta);
                });
            if(pending.Batch.Applied>0){
                nextCart=DateTimeOffset.MinValue;ScheduleEstimate(2);
                status=pending.Batch.AppliedCraftSteps>0
                    ? $"Updated crafting & shopping progress from inventory ({pending.Batch.Applied:N0}). Saved locally; synchronizing..."
                    : $"Marked {pending.Batch.Applied:N0} units acquired from inventory. Saved locally; synchronizing...";
            }
            if(pending.Batch.Complete){pendingInventory=null;Interlocked.Exchange(ref inventoryBatchReserved,0);}
        }
        catch(Exception) when(pending.Batch.AwaitingPersist||activeCart.Document.View.AwaitingPersist) {
            status=$"Inventory progress paused after {pending.Batch.Applied:N0} units; retry saving to finish the retained batch.";
        }
        catch(Exception) {
            // Native admission can require a sync/ack before the next edit fits.
            // Keep the unmutated cursor and let the rest of the worker loop run.
            status="Inventory progress is waiting for cart synchronization. Remaining gains are retained.";
            nextCart=DateTimeOffset.MinValue;
        }
    }
    public bool RetrySave(CartCommandTarget? target)=>target is not null&&Offer(()=>{
        if(connection?.Connected!=true||target?.Matches(connection?.Session,cart)!=true){RejectChangedDestination();return Task.CompletedTask;}
        cart!.Save();ResumeInventory();nextCart=DateTimeOffset.MinValue;return Task.CompletedTask;
    });
    private bool Recover(RecoveryChoiceTarget? target,bool useServer)=>target is not null&&Offer(()=>{
        if(connection?.Connected==true&&target.Matches(connection.Session,cart)&&(!useServer||cart!.Document.View.HasServerCopy)) {
            // A server-copy choice supersedes pending inventory for the discarded document.
            if(useServer)CancelQueuedInventory();
            CartCommands.Recover(target,connection?.Session,cart,useServer);
            nextCart=DateTimeOffset.MinValue;
        }
        else status="The recovery choices changed. Review the current copies and choose again.";
        return Task.CompletedTask;
    });
    public bool UseServerCopy(RecoveryChoiceTarget? target)=>Recover(target,true);
    public bool RetryRecovery(RecoveryChoiceTarget? target)=>Recover(target,false);
    public bool Estimate(CartCommandTarget? target)=>target is not null&&Offer(async()=>{
        if(connection?.Connected!=true||target?.Matches(connection?.Session,cart)!=true){RejectChangedDestination();return;}
        await SyncCart();
        if(!target.Matches(connection?.Session,cart))return;
        await FetchEstimate(target,manual:true);
    });
    private void ScheduleEstimate(int delaySeconds)
    {
        if(cart is null||!cart.Document.View.Ready||cart.Document.View.RecoveryReview)return;
        var candidate=DateTimeOffset.UtcNow.AddSeconds(delaySeconds);
        if(candidate<nextEstimate)nextEstimate=candidate;
    }
    private async Task FetchEstimate(CartCommandTarget target,bool manual)
    {
        if(!SessionReady()||!connection!.HasScope("lists:read")||!target.Matches(connection.Session,cart)
            ||cart!.Document.View.RecoveryReview||!cart.Document.View.Ready)return;
        nextEstimate=DateTimeOffset.MaxValue;
        estimating=true;Publish();
        try {
            var fetched=await connection.Send<CartEstimate>(HttpMethod.Get,$"/api/v1/plugin/lists/{cart.Id}/estimate",null,stop.Token);
            if(target.Matches(connection.Session,cart)) {
                estimate=fetched;
                if(manual)status="Market estimate refreshed. Prices are not reserved; whole stacks may cost more.";
            }
        }
        catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
        catch(ApiFailure e)when(e.Status is 401 or 426){throw;}
        catch(Exception){if(manual)throw;}
        finally{estimating=false;}
    }
    public bool Observe(ObservedCharacter observation)
    {
        var expected=View.Session;
        if(!View.Connected||expected is null||!expected.Scopes.Contains("retainers:register"))return false;
        return Offer(async()=>{
            if(!SameNotificationSession(expected)||!connection!.HasScope("retainers:register"))return;
            characters=await connection.Send<UnverifiedCharacter[]>(HttpMethod.Post,"/api/v1/plugin/characters/observe",ObservationForServer(observation),stop.Token);
            rosterStatus=status=LatestObservation(characters,observation)?.Registered==true?"Retainer details refreshed.":"Character saved. Save its retainers to add them to your account.";
        });
    }
    public static UnverifiedCharacter? LatestObservation(IEnumerable<UnverifiedCharacter> roster,ObservedCharacter observation)=>
        roster.Where(c=>c.Name==observation.Name&&c.HomeWorld==observation.HomeWorld)
            .OrderByDescending(c=>c.ObservedAt).FirstOrDefault();
    public static bool NeedsRegistration(IEnumerable<UnverifiedCharacter> roster,ObservedCharacter observation)
    {
        var saved=LatestObservation(roster,observation);
        return observation.Retainers.Length>0&&(saved?.Registered!=true||!saved.UploadEnabled&&saved.CaptureEpoch==0||observation.Retainers.Any(observed=>
            !saved.Retainers.Any(retainer=>retainer.Name==observed.Name&&(retainer.Registered||retainer.GroupingConflict))));
    }
    public bool Register(ObservedCharacter observation)
    {
        // A queued observation belongs to the account/device that saw it.
        var session=View.Session;
        if(!View.Connected||session is null||!session.Scopes.Contains("retainers:register"))return false;
        return Offer(async()=>{
            if(connection?.Connected!=true||connection.Session?.Id!=session.Id
                ||connection.Session.AccountId!=session.AccountId||!connection.HasScope("retainers:register"))return;
            registering=true;rosterStatus="Saving retainers to your Ultros account…";Publish();
            try {
                var request=new {operation_id=Guid.NewGuid().ToString("N"),character=ObservationForServer(observation)};
                characters=await connection!.Send<UnverifiedCharacter[]>(HttpMethod.Post,"/api/v1/plugin/retainers/register",request,stop.Token);
                var saved=LatestObservation(characters,observation);
                var count=observation.Retainers.Count(observed=>saved?.Retainers.Any(r=>r.Registered&&r.Name==observed.Name)==true);
                rosterStatus=status=$"Saved {count} of {observation.Retainers.Length} retainers for {observation.Name}. Available on the website and in game."
                    +(count<observation.Retainers.Length?" Some retainers already belong to another saved character; their assignments were kept.":"");
            }
            catch(ApiFailure e){rosterStatus="Retainers were not confirmed saved. "+e.Message;throw;}
            catch(Exception e){rosterStatus="Retainers were not confirmed saved. "+SafeError(e);throw;}
            finally{registering=false;}
        });
    }
    public bool UseGameRetainerOrder(ObservedCharacter observation)
    {
        var expected=View.Session;
        if(!View.Connected||!View.RetainerPreferences||expected is null||!expected.Scopes.Contains("retainers:register"))return false;
        return Offer(async()=>{
            if(!SameNotificationSession(expected)||!connection!.HasScope("retainers:register"))return;
            var saved=LatestObservation(characters,observation);
            if(saved is null||RetainerRoster.GameOrder(saved,observation) is not { } ids) {
                status=rosterStatus="Refresh this character's retainers at the summoning bell first.";return;
            }
            characters=await connection.Send<UnverifiedCharacter[]>(HttpMethod.Post,$"/api/v1/plugin/characters/{PositiveId(saved.Id)}/order",
                new{operation_id=Guid.NewGuid().ToString("N"),retainer_ids=ids},stop.Token);
            status=rosterStatus="Retainer order saved. Ultros and this client now follow the in-game order.";
        });
    }
    public bool SetRetainerEnabled(string retainer,bool enabled)
    {
        var expected=View.Session;
        if(!View.Connected||!View.RetainerPreferences||expected is null||!expected.Scopes.Contains("retainers:register"))return false;
        return Offer(async()=>{
            if(!SameNotificationSession(expected)||!connection!.HasScope("retainers:register"))return;
            CancelQueuedCaptures();
            characters=await connection.Send<UnverifiedCharacter[]>(HttpMethod.Post,$"/api/v1/plugin/retainers/{PositiveId(retainer)}/enabled",new{enabled},stop.Token);
            status=rosterStatus=enabled?"Retainer enabled. Revisit Markets to upload its current listings.":"Retainer disabled. Saved listings are kept and can be shown again by enabling it.";
        });
    }
    private ObservedCharacter ObservationForServer(ObservedCharacter observation)=>retainerPreferences?observation:
        observation with{Retainers=observation.Retainers.Select(r=>r with{GameOrder=null,Available=null}).ToArray()};
    public bool UploadConsent(string character,bool enabled,bool delete=false)=>Offer(async()=>{
        characters=await connection!.Send<UnverifiedCharacter[]>(HttpMethod.Post,$"/api/v1/plugin/characters/{PositiveId(character)}/uploads",new{enabled,delete_snapshots=delete},stop.Token);
        if(delete){var ids=characters.Where(c=>c.Id==character).SelectMany(c=>c.Retainers).Select(r=>r.Id).ToHashSet();retainerSnapshots=retainerSnapshots?.Where(s=>!ids.Contains(s.RetainerId)).ToArray();}
        status=enabled?"Uploads enabled for this character. Revisit a retainer's selling list.":"Uploads paused. Queued captures from the previous consent epoch are invalid.";
    });
    public Task<CaptureUploadResult>? Upload(string retainer,ListingCapture capture)
    {
        if(Interlocked.Increment(ref queuedCaptures)>10){Interlocked.Decrement(ref queuedCaptures);return null;}
        var session=View.Session;
        var generation=Volatile.Read(ref captureGeneration);
        var completion=new TaskCompletionSource<CaptureUploadResult>(TaskCreationOptions.RunContinuationsAsynchronously);
        var accepted=Offer(async()=>{try{
            if(generation!=Volatile.Read(ref captureGeneration)||session is null||!connection!.Connected
                ||connection.Session?.AccountId!=session.AccountId||connection.Session?.Id!=session.Id
                ||DateTimeOffset.UtcNow-capture.ObservedAt>TimeSpan.FromMinutes(10)
                ||characters.SelectMany(c=>c.Retainers).Any(r=>r.Id==retainer&&r.Disabled))return;
            var receipt=await connection.Send<CaptureReceipt>(HttpMethod.Post,$"/api/v1/plugin/retainers/{PositiveId(retainer)}/listings",capture,stop.Token);
            // The POST is acknowledged even if the following roster read fails.
            // Publish its revision before the game thread can queue the next capture.
            characters=characters.Select(c=>c with{Retainers=c.Retainers.Select(r=>r.Id==retainer?r with{Revision=Math.Max(r.Revision,receipt.Revision)}:r).ToArray()}).ToArray();
            if(retainerSnapshots?.FirstOrDefault(s=>s.RetainerId==retainer) is not { } known||known.Revision<=receipt.Revision)
                retainerSnapshots=[..(retainerSnapshots??[]).Where(s=>s.RetainerId!=retainer),new(retainer,receipt.Revision,DateTimeOffset.UtcNow,capture.ObservedAt,capture.Listings)];
            status="Private retainer listing snapshot uploaded.";
            try{characters=await connection.Send<UnverifiedCharacter[]>(HttpMethod.Get,"/api/v1/plugin/characters",null,stop.Token);}
            catch(Exception)when(!stop.IsCancellationRequested){nextLists=DateTimeOffset.MinValue;}
            Publish();completion.TrySetResult(new(true));
        }
        catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
        catch(Exception error){
            status=error is ApiFailure api?api.Message:SafeError(error);
            var retry=error is HttpRequestException or OperationCanceledException||error is ApiFailure{Status:429 or >=500};
            completion.TrySetResult(new(false,retry,error is ApiFailure failure?Math.Max(15,failure.RetryAfter):15));
        }
        finally{Interlocked.Decrement(ref queuedCaptures);completion.TrySetResult(new(false));}});
        if(!accepted)Interlocked.Decrement(ref queuedCaptures);
        return accepted?completion.Task:null;
    }
    public bool TestNotification()=>Offer(async()=>{
        _=await connection!.Send<bool>(HttpMethod.Post,"/api/v1/plugin/notifications/test",new{operation_id=Guid.NewGuid().ToString("N")},stop.Token);
        nextNotifications=DateTimeOffset.MinValue;
    });
    private bool SameNotificationSession(DeviceSession? expected)=>expected is not null&&SessionReady()
        &&connection!.Session?.Id==expected.Id&&connection.Session.AccountId==expected.AccountId;
    public bool MarkRead(string id)
    {
        var expected=View.Session;
        return Offer(async()=>{
            if(!SameNotificationSession(expected)||history is null)return;
            var entry=history.Entries.FirstOrDefault(d=>d.Id==id);
            if(entry is null)return;
            // Test deliveries have no website notification to mark read.
            if(entry.EventId is not null)
                _=await connection!.Send<bool>(HttpMethod.Post,"/api/v1/plugin/notifications/read",new{ids=new[]{PositiveId(id)}},stop.Token);
            history.MarkRead(id);status="Notification marked read.";
        });
    }
    public bool DeleteNotifications(DeviceSession? expected,string[] ids)=>Offer(()=>{
        if(SameNotificationSession(expected)&&history is not null){history.Delete(ids,DateTimeOffset.UtcNow);nextNotifications=DateTimeOffset.MinValue;status="Removed from this client's history.";}
        return Task.CompletedTask;
    });
    public bool ToastShown(string id)
    {
        var expected=View.Session;
        return Offer(async()=>{
            if(!SameNotificationSession(expected)||history is null)return;
            history.MarkShown(id);
            _=await connection!.Send<bool>(HttpMethod.Post,"/api/v1/plugin/notifications/ack",new{ids=new[]{id}},stop.Token);
        });
    }
    public bool TryToast(out GameDelivery? delivery)
    {
        while(toasts.TryDequeue(out delivery))
            if(Volatile.Read(ref history) is { } current&&!current.IsDeleted(delivery.Id))return true;
        delivery=null;return false;
    }
    private void ClearRetainerState(){retainerSnapshots=null;retainerPrices=null;pricesRead.Clear();}
    private void ClearGilState(){gilSummary=null;gilTrackingSupported=false;refreshingGil=false;gilStatus="";nextGilFlush=DateTimeOffset.MinValue;gilLedger=null;gilLedgerSupported=false;ledgerStale=false;}

    /// <summary>
    /// The queue belongs to the remembered account, connected or not. Sales found while the
    /// server is away, or before the player reconnects, are sent afterwards.
    /// </summary>
    private void OpenGilOutbox()
    {
        var account=connection?.Session?.AccountId;
        if(account==gilOutboxAccount)return;
        gilOutbox=null;gilOutboxAccount=account;
        if(account is null)return;
        try {
            var directory=Path.Combine(connection!.Directory,"accounts",account);
            Directory.CreateDirectory(directory);
            gilOutbox=new GilOutbox(Path.Combine(directory,"gil-outbox.json"));
        }
        catch(Exception){gilStatus="Local gil sync queue could not be read. The original file has been preserved.";}
    }

    /// <summary>The consent period this character last synced under, or null when it does not sync.</summary>
    public long? SyncedGilEpoch(string name,int homeWorld)=>Volatile.Read(ref gilOutbox)?.Synced(name,homeWorld)?.GilEpoch;

    public bool EnqueueGilObservation(GilObservationOutput output)
    {
        var expected=View.Session;
        if(expected is null||!expected.Scopes.Contains("gil:write"))return false;
        return Offer(()=>{
            var session=connection!.Session;
            if(session?.AccountId!=expected.AccountId||!connection.HasScope("gil:write")||gilOutbox is null||gilOutboxAccount!=session.AccountId)return Task.CompletedTask;
            var known=SessionReady()?gilSummary?.Characters.FirstOrDefault(c=>c.Name==output.CharacterName&&c.HomeWorld==output.HomeWorld):null;
            if(known is { GilEnabled: false }) {
                gilStatus="Gil sync is paused for this character.";
                return Task.CompletedTask;
            }
            var epoch=known?.GilEpoch??gilOutbox.Synced(output.CharacterName,output.HomeWorld)?.GilEpoch;
            // Offline, a character this account never synced has given no consent we can name.
            if(!SessionReady()&&epoch is null)return Task.CompletedTask;
            gilOutbox.Enqueue(output,epoch);
            nextGilFlush=DateTimeOffset.MinValue;
            return Task.CompletedTask;
        });
    }
    public bool RefreshGil()
    {
        var expected=View.Session;
        return Offer(async()=>{
            if(expected is null||!SameNotificationSession(expected)||!connection!.HasScope("gil:read"))return;
            refreshingGil=true;Publish();
            try {
                await ReadGilSummary();
                status=gilStatus=gilTrackingSupported?"Gil totals refreshed.":"Gil tracking is not yet enabled on this server.";
            }
            finally{refreshingGil=false;}
        });
    }
    public bool SetGilConsent(string characterId,bool enabled,bool deleteHistory=false)
    {
        var expected=View.Session;
        return Offer(async()=>{
            if(expected is null||!SameNotificationSession(expected)||!connection!.HasScope("gil:write"))return;
            var target=gilSummary?.Characters.FirstOrDefault(c=>c.Id==characterId);
            gilSummary=await connection.Send<GilOverview>(HttpMethod.Post,$"/api/v1/plugin/gil/characters/{PositiveId(characterId)}/consent",
                new{enabled,delete_history=deleteHistory},stop.Token);
            if((!enabled||deleteHistory)&&target is not null&&gilOutbox is not null)
                gilOutbox.DropByNameAndWorld(target.Name,target.HomeWorld);
            RememberSynced();
            if(deleteHistory)gilLedger=null;
            ledgerStale=true;
            status=gilStatus=deleteHistory
                ? "Deleted synced gil history and paused gil sync for this character."
                : enabled?"Gil sync enabled for this character.":"Gil sync paused for this character.";
        });
    }
    private async Task ReadGilSummary()
    {
        gilTrackingSupported=await connection!.Supports("gil-tracking",stop.Token);
        gilLedgerSupported=gilTrackingSupported&&await connection.Supports("gil-ledger",stop.Token);
        if(!gilTrackingSupported)return;
        gilSummary=await connection.Send<GilOverview>(HttpMethod.Get,"/api/v1/plugin/gil/summary",null,stop.Token);
        RememberSynced();
    }
    private void RememberSynced()
    {
        if(gilSummary is null||gilOutbox is null||gilOutboxAccount!=connection?.Session?.AccountId||!connection!.HasScope("gil:write"))return;
        gilOutbox.Remember(gilSummary.Characters.Where(c=>c.GilEnabled&&c.LastObservedAt is not null).Select(c=>new GilOutbox.SyncedCharacter(c.Name,c.HomeWorld,c.GilEpoch)));
    }

    private static bool Watched(ref long at)=>Environment.TickCount64-Volatile.Read(ref at)<3000;
    /// <summary>Call while the ledger is on screen. It loads and stays current without a refresh button.</summary>
    public void WatchGilLedger(GilLedgerFilter filter)
    {
        Volatile.Write(ref wantedLedger,filter);Volatile.Write(ref ledgerWatchedAt,Environment.TickCount64);
    }
    public void MoreGilLedger()=>Interlocked.Exchange(ref moreLedger,1);
    private async Task UpdateGilLedger()
    {
        if(!connection!.HasScope("gil:read")){gilLedger=null;return;}
        if(!gilLedgerSupported||!Watched(ref ledgerWatchedAt)||Volatile.Read(ref wantedLedger) is not { } filter)return;
        var now=DateTimeOffset.UtcNow;
        var changed=gilLedger?.Filter!=filter;
        var more=Interlocked.Exchange(ref moreLedger,0)!=0&&!changed&&gilLedger is { HasMore: true, Events.Length: < GilLedger.MaxLoaded };
        if(changed)nextLedger=DateTimeOffset.MinValue;
        if(now<nextLedger&&!more&&!(ledgerStale&&gilLedger?.Error is null))return;
        var loaded=changed?[]:gilLedger!.Events;
        // Replacing a long list would throw away what the player scrolled to. Leave it
        // alone until something actually changed.
        if(!changed&&!more&&!ledgerStale&&loaded.Length>GilLedger.MaxPage){nextLedger=now.AddSeconds(60);return;}
        if(changed||more){gilLedger=new(filter,loaded,!changed&&gilLedger!.HasMore,true,gilLedger?.FetchedAt);Publish();}
        try {
            var limit=more?GilLedger.PageSize:Math.Clamp(loaded.Length,GilLedger.PageSize,GilLedger.MaxPage);
            var reply=await connection.Send<GilLedgerReply>(HttpMethod.Post,"/api/v1/plugin/gil/ledger",
                new GilLedgerQuery(limit,more?loaded.Length:0,filter.CharacterId,GilCategory.For(filter.Kind,filter.Transfers),filter.Transfers),stop.Token);
            gilLedger=new(filter,more?GilLedger.Append(loaded,reply.Events):reply.Events,reply.HasMore,false,DateTimeOffset.UtcNow);
            if(!more){ledgerStale=false;nextLedger=DateTimeOffset.UtcNow.AddSeconds(60);}
        }
        catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
        catch(ApiFailure e)when(e.Status is 401 or 426){throw;}
        catch(Exception e) {
            gilLedger=gilLedger! with{Loading=false,Error=e is ApiFailure api?api.Message:SafeError(e)};
            nextLedger=DateTimeOffset.UtcNow.AddSeconds(Math.Max(15,(e as ApiFailure)?.RetryAfter??0));
        }
    }

    /// <summary>Call while uploaded listings are on screen, to compare them with other sellers.</summary>
    public void WatchRetainerPrices()=>Volatile.Write(ref pricesWatchedAt,Environment.TickCount64);
    private async Task UpdateRetainerPrices()
    {
        var now=DateTimeOffset.UtcNow;
        if(!connection!.HasScope("retainers:read")||!Watched(ref pricesWatchedAt)||now<nextPrices)return;
        // One retainer at a time, so the rest of the client stays responsive.
        var due=retainerSnapshots?.Where(s=>s.Listings.Length>0&&characters.SelectMany(c=>c.Retainers).Any(r=>r.Id==s.RetainerId&&r.Registered&&!r.Disabled&&!r.GroupingConflict)
            &&(!pricesRead.TryGetValue(s.RetainerId,out var read)||read.Revision!=s.Revision||now-read.At>TimeSpan.FromMinutes(10)))
            .OrderBy(s=>pricesRead.TryGetValue(s.RetainerId,out var read)?read.At:DateTimeOffset.MinValue).FirstOrDefault();
        if(due is null)return;
        // A failure also counts as a read: one retainer the server cannot price must not
        // hold up the others or be asked for again every second.
        pricesRead[due.RetainerId]=(due.Revision,now);
        nextPrices=now.AddSeconds(2.5);
        try {
            var lookup=await connection.Send<RetainerPriceLookup>(HttpMethod.Get,$"/api/v1/plugin/retainers/{PositiveId(due.RetainerId)}/prices",null,stop.Token);
            retainerPrices=new Dictionary<string,RetainerPriceLookup>(retainerPrices??new Dictionary<string,RetainerPriceLookup>()){[due.RetainerId]=lookup};
        }
        catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
        catch(ApiFailure e)when(e.Status is 401 or 426){throw;}
        catch(Exception e){nextPrices=now.AddSeconds(Math.Max(30,(e as ApiFailure)?.RetryAfter??0));}
    }
    private async Task FlushGilOutbox()
    {
        if(!SessionReady()||!connection!.HasScope("gil:write")||gilOutbox is not { PendingCount: > 0 }||DateTimeOffset.UtcNow<nextGilFlush)return;
        if(!gilTrackingSupported) {
            gilTrackingSupported=await connection.Supports("gil-tracking",stop.Token);
            if(!gilTrackingSupported){nextGilFlush=DateTimeOffset.UtcNow.AddSeconds(60);return;}
        }
        var batch=gilOutbox.PeekNextBatch();
        if(batch is null)return;
        try {
            // Receipts stay in the queue file, so an older server only loses them if it
            // is still old when they are sent.
            var sent=await connection.Supports("gil-sale-details",stop.Token)?batch
                :batch with{Snapshots=[..batch.Snapshots.Select(s=>s with{Sales=null})]};
            var receipt=await connection.Send<GilSyncReceipt>(HttpMethod.Post,"/api/v1/plugin/gil/sync",sent,stop.Token);
            gilOutbox.Acknowledge(batch,receipt.GilEpoch);
            ledgerStale=true;
            gilStatus=$"Gil synced ({DateTimeOffset.Now:t}).";
            if(connection.HasScope("gil:read")) {
                try{await ReadGilSummary();}catch(Exception)when(!stop.IsCancellationRequested){}
            }
            nextGilFlush=gilOutbox.PendingCount>0?DateTimeOffset.UtcNow.AddSeconds(1):DateTimeOffset.MinValue;
        }
        catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
        catch(ApiFailure e)when(e.Status is 401 or 426){throw;}
        catch(ApiFailure e)when(e.Status==409) {
            gilOutbox.DropCharacter(batch.CharacterContentId);
            gilOutbox.Forget(batch.CharacterName,batch.HomeWorld);
            gilStatus=e.Code=="gil_consent_paused"?"Gil sync is paused for this character.":"Gil sync consent changed; cleared stale queued events.";
            if(connection.HasScope("gil:read")) {
                try{await ReadGilSummary();}catch(Exception)when(!stop.IsCancellationRequested){}
            }
            nextGilFlush=DateTimeOffset.UtcNow.AddSeconds(5);
        }
        catch(ApiFailure e)when(e.Status==403) {
            gilOutbox.ClearAll();
            gilStatus="Gil sync permission is not approved on this connection.";
            nextGilFlush=DateTimeOffset.UtcNow.AddSeconds(60);
        }
        catch(ApiFailure e)when(e.Status==400&&e.Code.StartsWith("invalid_gil",StringComparison.Ordinal)) {
            // The server will never accept this batch (clock skew, entries older than the
            // retention window, ...). Retrying it forever would wedge every character queued
            // behind it, so drop this character's queue and keep flushing the rest.
            gilOutbox.DropCharacter(batch.CharacterContentId);
            gilStatus=$"Gil sync rejected queued data ({e.Code}); check your PC clock. Cleared this character's queue.";
            nextGilFlush=DateTimeOffset.UtcNow.AddSeconds(5);
        }
        catch(ApiFailure e) {
            gilStatus=e.Message;
            nextGilFlush=DateTimeOffset.UtcNow.AddSeconds(Math.Max(15,e.RetryAfter));
        }
        catch(Exception e) {
            gilStatus=SafeError(e);
            nextGilFlush=DateTimeOffset.UtcNow.AddSeconds(15);
        }
    }
    public bool RefreshRetainers()
    {
        var expected=View.Session;
        return Offer(async()=>{
            if(expected is null||!SessionReady()||connection!.Session?.Id!=expected.Id||connection.Session.AccountId!=expected.AccountId||!connection.HasScope("retainers:read"))return;
            refreshingRetainers=true;Publish();
            try{await ReadRetainers();status="Retainer listings refreshed.";}
            finally{refreshingRetainers=false;}
        });
    }
    private async Task ReadRetainers()
    {
        retainerPreferences=await connection!.Supports("retainer-preferences",stop.Token);
        characters=await connection!.Send<UnverifiedCharacter[]>(HttpMethod.Get,"/api/v1/plugin/characters",null,stop.Token);
        // Preserve the existing rows while refreshing; the table never clears
        // or changes columns as each retainer loads.
        retainerSnapshots=await connection.Send<RetainerSnapshot[]>(HttpMethod.Get,"/api/v1/plugin/retainers/snapshots",null,stop.Token);
    }
    public bool FetchItem(int item,string scope)=>Offer(async()=>{
        if(item<=0||scope.Length is <1 or >64)throw new ArgumentException("Select an item and price zone.");
        using var response=await connection!.Public<JsonDocument>($"/api/v1/listings/{Uri.EscapeDataString(scope)}/{item}",stop.Token);
        var rows=response.RootElement.GetProperty("listings").EnumerateArray().Select(pair=>{
            var listing=pair[0];var retainer=pair[1];
            return new MarketRow(listing.GetProperty("world_id").GetInt32(),retainer.GetProperty("name").GetString()??"Retainer",
                listing.GetProperty("hq").GetBoolean(),listing.GetProperty("quantity").GetInt32(),listing.GetProperty("price_per_unit").GetInt64());
        }).OrderBy(l=>l.UnitPrice).Take(100).ToArray();
        sales=response.RootElement.GetProperty("sales").EnumerateArray().Take(30).Select(s=>new SaleRow(
            s.GetProperty("hq").GetBoolean(),
            s.GetProperty("quantity").GetInt32(),
            s.GetProperty("price_per_item").GetInt64(),
            s.GetProperty("sold_date").GetString()??"",
            s.TryGetProperty("world_id",out var worldProp)&&worldProp.TryGetInt32(out var saleWorld)?saleWorld:0)).ToArray();
        var fetchedAt=DateTimeOffset.UtcNow;
        market=new(item,scope,rows,$"Fetched {fetchedAt.ToLocalTime():t} · cached market data",fetchedAt);status="Item market loaded.";
    });

    private static string PositiveId(string id)=>long.TryParse(id,out var value)&&value>0&&value.ToString()==id?id:throw new ArgumentException("Invalid identifier.");
    private bool CanTrackInventory()=>SessionReady()&&connection!.HasScope("lists:write")&&cart is not null
        &&!cart.AccessDenied&&lists.Any(list=>list.List.Id==cart.Id&&list.CanWrite)
        &&cart.Document.View.Ready&&!cart.Document.View.RecoveryReview;
    private bool CanEdit()=>SessionReady()&&connection!.HasScope("lists:write")&&cart is not null
        &&!cart.AccessDenied
        &&lists.Any(l=>l.List.Id==cart.Id&&l.CanWrite)&&cart.Document.View.Ready&&!cart.Document.View.RecoveryReview&&!cart.Document.View.AwaitingPersist;
    private async Task SyncCart()
    {
        if(cart is null)return;
        try {cart.CanWrite=lists.Any(l=>l.List.Id==cart.Id&&l.CanWrite);await cart.Sync(connection!,stop.Token);status=cart.Document.View.RecoveryReview?"Recovery needs review. Both copies are preserved.":"Cart synchronized.";}
        catch(Exception)when(cart?.AccessDenied==true){
            cart.Dispose();cart=null;estimate=null;lists=[];throw;
        }
    }
    private async Task RefreshAccount()
    {
        if(connection?.Connected!=true)return;
        if(connection.HasScope("lists:read"))lists=await connection.Send<ListAccess[]>(HttpMethod.Get,"/api/v1/plugin/lists",null,stop.Token);
        else lists=[];
        if(cart is null)
        {
            int? remembered=null;
            try{var path=SelectionPath();if(File.Exists(path)&&new FileInfo(path).Length<=32)remembered=JsonSerializer.Deserialize<int>(File.ReadAllBytes(path));}catch(JsonException){}catch(IOException){}
            if(ListSelection.Default(lists,remembered,connection.Session!.AccountId) is { } initial)await OpenList(initial);
        }
        if(connection.HasScope("retainers:read"))await ReadRetainers();
        if(connection.HasScope("gil:read"))await ReadGilSummary();
        nextLists=DateTimeOffset.UtcNow.AddSeconds(60);
    }
    private void LoadInbox()
    {
        history=null;queuedToasts.Clear();
        while(toasts.TryDequeue(out _)){}
        var session=connection!.Session!;
        loadedDevice=session.Id;
        var dir=Path.Combine(connection.Directory,"accounts",session.AccountId,"notifications");
        Directory.CreateDirectory(dir);
        var path=Path.Combine(dir,session.Id+".json");
        try{history=new NotificationHistory(path);}
        catch(JsonException){status="Local notification history could not be read. The original file has been preserved.";return;}
        foreach(var item in history.Entries.Where(d=>d.ExpiresAt>DateTimeOffset.UtcNow&&!history.WasShown(d.Id))){toasts.Enqueue(item);queuedToasts.Add(item.Id);}
    }
    private async Task PollNotifications()
    {
        if(history is null){nextNotifications=DateTimeOffset.UtcNow.AddMinutes(1);return;}
        var batch=await connection!.Send<DeliveryBatch>(HttpMethod.Get,"/api/v1/plugin/notifications",null,stop.Token);
        history.Receive(batch.Deliveries,DateTimeOffset.UtcNow);
        foreach(var item in batch.Deliveries)
        {
            if(item.ExpiresAt<=DateTimeOffset.UtcNow||history.WasShown(item.Id)||history.IsDeleted(item.Id)||!queuedToasts.Add(item.Id))continue;
            toasts.Enqueue(item);
        }
        var retry=batch.Deliveries.Where(i=>history.WasShown(i.Id)||history.IsDeleted(i.Id)).Select(i=>i.Id).ToArray();
        if(retry.Length>0)_=await connection.Send<bool>(HttpMethod.Post,"/api/v1/plugin/notifications/ack",new{ids=retry},stop.Token);
        nextNotifications=DateTimeOffset.UtcNow.AddMilliseconds(Math.Clamp(batch.PollAfterMs,1000,60_000));
    }
    private ListFeedTarget? CurrentListFeedTarget()=>SessionReady()&&connection!.HasScope("lists:read")&&cart is not null&&!cart.AccessDenied
        ?new(connection.Session!.Id,connection.Session.AccountId,cart.Id,cart.InstanceId):null;
    private async Task StopListFeed()
    {
        Interlocked.Increment(ref listFeedGeneration);
        if(listFeed is not null) {
            listFeed.Dispose();
            try{await listFeed.Completion;}catch(Exception){}
            listFeed=null;
        }
        listFeedTarget=null;nextListFeed=DateTimeOffset.MinValue;
        Interlocked.Exchange(ref listWake,0);Interlocked.Exchange(ref listFeedReady,0);
    }
    private void DelayListFeed()
    {
        listFeedFailures=Math.Min(listFeedFailures+1,5);
        nextListFeed=DateTimeOffset.UtcNow.AddSeconds(Math.Min(30,1<<listFeedFailures));
    }
    private async Task UpdateListFeed()
    {
        var target=CurrentListFeedTarget();
        if(target!=listFeedTarget) {await StopListFeed();listFeedFailures=0;}
        if(target is null)return;
        if(listFeed?.Completion.IsCompleted==true) {await StopListFeed();listFeedTarget=target;nextCart=DateTimeOffset.MinValue;DelayListFeed();}
        if(listFeed is null&&DateTimeOffset.UtcNow>=nextListFeed)
        {
            listFeedTarget=target;
            var generation=Volatile.Read(ref listFeedGeneration);
            try {
                listFeed=await connection!.SubscribeList(target.List,()=>{
                    if(generation!=Volatile.Read(ref listFeedGeneration))return;
                    Interlocked.Exchange(ref listWake,1);Interlocked.Exchange(ref listFeedReady,1);
                },stop.Token);
                if(listFeed is null)nextListFeed=DateTimeOffset.UtcNow.AddSeconds(60);
            }
            catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
            catch(ApiFailure e)when(e.Status is 401 or 426){throw;}
            catch(Exception){DelayListFeed();}
        }
        if(target==CurrentListFeedTarget()&&Interlocked.Exchange(ref listWake,0)!=0)
        {
            listFeedFailures=0;
            // Refresh permission/name metadata as well as document changes.
            // Retainer HTTP refreshes remain on their independent schedule.
            lists=await connection!.Send<ListAccess[]>(HttpMethod.Get,"/api/v1/plugin/lists",null,stop.Token);
            nextCart=DateTimeOffset.MinValue;
            ScheduleEstimate(1);
        }
    }
    private async Task StopFeed()
    {
        if(notificationFeed is not null)
        {
            notificationFeed.Dispose();
            try{await notificationFeed.Completion;}catch(Exception){}
            notificationFeed=null;
        }
        nextFeed=DateTimeOffset.MinValue;Interlocked.Exchange(ref notificationWake,0);Interlocked.Exchange(ref feedReady,0);
    }
    private async Task UpdateFeed()
    {
        if(notificationFeed?.Completion.IsCompleted==true)
        {
            await StopFeed();nextFeed=DateTimeOffset.UtcNow.AddSeconds(5);
        }
        if(notificationFeed is null&&DateTimeOffset.UtcNow>=nextFeed)
        {
            notificationFeed=await connection!.SubscribeNotifications(()=>{Interlocked.Exchange(ref notificationWake,1);Interlocked.Exchange(ref feedReady,1);},stop.Token);
            nextFeed=DateTimeOffset.UtcNow.AddSeconds(30);
        }
        if(Interlocked.Exchange(ref notificationWake,0)!=0)nextNotifications=DateTimeOffset.MinValue;
    }
    private void Publish()
    {
        var connected=connection?.Connected==true;
        var ready=SessionReady();
        var visibleCart=ready&&connection!.HasScope("lists:read")?cart:null;
        var liveLists=ready&&listFeedTarget is not null&&listFeedTarget==CurrentListFeedTarget()&&Volatile.Read(ref listFeedReady)!=0;
        var visibleStatus=pendingInventory is { } pending&&cart?.Document.View.AwaitingPersist==true
            ? $"Inventory progress paused after {pending.Batch.Applied:N0} units; retry saving to finish the retained batch."
            : status;
        Volatile.Write(ref view,new ClientView(connected,visibleStatus,connection?.StorageMode??"",connection?.HumanCode,connection?.VerificationUrl??endpoint.At("/plugin/verify").AbsoluteUri,
            connection?.Session,ready&&connection!.HasScope("lists:read")?lists:[],visibleCart?.Id,visibleCart?.Document.View,CanEdit(),ready&&connection!.HasScope("retainers:read")?characters:[],ready?history?.Entries??[]:[],market,sales,ready?estimate:null,connection?.Session?.Scopes??[],priceRegion,Volatile.Read(ref feedReady)!=0?"Live notifications (SSE)":"Polling fallback",ready?rosterStatus:"",registering,connection?.ApprovalUrl,
            visibleCart?.InstanceId,visibleCart?.RecoveryRevision??0,ready?history?.ReadIds:[],
            ready&&connection!.HasScope("retainers:read")?retainerSnapshots:null,ready&&refreshingRetainers,
            liveLists?"Live updates":"Periodic refresh",ready&&retainerPreferences,ready&&estimating,ready?history?.ReceivedTimes:null,
            ready&&connection!.HasScope("gil:read")?gilSummary:null,ready&&gilTrackingSupported,ready&&refreshingGil,ready?gilStatus:"",
            connection?.HasScope("gil:write")==true?gilOutbox?.PendingCount??0:0,
            State(),connection?.CanStaySignedIn==true,staySignedIn,usedProfile is not null&&usedProfile!=profile,
            ready&&connection!.HasScope("gil:read")?gilLedger:null,ready&&gilLedgerSupported,
            connection?.HasScope("gil:write")==true?gilOutbox?.PendingEventIds:null,ready&&connection!.HasScope("retainers:read")?retainerPrices:null));
    }
    private ConnectionState State()=>connection is not { } current?(inUse?ConnectionState.InUse:ConnectionState.Starting)
        :current.HumanCode is not null?ConnectionState.Approving
        :current.Connected?ConnectionState.Connected
        :current.UpdateRequired?ConnectionState.UpdateRequired
        :current.CanRestore?ConnectionState.Retrying
        :current.NeedsReconnect?ConnectionState.NeedsReconnect
        :ConnectionState.NotConnected;
    private async Task<Connection> AcquireConnection()
    {
        for(var attempt=0;;attempt++) {
            stop.Token.ThrowIfCancellationRequested();
            if(TryOpen(profile) is { } main)return main;
            // A reloaded plugin releases the profile within seconds. After that it belongs
            // to another game client, which can keep it for hours.
            if(attempt>=20) {
                for(var client=2;separateConnection&&client<=8;client++)
                    if(TryOpen($"{profile[..Math.Min(profile.Length,30)]}-{client}") is { } second)return second;
                inUse=true;
                status="Another game client on this PC is using this Ultros connection.";
            }
            else status="Waiting for the previous Ultros instance to finish closing...";
            Publish();
            await Task.Delay(500,stop.Token);
        }
    }
    private Connection? TryOpen(string name)
    {
        try{var opened=new Connection(root,endpoint,name,null,staySignedIn);usedProfile=name;return opened;}
        catch(ProfileBusyException){return null;}
    }
    private async Task Run()
    {
        try
        {
            connection=await AcquireConnection();
            inUse=false;
            await connection.Initialize(stop.Token);status=connection.Status;Publish();
            while(!stop.IsCancellationRequested)
            {
                OpenGilOutbox();
                while(commands.Reader.TryRead(out var command))
                {
                    try{await command();}
                    catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
                    catch(ApiFailure e){status=e.Message;if(e.Status==401){characters=[];lists=[];ClearRetainerState();ClearGilState();}}
                    catch(Exception e){status=SafeError(e);}
                    Publish();
                }
                try
                {
                    if(pendingInventory is not null&&(pendingInventory.Generation!=InventoryGeneration||DateTimeOffset.UtcNow>=nextInventory))ResumeInventory();
                    if(await connection.PollPairing(stop.Token)){status=connection.Status;nextLists=nextNotifications=nextCart=DateTimeOffset.MinValue;}
                    if(await connection.Restore(stop.Token)){status=connection.Status;nextLists=nextNotifications=nextCart=DateTimeOffset.MinValue;}
                    if(connection.Connected)
                    {
                        if(loadedDevice!=connection.Session!.Id){
                            CancelQueuedInventory();await StopFeed();
                            await StopListFeed();
                            // A failed save can delay the transition. Stop displaying
                            // the previous device's queued messages during that pause.
                            while(toasts.TryDequeue(out _)){}queuedToasts.Clear();
                            CloseCart();lists=[];characters=[];estimate=null;nextEstimate=DateTimeOffset.MaxValue;rosterStatus="";ClearRetainerState();ClearGilState();LoadInbox();nextLists=nextNotifications=nextCart=DateTimeOffset.MinValue;
                        }
                        if(DateTimeOffset.UtcNow>=nextLists)await RefreshAccount();
                        if(connection.HasScope("gil:write"))await FlushGilOutbox();
                        await UpdateGilLedger();
                        await UpdateRetainerPrices();
                        if(connection.HasScope("notifications:read"))await UpdateFeed();
                        await UpdateListFeed();
                        if(DateTimeOffset.UtcNow>=nextNotifications&&connection.HasScope("notifications:read"))await PollNotifications();
                        if(DateTimeOffset.UtcNow>=nextCart&&cart is not null){
                            var versionBefore=cart.Document.View.Version;
                            await SyncCart();
                            nextCart=DateTimeOffset.UtcNow.AddSeconds(60);
                            if(cart is not null&&(estimate is null||cart.Document.View.Version!=versionBefore))ScheduleEstimate(0);
                        }
                        if(DateTimeOffset.UtcNow>=nextEstimate&&cart is { } activeCart&&SessionReady()){
                            await FetchEstimate(new(connection.Session!.AccountId,connection.Session.Id,activeCart.Id,activeCart.InstanceId),manual:false);
                        }
                    }
                    else {
                        if(connection.CanRestore)status=connection.Status;
                        if(notificationFeed is not null)await StopFeed();
                        if(listFeed is not null)await StopListFeed();
                    }
                }
                catch(OperationCanceledException)when(stop.IsCancellationRequested){throw;}
                catch(Exception e){status=e is ApiFailure a?a.Message:SafeError(e);nextLists=nextNotifications=nextCart=DateTimeOffset.UtcNow.AddSeconds(15);}
                if(State() is var state&&state!=lastState) {
                    lastState=state;
                    // Say why once. After that, the result of the player's own clicks matters more.
                    if(state==ConnectionState.NeedsReconnect)status=connection.Status;
                }
                Publish();await Task.Delay(250,stop.Token);
            }
        }
        catch(OperationCanceledException)when(stop.IsCancellationRequested){}
        catch(Exception e){status=SafeError(e);Publish();}
        finally
        {
            await StopFeed();
            await StopListFeed();
            try{if(cart?.Document.View.AwaitingPersist==true)cart.Save();}catch{status="Final cart save failed; the last checkpoint is preserved.";}
            cart?.Dispose();cart=null;
            if(connection is not null){await connection.RevokeMemoryOnlyOnExit();connection.Dispose();}
        }
    }
    // Never expose exception messages from HTTP, JSON or credential APIs; they can contain secrets.
    private static string SafeError(Exception e)=>e switch{
        InvalidOperationException=>"The operation could not complete. Retry saving or reconnect; existing cart files are preserved.",
        IOException=>"Local storage is unavailable or this profile is open in another game process. Existing files are preserved.",
        HttpRequestException=>"Ultros could not be reached. Local cart work is preserved.",
        _=>"The operation could not complete. Reconnect or refresh to retry."
    };
    public void Dispose()
    {
        CancelQueuedInventory();commands.Writer.TryComplete();stop.Cancel();
        try{running.Wait(TimeSpan.FromSeconds(5));}catch(AggregateException){}
        // The worker retains ownership until its finally block completes.
    }
}

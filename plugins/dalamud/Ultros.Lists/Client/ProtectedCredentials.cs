using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;

namespace Ultros.Client;

/// <summary>
/// Refresh credentials only. Windows uses DPAPI. Wine (Linux, Steam Deck and Mac) has no
/// protected storage, so the credential stays in memory unless the player opts in to an
/// ordinary file that only their user account can open.
/// </summary>
internal sealed class ProtectedCredentials
{
    private readonly string directory;
    private readonly string path;
    private readonly string plainPath;
    private readonly string origin;
    private readonly byte[] entropy;
    private readonly bool protectedStorage;
    private readonly string unavailable = "Sign-in not saved. Reconnect after restarting the game.";
    private bool plainStorage;
    /// <summary>True only where Windows protection does not exist, never as a fallback when it fails.</summary>
    internal bool CanUsePlainFile { get; }
    internal bool CanPersist => protectedStorage || plainStorage;
    internal string Mode => protectedStorage ? "Sign-in saved, protected by your Windows account."
        : plainStorage ? "Sign-in saved in a file on this computer."
        : unavailable;
    private sealed record Envelope(int Version, string Origin, string Ciphertext);
    private sealed record PlainFile(int Version, string Origin, string RefreshToken);

    internal ProtectedCredentials(string directory, UltrosEndpoint endpoint, string profile, bool allowPlainFile = false)
    {
        Directory.CreateDirectory(directory);
        this.directory = directory;
        path = Path.Combine(directory, "refresh.protected.json");
        plainPath = Path.Combine(directory, "refresh.saved.json");
        origin = endpoint.Origin.AbsoluteUri;
        entropy = SHA256.HashData(Encoding.UTF8.GetBytes(origin + "/" + profile));
        if (!OperatingSystem.IsWindows() || IsWine())
        {
            CanUsePlainFile = true;
            plainStorage = allowPlainFile;
            if (!plainStorage) DeletePlainFile();
            return;
        }
        DeletePlainFile();
        try
        {
            ProtectDirectory(directory);
            var probe = RandomNumberGenerator.GetBytes(32);
            var protectedProbe = Transform(probe, false);
            var unprotected = Transform(protectedProbe, true);
            try
            {
                if (!CryptographicOperations.FixedTimeEquals(probe, unprotected))
                    throw new CryptographicException("Credential backend verification failed.");
                protectedStorage = true;
            }
            finally { CryptographicOperations.ZeroMemory(probe); CryptographicOperations.ZeroMemory(unprotected); }
        }
        catch
        {
            unavailable = "Sign-in not saved: Windows protected storage is unavailable. Reconnect after restarting the game.";
        }
    }

    internal string? Load()
    {
        if (plainStorage) return LoadPlainFile();
        if (!protectedStorage || !File.Exists(path)) return null;
        var info = new FileInfo(path);
        if (info.Length > 16 * 1024) throw new IOException("The protected credential file is invalid.");
        var envelope = JsonSerializer.Deserialize<Envelope>(File.ReadAllBytes(path), Protocol.Json)
            ?? throw new IOException("The protected credential file is invalid.");
        if (envelope.Version != 1 || envelope.Origin != origin) throw new CryptographicException("Credential origin mismatch.");
        var plain = Transform(Convert.FromBase64String(envelope.Ciphertext), true);
        try { return Encoding.UTF8.GetString(plain); }
        finally { CryptographicOperations.ZeroMemory(plain); }
    }

    internal void Save(string refresh)
    {
        if (plainStorage) { SavePlainFile(refresh); return; }
        if (!protectedStorage) return;
        var plain = Encoding.UTF8.GetBytes(refresh);
        try
        {
            var cipher = Transform(plain, false);
            AtomicFile.Write(path, JsonSerializer.SerializeToUtf8Bytes(new Envelope(1, origin, Convert.ToBase64String(cipher)), Protocol.Json));
        }
        finally { CryptographicOperations.ZeroMemory(plain); }
    }
    internal void Clear()
    {
        if (File.Exists(path)) File.Delete(path);
        DeletePlainFile();
    }

    /// <summary>Turn the unprotected file on or off. Turning it off deletes it immediately.</summary>
    internal void SetPlainFile(bool allowed, string? refresh)
    {
        if (!CanUsePlainFile) return;
        plainStorage = allowed;
        if (!allowed) DeletePlainFile();
        else if (refresh is not null) SavePlainFile(refresh);
    }

    private string? LoadPlainFile()
    {
        if (!File.Exists(plainPath)) return null;
        if (new FileInfo(plainPath).Length > 16 * 1024) throw new IOException("The saved credential file is invalid.");
        var file = JsonSerializer.Deserialize<PlainFile>(File.ReadAllBytes(plainPath), Protocol.Json)
            ?? throw new IOException("The saved credential file is invalid.");
        if (file.Version != 1 || file.Origin != origin) throw new CryptographicException("Credential origin mismatch.");
        return file.RefreshToken;
    }

    private void SavePlainFile(string refresh)
    {
        // Close the folder to other users first, so the file is never readable by them.
        RestrictToOwner();
        AtomicFile.Write(plainPath, JsonSerializer.SerializeToUtf8Bytes(new PlainFile(1, origin, refresh), Protocol.Json));
        if (!OperatingSystem.IsWindows())
            File.SetUnixFileMode(plainPath, UnixFileMode.UserRead | UnixFileMode.UserWrite);
    }

    private void RestrictToOwner()
    {
        // Wine maps these access rules to Unix permissions. This is best effort: the player
        // is told that other programs running as the same user can read the file.
        try
        {
            if (OperatingSystem.IsWindows()) ProtectDirectory(directory);
            else File.SetUnixFileMode(directory, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        }
        catch (SystemException) { }
    }

    private void DeletePlainFile()
    {
        if (File.Exists(plainPath)) File.Delete(plainPath);
    }

    private static bool IsWine() => OperatingSystem.IsWindows()
        && GetProcAddress(GetModuleHandleW("ntdll.dll"), "wine_get_version") != nint.Zero;

    [SupportedOSPlatform("windows")]
    private static void ProtectDirectory(string directory)
    {
        using var identity = WindowsIdentity.GetCurrent();
        var user = identity.User ?? throw new IOException("Current Windows user is unavailable.");
        var acl = new DirectorySecurity();
        acl.SetOwner(user);
        acl.SetAccessRuleProtection(true, false);
        acl.AddAccessRule(new FileSystemAccessRule(user, FileSystemRights.FullControl,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        new DirectoryInfo(directory).SetAccessControl(acl);
    }

    private byte[] Transform(byte[] input, bool decrypt)
    {
        if (!OperatingSystem.IsWindows()) throw new PlatformNotSupportedException();
        var data = new Blob { Length = input.Length, Data = Marshal.AllocHGlobal(input.Length) };
        var extra = new Blob { Length = entropy.Length, Data = Marshal.AllocHGlobal(entropy.Length) };
        var output = new Blob();
        try
        {
            Marshal.Copy(input, 0, data.Data, input.Length);
            Marshal.Copy(entropy, 0, extra.Data, entropy.Length);
            var ok = decrypt
                ? CryptUnprotectData(ref data, nint.Zero, ref extra, nint.Zero, nint.Zero, 1, out output)
                : CryptProtectData(ref data, null, ref extra, nint.Zero, nint.Zero, 1, out output);
            if (!ok || output.Length is < 1 or > 16 * 1024)
                throw new CryptographicException(new Win32Exception(Marshal.GetLastWin32Error()).Message);
            var bytes = new byte[output.Length];
            Marshal.Copy(output.Data, bytes, 0, bytes.Length);
            return bytes;
        }
        finally
        {
            Zero(data.Data, data.Length); Marshal.FreeHGlobal(data.Data);
            Marshal.FreeHGlobal(extra.Data);
            if (output.Data != nint.Zero) { Zero(output.Data, output.Length); _ = LocalFree(output.Data); }
        }
    }
    private static void Zero(nint data, int length)
    {
        for (var i = 0; i < length; i++) Marshal.WriteByte(data, i, 0);
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct Blob { public int Length; public nint Data; }

    [DllImport("crypt32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CryptProtectData(ref Blob input, string? description, ref Blob entropy, nint reserved, nint prompt, int flags, out Blob output);
    [DllImport("crypt32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CryptUnprotectData(ref Blob input, nint description, ref Blob entropy, nint reserved, nint prompt, int flags, out Blob output);
    [DllImport("kernel32.dll")]
    private static extern nint LocalFree(nint memory);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern nint GetModuleHandleW(string module);
    [DllImport("kernel32.dll", CharSet = CharSet.Ansi, ExactSpelling = true)]
    private static extern nint GetProcAddress(nint module, string name);
}

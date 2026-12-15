using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Web.Script.Serialization;

// Load the actual release bytes without launching the GUI. Every destination
// is private to this run, including the fake Downloads folder.
internal static class BootstrapTests
{
    delegate string Ensure(string source, string directory, Func<string, bool> confirm);
    static readonly string Root = AppDomain.CurrentDomain.BaseDirectory;
    static readonly string Source = Path.Combine(Root, "다운로드 파일", "사용자 편집 (2).exe");
    static readonly JavaScriptSerializer Json = new JavaScriptSerializer();
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false, true);

    static T Method<T>(Assembly program, string name) where T : class
    {
        var method = program.GetType("Bootstrap", true).GetMethod(name, BindingFlags.Static | BindingFlags.NonPublic);
        return Delegate.CreateDelegate(typeof(T), method) as T;
    }

    static void Check(bool condition, string what)
    {
        if (!condition) throw new Exception(what);
    }

    static string Hash(string path)
    {
        using (var sha = SHA256.Create())
        using (var file = File.OpenRead(path))
            return BitConverter.ToString(sha.ComputeHash(file)).Replace("-", "").ToLowerInvariant();
    }

    static string VersionOf(string cli)
    {
        var start = new ProcessStartInfo(cli, "--version") {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true
        };
        using (var process = Process.Start(start))
        {
            Check(process.WaitForExit(10000), "--version timeout");
            string text = process.StandardOutput.ReadToEnd().Trim();
            Check(process.ExitCode == 0 && text.StartsWith("xllock "), "bad reference CLI version");
            return text.Substring("xllock ".Length);
        }
    }

    sealed class Bin
    {
        internal readonly string Dir, Cli, Gui, Receipt, Lock;

        internal Bin(string name)
        {
            Dir = Path.Combine(Root, "설치 위치 (개인)", name);
            Cli = Path.Combine(Dir, "xllock.exe");
            Gui = Path.Combine(Dir, "xllock-explorer.exe");
            Receipt = Path.Combine(Dir, ".xllock-receipt.json");
            Lock = Path.Combine(Dir, ".xllock-upgrade.lock");
        }

        // Keep this independent of the launcher's serializer. The Rust
        // upgrade reader rejects both unknown fields and a UTF-8 BOM.
        internal Dictionary<string, object> Fields(string version, string hash)
        {
            return new Dictionary<string, object> {
                { "schemaVersion", 1 }, { "manager", "standalone" }, { "version", version },
                { "target", "win32-x64" }, { "executable", Cli }, { "releaseRepository", "cpaikr/xllock" },
                { "releaseTag", "v" + version }, { "assetName", "xllock-" + version + "-win32-x64.tar.gz" },
                { "sha256", hash }
            };
        }

        internal void Verify(string version, string hash, string launcherHash)
        {
            Check(Hash(Gui) == launcherHash, "wrong installed launcher");
            Check(Hash(Cli) == hash, "wrong installed CLI");
            var text = Utf8.GetString(File.ReadAllBytes(Receipt));
            Check(text.Length > 0 && text[0] != '\uFEFF', "invalid receipt encoding");
            var actual = Json.Deserialize<Dictionary<string, object>>(text);
            var expected = Fields(version, hash);
            Check(actual.Count == expected.Count && !actual.Except(expected).Any(), "receipt mismatch: " + text);
        }

        internal void Seed(string version)
        {
            Directory.CreateDirectory(Dir);
            // Not runnable: verifying a managed upgrade must not execute
            // arbitrary pre-existing bytes from the installation folder.
            File.WriteAllText(Cli, "placeholder CLI " + version);
            File.WriteAllText(Receipt, Json.Serialize(Fields(version, Hash(Cli))) + "\n", Utf8);
        }

        internal string[] Snapshot()
        {
            if (!Directory.Exists(Dir)) return new string[0];
            return Directory.GetFiles(Dir, "*", SearchOption.AllDirectories)
                .Where(f => f != Lock).OrderBy(f => f).Select(f => f + " " + Hash(f)).ToArray();
        }

        internal void Refused(Ensure install, string reason)
        {
            var before = Snapshot();
            try { install(Source, Dir, _ => true); }
            catch (IOException error)
            {
                Check(Snapshot().SequenceEqual(before), reason + " changed existing files");
                Console.WriteLine("Refused {0} ({1})", reason, error.GetType().Name);
                return;
            }
            throw new Exception("Expected refusal: " + reason);
        }
    }

    static void Destinations(Assembly download)
    {
        var destination = Method<Func<string, string, string, string, string>>(download, "Destination");
        var standard = new Bin("standard");
        var alternate = new Bin("alternate");
        var custom = new Bin("custom");
        var registered = new Bin("registered");
        Check(destination(Source, null, standard.Dir, alternate.Dir) == standard.Dir, "fresh install destination");
        alternate.Seed("0.2.0");
        Check(destination(Source, null, standard.Dir, alternate.Dir) == alternate.Dir, "alternate CLI not reused");
        standard.Seed("0.2.0");
        Check(destination(Source, null, standard.Dir, alternate.Dir) == standard.Dir, "standard CLI not preferred");
        Directory.CreateDirectory(custom.Dir);
        File.Copy(Source, custom.Gui);
        Check(destination(custom.Gui, null, standard.Dir, alternate.Dir) == standard.Dir, "used unmanaged source");
        custom.Seed("0.2.0");
        Check(destination(custom.Gui, null, standard.Dir, alternate.Dir) == custom.Dir, "lost custom bin");
        Check(destination(custom.Gui, registered.Gui, standard.Dir, alternate.Dir) == registered.Dir, "lost registered bin");
    }

    static void CheckIcon(string path)
    {
        using (var embedded = Icon.ExtractAssociatedIcon(Source))
        using (var expected = new Icon(path, embedded.Size))
        using (var actual = embedded.ToBitmap())
        using (var reference = expected.ToBitmap())
        {
            for (int y = 0; y < actual.Height; y++)
                for (int x = 0; x < actual.Width; x++)
                    Check(actual.GetPixel(x, y) == reference.GetPixel(x, y), "wrong Explorer icon");
        }
    }

    static void Run(string launcher, string cli, string icon)
    {
        var version = VersionOf(cli);
        var hash = Hash(cli);
        var launcherHash = Hash(launcher);
        var downloads = Directory.CreateDirectory(Path.GetDirectoryName(Source));
        File.Copy(launcher, Source);
        CheckIcon(icon);
        var download = Assembly.Load(File.ReadAllBytes(Source));
        Destinations(download);
        var install = Method<Ensure>(download, "Ensure");
        var fresh = new Bin("처음 설치");
        int prompts = 0;
        Check(install(Source, fresh.Dir, _ => { prompts++; return false; }) == null, "cancelled install returned a path");
        Check(prompts == 1 && !Directory.Exists(fresh.Dir), "cancelled install wrote files or skipped confirmation");

        var changed = new Bin("changed during confirmation");
        try
        {
            install(Source, changed.Dir, _ => {
                Directory.CreateDirectory(changed.Dir);
                File.WriteAllText(changed.Gui, "foreign");
                return true;
            });
            throw new Exception("accepted a file created during setup");
        }
        catch (IOException)
        {
            Check(!File.Exists(changed.Cli) && !File.Exists(changed.Receipt)
                && File.ReadAllText(changed.Gui) == "foreign", "overwrote another installation");
        }

        var decoy = Path.Combine(downloads.FullName, "xllock.exe");
        File.WriteAllText(decoy, "unrelated");
        Check(install(Source, fresh.Dir, _ => { prompts++; return true; }) == fresh.Gui, "wrong install location");
        Check(prompts == 2 && File.ReadAllText(decoy) == "unrelated", "confirmation or decoy mismatch");
        File.Delete(decoy);
        fresh.Verify(version, hash, launcherHash);
        Check(install(Source, fresh.Dir, _ => { throw new Exception("unexpected reinstall prompt"); }) == fresh.Gui,
            "repeat launch did not reuse the managed copy");

        var old = new Bin("prior");
        old.Seed("0.2.0");
        using (var locked = File.Open(old.Lock, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.ReadWrite))
        {
            locked.Lock(0, 1);
            old.Refused(install, "concurrent upgrade");
        }
        using (File.Open(old.Receipt, FileMode.Open, FileAccess.Read, FileShare.Read))
            old.Refused(install, "receipt replacement blocked");
        var equivalent = old.Fields("0.2.0", Hash(old.Cli));
        equivalent["executable"] = old.Cli.ToUpperInvariant();
        File.WriteAllText(old.Receipt, Json.Serialize(equivalent), Utf8);
        Check(install(Source, old.Dir, _ => true) == old.Gui, "old installation upgrade failed");
        old.Verify(version, hash, launcherHash);

        var newer = new Bin("newer");
        newer.Seed("999.0.0");
        var newerCli = Hash(newer.Cli);
        var newerReceipt = Hash(newer.Receipt);
        Check(install(Source, newer.Dir, _ => true) == newer.Gui, "failed to reuse newer CLI");
        newer.Verify("999.0.0", newerCli, launcherHash);
        Check(Hash(newer.Receipt) == newerReceipt, "replaced newer receipt");
        File.Delete(newer.Cli);
        newer.Refused(install, "repair that would downgrade a missing newer CLI");

        var foreign = new Bin("unmanaged");
        Directory.CreateDirectory(foreign.Dir);
        File.WriteAllText(foreign.Cli, "unowned");
        foreign.Refused(install, "unmanaged CLI");
        foreign.Seed("0.2.0");
        File.AppendAllText(foreign.Cli, "tampered");
        foreign.Refused(install, "altered CLI");
        foreign.Seed("0.2.0");
        File.WriteAllText(foreign.Receipt, "{");
        foreign.Refused(install, "malformed receipt");
        var fields = foreign.Fields("0.2.0", Hash(foreign.Cli));
        fields["executable"] = decoy;
        File.WriteAllText(foreign.Receipt, Json.Serialize(fields), Utf8);
        foreign.Refused(install, "receipt for a different path");

        File.Delete(Source);
        File.Delete(fresh.Cli);
        var repair = Method<Ensure>(Assembly.Load(File.ReadAllBytes(fresh.Gui)), "Ensure");
        Check(repair(fresh.Gui, fresh.Dir, _ => true) == fresh.Gui, "missing CLI was not repaired");
        fresh.Verify(version, hash, launcherHash);
        Check(VersionOf(fresh.Cli) == version, "repaired CLI did not run after deleting the download");
    }

    static int Main(string[] args)
    {
        try
        {
            Run(args[0], args[1], args[2]);
            Console.WriteLine("Standalone install, receipt, repeat, upgrade, rollback and repair passed.");
            return 0;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine(error);
            return 1;
        }
    }
}

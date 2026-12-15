using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Web.Script.Serialization;
using System.Windows.Forms;

// Select the installation before starting a CLI. Never search the working
// directory or PATH for an executable to run.
internal static class Bootstrap
{
    const string Cli = "xllock.exe";
    const string Gui = "xllock-explorer.exe";
    const string Receipt = ".xllock-receipt.json";
    static readonly Assembly Bundle = typeof(Bootstrap).Assembly;
    static readonly string VersionText = Bundle.GetName().Version.ToString(3);
    static readonly JavaScriptSerializer Json = new JavaScriptSerializer();

    internal static string Install(bool openingDocument = false)
    {
        string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        string profile = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        if (String.IsNullOrEmpty(local) || String.IsNullOrEmpty(profile))
            throw new IOException("사용자 설치 폴더를 찾을 수 없습니다.");
        string standard = Path.Combine(local, @"xllock\bin");
        string alternate = Path.Combine(profile, @".local\bin");
        string source = Bundle.Location;
        string registered = Registration.InstalledLauncher();
        string directory = Destination(source, registered, standard, alternate);
        // A normal Explorer command must not take an upgrade lock on each
        // workbook open. Open With may instead point at a fresh download.
        if (openingDocument && String.Equals(registered, source, StringComparison.OrdinalIgnoreCase)
            && File.Exists(Path.Combine(directory, Cli))) return source;
        return Ensure(source, directory, question => MessageBox.Show(question, "xllock 설치",
            MessageBoxButtons.OKCancel, MessageBoxIcon.Information) == DialogResult.OK);
    }

    internal static string Destination(string source, string registered, string standard, string alternate)
    {
        // Keep custom -BinDirectory installs and existing commands stable.
        if (registered != null) return Path.GetDirectoryName(registered);
        string own = Path.GetDirectoryName(source);
        if (String.Equals(Path.GetFileName(source), Gui, StringComparison.OrdinalIgnoreCase) &&
            File.Exists(Path.Combine(own, Receipt))) return own;
        if (File.Exists(Path.Combine(standard, Receipt))) return standard;
        if (File.Exists(Path.Combine(alternate, Receipt))) return alternate;
        return standard;
    }

    static string Hash(string path)
    {
        using (var input = File.OpenRead(path))
        using (var hash = SHA256.Create())
            return BitConverter.ToString(hash.ComputeHash(input)).Replace("-", "").ToLowerInvariant();
    }

    static IOException Conflict(string path)
    {
        return new IOException("기존 파일이나 설치 기록을 확인할 수 없어 덮어쓰지 않았습니다.\n" +
            path + "\n설치 폴더와 파일을 확인한 뒤 다시 시도하세요.");
    }

    static bool Regular(string path)
    {
        FileAttributes attributes;
        try { attributes = File.GetAttributes(path); }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
        if ((attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != 0) throw Conflict(path);
        return true;
    }

    static Dictionary<string, object> Record(string exe, string version, string digest)
    {
        return new Dictionary<string, object> {
            { "schemaVersion", 1 }, { "manager", "standalone" }, { "version", version },
            { "target", "win32-x64" }, { "executable", exe },
            { "releaseRepository", "cpaikr/xllock" }, { "releaseTag", "v" + version },
            { "assetName", "xllock-" + version + "-win32-x64.tar.gz" }, { "sha256", digest }
        };
    }

    static Version Existing(string receipt, string cli, string cliBefore)
    {
        if (!Regular(receipt))
        {
            if (cliBefore != null) throw Conflict(cli);
            return null;
        }
        if (new FileInfo(receipt).Length > 65536) throw Conflict(receipt);
        try
        {
            var record = Json.Deserialize<Dictionary<string, object>>(File.ReadAllText(receipt));
            object v, d, exe;
            Version version;
            if (record == null || !record.TryGetValue("version", out v) || !record.TryGetValue("sha256", out d)
                || !Version.TryParse(v as string, out version) || version.Build < 0 || version.Revision >= 0
                || !(d is string) || ((string)d).Length != 64 || !((string)d).All(Uri.IsHexDigit)
                || !record.TryGetValue("executable", out exe)
                || !String.Equals(cli, exe as string, StringComparison.OrdinalIgnoreCase)
                || record.Count != 9 || Record((string)exe, version.ToString(), (string)d).Except(record).Any())
                throw Conflict(receipt);
            if (cliBefore != null && !String.Equals((string)d, cliBefore, StringComparison.OrdinalIgnoreCase))
                throw Conflict(cli);
            return version;
        }
        catch (ArgumentException) { throw Conflict(receipt); }
        catch (InvalidOperationException) { throw Conflict(receipt); }
    }

    static void CheckFolder(string directory)
    {
        for (var dir = new DirectoryInfo(directory); dir != null; dir = dir.Parent)
            if (dir.Exists && (dir.Attributes & FileAttributes.ReparsePoint) != 0) throw Conflict(dir.FullName);
    }

    static string Snapshot(string path)
    {
        if (!Regular(path)) return null;
        if (Path.GetFileName(path) == Receipt && new FileInfo(path).Length > 65536) throw Conflict(path);
        return Hash(path);
    }

    static void CheckUnchanged(string path, string before)
    {
        if (Snapshot(path) != before) throw Conflict(path);
    }

    internal static string Ensure(string source, string directory, Func<string, bool> confirm)
    {
        if (String.IsNullOrEmpty(directory) || directory.Contains("%") ||
            directory.StartsWith(@"\\", StringComparison.Ordinal) || directory.Length < 3 ||
            directory[1] != ':' || directory[2] != '\\' ||
            new DriveInfo(Path.GetPathRoot(directory)).DriveType == DriveType.Network)
            throw new IOException("설치 위치는 % 문자가 없는 로컬 폴더여야 합니다.");
        directory = Path.GetFullPath(directory);
        CheckFolder(directory);
        string cli = Path.Combine(directory, Cli);
        string receipt = Path.Combine(directory, Receipt);
        string launcher = Path.Combine(directory, Gui);
        string cliBefore = Snapshot(cli);
        string receiptBefore = Snapshot(receipt);
        string guiBefore = Snapshot(launcher);
        bool present = cliBefore != null;
        var old = Existing(receipt, cli, cliBefore);
        var version = new Version(VersionText);
        string digest = Bundle.GetCustomAttributes<AssemblyMetadataAttribute>().Single(a => a.Key == "CliSha256").Value;
        if (!present && old > version)
            throw new IOException("설치 기록보다 오래된 버전입니다. 최신 xllock-explorer.exe로 복구하세요.");
        bool updateCli = !present || old < version;
        if (old == version && present && cliBefore != digest) throw Conflict(cli);
        bool updateGui = guiBefore == null || !String.Equals(source, launcher, StringComparison.OrdinalIgnoreCase)
            && Hash(source) != guiBefore;
        if (updateGui && guiBefore != null)
        {
            if (old == null) throw Conflict(launcher);
            var installed = AssemblyName.GetAssemblyName(launcher);
            if (installed.Name != "xllock-explorer") throw Conflict(launcher);
            if (installed.Version > Bundle.GetName().Version) updateGui = false;
        }
        if (!updateCli && !updateGui) return launcher;
        if (!confirm("xllock " + VersionText + " 설치\n현재 계정에 설치하거나 기존 버전을 업데이트할까요?\n\n" +
            directory + "\n\n설치 후 탐색기 설정이 열립니다. 기본 앱은 그대로 유지됩니다.")) return null;

        CheckFolder(directory);
        Directory.CreateDirectory(directory);
        string lockPath = Path.Combine(directory, ".xllock-upgrade.lock");
        Regular(lockPath);
        using (var gate = new FileStream(lockPath, FileMode.OpenOrCreate, FileAccess.Write, FileShare.ReadWrite))
        {
            // The Rust updater holds an exclusive whole-file lock here.
            try { gate.Lock(0, 1); }
            catch (IOException) { throw new IOException("다른 업데이트가 진행 중입니다. 잠시 뒤 다시 시도하세요."); }
            CheckUnchanged(cli, cliBefore);
            CheckUnchanged(receipt, receiptBefore);
            CheckUnchanged(launcher, guiBefore);
            string stage = Path.Combine(directory, ".xllock-install-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(stage);
            var undo = new Stack<Action>();
            bool keep = false;
            try
            {
                if (updateCli)
                {
                    string candidate = Path.Combine(stage, Cli);
                    using (var input = Bundle.GetManifestResourceStream(Cli))
                    using (var output = File.Open(candidate, FileMode.CreateNew, FileAccess.Write))
                        input.CopyTo(output);
                    if (Hash(candidate) != digest) throw new IOException("내장 CLI의 체크섬이 일치하지 않습니다.");
                    Registration.CheckCli(stage);
                    File.WriteAllText(Path.Combine(stage, Receipt),
                        Json.Serialize(Record(cli, VersionText, digest)) + "\n", new UTF8Encoding(false));
                }
                if (updateGui) File.Copy(source, Path.Combine(stage, Gui));
                if (updateCli)
                {
                    Publish(stage, cli, cliBefore, undo);
                    Publish(stage, receipt, receiptBefore, undo);
                }
                if (updateGui) Publish(stage, launcher, guiBefore, undo);
                return launcher;
            }
            catch (Exception error)
            {
                while (undo.Count > 0)
                {
                    try { undo.Pop()(); }
                    catch (IOException) { keep = true; }
                    catch (UnauthorizedAccessException) { keep = true; }
                }
                if (keep) throw new IOException("설치를 복원하지 못했습니다. 백업을 확인하세요.\n" + stage, error);
                throw new IOException("설치하지 못했습니다. xllock으로 편집하거나 둘러보는 파일을 닫고 다시 시도하세요.\n" + error.Message, error);
            }
            finally
            {
                if (!keep) Directory.Delete(stage, true);
            }
        }
    }

    static void Publish(string stage, string path, string before, Stack<Action> undo)
    {
        string staged = Path.Combine(stage, Path.GetFileName(path));
        CheckUnchanged(path, before);
        if (before != null)
        {
            string backup = staged + ".bak";
            File.Replace(staged, path, backup);
            undo.Push(() => File.Replace(backup, path, null));
        }
        else
        {
            File.Move(staged, path);
            undo.Push(() => File.Delete(path));
        }
    }
}

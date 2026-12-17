using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

using Values = System.Collections.Generic.Dictionary<string, string>;

internal static class Registration
{
    const string App = "xllock";
    const string ProgId = "xllock.Workbook";
    const string Registered = @"Software\RegisteredApplications";
    const string Capabilities = @"Software\xllock\Capabilities";
    static readonly Entry Mute = new Entry(@"Software\xllock\MuteWaitNotices", new Values { { "", "1" } });
    static readonly string[] Extensions = { ".xlsx", ".xlsm", ".xlsb" };

    internal interface IKeys
    {
        Values Read(string path, string only);
        void Set(string path, string name, string value);
        void Delete(string path, string only);
        bool IsDefault(string extension);
    }

    internal static bool IsOurHandler(string id)
    {
        return String.Equals(id, ProgId, StringComparison.OrdinalIgnoreCase) ||
               String.Equals(id, @"Applications\xllock-explorer.exe", StringComparison.OrdinalIgnoreCase);
    }

    sealed class UserKeys : IKeys
    {
        public Values Read(string path, string only)
        {
            using (var key = Registry.CurrentUser.OpenSubKey(path))
            {
                if (key == null) return null;
                // RegisteredApplications is shared. Only inspect our own value.
                var names = key.GetValueNames();
                if (only != null)
                {
                    names = names.Where(n => String.Equals(n, only, StringComparison.OrdinalIgnoreCase)).ToArray();
                    if (names.Length == 0) return null;
                }
                else if (key.GetSubKeyNames().Any(n => !OwnedChildren.Contains(path + "\\" + n)))
                    throw Conflict(path);
                if (names.Any(n => key.GetValueKind(n) != RegistryValueKind.String)) throw Conflict(path);
                return names.ToDictionary(n => n, n => (string)key.GetValue(n));
            }
        }

        public void Set(string path, string name, string value)
        {
            using (var key = Registry.CurrentUser.CreateSubKey(path))
                key.SetValue(name, value, RegistryValueKind.String);
        }

        public void Delete(string path, string only)
        {
            if (only != null)
            {
                using (var key = Registry.CurrentUser.OpenSubKey(path, true)) key.DeleteValue(only);
            }
            else Registry.CurrentUser.DeleteSubKey(path);
        }

        [DllImport("shlwapi.dll", CharSet = CharSet.Unicode)]
        static extern int AssocQueryString(uint flags, uint query, string association, string extra,
            StringBuilder result, ref uint size);

        public bool IsDefault(string extension)
        {
            string path = @"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\" + extension + @"\UserChoice";
            using (var key = Registry.CurrentUser.OpenSubKey(path))
                if (key != null && IsOurHandler(key.GetValue("ProgId") as string))
                    return true;
            var result = new StringBuilder(1024);
            uint size = (uint)result.Capacity;
            int hr = AssocQueryString(0, 20, extension, null, result, ref size); // ASSOCSTR_PROGID
            if (hr == unchecked((int)0x80070483)) return false; // ERROR_NO_ASSOCIATION
            if (hr != 0) throw new IOException(extension + " 기본 앱을 확인할 수 없어 등록을 유지합니다.");
            return IsOurHandler(result.ToString());
        }
    }

    static Exception Conflict(string path)
    {
        return new InvalidOperationException("다른 설치본이나 기존 설정과 충돌합니다. 설정을 확인해 주세요.\n" + path);
    }

    sealed class Entry
    {
        internal readonly string Path;
        internal readonly Values Data;
        readonly string only;
        readonly Entry legacy;

        internal Entry(string path, Values data, string oldCaption = null)
        {
            Path = path;
            Data = data;
            only = path == Registered ? App : null;
            if (oldCaption != null)
            {
                var old = new Values(data);
                old["MUIVerb"] = oldCaption;
                legacy = new Entry(path, old);
            }
        }

        internal Entry Match(IKeys keys)
        {
            var current = keys.Read(Path, only);
            if (current == null) return null;
            if (current.Count == Data.Count && !current.Except(Data).Any()) return this;
            if (legacy != null && current.Count == legacy.Data.Count && !current.Except(legacy.Data).Any())
                return legacy;
            throw Conflict(Path);
        }

        internal bool Exists(IKeys keys) { return Match(keys) != null; }

        internal void UpdateCaption(IKeys keys, Stack<Action> undo)
        {
            if (Match(keys) != legacy) throw Conflict(Path);
            keys.Set(Path, "MUIVerb", Data["MUIVerb"]);
            undo.Push(() => {
                if (Match(keys) != this) throw Conflict(Path);
                keys.Set(Path, "MUIVerb", legacy.Data["MUIVerb"]);
            });
        }

        internal void Add(IKeys keys, Stack<Action> undo)
        {
            if (keys.Read(Path, only) != null) throw Conflict(Path);
            if (undo != null) undo.Push(() => {
                var current = keys.Read(Path, only);
                if (current == null) return;
                if (current.Except(Data).Any()) throw Conflict(Path);
                keys.Delete(Path, only);
            });
            foreach (var pair in Data) keys.Set(Path, pair.Key, pair.Value);
        }

        internal void Remove(IKeys keys, Stack<Action> undo)
        {
            if (!Exists(keys)) throw Conflict(Path);
            keys.Delete(Path, only);
            undo.Push(() => Add(keys, null));
        }
    }

    static Entry Command(string path, string launcher, string option)
    {
        return new Entry(path + @"\command", new Values { { "", "\"" + launcher + "\" " + option + " \"%1\"" } });
    }

    static IEnumerable<Entry> Menu(string launcher, string action, string caption, char shortcut)
    {
        foreach (var ext in Extensions)
        {
            string verb = @"Software\Classes\SystemFileAssociations\" + ext + @"\shell\xllock." + action;
            yield return new Entry(verb, new Values {
                { "MUIVerb", caption + " (&" + shortcut + ")" },
                { "MultiSelectModel", "Single" }, { "NeverDefault", "" }
            }, caption);
            yield return Command(verb, launcher, "--" + action);
        }
    }

    static IEnumerable<Entry> Edit(string launcher) { return Menu(launcher, "edit", "xllock으로 편집", 'X'); }
    static IEnumerable<Entry> Activity(string launcher) { return Menu(launcher, "activity", "xllock 작업 현황", 'K'); }
    static IEnumerable<Entry> Explore(string launcher) { return Menu(launcher, "explore", "xllock으로 둘러보기", 'L'); }

    static IEnumerable<Entry> Candidate(string launcher)
    {
        const string root = @"Software\Classes\" + ProgId;
        yield return new Entry(root, new Values { { "", "Excel 통합 문서" }, { "Launcher", launcher } });
        yield return new Entry(root + @"\shell", new Values { { "", "open" } });
        yield return new Entry(root + @"\shell\open", new Values { { "MultiSelectModel", "Document" } });
        yield return Command(root + @"\shell\open", launcher, "--open");
        yield return new Entry(Capabilities, new Values {
            { "ApplicationName", App }, { "ApplicationDescription", "Excel 통합 문서의 버전을 확인하고 편집합니다." },
            { "ApplicationIcon", "\"" + launcher + "\",0" }
        });
        yield return new Entry(Capabilities + @"\FileAssociations", Extensions.ToDictionary(e => e, e => ProgId));
        yield return new Entry(Registered, new Values { { App, Capabilities } });
    }

    static IEnumerable<Entry> AllEntries()
    {
        return Edit("").Concat(Activity("")).Concat(Explore("")).Concat(Candidate(""));
    }

    static readonly HashSet<string> OwnedChildren = new HashSet<string>(AllEntries().Select(entry => entry.Path));

    static CheckState State(IKeys keys, IEnumerable<Entry> entries)
    {
        bool unused;
        return State(keys, entries, out unused);
    }

    static CheckState State(IKeys keys, IEnumerable<Entry> entries, out bool refresh)
    {
        bool legacy = false;
        var states = entries.Select(e => {
            var current = e.Match(keys);
            if (current != null && current != e) legacy = true;
            return current != null;
        }).Distinct().ToArray();
        refresh = legacy && states.Length == 1;
        if (states.Length > 1) return CheckState.Indeterminate;
        return states[0] ? CheckState.Checked : CheckState.Unchecked;
    }

    internal static void Apply(IKeys keys, string launcher, bool? menu, bool? candidate, bool? explore = null,
                               bool? notices = null)
    {
        if (launcher.Contains("%"))
            throw new InvalidOperationException("실행기를 % 문자가 없는 폴더에 두세요.");
        // Validate all touched keys before writing. Remove children before
        // parents, and the shared advertisement before the ProgID.
        var actions = new List<Action<Stack<Action>>>();
        Action<IEnumerable<Entry>, bool?> plan = (entries, enabled) => {
            if (!enabled.HasValue) return;
            foreach (var entry in enabled.Value ? entries : entries.Reverse())
            {
                var current = entry.Match(keys);
                if (!enabled.Value && current != null) actions.Add(undo => current.Remove(keys, undo));
                else if (enabled.Value && current == null) actions.Add(undo => entry.Add(keys, undo));
                else if (enabled.Value && current != entry) actions.Add(undo => entry.UpdateCaption(keys, undo));
            }
        };
        plan(Edit(launcher).Concat(Activity(launcher)), menu);
        plan(Explore(launcher), explore);
        plan(Candidate(launcher), candidate);
        plan(new[] { Mute }, !notices);
        if (candidate == false)
        {
            var defaults = Extensions.Where(keys.IsDefault).ToArray();
            if (defaults.Length > 0)
                throw new InvalidOperationException("Windows 기본 앱에서 " + String.Join(", ", defaults) +
                    "의 기본 앱을 Excel 등으로 변경한 뒤 등록을 해제하세요.");
        }
        var rollback = new Stack<Action>();
        try { foreach (var change in actions) change(rollback); }
        catch (Exception error)
        {
            var errors = new List<Exception> { error };
            while (rollback.Count != 0)
            {
                try { rollback.Pop()(); }
                catch (Exception failure) { errors.Add(failure); }
            }
            if (errors.Count != 1)
                throw new AggregateException("설정을 모두 복원하지 못했습니다. 레지스트리 설정을 확인해 주세요.", errors);
            throw;
        }
    }

    internal static void CheckCli(string directory)
    {
        // Earlier CLIs reject the checkpoint handshake before printing help.
        CheckCommand(directory, "manual --checkpoints");
        CheckCommand(directory, "activity");
        CheckCommand(directory, "series split");
    }

    static void CheckCommand(string directory, string command)
    {
        var start = new ProcessStartInfo(Path.Combine(directory, "xllock.exe"), command + " --help") {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true
        };
        if (File.Exists(start.FileName))
        {
            using (var process = Process.Start(start))
            {
                var help = process.StandardOutput.ReadToEndAsync();
                process.StandardError.ReadToEndAsync();
                if (process.WaitForExit(10000) && process.ExitCode == 0 && help.Result.Contains("--series")) return;
            }
        }
        throw new InvalidOperationException("편집과 작업 현황, 버전 그룹 설정, 편집 중 버전 남기기를 지원하는 xllock.exe를 실행기와 같은 폴더에 두세요.");
    }

    [DllImport("shell32.dll")]
    static extern void SHChangeNotify(int eventId, uint flags, IntPtr item1, IntPtr item2);

    internal static bool NoticesEnabled()
    {
        // A damaged or unreadable optional setting must not interrupt an edit.
        try { return !Mute.Exists(new UserKeys()); }
        catch (Exception) { return false; }
    }

    internal static void UpgradeMenu(string path)
    {
        CheckCli(Path.GetDirectoryName(path));
        bool created;
        using (var mutex = new Mutex(false, @"Local\xllock.explorer.configure", out created))
        {
            if (!created) throw new InvalidOperationException("설정 변경 중입니다.");
            if (UpgradeMenu(new UserKeys(), path))
                SHChangeNotify(0x08000000, 0, IntPtr.Zero, IntPtr.Zero);
        }
    }

    // Refresh only menus already enabled for this installation.
    internal static bool UpgradeMenu(IKeys keys, string path)
    {
        var edit = State(keys, Edit(path));
        var explore = State(keys, Explore(path));
        if (edit == CheckState.Indeterminate || explore == CheckState.Indeterminate) throw Conflict(path);
        if (edit == CheckState.Unchecked && explore == CheckState.Unchecked) return false;
        Apply(keys, path, edit == CheckState.Checked ? true : (bool?)null, null,
              explore == CheckState.Checked ? true : (bool?)null);
        return true;
    }

    internal static string InstalledLauncher()
    {
        return InstalledLauncher(new UserKeys());
    }

    internal static string InstalledLauncher(IKeys keys)
    {
        string installed = null;
        foreach (var entry in AllEntries())
        {
            if (!entry.Path.EndsWith(@"\command", StringComparison.Ordinal)) continue;
            Values key = keys.Read(entry.Path, null);
            if (key == null) continue;
            string command;
            string suffix = entry.Data[""].Substring(1);
            if (key.Count != 1 || !key.TryGetValue("", out command) ||
                !command.StartsWith("\"", StringComparison.Ordinal) ||
                !command.EndsWith(suffix, StringComparison.Ordinal) || command.Length <= suffix.Length + 1)
                throw Conflict(entry.Path);
            string path = command.Substring(1, command.Length - suffix.Length - 1);
            if (!String.Equals(Path.GetFileName(path), "xllock-explorer.exe", StringComparison.OrdinalIgnoreCase)
                || installed != null && !String.Equals(installed, path, StringComparison.OrdinalIgnoreCase))
                throw Conflict(entry.Path);
            installed = path;
        }
        return installed;
    }

    internal static void Configure(string path, bool removalOnly = false)
    {
        bool created;
        using (var mutex = new Mutex(false, @"Local\xllock.explorer.configure", out created))
        {
            if (!created) throw new InvalidOperationException("다른 창에서 설정을 변경하고 있습니다.");
            var keys = new UserKeys();
            bool refreshMenu, refreshExplore;
            var editState = State(keys, Edit(path).Concat(Activity(path)), out refreshMenu);
            var exploreState = State(keys, Explore(path), out refreshExplore);
            using (var dialog = new Settings(editState, State(keys, Candidate(path)),
                exploreState, !Mute.Exists(keys), (menu, candidate, explore, notices) => {
                if (removalOnly && (menu == true || candidate == true || explore == true))
                    throw new InvalidOperationException("기존 설정만 해제할 수 있습니다.");
                if (menu == true || candidate == true)
                    CheckCli(Path.GetDirectoryName(path));
                Apply(keys, path, menu, candidate, explore, notices);
                SHChangeNotify(0x08000000, 0, IntPtr.Zero, IntPtr.Zero); // SHCNE_ASSOCCHANGED
            }, removalOnly, !removalOnly && refreshMenu, !removalOnly && refreshExplore))
                dialog.ShowDialog();
        }
    }
}

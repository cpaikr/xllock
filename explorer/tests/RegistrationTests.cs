using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows.Forms;

internal static class RegistrationTests
{
    const string Launcher = @"C:\한글 경로\My Tools (1)\xllock-explorer.exe";
    const string Root = @"Software\Classes\SystemFileAssociations\";
    const string Verb = @"\shell\xllock.edit";
    const string Command = Verb + @"\command";
    const string Activity = @"\shell\xllock.activity";
    const string Mute = @"Software\xllock\MuteWaitNotices";

    sealed class Fake : Registration.IKeys
    {
        public readonly Dictionary<string, Dictionary<string, string>> Keys =
            new Dictionary<string, Dictionary<string, string>>();
        public int FailAt;
        public string Default;
        public bool IsDefault(string ext) { return ext == Default; }

        public Dictionary<string, string> Read(string path, string only = null)
        {
            if (only != null)
            {
                if (!Keys.ContainsKey(path) || !Keys[path].ContainsKey(only)) return null;
                return new Dictionary<string, string> { { only, Keys[path][only] } };
            }
            return Keys.ContainsKey(path) ? Keys[path] : null;
        }

        void BeforeWrite()
        {
            if (--FailAt == 0) throw new IOException("simulated failure");
        }

        public void Set(string path, string name, string value)
        {
            if (path == @"Software\RegisteredApplications") BeforeWrite();
            if (!Keys.ContainsKey(path)) Keys.Add(path, new Dictionary<string, string>());
            if (path != @"Software\RegisteredApplications") BeforeWrite();
            Keys[path][name] = value;
        }

        public void Delete(string path, string only)
        {
            BeforeWrite();
            if (only != null)
            {
                Assert(Keys[path].Remove(only));
                if (Keys[path].Count > 0) return;
            }
            Assert(!Keys.Keys.Any(n => n.StartsWith(path + "\\")));
            Assert(Keys.Remove(path));
        }
    }

    static void Assert(bool ok)
    {
        if (!ok) throw new Exception("Registration assertion failed.");
    }

    static void Reject<T>(Action action) where T : Exception
    {
        try { action(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    static void CheckInstalled(Fake store)
    {
        Assert(store.Keys.Count == 12);
        foreach (string ext in new[] { ".xlsx", ".xlsm", ".xlsb" })
        {
            var label = store.Read(Root + ext + Verb);
            Assert(label.Count == 3 && label["MUIVerb"] == "xllock으로 편집 (&X)" &&
                   label["MultiSelectModel"] == "Single" && label["NeverDefault"] == "");
            var action = store.Read(Root + ext + Command);
            Assert(action.Count == 1 && action[""] == "\"" + Launcher + "\" --edit \"%1\"");
            var activity = store.Read(Root + ext + Activity);
            Assert(activity["MUIVerb"] == "xllock 작업 현황 (&K)" && activity["MultiSelectModel"] == "Single" &&
                activity["NeverDefault"] == "");
            Assert(store.Read(Root + ext + Activity + @"\command")[""] == "\"" + Launcher + "\" --activity \"%1\"");
        }
    }

    [STAThread]
    static void Main(string[] args)
    {
        Reject<InvalidOperationException>(() => Registration.CheckCli(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "missing")));
        if (args.Length > 0) Registration.CheckCli(args[0]);

        const string registered = @"Software\RegisteredApplications";
        Assert(Registration.IsOurHandler(@"Applications\XLLOCK-EXPLORER.EXE"));
        Assert(Registration.IsOurHandler("xllock.Workbook"));
        Assert(!Registration.IsOurHandler("Excel.Sheet.12") && !Registration.IsOurHandler(null));
        const string progId = @"Software\Classes\xllock.Workbook";
        const string capabilities = @"Software\xllock\Capabilities";
        var store = new Fake();
        Assert(Registration.InstalledLauncher(store) == null);
        Registration.Apply(store, Launcher, false, false);
        Assert(store.Keys.Count == 0);
        Assert(!Registration.UpgradeMenu(store, Launcher));
        using (var refresh = new Settings(CheckState.Checked, CheckState.Unchecked, CheckState.Checked, true,
            (menu, app, explore, notices) => { throw new Exception("Applied without consent"); },
            refreshMenu: true, refreshExplore: true))
        {
            Assert(refresh.Controls.OfType<Button>().Single(c => c.Text == "적용").Enabled);
        }
        using (var settings = new Settings(CheckState.Unchecked, CheckState.Unchecked, CheckState.Unchecked, true,
            (menu, app, explore, notices) => Registration.Apply(store, Launcher, menu, app, explore, notices)))
        {
            var checks = settings.Controls.OfType<CheckBox>().ToArray();
            var notifications = checks.Single(c => c.Text.Contains("알림"));
            Assert(checks.Length == 4 && notifications.Checked && !notifications.Enabled);
            checks.Single(c => c.Text.Contains("둘러보기")).Checked = true;
            Assert(!notifications.Enabled);
            checks.Single(c => c.Text.Contains("작업 현황")).Checked = true;
            Assert(notifications.Enabled);
            Assert(settings.Controls.OfType<Button>().Single(c => c.Text == "적용").Enabled);
            Assert(store.Keys.Count == 0);
        }
        // Every mutation can fail, even after a key was created.
        for (int i = 1; i <= 49; i++)
        {
            store.FailAt = i;
            Reject<IOException>(() => Registration.Apply(store, Launcher, true, true, true, false));
            Assert(store.Keys.Count == 0);
        }
        Registration.Apply(store, Launcher, true, null);
        Assert(Registration.InstalledLauncher(store) == Launcher);
        CheckInstalled(store);
        // Old installations have only edit. Preserve ownership, user
        // preferences and rollback if upgrading one of the extensions fails.
        foreach (string ext in new[] { ".xlsx", ".xlsm", ".xlsb" })
        {
            store.Keys.Remove(Root + ext + Activity + @"\command");
            store.Keys.Remove(Root + ext + Activity);
        }
        using (var settings = new Settings(CheckState.Indeterminate, CheckState.Unchecked, CheckState.Unchecked, false,
            (menu, app, explore, notices) => { throw new Exception("Applied without consent"); }))
        {
            var checks = settings.Controls.OfType<CheckBox>();
            Assert(checks.Single(c => c.Text.Contains("작업 현황")).CheckState == CheckState.Checked);
            Assert(!checks.Single(c => c.Text.Contains("알림")).Checked);
            Assert(settings.Controls.OfType<Button>().Single(c => c.Text == "적용").Enabled);
        }
        Registration.Apply(store, Launcher, null, null, null, false);
        Assert(store.Read(Mute)[""] == "1");
        Reject<InvalidOperationException>(() => Registration.UpgradeMenu(store, Launcher + ".other"));
        store.FailAt = 5;
        Reject<IOException>(() => Registration.UpgradeMenu(store, Launcher));
        Assert(store.Keys.Count == 7);
        Assert(Registration.UpgradeMenu(store, Launcher) && Registration.UpgradeMenu(store, Launcher));
        Assert(store.Read(Mute)[""] == "1");
        Registration.Apply(store, Launcher, null, null, null, true);
        CheckInstalled(store);
        // Existing edit-only installs can add and remove viewing separately.
        const string view = @"\shell\xllock.explore";
        Registration.Apply(store, Launcher, null, null, true);
        var oldEdit = store.Read(Root + ".xlsx" + Verb);
        var oldActivity = store.Read(Root + ".xlsm" + Activity);
        var oldView = store.Read(Root + ".xlsb" + view);
        oldEdit["MUIVerb"] = "xllock으로 편집";
        oldActivity["MUIVerb"] = "xllock 작업 현황";
        oldView["MUIVerb"] = "custom";
        Reject<InvalidOperationException>(() => Registration.UpgradeMenu(store, Launcher));
        oldView["MUIVerb"] = "xllock으로 둘러보기";
        store.FailAt = 3;
        Reject<IOException>(() => Registration.UpgradeMenu(store, Launcher));
        Assert(oldEdit["MUIVerb"] == "xllock으로 편집" && oldActivity["MUIVerb"] == "xllock 작업 현황");
        Assert(Registration.UpgradeMenu(store, Launcher));
        Assert(oldEdit["MUIVerb"] == "xllock으로 편집 (&X)" && oldActivity["MUIVerb"] == "xllock 작업 현황 (&K)");
        Assert(store.Keys.Count == 18);
        foreach (string ext in new[] { ".xlsx", ".xlsm", ".xlsb" })
        {
            var label = store.Read(Root + ext + view);
            Assert(label["MUIVerb"] == "xllock으로 둘러보기 (&L)" && label["NeverDefault"] == "" &&
                   label["MultiSelectModel"] == "Single");
            Assert(store.Read(Root + ext + view + @"\command")[""] == "\"" + Launcher + "\" --explore \"%1\"");
        }
        Registration.Apply(store, Launcher, false, null);
        oldView["MUIVerb"] = "xllock으로 둘러보기";
        Assert(Registration.UpgradeMenu(store, Launcher) && oldView["MUIVerb"] == "xllock으로 둘러보기 (&L)");
        Assert(store.Keys.Count == 6 && Registration.InstalledLauncher(store) == Launcher);
        for (int i = 1; i <= 6; i++)
        {
            store.FailAt = i;
            Reject<IOException>(() => Registration.Apply(store, Launcher, null, null, false));
            Assert(store.Keys.Count == 6 && Registration.InstalledLauncher(store) == Launcher);
        }
        store.Read(Root + ".xlsx" + view).Add("Extra", "mine");
        Reject<InvalidOperationException>(() => Registration.Apply(store, Launcher, true, null, false));
        Assert(store.Keys.Count == 6 && store.Read(Root + ".xlsx" + view).Remove("Extra"));
        Registration.Apply(store, Launcher, true, null, false);
        CheckInstalled(store);
        Registration.Apply(store, Launcher, true, null);
        CheckInstalled(store);
        Reject<InvalidOperationException>(() => Registration.Apply(store, Launcher + ".other", true, null));
        store.Read(Root + ".xlsb" + Command).Add("Extra", "mine");
        Reject<InvalidOperationException>(() => Registration.Apply(store, Launcher, false, true));
        Assert(store.Read(Root + ".xlsb" + Command).Remove("Extra"));
        CheckInstalled(store);
        store.Keys.Remove(Root + ".xlsm" + Command);
        store.Keys.Remove(Root + ".xlsm" + Verb);
        Reject<InvalidOperationException>(() => Registration.UpgradeMenu(store, Launcher));
        store.FailAt = 4;
        Reject<IOException>(() => Registration.Apply(store, Launcher, true, null));
        Assert(store.Keys.Count == 10);
        Registration.Apply(store, Launcher, true, null);
        CheckInstalled(store);
        Registration.Apply(store, Launcher, null, true);
        Assert(store.Keys.Count == 19);
        Assert(Registration.InstalledLauncher(store) == Launcher);
        var cmd = store.Read(Root + ".xlsx" + Command);
        string original = cmd[""];
        cmd[""] = original.Replace("My Tools", "Other");
        Reject<InvalidOperationException>(() => Registration.InstalledLauncher(store));
        cmd[""] = original;
        for (int i = 1; i <= 19; i++)
        {
            store.FailAt = i;
            Reject<IOException>(() => Registration.Apply(store, Launcher, false, false));
            Assert(store.Keys.Count == 19);
            Registration.Apply(store, Launcher, true, true);
        }
        store.Default = ".xlsb";
        Reject<InvalidOperationException>(() => Registration.Apply(store, Launcher, false, false));
        Assert(store.Keys.Count == 19);
        Registration.Apply(store, Launcher, false, null);
        Assert(store.Keys.Count == 7);
        Assert(Registration.InstalledLauncher(store) == Launcher);
        Assert(store.Read(registered)["xllock"] == capabilities);
        foreach (string ext in new[] { ".xlsx", ".xlsm", ".xlsb" })
            Assert(store.Read(capabilities + @"\FileAssociations")[ext] == "xllock.Workbook");
        Assert(store.Read(progId + @"\shell\open\command")[""] == "\"" + Launcher + "\" --open \"%1\"");
        store.Default = null;
        store.Read(registered)["xllock"] = "other";
        Reject<InvalidOperationException>(() => Registration.Apply(store, Launcher, true, false));
        Assert(store.Keys.Count == 7 && store.Read(registered)["xllock"] == "other");
        store.Read(registered).Remove("xllock");
        store.Read(registered).Add("AnotherApp", "other");
        Registration.Apply(store, Launcher, null, true);
        Assert(store.Read(registered)["xllock"] == capabilities);
        Registration.Apply(store, Launcher, null, false);
        Assert(store.Keys.Count == 1 && store.Read(registered).Count == 1 && store.Read(registered)["AnotherApp"] == "other");
        Console.WriteLine("Menu and Default Apps registration, ownership, cancellation and rollback passed.");
    }
}

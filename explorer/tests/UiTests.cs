using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;

internal sealed class UiTests : Launcher.IDesktop
{
    readonly string selected, latest, dir;
    FileStream external;
    string mode;
    int opens;
    Action<string> viewing;

    // Substitute for Excel's late-bound automation objects.
    public int AutomationSecurity { get; set; }
    public bool EnableEvents { get; set; }
    public string StartupPath { get { return dir; } }
    public UiTests Windows { get { return this; } }
    public bool Visible { get; set; }
    public bool Saved { get; set; }
    public bool ReadOnly { get; set; }
    public UiTests Application { get { return this; } }
    public bool Ready { get; set; }
    public string FullName { get; set; }
    public int Count { get { return 1; } }
    public object this[int index] { get { Check(index == 1); return this; } }

    UiTests()
    {
        dir = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "회계 (Q3) & 검토");
        Directory.CreateDirectory(dir);
        selected = Path.Combine(dir, "가상_261201_1200.xlsm");
        latest = Path.Combine(dir, "가상_261201_1201.xlsm");
        File.WriteAllText(selected, "v1");
        File.WriteAllText(latest, "v2");
    }

    static void Check(bool condition)
    {
        if (!condition) throw new Exception("unexpected launcher state");
    }

    public object Open(string path, int UpdateLinks, bool ReadOnly, bool IgnoreReadOnlyRecommended,
                       bool Notify, bool AddToMru)
    {
        Check(UpdateLinks == 0 && !Notify && !AddToMru && IgnoreReadOnlyRecommended);
        if (path == Path.Combine(dir, "PERSONAL.xlsb"))
        {
            Check(AutomationSecurity == 2 && !EnableEvents && ReadOnly);
            if (mode == "failed") throw new System.Runtime.InteropServices.COMException();
        }
        else Check(AutomationSecurity == 3);
        FullName = path;
        this.ReadOnly = mode == "mismatch" ? !ReadOnly : ReadOnly;
        return this;
    }

    public void Ordinary(string path)
    {
        Check(mode == "plain" && File.ReadAllText(path) == "ordinary");
        opens++;
    }

    public string Older(string path, string current)
    {
        Check(path == selected && current == latest);
        if (mode == "oldCancel") return null;
        if (mode == "oldRead") return "read";
        Check(mode == "oldEdit");
        return "edit";
    }

    public string Choose(Launcher.Turn busy, string exactRead, Func<Task<string>> wait)
    {
        Check(busy.open == Path.GetFileName(latest));
        if (mode == "busyRead") { Check(exactRead == selected); return "read"; }
        if (mode == "cancel") return null;
        if (mode == "read") return "read";
        Check(mode == "wait" && exactRead == selected);
        var next = wait();
        external.Dispose();
        Check(next.Wait(10000));
        return next.Result;
    }

    public string Open(string selection, string basis, string path, bool readOnly)
    {
        if (readOnly && viewing != null)
        {
            Check(selection == path && basis == path);
            viewing(path);
            return path;
        }
        opens++;
        if (mode == "oldRead" || mode == "busyRead")
        {
            Check(selection == selected && path == selected && basis == selected && readOnly);
            Check(File.ReadAllText(path) == "v1");
            return path;
        }
        if (mode == "whileEditing") Explore(selected, () => Check(File.ReadAllText(selected) == "v1"));
        Check(selection == (mode == "current" || mode == "whileEditing" ? latest : selected) && basis == latest);
        Check(readOnly == (mode == "read") && readOnly == (path == basis));
        using (var reader = new StreamReader(File.Open(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite)))
            Check(reader.ReadToEnd() == "v2");
        if (mode == "unavailable") throw new IOException("Excel unavailable");
        if (mode == "saveAs")
        {
            File.AppendAllText(path, "+draft");
            string separate = Path.Combine(dir, "separate.xlsm");
            File.WriteAllText(separate, "separate");
            return separate;
        }
        if (mode == "wait") File.AppendAllText(path, "+User");
        return path;
    }

    public void Notify(string text) { Check(!String.IsNullOrEmpty(text)); }

    void Exercise(string action)
    {
        mode = action;
        opens = 0;
        bool busy = action == "read" || action == "cancel" || action == "wait" || action == "busyRead";
        bool open = action.StartsWith("old") || action == "busyRead" || action == "wait" || action == "current";
        string pick = mode == "current" ? latest : selected;
        using (external = busy ? new FileStream(latest, FileMode.Open, FileAccess.ReadWrite, FileShare.Read) : null)
        using (var client = new Launcher(pick))
        {
            try { client.Run(pick, this, open); Check(mode != "unavailable"); }
            catch (IOException e) { if (mode != "unavailable" || !e.Message.Contains("Excel unavailable")) throw; }
        }
        Check(opens == (action == "cancel" || action == "oldCancel" ? 0 : 1));
        Check(File.ReadAllText(latest) == "v2" && File.ReadAllText(selected) == "v1");
        var versions = Directory.GetFiles(dir,"가상_*.xlsm");
        Check(versions.Length == (action == "wait" ? 3 : 2));
        if (action == "wait") Check(versions.Any(p => File.ReadAllText(p) == "v2+User"));
    }

    void Explore(string path, Action duringView)
    {
        bool seen = false;
        viewing = p => {
            Check(!seen && path == p);
            seen = true;
            duringView();
        };
        try
        {
            Launcher.OpenDocument(new[] { "--explore", path }, client => {
                Check(client == null);
                return this;
            });
            Check(seen);
        }
        finally { viewing = null; }
    }

    void ExploreRoutes()
    {
        string locks = Path.Combine(dir, ".xllock");
        Explore(selected, () => Check(!Directory.Exists(locks)));
        Explore(latest, () => Check(!Directory.Exists(locks)));
        Check(!Directory.Exists(locks));
        try { Explore(Path.Combine(dir, "missing.xlsx"), () => {}); throw new Exception("accepted missing file"); }
        catch (IOException error) { Check(error.Message.Contains("찾을 수 없습니다")); }
        try { Explore(selected, () => { throw new IOException("Excel unavailable"); }); throw new Exception("ignored failure"); }
        catch (IOException error) { Check(error.Message == "Excel unavailable"); }
        Check(!Directory.Exists(locks));
        // A viewer must get in while another manual request already owns
        // both locks, and a new editor must get in while viewing.
        using (var active = new Launcher(latest))
        {
            mode = "whileEditing";
            active.Run(latest, this);
        }
        Check(opens == 1);
        Explore(latest, () => Exercise("current"));
        opens = 0;
    }

    void Routes()
    {
        Launcher.Route route;
        mode = "plain";
        foreach (string ext in new[] { ".XLSX", ".xlsb", ".xlsm" })
        {
            string path = Path.Combine(dir, "일반 & 검토" + ext);
            File.WriteAllText(path, "ordinary");
            Explore(path, () => Check(File.ReadAllText(path) == "ordinary"));
            Check(Launcher.Selection(new[] { "--open", path }, out route) == path && route == Launcher.Route.Open);
            Check(Launcher.Selection(new[] { path }, out route) == path && route == Launcher.Route.Open);
            var command = Desktop.ExcelCommand(@"C:\Office\EXCEL.EXE", path);
            Check(!command.UseShellExecute && command.Arguments == "\"" + path + "\"" &&
                command.WorkingDirectory == @"C:\Office");
            using (var client = new Launcher(path)) client.Run(path, this, true);
            Check(Launcher.Selection(new[] { "--edit", path }, out route) == path && route == Launcher.Route.Edit);
            using (var client = new Launcher(path))
            {
                try { client.Run(path, this); throw new Exception("accepted unstamped edit"); }
                catch (IOException e) { Check(e.Message.Contains("날짜")); }
            }
        }
        Check(opens == 3);
        foreach (string name in new[] { "test.csv", "~$test.xlsx", @".xllock\staging\test.xlsb" })
        {
            try { Explore(Path.Combine(dir, name), () => {}); throw new Exception("accepted invalid view"); }
            catch (ArgumentException) { }
            try { Launcher.Selection(new[] { Path.Combine(dir, name) }, out route); throw new Exception("accepted invalid file"); }
            catch (ArgumentException) { }
        }
        mode = "ambiguous";
        File.WriteAllText(latest, "v1");
        Explore(latest, () => Check(File.ReadAllText(latest) == "v1"));
        using (var client = new Launcher(selected))
        {
            try { client.Run(selected, this, true); throw new Exception("accepted duplicate"); }
            catch (IOException e) { Check(e.Message.Contains("기준")); }
        }
        File.WriteAllText(latest, "v2");
    }

    [STAThread]
    static int Main()
    {
        try
        {
            // Exercise the .NET Framework writer's UTF-8 preamble on
            // redirected stdin even on a machine with a legacy code page.
            Console.InputEncoding = System.Text.Encoding.UTF8;
            var test = new UiTests();
            var close = new ExcelSession.CloseState { Closing = true };
            close.StillOpen(test);
            Check(close.Confirm());
            test.Ready = true;
            close.StillOpen(test);
            try { close.Confirm(); throw new Exception("accepted cancelled close"); }
            catch (IOException) { }
            close.Closing = close.UncertainSave = true;
            try { close.Confirm(); throw new Exception("accepted uncertain save"); }
            catch (IOException) { }
            var turn = new Launcher.Turn { holder = new Launcher.Holder {
                label = "A", message = "예상 매출 수정", startedAt = "2026-12-15T01:00:30.1234567Z" } };
            string caption = Desktop.Description(turn, DateTimeOffset.Parse("2026-12-15T01:02:35Z"));
            Check(caption.Contains("예상 매출 수정") && caption.Contains("2분 4초"));
            using (var form = Desktop.Panel("대기",caption)) Check(form.Controls["detail"].Text.Contains(turn.holder.message));
            foreach (bool readOnly in new[] { true, false })
            {
                test.mode = "normal";
                test.AutomationSecurity = 1;
                Check(ExcelSession.OpenChecked(test,test,test.latest,readOnly) == test);
                Check(test.ReadOnly == readOnly && test.AutomationSecurity == 1);
                test.FullName = "saved-as";
                Check(ExcelSession.Find(test,test) == "saved-as" && ExcelSession.Find(test,new object()) == null);
                test.mode = "mismatch";
                try { ExcelSession.OpenChecked(test,test,test.latest,readOnly); throw new Exception("accepted wrong mode"); }
                catch (IOException) { Check(test.AutomationSecurity == 1); }
            }
            test.FullName = null;
            test.AutomationSecurity = 1;
            test.EnableEvents = test.Visible = true;
            Check(ExcelSession.LoadPersonal(test, test));
            Check(test.FullName == null);
            string personal = Path.Combine(test.dir, "PERSONAL.xlsb");
            File.WriteAllText(personal, "fixture");
            test.mode = "normal";
            Check(ExcelSession.LoadPersonal(test, test));
            Check(test.FullName == personal && !test.Visible && test.EnableEvents && test.AutomationSecurity == 1);
            test.mode = "failed";
            test.EnableEvents = false;
            test.AutomationSecurity = 3;
            Check(!ExcelSession.LoadPersonal(test, test));
            Check(!test.EnableEvents && test.AutomationSecurity == 3);
            test.ExploreRoutes();
            test.Routes();
            foreach (var action in new[] { "noSave", "unavailable", "cancel", "read", "saveAs",
                    "current", "oldRead", "oldEdit", "oldCancel", "busyRead" })
                test.Exercise(action);
            test.Explore(test.latest, () => test.Exercise("wait"));
            Console.WriteLine("Launcher, lock-free viewing, Korean UI, Excel mode, Save As and handoff checks passed.");
            return 0;
        }
        catch (Exception e) { Console.Error.WriteLine(e); return 1; }
    }
}

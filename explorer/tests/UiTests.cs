using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using Cleanup = ExcelDiagnostics.Cleanup;
using Personal = ExcelDiagnostics.Personal;

internal sealed class UiTests : Launcher.IDesktop
{
    readonly string selected, latest, dir;
    FileStream external;
    string mode;
    int opens;
    int saveAsNotices;
    int reviewNotices;
    string expiryDraft;
    int expiryNotices;
    string workingCopy;
    Action<string> viewing;
    Process waiter;
    string choiceFile, otherFile;
    Series.Choice groupChoice;
    int prompts;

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

    int closes;
    public void Close(bool save) { Check(!save); closes++; }

    public object Open(string path, int UpdateLinks, bool ReadOnly, bool IgnoreReadOnlyRecommended,
                       bool Notify, bool AddToMru)
    {
        Check(UpdateLinks == 0 && !Notify && !AddToMru && IgnoreReadOnlyRecommended);
        if (path == Path.Combine(dir, "PERSONAL.xlsb"))
        {
            Check(AutomationSecurity == 2 && !EnableEvents && ReadOnly);
            if (mode == "failed") throw new COMException();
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
        if (mode == "group")
        {
            Check(path == choiceFile && current == otherFile && groupChoice == Series.Choice.Join);
            return "read";
        }
        Check(path == selected && current == latest);
        if (mode == "oldCancel") return null;
        if (mode == "oldRead") return "read";
        Check(mode == "oldEdit");
        return "edit";
    }

    public string Choose(Launcher.Turn busy, string exactRead, Func<Task<string>> wait)
    {
        if (mode == "group")
        {
            Check(busy.open == Path.GetFileName(choiceFile) && exactRead == choiceFile);
            var pending = wait();
            File.WriteAllText(otherFile, "other");
            external.Dispose();
            Check(pending.Wait(10000) && pending.Result == null);
            return "";
        }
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

    public string Open(string selection, string basis, string path, bool readOnly, Launcher.Checkpoints checkpoints = null)
    {
        if (!readOnly) workingCopy = path;
        Check(readOnly == (checkpoints == null));
        if (mode == "group")
        {
            opens++;
            Check(selection == choiceFile && basis == choiceFile && File.ReadAllText(path) == "picked");
            Check((groupChoice == Series.Choice.Split) == !readOnly && readOnly == (path == choiceFile));
            return path;
        }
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
        if (mode == "whileEditing")
        {
            Explore(selected, () => Check(File.ReadAllText(selected) == "v1"));
            CheckActivity(path);
        }
        Check(selection == (mode == "current" || mode == "whileEditing" ? latest : selected) && basis == latest);
        Check(readOnly == (mode == "read") && readOnly == (path == basis));
        // A read-only base must still give an editable working copy.
        if (mode == "current") Check((File.GetAttributes(path) & FileAttributes.ReadOnly) == 0 &&
            (File.GetAttributes(basis) & FileAttributes.ReadOnly) != 0);
        using (var reader = new StreamReader(File.Open(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite)))
            Check(reader.ReadToEnd() == "v2");
        if (mode == "unavailable") throw new IOException("Excel unavailable");
        if (mode == "saveAs" || mode == "saveAsUnchanged")
        {
            if (mode == "saveAs") File.AppendAllText(path, "+draft");
            string separate = Path.Combine(dir, "separate.xlsm");
            File.WriteAllText(separate, "separate");
            return separate;
        }
        if (mode == "wait") File.AppendAllText(path, "+User");
        if (mode.StartsWith("checkpoint"))
        {
            // Excel saves in place and keeps the working copy open.
            using (var excel = new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.Read))
            {
                Action<string> save = text => {
                    var bytes = System.Text.Encoding.UTF8.GetBytes(text);
                    excel.Seek(0, SeekOrigin.End);
                    excel.Write(bytes, 0, bytes.Length);
                    excel.Flush();
                };
                Check(checkpoints.Publish() == null);
                save("+A");
                string first = checkpoints.Publish();
                Check(first != null && File.ReadAllText(Path.Combine(dir, first)) == "v2+A");
                Check(checkpoints.Publish() == null);
                save("+B");
                string second = checkpoints.Publish();
                Check(String.CompareOrdinal(second, first) > 0 && File.ReadAllText(Path.Combine(dir, second)) == "v2+A+B");
            }
            if (mode == "checkpointMore") File.AppendAllText(path, "+C");
        }
        return path;
    }

    public void Warn(string text)
    {
        if (mode != "noSave" || expiryDraft == null || !text.Contains(expiryDraft) || !text.Contains("7일"))
            throw new Exception("Unexpected warning: " + text);
        expiryNotices++;
    }

    public void Notify(string text)
    {
        if (mode == "noSave")
        {
            Check(!String.IsNullOrWhiteSpace(text));
            reviewNotices++;
            return;
        }
        Check(mode.StartsWith("saveAs") && text.Contains("다른 이름으로 저장"));
        saveAsNotices++;
    }

    public Series.Choice Group(string path, Series group)
    {
        Check(mode == "group" && path == choiceFile && group.ambiguous && ++prompts == 1);
        Check(group.members.SequenceEqual(new[] { Path.GetFileName(choiceFile), Path.GetFileName(otherFile) }));
        return groupChoice;
    }

    void CheckGroups()
    {
        string bin = AppDomain.CurrentDomain.BaseDirectory;
        mode = "group";
        foreach (var answer in new[] { Series.Choice.Cancel, Series.Choice.Read, Series.Choice.Split, Series.Choice.Join })
        {
            prompts = opens = 0;
            groupChoice = answer;
            string prefix = Path.Combine(dir, "계획 & 검토 " + answer + "_261201_1200_");
            choiceFile = prefix + "시나리오1.xlsx";
            otherFile = prefix + "시나리오2.xlsx";
            File.WriteAllText(choiceFile, "picked");
            bool afterWait = answer == Series.Choice.Read;
            if (!afterWait) File.WriteAllText(otherFile, "other");
            var initial = Series.Read(bin, choiceFile);
            Check(initial.mode == "auto" && initial.ambiguous != afterWait);
            using (external = afterWait ? new FileStream(choiceFile, FileMode.Open, FileAccess.ReadWrite, FileShare.Read) : null)
                Launcher.Edit(bin, choiceFile, client => this, answer != Series.Choice.Split);
            Check(prompts == 1 && opens == (answer == Series.Choice.Cancel ? 0 : 1));
            Check(File.ReadAllText(choiceFile) == "picked" && File.ReadAllText(otherFile) == "other");
            var current = Series.Read(bin, choiceFile);
            if (answer == Series.Choice.Read || answer == Series.Choice.Cancel)
            {
                Check(current.ambiguous && current.mode == "auto");
                try { Activity.Read(bin, choiceFile); throw new Exception("accepted unresolved group"); }
                catch (Series.Ambiguous) { }
                foreach (bool edit in new[] { false, true })
                    using (var dialog = Desktop.GroupPanel(choiceFile, current, edit))
                    {
                        Check(dialog.ActiveControl == dialog.CancelButton && dialog.AcceptButton == null);
                        Check(dialog.Controls["detail"].Text.Contains(Path.GetFileName(otherFile)));
                        Check(dialog.Controls.Cast<System.Windows.Forms.Control>().Any(c => c.Text == "선택한 파일 읽기 전용") == edit);
                    }
                continue;
            }
            bool split = answer == Series.Choice.Split;
            Check(!current.ambiguous && current.mode == (split ? "split" : "join"));
            Check(Activity.Read(bin, choiceFile).@base == Path.GetFileName(split ? choiceFile : otherFile));
            try { initial.Apply(bin, choiceFile, Series.Choice.Join); throw new Exception("accepted stale choice"); }
            catch (IOException e) { Check(e.Message == Series.Changed); }
            current.Apply(bin, choiceFile, split ? Series.Choice.Join : Series.Choice.Split);
            Check(Activity.Read(bin, choiceFile).@base == Path.GetFileName(split ? otherFile : choiceFile));
        }
    }

    void CheckReview()
    {
        // One unresolved edit gets a modal warning in addition to the
        // weekly reminder. Only a capable launcher can start its countdown.
        string run = Path.Combine(dir, ".xllock", "staging", "20261201-120000-000-1000");
        Directory.CreateDirectory(run);
        expiryDraft = Path.Combine(run, "가상_261201_1202.xlsm");
        File.WriteAllText(expiryDraft, "draft");
        DateTime old = DateTime.UtcNow.AddDays(-8);
        Directory.SetCreationTimeUtc(run, old);
        File.SetCreationTimeUtc(expiryDraft, old);
        File.SetLastWriteTimeUtc(expiryDraft, old);
        var entry = new {
            runId = Path.GetFileName(run), pid = 1000, holder = "Explorer",
            @base = Path.GetFileName(latest), baseSha256 = new string('0', 64),
            output = Path.GetFileName(expiryDraft), unpublishedEdit = Path.GetFileName(expiryDraft),
            outcome = "abandoned", finishedAt = old.ToString("o")
        };
        File.AppendAllText(Path.Combine(dir, ".xllock", "가상.xlsm.jsonl"),
            new JavaScriptSerializer().Serialize(entry) + "\n");
        Exercise("noSave");
        Check(reviewNotices == 1 && expiryNotices == 1);
        Check(File.Exists(Path.Combine(dir, ".xllock", "staging-warning-" + entry.runId)));
        Exercise("noSave");
        Check(reviewNotices == 1 && expiryNotices == 1 && File.Exists(expiryDraft));
    }

    void Exercise(string action)
    {
        mode = action;
        opens = 0;
        saveAsNotices = 0;
        bool busy = action == "read" || action == "cancel" || action == "wait" || action == "busyRead";
        bool open = action.StartsWith("old") || action == "busyRead" || action == "wait" || action == "current";
        string pick = mode == "current" ? latest : selected;
        if (mode == "current") File.SetAttributes(latest, FileAttributes.ReadOnly);
        using (external = busy ? new FileStream(latest, FileMode.Open, FileAccess.ReadWrite, FileShare.Read) : null)
        using (var client = new Launcher(pick))
        {
            try { client.Run(pick, this, open); Check(mode != "unavailable"); }
            catch (IOException e) { if (mode != "unavailable" || !e.Message.Contains("Excel unavailable")) throw; }
        }
        File.SetAttributes(latest, FileAttributes.Normal);
        Check(opens == (action == "cancel" || action == "oldCancel" ? 0 : 1));
        Check(saveAsNotices == (action.StartsWith("saveAs") ? 1 : 0));
        if (action.StartsWith("saveAs"))
        {
            Check(File.ReadAllText(Path.Combine(dir, "separate.xlsm")) == "separate");
            Check(File.ReadAllText(workingCopy) == (action == "saveAs" ? "v2+draft" : "v2"));
        }
        if (action == "unavailable") Check(File.ReadAllText(workingCopy) == "v2");
        if (action == "noSave" || action == "checkpoint") Check(!File.Exists(workingCopy));
        Check(File.ReadAllText(latest) == "v2" && File.ReadAllText(selected) == "v1");
        var versions = Directory.GetFiles(dir,"가상_*.xlsm");
        Check(versions.Length == (action == "wait" ? 3 : action == "checkpoint" ? 4 : action == "checkpointMore" ? 5 : 2));
        if (action == "wait") Check(versions.Any(p => File.ReadAllText(p) == "v2+User"));
        if (action.StartsWith("checkpoint"))
        {
            // Close publishes only what changed after the last checkpoint.
            Check(versions.Count(p => File.ReadAllText(p) == "v2+A+B+C") == (action == "checkpointMore" ? 1 : 0));
            foreach (var p in versions.Where(p => File.ReadAllText(p).StartsWith("v2+"))) File.Delete(p);
        }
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
        Launcher.Route action;
        Check(Launcher.Selection(new[] { "--activity", selected }, out action) == selected && action == Launcher.Route.Activity);
        var idle = Activity.Read(AppDomain.CurrentDomain.BaseDirectory, selected);
        Check(!idle.@lock.held && !idle.manualRequested && idle.waiters.Length == 0);
        Check(idle.@base == Path.GetFileName(latest) && Activity.Staging(selected, idle) == null);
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
        try
        {
            using (var active = new Launcher(latest))
            {
                mode = "whileEditing";
                active.Run(latest, this);
            }
            Check(waiter.WaitForExit(10000) && waiter.ExitCode == 0);
        }
        finally { if (waiter != null) waiter.Dispose(); }
        var done = Activity.Read(AppDomain.CurrentDomain.BaseDirectory, latest);
        Check(!done.@lock.held && !done.manualRequested && done.waiters.Length == 0);
        Check(opens == 1);
        Explore(latest, () => Exercise("current"));
        opens = 0;
    }

    void CheckActivity(string staged)
    {
        string bin = AppDomain.CurrentDomain.BaseDirectory;
        waiter = Process.Start(new ProcessStartInfo(Path.Combine(bin, "xllock.exe"),
            "wait --series \"" + selected + "\" --holder \"Claude Code\" --message \"예상 매출 수정\" --timeout 15") {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true
        });
        var elapsed = Stopwatch.StartNew();
        Activity.Snapshot snapshot;
        do
        {
            System.Threading.Thread.Sleep(50);
            snapshot = Activity.Read(bin, selected);
        } while (snapshot.waiters.Length == 0 && elapsed.ElapsedMilliseconds < 8000 && !waiter.HasExited);
        Check(snapshot.@lock.held && snapshot.manualRequested && snapshot.@lock.holder.manual);
        Check(snapshot.waiters.Length == 1 && snapshot.waiters[0].label == "Claude Code");
        Check(Activity.Heading(snapshot, DateTimeOffset.Now).Contains("사용자 편집 중"));
        Check(Activity.Details(snapshot).Contains(Path.GetFileName(latest)) && Activity.Details(snapshot).Contains(Path.GetFileName(staged)));
        Check(Activity.Staging(selected, snapshot) == Path.Combine(dir, ".xllock", "staging"));
        snapshot.stagingDir = dir;
        Check(Activity.Staging(selected, snapshot) == null);
        using (var notices = new WaitNotices(bin, selected, staged))
        {
            string message = notices.Message(snapshot);
            Check(message.Contains("Claude Code") && message.Contains("예상 매출 수정") && message.Contains(Path.GetFileName(staged)));
            Check(notices.Message(snapshot) == null);
            snapshot.waiters = new[] { snapshot.waiters[0], new Launcher.Holder { label = "Codex", runId = "new" } };
            Check(notices.Message(snapshot).Contains("Codex"));
            snapshot.@lock.holder.staged = "other";
            snapshot.waiters[1].runId = "next";
            Check(notices.Message(snapshot) == null);
        }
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
            try { Activity.Read(AppDomain.CurrentDomain.BaseDirectory, path); throw new Exception("accepted unstamped activity"); }
            catch (ArgumentException error) { Check(error.Message.Contains("날짜")); }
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

    [DllImport("ole32.dll")]
    static extern int CoRegisterMessageFilter(IOleMessageFilter filter, out IOleMessageFilter previous);

    [DllImport("user32.dll")]
    static extern int GetWindowLong(IntPtr window, int index);

    static void CheckNotice()
    {
        using (var notice = new Desktop.Notice("Claude Code 편집 대기 중\nA & B"))
        {
            // Even creating the handle can activate a topmost form before it is shown.
            bool activated = false;
            notice.Activated += delegate { activated = true; };
            const int GWL_EXSTYLE = -20, WS_EX_NOACTIVATE = 0x08000000;
            Check((GetWindowLong(notice.Handle, GWL_EXSTYLE) & WS_EX_NOACTIVATE) != 0);
            Check(!activated && !notice.ShowInTaskbar);
            // Stop all external polling as on reservation loss. The notice
            // must still expire, without showing any form during the test.
            var elapsed = Stopwatch.StartNew();
            while (!notice.IsDisposed && elapsed.ElapsedMilliseconds < 8000)
            {
                System.Windows.Forms.Application.DoEvents();
                System.Threading.Thread.Sleep(20);
            }
            Check(notice.IsDisposed && !activated);
        }
    }

    // Stands in for the Excel instance left by a failed open.
    public sealed class FailedExcel
    {
        public bool Visible { get; set; }
        public bool UserControl { get; set; }
        public int Count { get; set; }
        public bool Rejects;
        public bool RejectsQuit;
        public int Quits;
        public FailedExcel Workbooks
        {
            get
            {
                if (Rejects) throw new COMException("rejected", unchecked((int)0x80010001));
                return this;
            }
        }
        public void Quit() { Quits++; if (RejectsQuit) throw new COMException(); }
    }

    static void FailedOpenCleanup()
    {
        var unused = new FailedExcel();
        int? count;
        Check(ExcelSession.QuitUnused(unused, out count) == Cleanup.QuitRequested && unused.Quits == 1 && count == 0);
        var rejected = new FailedExcel { RejectsQuit = true };
        Check(ExcelSession.QuitUnused(rejected, out count) == Cleanup.QuitFailed && rejected.Quits == 1 && count == 0);
        foreach (var pair in new Dictionary<Cleanup, FailedExcel> {
            { Cleanup.Visible, new FailedExcel { Visible = true } },
            { Cleanup.UserControlled, new FailedExcel { UserControl = true } },
            { Cleanup.HasWorkbooks, new FailedExcel { Count = 1 } },
            { Cleanup.CheckFailed, new FailedExcel { Rejects = true } } })
        {
            Check(ExcelSession.QuitUnused(pair.Value, out count) == pair.Key && pair.Value.Quits == 0);
            Check(count == (pair.Key == Cleanup.HasWorkbooks ? (int?)1 : null));
        }
    }

    void SessionDiagnostics()
    {
        using (var process = Process.GetCurrentProcess())
        {
            long start = process.StartTime.ToFileTimeUtc();
            string folder = Path.Combine(dir, "xllock", "excel-sessions");
            string file = Path.Combine(folder, process.Id + "-" + start + ".json");
            var json = new JavaScriptSerializer();
            Func<Dictionary<string, object>> read = delegate {
                string raw = File.ReadAllText(file);
                Check(!raw.Contains(Path.GetFileName(dir)) && !raw.Contains(Path.GetFileName(latest)));
                return json.Deserialize<Dictionary<string, object>>(raw);
            };
            var log = new ExcelDiagnostics();
            log.Start(process, false, dir);
            var record = read();
            Check((int)record["schema"] == 1 && (string)record["state"] == "starting" &&
                (string)record["mode"] == "edit" && (int)record["excelPid"] == process.Id &&
                (long)record["excelStartFileTime"] == start && (int)record["launcherPid"] == process.Id &&
                (long)record["launcherStartFileTime"] == start && ((string)record["updatedAtUtc"]).EndsWith("Z"));
            log.Opened();
            Check((string)read()["state"] == "opened");
            log.PersonalBook = Personal.Loaded;
            log.Displayed();
            Check((string)read()["state"] == "displayed");
            log.End(true, 2);
            log.End(false, null); // Dispose must preserve the terminal outcome.
            record = read();
            Check((string)record["state"] == "closed" && (int)record["workbookCount"] == 2 &&
                (string)record["personal"] == "Loaded" && (string)record["cleanup"] == "NotRequested" &&
                record["openedAtUtc"] != null && record["displayedAtUtc"] != null);

            var view = new ExcelDiagnostics();
            view.Start(process, true, dir);
            view.End(false, 0, Cleanup.QuitRequested);
            record = read();
            Check((string)record["state"] == "openFailed" && (string)record["mode"] == "readOnly" &&
                (string)record["cleanup"] == "QuitRequested" && record["openedAtUtc"] == null &&
                record["displayedAtUtc"] == null && (string)record["personal"] == "Skipped");

            var lost = new ExcelDiagnostics();
            lost.Start(process, false, dir);
            using (File.Open(file, FileMode.Open, FileAccess.Read, FileShare.Read)) lost.Opened();
            Check((string)read()["state"] == "starting" && !File.Exists(file + ".tmp"));
            lost.End(false, null);
            Check((string)read()["state"] == "unconfirmed" && read()["workbookCount"] == null);
            var blocked = new ExcelDiagnostics();
            blocked.Start(process, false, selected); // A file in place of a directory.
            blocked.Opened();
            blocked.Displayed();
            blocked.End(true, 0);
            Check(File.ReadAllText(selected) == "v1");

            string unrelated = Path.Combine(folder, "other.json");
            File.WriteAllText(unrelated, "keep");
            var longSession = new ExcelDiagnostics();
            longSession.Start(process, false, dir);
            File.Delete(file); // Simulate eviction while the workbook stayed open.
            string stale = Path.Combine(folder, "1-1.json.tmp");
            File.WriteAllText(stale, "");
            File.SetLastWriteTimeUtc(stale, DateTime.UtcNow.AddDays(-2));
            string current = Path.Combine(folder, "2-1.json.tmp");
            File.WriteAllText(current, "");
            for (int i = 1; i <= ExcelDiagnostics.Limit; i++)
            {
                string old = Path.Combine(folder, i + "-1.json");
                File.WriteAllText(old, "{}");
                File.SetLastWriteTimeUtc(old, DateTime.UtcNow.AddDays(-1));
            }
            longSession.End(true, 0);
            Check(Directory.GetFiles(folder, "*.json").Length == ExcelDiagnostics.Limit + 1 &&
                (string)read()["state"] == "closed" && File.ReadAllText(unrelated) == "keep" &&
                !File.Exists(stale) && File.Exists(current));
        }
    }

    void StartupFailures()
    {
        Check(ExcelRetry.RetryDelay(1, 9800) == 200 && ExcelRetry.RetryDelay(2, 9801) == -1);
        Check(ExcelRetry.RetryDelay(0, 0) == -1);
        var rejected = new COMException(latest, unchecked((int)0x80010001));
        // Restore any previous filter on the STA even when startup fails.
        using (var outer = new ExcelRetry())
        {
            var inner = new ExcelRetry();
            try
            {
                using (inner)
                {
                    Check(inner.RetryRejectedCall(IntPtr.Zero, 0, 1) == 200);
                    Check(inner.RetryRejectedCall(IntPtr.Zero, 0, 2) == 200);
                    Check(inner.Retries == 2);
                    throw rejected;
                }
            }
            catch (COMException error) { Check(error == rejected); }
            Check(inner.RetryRejectedCall(IntPtr.Zero, 0, 1) == -1);
            IOleMessageFilter restored;
            Check(CoRegisterMessageFilter(outer, out restored) == 0 && restored == outer);
        }

        string step = ExcelSession.OpenCopyStep;
        var failure = ExcelSession.OpenFailure(new System.Reflection.TargetInvocationException(rejected), step, 2, dir);
        Check(failure.Message.Contains("문서 복구") && !failure.Message.Contains("권한"));
        string file = Path.Combine(dir, "xllock", "excel-open-error.log");
        string record = File.ReadAllText(file);
        Check(record.Contains(step) && record.Contains("0x80010001") && record.Contains("2회"));
        Check(!record.Contains(dir) && !record.Contains(Path.GetFileName(latest)));
        foreach (uint code in new uint[] { 0x8001010A, 0x8001010B })
            Check(ExcelSession.OpenFailure(new COMException(latest, (int)code), step, 0, dir).Message.Contains("문서 복구"));
        failure = ExcelSession.OpenFailure(new UnauthorizedAccessException(), "Excel 시작", 0, dir);
        Check(failure.Message.Contains("권한") && !failure.Message.Contains("문서 복구"));
        Check(File.ReadAllLines(file).Length == 1 && !File.ReadAllText(file).Contains(step));
        // The log is optional. Even a blocked path must leave the original cause intact.
        var other = new COMException("다른 오류", unchecked((int)0x800A03EC));
        failure = ExcelSession.OpenFailure(other, step, 0, selected);
        Check(failure.InnerException == other && failure.Message.Contains(other.Message) &&
            !failure.Message.Contains("권한") && !failure.Message.Contains("문서 복구"));
        // Excel reports a malformed workbook only as this generic error.
        Check(failure.Message.Contains("손상") && failure.Message.Contains("최신본을"));
        string viewing = ExcelSession.OpenFailure(other, ExcelSession.OpenReadOnlyStep, 0, dir).Message;
        Check(viewing.Contains("손상") && !viewing.Contains("최신본"));
        Check(!ExcelSession.OpenFailure(other, "Excel 창 표시", 0, dir).Message.Contains("손상"));
        Check(!ExcelSession.OpenFailure(new COMException(latest, unchecked((int)0x80004005)), step, 0, dir).Message.Contains("손상"));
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
            test.SessionDiagnostics();
            test.StartupFailures();
            FailedOpenCleanup();
            CheckNotice();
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
            // A cancelled Save As arrives as a failed save. A later save
            // with a readable path settles it; a failed last save does not.
            close.UncertainSave = false;
            string opened = test.FullName;
            test.FullName = "staged";
            Check(close.Saved(false, test) == null && close.UncertainSave);
            Check(close.Saved(true, test) == "staged" && !close.UncertainSave && close.Confirm());
            Check(close.Saved(false, test) == null);
            try { close.Confirm(); throw new Exception("accepted failed last save"); }
            catch (IOException) { }
            test.FullName = opened;
            var turn = new Launcher.Turn { holder = new Launcher.Holder {
                label = "A", message = "예상 매출 수정", startedAt = "2026-12-15T01:00:30.1234567Z" } };
            string caption = Desktop.Description(turn, DateTimeOffset.Parse("2026-12-15T01:02:35Z"));
            Check(caption.Contains("예상 매출 수정") && caption.Contains("2분 4초"));
            using (var form = Desktop.Panel("대기",caption)) Check(form.Controls["detail"].Text.Contains(turn.holder.message));
            using (var prompt = Desktop.SaveAsPanel())
            {
                prompt.PerformLayout();
                Func<System.Windows.Forms.Control, IEnumerable<System.Windows.Forms.Control>> all = null;
                all = c => c.Controls.Cast<System.Windows.Forms.Control>().SelectMany(x => new[] { x }.Concat(all(x)));
                var buttons = all(prompt).OfType<System.Windows.Forms.Button>().ToArray();
                Check(buttons.Select(b => b.Text).SequenceEqual(new[] { "새 버전으로 남기고 계속 편집", "다른 이름으로 저장", "취소" }));
                Check(prompt.AcceptButton == buttons[0] && prompt.CancelButton == buttons[2] && prompt.TopMost);
                // Captions and lines extend the dialog instead of wrapping or being cut.
                foreach (var c in all(prompt).Where(c => c is System.Windows.Forms.Button || c is System.Windows.Forms.Label))
                    Check(c.Width >= c.PreferredSize.Width && c.Height >= c.PreferredSize.Height &&
                        prompt.RectangleToClient(c.RectangleToScreen(c.ClientRectangle)).Right <= prompt.ClientSize.Width);
            }
            foreach (bool readOnly in new[] { true, false })
            {
                test.mode = "normal";
                test.AutomationSecurity = 1;
                Check(ExcelSession.OpenChecked(test,test,test.latest,readOnly) == test);
                Check(test.ReadOnly == readOnly && test.AutomationSecurity == 1);
                test.FullName = "saved-as";
                Check(ExcelSession.Find(test,test) == "saved-as" && ExcelSession.Find(test,new object()) == null);
                test.mode = "mismatch";
                test.closes = 0;
                try { ExcelSession.OpenChecked(test,test,test.latest,readOnly); throw new Exception("accepted wrong mode"); }
                catch (IOException) { Check(test.AutomationSecurity == 1 && test.closes == 1); }
            }
            test.FullName = null;
            test.AutomationSecurity = 1;
            test.EnableEvents = test.Visible = true;
            Check(ExcelSession.LoadPersonal(test, test) == Personal.Absent);
            Check(test.FullName == null);
            string personal = Path.Combine(test.dir, "PERSONAL.xlsb");
            File.WriteAllText(personal, "fixture");
            test.mode = "normal";
            Check(ExcelSession.LoadPersonal(test, test) == Personal.Loaded);
            Check(test.FullName == personal && !test.Visible && test.EnableEvents && test.AutomationSecurity == 1);
            test.mode = "failed";
            test.EnableEvents = false;
            test.AutomationSecurity = 3;
            Check(ExcelSession.LoadPersonal(test, test) == Personal.Unavailable);
            Check(!test.EnableEvents && test.AutomationSecurity == 3);
            test.ExploreRoutes();
            test.Routes();
            foreach (var action in new[] { "noSave", "unavailable", "cancel", "read", "saveAs", "saveAsUnchanged",
                    "checkpoint", "checkpointMore", "current", "oldRead", "oldEdit", "oldCancel", "busyRead" })
                test.Exercise(action);
            test.CheckReview();
            test.Explore(test.latest, () => test.Exercise("wait"));
            test.CheckGroups();
            Console.WriteLine("Launcher, lock-free viewing, Korean UI, Excel mode, Save As and handoff checks passed.");
            return 0;
        }
        catch (Exception e) { Console.Error.WriteLine(e); return 1; }
    }
}

using System;
using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;

// Only the companion owns Excel. The sibling CLI owns both locks and
// publishes only after an explicit close acknowledgement.
internal sealed class Launcher : IDisposable
{
    internal sealed class Holder
    {
        public string label { get; set; }
        public string message { get; set; }
        public string startedAt { get; set; }
        public bool manual { get; set; }
        public string runId { get; set; }
        public string @base { get; set; }
        public string output { get; set; }
        public string staged { get; set; }
    }

    internal sealed class Turn
    {
        public string @event { get; set; }
        public Holder holder { get; set; }
        public string open { get; set; }
        public string @base { get; set; }
        public string staged { get; set; }
        public string sha256 { get; set; }
        // Older brokers only accept cancel for an unchanged close.
        public bool cleanup { get; set; }
        // Where the next checkpoint copy goes. Changes after each request.
        public string checkpoint { get; set; }
    }

    sealed class CheckpointReply
    {
        public string @event { get; set; }
        public bool published { get; set; }
        public Output output { get; set; }
        public Failure error { get; set; }
        public Failure[] warnings { get; set; }
        public string @base { get; set; }
        public string sha256 { get; set; }
        public string checkpoint { get; set; }
    }

    sealed class Output { public string file { get; set; } }

    sealed class Failure
    {
        public string code { get; set; }
        public string message { get; set; }
        public Details details { get; set; }
    }

    sealed class Details { public string reason { get; set; } }

    sealed class Result
    {
        public string state { get; set; }
        public string path { get; set; }
        public Publication output { get; set; }
    }

    sealed class Publication
    {
        public bool published { get; set; }
    }

    sealed class Envelope
    {
        public bool ok { get; set; }
        public Result result { get; set; }
        public Failure error { get; set; }
        public Failure[] warnings { get; set; }
    }

    internal interface IDesktop
    {
        // null means cancel, "read" means release the reservation now.
        string Choose(Turn busy, string exactRead, Func<Task<string>> wait);
        string Older(string selected, string latest);
        Series.Choice Group(string selected, Series group);
        void Ordinary(string path);
        // checkpoints is null for read-only opens.
        string Open(string selected, string basis, string path, bool readOnly, Checkpoints checkpoints = null);
        void Notify(string text);
        void Warn(string text);
    }

    readonly Process broker;
    readonly string cliDirectory;
    readonly Task<string> response;
    readonly JavaScriptSerializer json = new JavaScriptSerializer();

    internal Launcher(string path, string dir = null)
    {
        if (dir == null) dir = AppDomain.CurrentDomain.BaseDirectory;
        cliDirectory = dir;
        var start = new ProcessStartInfo(Path.Combine(dir, "xllock.exe"),
            "manual --require-series-rules --checkpoints --series \"" + path + "\"") {
            UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = dir,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
            StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8
        };
        // Older launchers ignore expiry warnings. Signal support without
        // adding an argument that would break an older broker.
        start.EnvironmentVariables["XLLOCK_EXPLORER_EXPIRY"] = "1";
        broker = Process.Start(start);
        response = broker.StandardOutput.ReadToEndAsync();
    }

    public void Dispose()
    {
        // No kill on close. Losing this pipe also frees the reservation if
        // Explorer or this process exits in the middle of the conversation.
        try { broker.StandardInput.Close(); }
        catch (IOException) { }
        broker.Dispose();
    }

    Result Complete(IDesktop ui, string ordinary = null)
    {
        Envelope reply = json.Deserialize<Envelope>(response.GetAwaiter().GetResult());
        if (reply == null) throw new IOException("xllock 연결이 끊겼습니다.");
        if (!reply.ok)
        {
            switch (reply.error.code)
            {
                case "series_ambiguous": throw new Series.Ambiguous();
                case "locked": throw new IOException("이 파일에 이미 편집 요청이 있습니다. 기존 대기 창이나 Excel 창을 확인하세요.");
                case "ambiguous_latest": throw new IOException("최신본과 내용이 같은 이전 버전이 있습니다. 어느 파일이 기준인지 먼저 확인하세요.");
                case "no_series":
                    // Let the CLI be the only stamp parser. A missing series,
                    // ambiguous latest or other refusal must never fall through.
                    if (ordinary != null && reply.error.details != null && reply.error.details.reason == "not_stamped")
                    {
                        ui.Ordinary(ordinary);
                        return null;
                    }
                    throw new IOException("같은 폴더에 날짜와 시간이 붙은 버전이 필요합니다.\n예: Lead_261210_1600.xlsx (.xlsx, .xlsm, .xlsb)");
                case "open_elsewhere": throw new IOException("다른 프로그램이 파일을 사용 중입니다. 닫은 후 다시 시도하세요.");
                case "base_modified":
                case "publish_failed": throw new IOException(Refusal(reply.error) + "작업 사본을 최신본과 비교하세요.");
                default: throw new IOException("xllock을 확인하세요. 실행기와 호환되는 버전이 필요합니다.\n" + reply.error.message);
            }
        }
        WarnAbout(reply.warnings, ui, true);
        return reply.result;
    }

    static string Refusal(Failure error)
    {
        if (error.code == "base_modified" || error.code == "publish_failed")
            return "다른 편집이나 파일 상태를 확인해야 하므로 새 버전을 게시하지 않았습니다.\n" + error.message + "\n";
        return "xllock을 확인하세요. 실행기와 호환되는 버전이 필요합니다.\n" + error.message + "\n";
    }

    static void WarnAbout(Failure[] warnings, IDesktop ui, bool completed = false)
    {
        if (warnings == null) return;
        foreach (Failure warning in warnings)
            if (warning.code == "ledger_not_written" || warning.code == "newer_version_exists" || warning.code == "staging_unverified")
                ui.Warn("저장 결과를 확인하세요.\n" + warning.message);
            else if (completed && warning.code == "staging_expiry")
                ui.Warn("아직 게시하지 않은 작업 사본이 7일 후부터 영구 삭제될 수 있습니다.\n필요한 사본은 .xllock 폴더 밖에 복사해 두세요.\n\n" + warning.message);
            else if (completed && warning.code == "staging_review")
                ui.Notify(warning.message);
    }

    // Publishes the saved working copy as the next version while Excel keeps
    // it open. The CLI holds both locks throughout and runs the same checks
    // as on close. Only the UI thread calls this, between Excel events.
    internal sealed class Checkpoints
    {
        readonly Launcher launcher;
        readonly Turn turn;
        readonly IDesktop ui;

        internal Checkpoints(Launcher launcher, Turn turn, IDesktop ui)
        {
            this.launcher = launcher;
            this.turn = turn;
            this.ui = ui;
        }

        // After Excel saved the working copy: the published file name, or
        // null when nothing changed since the base. A refusal throws and
        // leaves the copy for comparison; editing can continue.
        internal string Publish()
        {
            if (Unchanged(turn, FileShare.ReadWrite)) return null;
            string copy = turn.checkpoint;
            // The CLI makes the folder; recreate one it could not make.
            Directory.CreateDirectory(Path.GetDirectoryName(copy));
            // Excel keeps the working copy open with read sharing for others.
            File.Copy(turn.staged, copy, false);
            if (!String.Equals(Digest(copy, FileShare.Read), Digest(turn.staged, FileShare.ReadWrite), StringComparison.Ordinal))
            {
                File.Delete(copy); // our own unpublished copy of a save still in progress
                throw new IOException("복사하는 동안 작업 사본이 다시 저장됐습니다. 잠시 후 다시 시도하세요.");
            }
            var broker = launcher.broker;
            string line;
            try
            {
                broker.StandardInput.WriteLine("checkpoint");
                // Keep Excel's events flowing while the CLI hashes and moves:
                // a blocked STA would leave Excel showing an OLE wait.
                var reading = broker.StandardError.ReadLineAsync();
                while (!reading.Wait(50)) System.Windows.Forms.Application.DoEvents();
                line = reading.GetAwaiter().GetResult();
            }
            catch (IOException) { line = null; }
            if (line == null)
                throw new IOException("편집 예약이 끊겨 새 버전을 남기지 못했습니다. 작업 사본을 저장하고 닫은 뒤 최신본과 비교하세요.\n남긴 사본 위치\n" + copy);
            var reply = launcher.json.Deserialize<CheckpointReply>(line);
            if (reply == null || reply.@event != "checkpoint" || reply.checkpoint == null || reply.sha256 == null)
                throw new IOException("호환되지 않는 xllock 응답입니다.");
            turn.@base = reply.@base;
            turn.sha256 = reply.sha256;
            turn.checkpoint = reply.checkpoint;
            WarnAbout(reply.warnings, ui);
            if (reply.error != null)
                throw new IOException(Refusal(reply.error) + "편집은 계속할 수 있습니다. 남긴 사본 위치\n" + copy);
            return reply.published && reply.output != null ? reply.output.file : null;
        }
    }

    internal void Run(string selected, IDesktop ui, bool open = false, bool regrouped = false)
    {
        string line = broker.StandardError.ReadLine();
        if (line == null) { Complete(ui, open ? selected : null); return; }
        Turn turn = json.Deserialize<Turn>(line);
        bool busy = turn.@event == "busy";
        if (busy)
        {
            line = ui.Choose(turn, open ? selected : null, delegate {
                broker.StandardInput.WriteLine("wait");
                return broker.StandardError.ReadLineAsync();
            });
            if (line == null) return;
            if (line == "read")
            {
                if (open) { ReadSelected(selected, ui); return; }
                broker.StandardInput.WriteLine("read");
                Result read = Complete(ui);
                if (read.state != "read") throw new IOException("읽기 전용 요청을 확인하지 못했습니다.");
                ui.Open(selected, read.path, read.path, true);
                return;
            }
            if (line.Length == 0) { Complete(ui); return; }
            turn = json.Deserialize<Turn>(line);
        }
        if ((regrouped || (open && !busy)) && turn.@event == "edit" &&
            !String.Equals(selected, turn.@base, StringComparison.OrdinalIgnoreCase))
        {
            string choice = ui.Older(selected, turn.@base);
            if (choice == "read") { ReadSelected(selected, ui); return; }
            if (choice != "edit") return;
        }
        if (turn.@event != "edit") throw new IOException("호환되지 않는 xllock 응답입니다.");

        // Copy, never SaveAs the original. Excel may rewrite a workbook
        // even on a save with no edits. Opening this copy does not save it.
        File.Copy(turn.@base, turn.staged, false);
        // The copy inherits the base's read-only attribute, with which Excel
        // refuses to edit it. The base itself is never written, so keep its own.
        File.SetAttributes(turn.staged, File.GetAttributes(turn.staged) & ~FileAttributes.ReadOnly);
        try
        {
            if (!Unchanged(turn)) throw new IOException("복사하는 동안 최신본이 바뀌었습니다. 다시 시도하세요.");
            if (broker.HasExited) throw new IOException("편집 예약이 해제됐습니다. 다시 시도하세요.");
            var checkpoints = turn.checkpoint == null ? null : new Checkpoints(this, turn, ui);
            string lastPath = ui.Open(selected, turn.@base, turn.staged, false, checkpoints);
            if (!String.Equals(lastPath, turn.staged, StringComparison.OrdinalIgnoreCase))
            {
                DisposeRequest();
                ui.Notify("다른 이름으로 저장했습니다.\n기존 작업 사본은 새 버전으로 등록하지 않았습니다.");
                return;
            }
            if (Unchanged(turn))
            {
                if (!turn.cleanup) { DisposeRequest(); return; }
                // Only a confirmed close at the original working path reaches here.
                // The broker still has to verify both files under its locks.
                broker.StandardInput.WriteLine("unchanged");
                Complete(ui);
                return;
            }
            broker.StandardInput.WriteLine("closed");
            Result result = Complete(ui);
            if (result.output == null || !result.output.published)
                throw new IOException("저장한 버전을 확인하지 못했습니다.");
        }
        catch (Exception e)
        {
            throw new IOException(e.Message + "\n작업 사본 위치\n" + turn.staged, e);
        }
    }

    void ReadSelected(string path, IDesktop ui)
    {
        DisposeRequest();
        ui.Open(path, path, path, true);
    }

    void DisposeRequest()
    {
        broker.StandardInput.WriteLine("cancel");
        broker.StandardInput.Close();
        response.GetAwaiter().GetResult();
    }

    // Compared with the latest checkpoint once one was published.
    static bool Unchanged(Turn turn, FileShare share = FileShare.None)
    {
        return String.Equals(Digest(turn.staged, share), turn.sha256, StringComparison.OrdinalIgnoreCase);
    }

    static string Digest(string path, FileShare share)
    {
        using (var hash = SHA256.Create())
        using (var input = File.Open(path, FileMode.Open, FileAccess.Read, share))
            return BitConverter.ToString(hash.ComputeHash(input)).Replace("-", "");
    }

    internal enum Route { Edit, Open, Explore, Activity }

    internal static string Selection(string[] args, out Route action)
    {
        if (args.Length == 1 || (args.Length == 2 && args[0] == "--open")) action = Route.Open;
        else if (args.Length == 2 && args[0] == "--edit") action = Route.Edit;
        else if (args.Length == 2 && args[0] == "--explore") action = Route.Explore;
        else if (args.Length == 2 && args[0] == "--activity") action = Route.Activity;
        else throw new ArgumentException("탐색기에서 파일 하나를 선택하세요.");
        string path = Path.GetFullPath(args[args.Length - 1]);
        string ext = Path.GetExtension(path).ToLowerInvariant();
        if ((ext != ".xlsx" && ext != ".xlsm" && ext != ".xlsb") ||
            Path.GetFileName(path).StartsWith("~$", StringComparison.Ordinal) ||
            path.IndexOf(@"\.xllock\", StringComparison.OrdinalIgnoreCase) >= 0 ||
            path.StartsWith(@"\\", StringComparison.Ordinal) ||
            new DriveInfo(Path.GetPathRoot(path)).DriveType == DriveType.Network)
            throw new ArgumentException("로컬 폴더의 .xlsx, .xlsm, .xlsb 파일 하나를 선택하세요.");
        if (action != Route.Edit && !File.Exists(path)) throw new IOException("선택한 파일을 찾을 수 없습니다.");
        return path;
    }

    internal static void OpenDocument(string[] args, Func<Launcher, IDesktop> desktop)
    {
        Route action;
        string path = Selection(args, out action);
        if (action == Route.Explore)
        {
            // Even starting the manual broker would briefly give us priority.
            desktop(null).Open(path, path, path, true);
            return;
        }
        string launcher = Bootstrap.Install(true);
        if (launcher == null) return;
        string directory = Path.GetDirectoryName(launcher);
        if (action == Route.Activity)
        {
            Activity.Show(directory, path);
            return;
        }
        Edit(directory, path, desktop, action == Route.Open);
    }

    internal static void Edit(string directory, string path, Func<Launcher, IDesktop> desktop, bool open)
    {
        bool regrouped = false;
        while (true)
        {
            // A refused broker has released its locks. After a choice, start a
            // new one and bind the desktop's reservation monitor to that process.
            using (var client = new Launcher(path, directory))
            {
                var ui = desktop(client);
                try { client.Run(path, ui, open, regrouped); return; }
                catch (Series.Ambiguous)
                {
                    var group = Series.Read(directory, path);
                    if (!group.ambiguous) throw new IOException(Series.Changed);
                    var choice = ui.Group(path, group);
                    if (choice == Series.Choice.Cancel) return;
                    if (choice == Series.Choice.Read) { ui.Open(path, path, path, true); return; }
                    group.Apply(directory, path, choice);
                    regrouped = true;
                }
            }
        }
    }

    [STAThread]
    static int Main(string[] args)
    {
        bool check = args.Length == 1 && args[0] == "--check";
        bool upgrade = args.Length == 1 && args[0] == "--upgrade-menu";
        try
        {
            if (check) { Registration.CheckCli(Application.StartupPath); return 0; }
            if (upgrade) { Registration.UpgradeMenu(Application.ExecutablePath); return 0; }
            Application.SetUnhandledExceptionMode(UnhandledExceptionMode.ThrowException);
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            if (args.Length == 0)
            {
                string installed;
                try { installed = Bootstrap.Install(); }
                catch (IOException error)
                {
                    string registered = Registration.InstalledLauncher();
                    if (registered == null) throw;
                    if (MessageBox.Show(error.Message + "\n\n기존 설정을 해제하는 창을 열까요?", "xllock 설정",
                        MessageBoxButtons.YesNo, MessageBoxIcon.Warning) == DialogResult.Yes)
                        Registration.Configure(registered, true);
                    return 1;
                }
                if (installed != null) Registration.Configure(installed);
                return 0;
            }
            OpenDocument(args, client => new Desktop(() => client != null && !client.broker.HasExited,
                client == null ? null : client.cliDirectory));
            return 0;
        }
        catch (Exception e)
        {
            if (!check && !upgrade) MessageBox.Show(e.Message, "xllock", MessageBoxButtons.OK, MessageBoxIcon.Warning);
            return 1;
        }
    }
}

using System;
using System.Diagnostics;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;

// Neither the window nor wait notifications start a manual editing turn.
internal static class Activity
{
    internal sealed class Lock
    {
        public bool held { get; set; }
        public Launcher.Holder holder { get; set; }
    }

    internal sealed class Snapshot
    {
        public string @base { get; set; }
        public string stagingDir { get; set; }
        public bool manualRequested { get; set; }
        public Lock @lock { get; set; }
        public Launcher.Holder[] waiters { get; set; }
    }

    sealed class Error { public string code { get; set; } }
    sealed class Reply
    {
        public bool ok { get; set; }
        public Snapshot result { get; set; }
        public Error error { get; set; }
    }

    internal static Snapshot Read(string directory, string path)
    {
        var start = new ProcessStartInfo(Path.Combine(directory, "xllock.exe"),
            "activity --series \"" + path + "\"") {
            UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = directory,
            RedirectStandardOutput = true, RedirectStandardError = true, StandardOutputEncoding = Encoding.UTF8
        };
        using (var process = Process.Start(start))
        {
            var output = process.StandardOutput.ReadToEndAsync();
            process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(10000))
            {
                // This process is our own read-only query. Never touch the
                // manual broker, the editing application or another query.
                try { process.Kill(); }
                catch (InvalidOperationException) { /* Exited during timeout. */ }
                throw new IOException("작업 현황을 확인하는 데 시간이 오래 걸립니다.");
            }
            var reply = new JavaScriptSerializer().Deserialize<Reply>(output.GetAwaiter().GetResult());
            if (reply != null && reply.ok && reply.result != null && reply.result.@lock != null &&
                reply.result.waiters != null) return reply.result;
            if (reply != null && reply.error != null && reply.error.code == "no_series")
                throw new ArgumentException("날짜와 시간이 붙은 버전을 선택하세요. 예: Lead_261210_1600.xlsx");
            throw new IOException("작업 현황을 확인할 수 없습니다. xllock 설치와 폴더 권한을 확인하세요.");
        }
    }

    internal static string Name(Launcher.Holder writer)
    {
        if (writer.manual) return "사용자";
        return String.IsNullOrWhiteSpace(writer.label) ? "다른 작업" : writer.label;
    }

    internal static string Elapsed(Launcher.Holder writer, DateTimeOffset now)
    {
        DateTimeOffset start;
        if (!DateTimeOffset.TryParse(writer.startedAt, CultureInfo.InvariantCulture,
            DateTimeStyles.AssumeUniversal, out start)) return "";
        TimeSpan delta = now > start ? now - start : TimeSpan.Zero;
        return String.Format("{0}분 {1}초", (int)delta.TotalMinutes, delta.Seconds);
    }

    internal static string Heading(Snapshot snapshot, DateTimeOffset now)
    {
        if (!snapshot.@lock.held)
            return snapshot.manualRequested ? "사용자가 편집을 요청했습니다" : "xllock에서 편집 중인 작업이 없습니다";
        var writer = snapshot.@lock.holder;
        if (writer == null) return "편집자 확인 중";
        return Name(writer) + " 편집 중     " + Elapsed(writer, now);
    }

    internal static string Details(Snapshot snapshot)
    {
        string detail = "최신 확정본     " + snapshot.@base;
        var writer = snapshot.@lock.holder;
        if (writer == null) return detail;
        if (writer.@base != snapshot.@base) detail += "\r\n편집 기준        " + writer.@base;
        detail += "\r\n작업 사본        " + writer.output;
        if (!writer.manual && !String.IsNullOrEmpty(writer.message))
            detail += "\r\n작업 내용        " + writer.message;
        return detail;
    }

    internal static bool IsPlainFolder(string path)
    {
        return Directory.Exists(path) && (File.GetAttributes(path) & FileAttributes.ReparsePoint) == 0;
    }

    // Never use a path taken from a holder or waiter file as a shell command.
    internal static string Staging(string path, Snapshot snapshot)
    {
        string state = Path.Combine(Path.GetDirectoryName(path), ".xllock");
        string folder = Path.Combine(state, "staging");
        if (!String.Equals(snapshot.stagingDir, folder, StringComparison.OrdinalIgnoreCase) ||
            !IsPlainFolder(state) || !IsPlainFolder(folder)) return null;
        return folder;
    }

    internal static void Show(string directory, string path)
    {
        using (var form = Desktop.Panel("작업 현황 확인 중", Path.GetFileName(path)))
        using (var timer = new Timer { Interval = 3000 })
        {
            form.Text = "xllock 작업 현황";
            form.ClientSize = new Size(700, 416);
            var title = form.Controls["title"];
            title.Width = 660;
            var detail = form.Controls["detail"];
            detail.Bounds = new Rectangle(22, 57, 656, 100);
            var heading = new Label {
                Bounds = new Rectangle(22, 166, 656, 26), Font = new Font(form.Font, FontStyle.Bold)
            };
            var waiting = new TextBox {
                Bounds = new Rectangle(22, 196, 656, 118), Multiline = true, ReadOnly = true,
                BackColor = Color.White, BorderStyle = BorderStyle.None, ScrollBars = ScrollBars.Vertical
            };
            var hint = new Label {
                Bounds = new Rectangle(22, 323, 656, 27), ForeColor = Color.FromArgb(69, 82, 77),
                Text = "작업 사본 폴더에는 다른 파일의 사본과 저장하지 않은 사본도 남아 있습니다."
            };
            var folder = new Button {
                Bounds = new Rectangle(22, 360, 180, 36), Text = "작업 사본 폴더 열기", Enabled = false
            };
            var close = new Button { Bounds = new Rectangle(582, 360, 96, 36), Text = "닫기", DialogResult = DialogResult.Cancel };
            form.Controls.AddRange(new Control[] { heading, waiting, hint, folder, close });
            form.CancelButton = close;
            form.ActiveControl = close;
            Snapshot current = null;
            folder.Click += delegate {
                try
                {
                    string target = Staging(path, current);
                    if (target == null) throw new IOException();
                    var explorer = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe");
                    using (Process.Start(new ProcessStartInfo(explorer, "\"" + target + "\"") { UseShellExecute = false })) { }
                }
                catch (Exception) { hint.Text = "작업 사본 폴더를 열지 못했습니다."; }
            };
            EventHandler refresh = async delegate {
                timer.Stop();
                try
                {
                    current = await Task.Run(() => Read(directory, path));
                    if (form.IsDisposed) return;
                    var now = DateTimeOffset.UtcNow;
                    title.Text = Heading(current, now);
                    string info = Details(current);
                    if (detail.Text != info) detail.Text = info;
                    bool manualWaiting = current.manualRequested && current.@lock.holder != null &&
                        !current.@lock.holder.manual;
                    heading.Text = "대기 중인 작업   " + current.waiters.Length + "개" +
                        (manualWaiting ? "     사용자 편집 요청이 우선합니다." : "");
                    string list = String.Join("\r\n\r\n", current.waiters.Select(w =>
                        Name(w) + "     " + Elapsed(w, now) + " 대기\r\n" + w.message));
                    if (waiting.Text != list)
                    {
                        int first = waiting.GetCharIndexFromPosition(Point.Empty);
                        waiting.Text = list;
                        if (first > 0) { waiting.SelectionStart = first; waiting.ScrollToCaret(); }
                    }
                    folder.Enabled = Staging(path, current) != null;
                }
                catch (Exception error)
                {
                    if (form.IsDisposed) return;
                    title.Text = "작업 현황을 확인할 수 없습니다";
                    detail.Text = error.Message;
                    heading.Text = waiting.Text = "";
                    folder.Enabled = false;
                    if (error is ArgumentException) return;
                }
                timer.Start();
            };
            form.Shown += refresh;
            timer.Tick += refresh;
            form.ShowDialog();
        }
    }
}

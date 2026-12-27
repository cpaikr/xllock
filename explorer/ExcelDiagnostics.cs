using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Web.Script.Serialization;

// One local snapshot per new Excel process. Never consult it for admission,
// publication or permission to quit. No workbook or exception text enters here.
internal sealed class ExcelDiagnostics
{
    internal enum Personal { Skipped, Unknown, Absent, Loaded, Unavailable }
    internal enum Cleanup { NotRequested, Visible, UserControlled, HasWorkbooks, CheckFailed, QuitFailed, QuitRequested }
    internal const int Limit = 128;
    string file;
    int excelPid, launcherPid;
    long excelStartFileTime, launcherStartFileTime;
    string mode, openedAtUtc, displayedAtUtc;
    bool ended;
    internal Personal PersonalBook = Personal.Skipped;

    internal void Start(Process excel, bool readOnly, string local = null)
    {
        try
        {
            if (local == null) local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (String.IsNullOrEmpty(local)) return;
            excelPid = excel.Id;
            excelStartFileTime = excel.StartTime.ToFileTimeUtc();
            using (var launcher = Process.GetCurrentProcess())
            {
                launcherPid = launcher.Id;
                launcherStartFileTime = launcher.StartTime.ToFileTimeUtc();
            }
            mode = readOnly ? "readOnly" : "edit";
            var dir = Directory.CreateDirectory(Path.Combine(local, "xllock", "excel-sessions"));
            file = Path.Combine(dir.FullName, String.Format(CultureInfo.InvariantCulture,
                "{0}-{1}.json", excelPid, excelStartFileTime));
            Write("starting");
        }
        catch (Exception) { } // Diagnostics must never interrupt startup.
    }

    // A long session can outlive its record. Prune on every insertion,
    // including a terminal write that restores a previously evicted record.
    static void Prune(string directory)
    {
        int retained = 0;
        DateTime stale = DateTime.UtcNow.AddDays(-1);
        foreach (var entry in new DirectoryInfo(directory).EnumerateFiles()
            .Where(f => Regex.IsMatch(f.Name, @"\A[0-9]+-[0-9]+\.json(?:\.tmp)?\z"))
            .OrderByDescending(f => f.LastWriteTimeUtc))
        {
            if (entry.Extension == ".tmp")
            {
                if (entry.LastWriteTimeUtc >= stale) continue;
            }
            else if (++retained <= Limit) continue;
            try { entry.Delete(); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    internal void Opened() { Write("opened"); }
    internal void Displayed() { Write("displayed"); }

    internal void End(bool confirmed, int? count, Cleanup cleanup = Cleanup.NotRequested)
    {
        if (ended) return;
        ended = true;
        Write(cleanup != Cleanup.NotRequested ? "openFailed" : confirmed ? "closed" : "unconfirmed",
            count, cleanup);
    }

    void Write(string state, int? count = null, Cleanup cleanup = Cleanup.NotRequested)
    {
        if (file == null) return;
        try
        {
            string now = DateTime.UtcNow.ToString("o", CultureInfo.InvariantCulture);
            if (state == "opened") openedAtUtc = now;
            if (state == "displayed") displayedAtUtc = now;
            string json = new JavaScriptSerializer().Serialize(new {
                schema = 1, excelPid, excelStartFileTime, launcherPid, launcherStartFileTime,
                version = typeof(ExcelDiagnostics).Assembly.GetName().Version.ToString(3),
                mode, state, updatedAtUtc = now, openedAtUtc, displayedAtUtc,
                personal = PersonalBook.ToString(), workbookCount = count,
                visibleWindow = ended ? VisibleWindow(excelPid) : null, cleanup = cleanup.ToString()
            });
            // Keep the last complete snapshot if replacement fails, even if a
            // reader has the file open without delete sharing.
            string temp = file + ".tmp";
            var stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write);
            try
            {
                using (stream)
                {
                    byte[] bytes = Encoding.UTF8.GetBytes(json);
                    stream.Write(bytes, 0, bytes.Length);
                }
                if (File.Exists(file)) File.Replace(temp, file, null);
                else
                {
                    File.Move(temp, file);
                    Prune(Path.GetDirectoryName(file));
                }
            }
            catch
            {
                File.Delete(temp);
                throw;
            }
        }
        catch (Exception) { } // Preserve the actual Excel outcome.
    }

    delegate bool Callback(IntPtr window, IntPtr unused);
    [DllImport("user32.dll")]
    static extern bool EnumWindows(Callback callback, IntPtr unused);
    [DllImport("user32.dll")]
    static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetClassName(IntPtr window, StringBuilder name, int size);

    // Observe the same window class as aitasks. No extra COM calls when
    // Excel might be busy, disconnected or already shutting down.
    static bool? VisibleWindow(int pid)
    {
        bool visible = false;
        var name = new StringBuilder(64);
        bool complete = EnumWindows(delegate(IntPtr window, IntPtr unused) {
            int owner;
            ExcelSession.GetWindowThreadProcessId(window, out owner);
            if (owner == pid && IsWindowVisible(window) &&
                GetClassName(window, name, name.Capacity) > 0 && name.ToString() == "XLMAIN")
                visible = true;
            return true;
        }, IntPtr.Zero);
        return complete ? (bool?)visible : null;
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;

// Run on the existing Excel tracking timer. A slow or unavailable status
// command must never delay the close acknowledgement or change publication.
internal sealed class WaitNotices : IDisposable
{
    readonly string directory, selected, staged;
    readonly HashSet<string> seen = new HashSet<string>();
    Task<Activity.Snapshot> pending;
    DateTime lastWrite, retry;
    Desktop.Notice notice;

    internal WaitNotices(string directory, string selected, string staged)
    {
        this.directory = directory;
        this.selected = selected;
        this.staged = staged;
    }

    Activity.Snapshot ReadChange()
    {
        // Check the folder as a hint only. The CLI validates live registrations
        // for this series and filters out copied, stale or incomplete records.
        string state = Path.Combine(Path.GetDirectoryName(selected), ".xllock");
        string waiters = Path.Combine(state, "waiters");
        if (!Activity.IsPlainFolder(state) || !Activity.IsPlainFolder(waiters)) return null;
        var modified = Directory.GetLastWriteTimeUtc(waiters);
        if (modified == lastWrite && DateTime.UtcNow < retry) return null;
        lastWrite = modified;
        retry = DateTime.UtcNow.AddSeconds(15);
        if (!Directory.EnumerateFiles(waiters, "*.json").Any()) return null;
        return Activity.Read(directory, selected);
    }

    internal string Message(Activity.Snapshot snapshot)
    {
        if (snapshot == null || !snapshot.@lock.held || snapshot.@lock.holder == null ||
            !String.Equals(snapshot.@lock.holder.staged, staged, StringComparison.OrdinalIgnoreCase)) return null;
        var added = snapshot.waiters.Where(w => seen.Add(w.runId)).ToArray();
        if (added.Length == 0) return null;
        string who = Activity.Name(added[0]) + (added.Length > 1 ? " 외 " + (added.Length - 1) + "개" : "");
        return "xllock    " + who + " 편집 대기 중\n" + Path.GetFileName(staged) + "\n" + added[0].message;
    }

    internal void Tick()
    {
        try
        {
            if (pending != null)
            {
                if (!pending.IsCompleted) return;
                var completed = pending;
                pending = null;
                string message = Message(completed.GetAwaiter().GetResult());
                if (message != null)
                {
                    if (notice != null) notice.Dispose();
                    notice = new Desktop.Notice(message);
                    notice.Show();
                }
            }
            pending = Task.Run(() => ReadChange());
        }
        catch (Exception) { /* Notifications are optional even when status fails. */ }
    }

    public void Dispose()
    {
        if (notice != null) notice.Dispose();
        notice = null;
    }
}

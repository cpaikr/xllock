using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

// OLE calls this filter on the launcher's STA. Retrying at the COM boundary
// repeats only a rejected call, never a successful Open or event subscription.
[ComImport, Guid("00000016-0000-0000-C000-000000000046")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
internal interface IOleMessageFilter
{
    [PreserveSig] int HandleInComingCall(int type, IntPtr caller, int elapsed, IntPtr info);
    [PreserveSig] int RetryRejectedCall(IntPtr callee, int elapsed, int reason);
    [PreserveSig] int MessagePending(IntPtr callee, int elapsed, int type);
}

internal sealed class ExcelRetry : IOleMessageFilter, IDisposable
{
    [DllImport("ole32.dll")]
    static extern int CoRegisterMessageFilter(IOleMessageFilter filter, out IOleMessageFilter previous);

    const int Rejected = 1, RetryLater = 2;
    const int DelayMs = 200, LimitMs = 10000;
    readonly Stopwatch sinceRejection = new Stopwatch();
    readonly IOleMessageFilter previous;
    bool disposed;
    internal int Retries { get; private set; }

    internal ExcelRetry()
    {
        System.Windows.Forms.Application.OleRequired();
        if (CoRegisterMessageFilter(this, out previous) != 0)
            throw new InvalidOperationException("Excel 요청을 재시도할 수 없습니다.");
    }

    public int RetryRejectedCall(IntPtr callee, int elapsed, int reason)
    {
        if (disposed) return -1;
        // Share one window across startup, even if a later property also
        // rejects calls. Values below 100 would tell COM to retry immediately.
        sinceRejection.Start();
        int delay = RetryDelay(reason, sinceRejection.ElapsedMilliseconds);
        if (delay > 0) Retries++;
        return delay;
    }

    internal static int RetryDelay(int reason, long elapsedMs)
    {
        if (reason != Rejected && reason != RetryLater) return -1;
        return elapsedMs <= LimitMs - DelayMs ? DelayMs : -1;
    }

    public int HandleInComingCall(int type, IntPtr caller, int elapsed, IntPtr info)
    {
        return 0; // SERVERCALL_ISHANDLED
    }

    public int MessagePending(IntPtr callee, int elapsed, int type)
    {
        return 2; // PENDINGMSG_WAITDEFPROCESS
    }

    public void Dispose()
    {
        if (disposed) return;
        // Even if OLE returns S_FALSE, leave retries disabled. Throwing here
        // could abandon a visible workbook or mask the original open error.
        disposed = true;
        IOleMessageFilter removed;
        CoRegisterMessageFilter(previous, out removed);
    }
}

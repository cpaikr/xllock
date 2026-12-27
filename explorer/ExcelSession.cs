using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using Cleanup = ExcelDiagnostics.Cleanup;
using Personal = ExcelDiagnostics.Personal;

internal sealed class ExcelSession : IDisposable
{
    [DllImport("user32.dll")]
    internal static extern uint GetWindowThreadProcessId(IntPtr window, out int pid);

    readonly Process process;
    readonly object books;
    readonly object book;
    readonly object application;
    readonly string original;
    int absent;
    readonly CloseState close = new CloseState();
    readonly ExcelDiagnostics diagnostics = new ExcelDiagnostics();
    int disconnected;
    // Excel WorkbookEvents, as declared by the Excel type library.
    static readonly Guid Events = new Guid("00024412-0000-0000-c000-000000000046");
    delegate void BeforeClose(ref bool cancel);
    delegate void BeforeSave(bool saveAsUI, ref bool cancel);

    internal sealed class CloseState
    {
        internal bool Closing;
        internal bool UncertainSave;

        internal bool Confirm()
        {
            if (!Closing || UncertainSave)
                throw new IOException("Excel이 정상적으로 저장을 마치고 닫혔는지 확인할 수 없어 게시하지 않았습니다.");
            return true;
        }

        // Excel also reports a cancelled Save As as a failed save. Only the
        // latest save decides, so a later save with a readable path clears
        // the doubt. Returns that path, or null when it stays uncertain.
        internal string Saved(bool success, dynamic workbook)
        {
            UncertainSave = true;
            if (!success) return null;
            try
            {
                string path = (string)workbook.FullName;
                UncertainSave = false;
                return path;
            }
            catch (COMException) { return null; }
        }

        internal void StillOpen(dynamic workbook)
        {
            // BeforeClose precedes the unsaved-changes prompt. If the
            // workbook is still usable, that close was cancelled.
            if (Closing && (bool)workbook.Application.Ready) Closing = false;
        }
    }

    void OnClose(ref bool cancel) { close.Closing = !cancel; }

    void AfterSave(bool success)
    {
        // Excel reports a save cancelled in BeforeSave, by us or the person in
        // the dialog we opened, as a failed save of unchanged bytes.
        if (!success && (cancelled || bypass)) { cancelled = false; return; }
        cancelled = false;
        // Save As can be followed by Close before the next timer tick.
        string path = close.Saved(success, book);
        if (path != null) LastPath = path;
    }

    // Only cancel and record here. Excel waits for this handler, so any
    // prompt shown inside it leaves Excel showing an OLE wait warning.
    void OnBeforeSave(bool saveAsUI, ref bool cancel)
    {
        // A save requested by the close prompt must never be cancelled.
        if (!saveAsUI || bypass || close.Closing || !Intercepting) return;
        cancel = cancelled = true;
        SaveAsRequested = true;
    }

    bool bypass;
    bool cancelled;
    bool intercept;

    // F12 and File > Save As become a request for the launcher's prompt
    // while the workbook is still the working copy this session publishes.
    internal bool Intercepting
    {
        get { return intercept && String.Equals(LastPath, original, StringComparison.OrdinalIgnoreCase); }
        set { intercept = value; }
    }

    internal bool SaveAsRequested { get; set; }

    // Excel's own Save As dialog for the person's choice, without another
    // prompt. AfterSave then records a changed destination as before.
    internal void SaveAs()
    {
        bypass = true;
        try
        {
            ((dynamic)book).Activate();
            ((dynamic)application).Dialogs[5].Show(); // xlDialogSaveAs
        }
        finally { bypass = false; }
    }

    // Saves the working copy in place for a checkpoint.
    internal void Save()
    {
        bypass = true;
        try { ((dynamic)book).Save(); }
        finally { bypass = false; }
        if (!(bool)((dynamic)book).Saved) throw new IOException("Excel이 작업 사본을 저장하지 못했습니다.");
    }

    // Whether the workbook is still open, for prompts shown between polls.
    internal bool Present()
    {
        try { return !process.HasExited && Find(books, book) != null; }
        catch (COMException) { return true; }
    }

    internal IntPtr Window { get; private set; }
    internal string LastPath { get; private set; }
    internal bool PersonalUnavailable { get; private set; }

    internal ExcelSession(string path, bool readOnly, bool intercept = false)
    {
        LastPath = original = path;
        this.intercept = intercept && !readOnly;
        // Never attach via GetActiveObject, shell association or DDE.
        // Reject a pre-existing/visible instance before changing any setting.
        var known = new HashSet<int>();
        foreach (var p in Process.GetProcessesByName("EXCEL"))
            using (p) known.Add(p.Id);
        string step = "Excel 시작 준비";
        ExcelRetry retry = null;
        try
        {
            Type type = Type.GetTypeFromProgID("Excel.Application");
            if (type == null) throw new InvalidOperationException("데스크톱 Excel을 찾을 수 없습니다.");
            using (retry = new ExcelRetry())
            {
                step = "Excel 시작";
                dynamic app = Activator.CreateInstance(type);
                step = "새 Excel 창 확인";
                int pid;
                GetWindowThreadProcessId(new IntPtr((int)app.Hwnd), out pid);
                if (pid == 0 || known.Contains(pid) || app.Visible || app.UserControl)
                    throw new InvalidOperationException("별도의 Excel 창을 만들 수 없습니다.");
                process = Process.GetProcessById(pid);
                application = app;
                diagnostics.Start(process, readOnly);
                Window = new IntPtr((int)app.Hwnd);
                step = "열린 통합 문서 확인";
                books = app.Workbooks;
                if (((dynamic)books).Count != 0)
                    throw new InvalidOperationException("새 Excel 창에 다른 파일이 열려 있어 중단했습니다.\n" + RecoveryHint);
                step = readOnly ? OpenReadOnlyStep : OpenCopyStep;
                book = OpenChecked(app, books, path, readOnly);
                diagnostics.Opened();
                if (!readOnly)
                {
                    step = "개인용 매크로 통합 문서 준비";
                    diagnostics.PersonalBook = Personal.Unknown;
                    diagnostics.PersonalBook = LoadPersonal(app, books);
                    PersonalUnavailable = diagnostics.PersonalBook == Personal.Unavailable;
                }
                step = "저장 및 닫기 이벤트 연결";
                ComEventsHelper.Combine(book, Events, 1546, new BeforeClose(OnClose));
                ComEventsHelper.Combine(book, Events, 2900, new Action<bool>(AfterSave));
                if (this.intercept) ComEventsHelper.Combine(book, Events, 1547, new BeforeSave(OnBeforeSave));
                step = "Excel 창 표시";
                app.Visible = true;
                diagnostics.Displayed();
            }
        }
        catch (Exception e)
        {
            // Set only once the instance was verified as newly created here.
            if (application != null)
            {
                int? count;
                Cleanup cleanup = QuitUnused(application, out count);
                diagnostics.End(false, count, cleanup);
            }
            Dispose();
            throw OpenFailure(e, step, retry == null ? 0 : retry.Retries,
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
        }
    }

    // A failed open otherwise leaves a hidden, empty Excel running even after
    // this process exits. Quit only while nobody can be using it; on any
    // doubt or rejected call leave it, and never hide the original failure.
    internal static Cleanup QuitUnused(dynamic app, out int? count)
    {
        count = null;
        try
        {
            if ((bool)app.Visible) return Cleanup.Visible;
            if ((bool)app.UserControl) return Cleanup.UserControlled;
            count = (int)app.Workbooks.Count;
            if (count != 0) return Cleanup.HasWorkbooks;
        }
        catch (Exception) { return Cleanup.CheckFailed; }
        try { app.Quit(); return Cleanup.QuitRequested; }
        catch (Exception) { return Cleanup.QuitFailed; }
    }

    internal const string OpenReadOnlyStep = "읽기 전용으로 열기";
    internal const string OpenCopyStep = "작업 사본 열기";
    const string RecoveryHint = "Excel을 직접 열어 문서 복구나 확인 창이 있는지 확인하세요.\n필요한 복구본은 다른 이름으로 저장한 뒤 다시 시도하세요.";

    internal static IOException OpenFailure(Exception error, string step, int retries, string local)
    {
        Exception cause = error.GetBaseException();
        string detail = step + " (0x" + cause.HResult.ToString("X8") + ", 재시도 " + retries + "회)";
        // A diagnostic must never contain a workbook path or Excel's raw
        // exception text. Keep just the most recent startup failure.
        if (!String.IsNullOrEmpty(local))
        {
            try
            {
                string dir = Path.Combine(local, "xllock");
                Directory.CreateDirectory(dir);
                File.WriteAllText(Path.Combine(dir, "excel-open-error.log"),
                    DateTimeOffset.Now.ToString("o") + " " + detail + Environment.NewLine);
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            catch (System.Security.SecurityException) { }
        }

        string message;
        switch ((uint)cause.HResult)
        {
            case 0x80010001: // RPC_E_CALL_REJECTED
            case 0x8001010A: // RPC_E_SERVERCALL_RETRYLATER
            case 0x8001010B: // RPC_E_SERVERCALL_REJECTED
                message = "Excel이 xllock의 요청을 받아들이지 않았습니다.\n" + RecoveryHint;
                break;
            case 0x80070005: // E_ACCESSDENIED
                message = "접근이 거부되었습니다. Excel과 파일의 접근 권한을 확인하세요.";
                break;
            default:
                message = "Excel에서 파일을 열지 못했습니다.\n" + cause.Message;
                // Excel's generic failure. From Workbooks.Open it is also
                // all Excel says about a malformed workbook, so name that.
                if ((uint)cause.HResult == 0x800A03EC && (step == OpenCopyStep || step == OpenReadOnlyStep))
                    // Editing copies the latest version, whichever was selected.
                    message += "\n파일이 손상되었을 수 있습니다. " + (step == OpenCopyStep ? "최신본을" : "열려던 파일을") +
                        " Excel에서 직접 열어 확인하세요.";
                break;
        }
        return new IOException(message + "\n실패 단계  " + detail, error);
    }

    // COM startup skips XLSTART. Only the user's personal macro workbook
    // gets Excel's interactive trust policy, never the staged document.
    internal static Personal LoadPersonal(dynamic app, dynamic collection)
    {
        string startup = (string)app.StartupPath;
        if (String.IsNullOrEmpty(startup) || !Path.IsPathRooted(startup)
            || startup.StartsWith(@"\\")) return Personal.Skipped;
        string path = Path.Combine(startup, "PERSONAL.xlsb");
        if (!File.Exists(path)) return Personal.Absent;

        int original = (int)app.AutomationSecurity;
        bool events = (bool)app.EnableEvents;
        try
        {
            app.EnableEvents = false;
            try
            {
                app.AutomationSecurity = 2; // msoAutomationSecurityByUI
                dynamic personal = collection.Open(path, UpdateLinks: 0, ReadOnly: true,
                    IgnoreReadOnlyRecommended: true, Notify: false, AddToMru: false);
                if (personal == null || !(bool)personal.ReadOnly ||
                    !String.Equals((string)personal.FullName, path, StringComparison.OrdinalIgnoreCase))
                    return Personal.Unavailable;
                dynamic window = personal.Windows[1];
                if (window.Visible)
                {
                    // Hiding a visible window alone marks the book dirty.
                    bool clean = (bool)personal.Saved;
                    window.Visible = false;
                    if (clean) personal.Saved = true;
                }
                return Personal.Loaded;
            }
            catch (COMException) { return Personal.Unavailable; }
            finally { app.AutomationSecurity = original; }
        }
        finally { app.EnableEvents = events; }
    }

    internal static object OpenChecked(dynamic app, dynamic collection, string path, bool readOnly)
    {
        int original = (int)app.AutomationSecurity;
        dynamic opened;
        try
        {
            app.AutomationSecurity = 3; // msoAutomationSecurityForceDisable
            opened = collection.Open(path, UpdateLinks: 0, ReadOnly: readOnly,
                IgnoreReadOnlyRecommended: true, Notify: false, AddToMru: false);
        }
        finally { app.AutomationSecurity = original; }
        if (opened == null || !String.Equals((string)opened.FullName, path, StringComparison.OrdinalIgnoreCase)
            || (bool)opened.ReadOnly != readOnly)
        {
            // Still hidden and unedited. Left open, it would keep this hidden
            // Excel from being empty, and so from quitting after the failure.
            try { if (opened != null) opened.Close(false); }
            catch (COMException) { }
            throw new IOException(readOnly ? "읽기 전용 상태를 확인할 수 없습니다." : "편집 가능한 상태로 열리지 않았습니다.");
        }
        return opened;
    }

    // Track the workbook itself. Both its path and its file handles can
    // change on save. Do not interpret a busy COM server as a close.
    internal static string Find(object collection, object target)
    {
        int count;
        return Find(collection, target, out count);
    }

    static string Find(dynamic collection, object target, out int count)
    {
        count = collection.Count;
        for (int i = 1; i <= count; i++)
        {
            object candidate = collection[i];
            if (Object.ReferenceEquals(candidate, target)) return (string)((dynamic)candidate).FullName;
        }
        return null;
    }

    bool ConfirmClose(int? count)
    {
        bool confirmed = false;
        try { confirmed = close.Confirm(); return confirmed; }
        finally { diagnostics.End(confirmed, count); }
    }

    internal bool Closed()
    {
        if (process.HasExited) return ConfirmClose(null);
        try
        {
            int count;
            string path = Find(books, book, out count);
            disconnected = 0;
            if (path == null) return ++absent >= 2 && ConfirmClose(count);
            LastPath = path;
            close.StillOpen(book);
        }
        catch (COMException e)
        {
            // RPC_E_DISCONNECTED or CO_E_OBJNOTCONNECTED after Excel exits.
            // Calls rejected while editing a cell or showing a modal dialog
            // are temporary and must never release the turn.
            if ((e.ErrorCode == unchecked((int)0x80010108) || e.ErrorCode == unchecked((int)0x800401FD))
                && ++disconnected >= 4) return ConfirmClose(null);
        }
        absent = 0;
        return false;
    }

    public void Dispose()
    {
        // Never quit or kill Excel here. Even the new instance may now contain
        // another user workbook. Only QuitUnused may, after a failed open.
        // Our short-lived process releases its RCWs.
        diagnostics.End(false, null);
        if (process != null) process.Dispose();
    }
}

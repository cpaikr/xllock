using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;

internal sealed class ExcelSession : IDisposable
{
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr window, out int pid);

    readonly Process process;
    readonly object books;
    readonly object book;
    int absent;
    readonly CloseState close = new CloseState();
    int disconnected;
    // Excel WorkbookEvents, as declared by the Excel type library.
    static readonly Guid Events = new Guid("00024412-0000-0000-c000-000000000046");
    delegate void BeforeClose(ref bool cancel);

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
        // Save As can be followed by Close before the next timer tick.
        if (!success) { close.UncertainSave = true; return; }
        try { LastPath = (string)((dynamic)book).FullName; }
        catch (COMException) { close.UncertainSave = true; }
    }
    internal string LastPath { get; private set; }
    internal bool PersonalUnavailable { get; private set; }

    internal ExcelSession(string path, bool readOnly)
    {
        LastPath = path;
        // Never attach via GetActiveObject, shell association or DDE.
        // Reject a pre-existing/visible instance before changing any setting.
        var known = new HashSet<int>();
        foreach (var p in Process.GetProcessesByName("EXCEL"))
            using (p) known.Add(p.Id);
        Type type = Type.GetTypeFromProgID("Excel.Application");
        if (type == null) throw new InvalidOperationException("데스크톱 Excel을 찾을 수 없습니다.");
        try
        {
            dynamic app = Activator.CreateInstance(type);
            int pid;
            GetWindowThreadProcessId(new IntPtr((int)app.Hwnd), out pid);
            if (pid == 0 || known.Contains(pid) || app.Visible || app.UserControl)
                throw new InvalidOperationException("별도의 Excel 창을 만들 수 없습니다.");
            process = Process.GetProcessById(pid);
            books = app.Workbooks;
            if (((dynamic)books).Count != 0)
                throw new InvalidOperationException("새 Excel 창에 다른 파일이 열려 있어 중단했습니다.");
            book = OpenChecked(app, books, path, readOnly);
            if (!readOnly) PersonalUnavailable = !LoadPersonal(app, books);
            ComEventsHelper.Combine(book, Events, 1546, new BeforeClose(OnClose));
            ComEventsHelper.Combine(book, Events, 2900, new Action<bool>(AfterSave));
            app.Visible = true;
        }
        catch (Exception e)
        {
            Dispose();
            throw new IOException("Excel에서 파일을 열 수 없습니다. 데스크톱 Excel과 파일 권한을 확인하세요.\n" + e.Message, e);
        }
    }

    // COM startup skips XLSTART. Only the user's personal macro workbook
    // gets Excel's interactive trust policy, never the staged document.
    internal static bool LoadPersonal(dynamic app, dynamic collection)
    {
        string startup = (string)app.StartupPath;
        if (String.IsNullOrEmpty(startup) || !Path.IsPathRooted(startup)
            || startup.StartsWith(@"\\")) return true;
        string path = Path.Combine(startup, "PERSONAL.xlsb");
        if (!File.Exists(path)) return true;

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
                    return false;
                dynamic window = personal.Windows[1];
                if (window.Visible)
                {
                    // Hiding a visible window alone marks the book dirty.
                    bool clean = (bool)personal.Saved;
                    window.Visible = false;
                    if (clean) personal.Saved = true;
                }
                return true;
            }
            catch (COMException) { return false; }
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
            throw new IOException(readOnly ? "읽기 전용 상태를 확인할 수 없습니다." : "편집 가능한 상태로 열리지 않았습니다.");
        return opened;
    }

    // Track the workbook itself. Both its path and its file handles can
    // change on save. Do not interpret a busy COM server as a close.
    internal static string Find(dynamic collection, object target)
    {
        int count = collection.Count;
        for (int i = 1; i <= count; i++)
        {
            object candidate = collection[i];
            if (Object.ReferenceEquals(candidate, target)) return (string)((dynamic)candidate).FullName;
        }
        return null;
    }

    internal bool Closed()
    {
        if (process.HasExited) return close.Confirm();
        try
        {
            string path = Find(books, book);
            disconnected = 0;
            if (path == null) return ++absent >= 2 && close.Confirm();
            LastPath = path;
            close.StillOpen(book);
        }
        catch (COMException e)
        {
            // RPC_E_DISCONNECTED or CO_E_OBJNOTCONNECTED after Excel exits.
            // Calls rejected while editing a cell or showing a modal dialog
            // are temporary and must never release the turn.
            if ((e.ErrorCode == unchecked((int)0x80010108) || e.ErrorCode == unchecked((int)0x800401FD))
                && ++disconnected >= 4) return close.Confirm();
        }
        absent = 0;
        return false;
    }

    public void Dispose()
    {
        // Never quit or kill Excel. Even the new instance may now contain
        // another user workbook. Our short-lived process releases its RCWs.
        if (process != null) process.Dispose();
    }
}

using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;

// One prefix and extension in one folder. Only the CLI interprets file
// names, computes revisions, and stores the rule.
internal sealed class Series
{
    internal enum Choice { Cancel, Read, Split, Join }
    internal const string Changed = "버전 그룹이나 파일 목록이 바뀌었습니다. 다시 확인하세요.";
    internal sealed class Ambiguous : IOException
    {
        internal Ambiguous() : base("‘버전 그룹 설정’에서 이 파일들을 함께 관리할지 선택하세요.") { }
    }

    public string mode { get; set; }
    public bool ambiguous { get; set; }
    public string[] members { get; set; }
    public string revision { get; set; }

    internal static Series Read(string directory, string path)
    {
        var group = SeriesCommand.Run<Series>(directory, path, "series show");
        if ((group.mode != "auto" && group.mode != "split" && group.mode != "join") ||
            group.members == null || group.members.Length == 0 ||
            group.revision == null || !System.Text.RegularExpressions.Regex.IsMatch(group.revision, @"\A[a-f0-9]{64}\z"))
            throw new IOException("버전 그룹 정보를 확인할 수 없습니다. xllock을 업데이트하세요.");
        return group;
    }

    internal void Apply(string directory, string path, Choice choice)
    {
        string command;
        switch (choice)
        {
            case Choice.Split: command = "series split --by suffix"; break;
            case Choice.Join: command = "series join"; break;
            default: throw new ArgumentException("버전 그룹 설정을 선택하세요.");
        }
        var saved = SeriesCommand.Run<Series>(directory, path, command + " --expect-revision " + revision);
        if (saved.ambiguous || saved.mode != (choice == Choice.Split ? "split" : "join"))
            throw new IOException(Changed);
    }
}

// One-shot requests only. The manual broker has its own long-lived pipes.
internal static class SeriesCommand
{
    sealed class Error { public string code { get; set; } }
    sealed class Reply<T>
    {
        public bool ok { get; set; }
        public T result { get; set; }
        public Error error { get; set; }
    }

    internal static T Run<T>(string directory, string path, string command) where T : class
    {
        var start = new ProcessStartInfo(Path.Combine(directory, "xllock.exe"),
            command + " --series \"" + path + "\"") {
            UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = directory,
            RedirectStandardOutput = true, RedirectStandardError = true, StandardOutputEncoding = Encoding.UTF8
        };
        using (var process = Process.Start(start))
        {
            var output = process.StandardOutput.ReadToEndAsync();
            process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(10000))
            {
                if (command == "activity" || command == "series show")
                {
                    try { process.Kill(); }
                    catch (InvalidOperationException) { /* Exited during timeout. */ }
                }
                throw new IOException("xllock 응답이 지연되고 있습니다. 잠시 후 작업 현황에서 설정을 확인하세요.");
            }
            var reply = new JavaScriptSerializer().Deserialize<Reply<T>>(output.GetAwaiter().GetResult());
            if (reply != null && reply.ok && process.ExitCode == 0 && reply.result != null) return reply.result;
            if (reply != null && reply.error != null)
            {
                switch (reply.error.code)
                {
                    case "no_series": throw new ArgumentException("날짜와 시간이 붙은 버전을 선택하세요. 예: Lead_261210_1600.xlsx");
                    case "series_ambiguous": throw new Series.Ambiguous();
                    case "series_changed": throw new IOException(Series.Changed);
                    case "locked": throw new IOException("편집이나 대기가 끝난 후 버전 그룹 설정을 다시 시도하세요.");
                }
            }
            throw new IOException("요청을 처리할 수 없습니다. xllock 설치와 폴더 권한을 확인하세요.");
        }
    }
}

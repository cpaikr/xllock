using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

internal sealed class Desktop : Launcher.IDesktop
{
    const string Title = "xllock으로 편집";
    readonly Func<bool> reserved;
    readonly string directory;

    internal Desktop(Func<bool> reserved, string directory)
    {
        this.reserved = reserved;
        this.directory = directory;
    }

    internal static string Description(Launcher.Turn busy, DateTimeOffset now)
    {
        if (busy.open != null) return "다른 프로그램에서 열려 있습니다.\n" + busy.open;
        var h = busy.holder;
        if (h == null) return "다른 작업이 진행 중입니다.";
        string elapsed = Activity.Elapsed(h, now);
        return Activity.Name(h) + (elapsed == "" ? "" : "   " + elapsed + " 경과") +
            "\n" + (h.message ?? "편집 내용이 표시되지 않았습니다.");
    }

    internal static Form Panel(string heading, string detail)
    {
        var dialog = new Form {
            Text = Title, StartPosition = FormStartPosition.CenterScreen, MinimizeBox = true,
            MaximizeBox = false, FormBorderStyle = FormBorderStyle.FixedDialog,
            Font = new Font("Malgun Gothic", 10), AutoScaleMode = AutoScaleMode.Dpi,
            AutoScaleDimensions = new SizeF(96,96), ClientSize = new Size(486, 222),
            BackColor = Color.White
        };
        dialog.Controls.Add(new Label {
            Text = heading, Name = "title", UseMnemonic = false, AutoEllipsis = true,
            Font = new Font(dialog.Font.FontFamily, 13, FontStyle.Bold),
            ForeColor = Color.FromArgb(18,87,65), Bounds = new Rectangle(20,16,446,32)
        });
        dialog.Controls.Add(new TextBox {
            Text = detail.Replace("\n","\r\n"), Name = "detail", Multiline = true, ReadOnly = true,
            BackColor = Color.White, BorderStyle = BorderStyle.None, ScrollBars = ScrollBars.Vertical,
            Bounds = new Rectangle(22,55,442,98), TabStop = false
        });
        return dialog;
    }

    static Button ActionButton(Form dialog, string caption, int x, int width)
    {
        var button = new Button { Text = caption, Bounds = new Rectangle(x,169,width,36) };
        dialog.Controls.Add(button);
        return button;
    }

    public string Older(string selected, string latest)
    {
        using (var dialog = Panel("선택한 파일보다 최신 버전이 있습니다",
            "선택한 파일   " + Path.GetFileName(selected) + "\n최신본   " + Path.GetFileName(latest)))
        {
            var edit = ActionButton(dialog, "최신본 편집", 22, 134);
            edit.DialogResult = DialogResult.Yes;
            ActionButton(dialog, "선택한 파일 읽기 전용", 166, 190).DialogResult = DialogResult.No;
            var cancel = ActionButton(dialog, "취소", 366, 98);
            cancel.DialogResult = DialogResult.Cancel;
            dialog.AcceptButton = edit;
            dialog.CancelButton = cancel;
            dialog.ActiveControl = edit;
            var answer = dialog.ShowDialog();
            return answer == DialogResult.Yes ? "edit" : answer == DialogResult.No ? "read" : null;
        }
    }

    public Series.Choice Group(string selected, Series group)
    {
        return ChooseGroup(selected, group, true);
    }

    internal static Series.Choice ChooseGroup(string selected, Series group, bool editing)
    {
        using (var dialog = GroupPanel(selected, group, editing))
        {
            switch (dialog.ShowDialog())
            {
                case DialogResult.Yes: return Series.Choice.Split;
                case DialogResult.No: return Series.Choice.Join;
                case DialogResult.Retry: return Series.Choice.Read;
                default: return Series.Choice.Cancel;
            }
        }
    }

    internal static Form GroupPanel(string selected, Series group, bool editing)
    {
        string state = group.ambiguous ? "확인 필요" :
            group.mode == "split" ? "별개 파일" : group.mode == "join" ? "같은 파일의 버전" : "자동";
        var dialog = Panel("이 파일들의 버전을 어떻게 관리할까요?",
            "선택한 파일    " + Path.GetFileName(selected) + "\n\n" + String.Join("\n", group.members));
        dialog.Text = "xllock 버전 그룹 설정";
        dialog.ClientSize = new Size(660, 392);
        dialog.Controls["title"].Width = 616;
        dialog.Controls["detail"].Bounds = new Rectangle(22, 54, 616, 119);
        dialog.Controls.Add(new Label {
            Bounds = new Rectangle(22, 184, 616, 28), ForeColor = Color.FromArgb(69, 82, 77),
            Text = "현재 설정    " + state + "     |     이 폴더에서 탐색기와 AI에 함께 적용됩니다."
        });
        var split = ActionButton(dialog, "별개 파일로 관리", 22, 220);
        split.Top = 221;
        split.DialogResult = DialogResult.Yes;
        dialog.Controls.Add(new Label {
            Bounds = new Rectangle(258, 218, 380, 44),
            Text = "파일명에서 날짜와 시간 뒤의 문구가 다르면\n각각 최신본을 관리합니다."
        });
        var join = ActionButton(dialog, "같은 파일의 버전으로 관리", 22, 220);
        join.Top = 273;
        join.DialogResult = DialogResult.No;
        dialog.Controls.Add(new Label {
            Bounds = new Rectangle(258, 270, 380, 46),
            Text = "목록의 파일들을 한 그룹으로 묶습니다.\n시각이 같으면 파일명 순서로 최신본을 정합니다."
        });
        if (editing)
        {
            var read = ActionButton(dialog, "선택한 파일 읽기 전용", 22, 220);
            read.Top = 336;
            read.DialogResult = DialogResult.Retry;
        }
        var cancel = ActionButton(dialog, "취소", 538, 100);
        cancel.Top = 336;
        cancel.DialogResult = DialogResult.Cancel;
        dialog.CancelButton = cancel;
        dialog.ActiveControl = cancel;
        return dialog;
    }

    public void Ordinary(string path)
    {
        // Launch Excel itself. Asking the shell to open the document would
        // re-enter the default handler. Never search the document directory.
        foreach (var view in new[] { RegistryView.Registry64, RegistryView.Registry32 })
        using (var machine = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, view))
        using (var key = machine.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\excel.exe"))
        {
            string exe = key == null ? null : key.GetValue(null) as string;
            if (String.IsNullOrEmpty(exe)) continue;
            exe = exe.Trim('"');
            if (exe.Length < 4 || exe[1] != ':' || exe[2] != '\\' ||
                !String.Equals(Path.GetFileName(exe), "EXCEL.EXE", StringComparison.OrdinalIgnoreCase) ||
                !File.Exists(exe)) continue;
            using (System.Diagnostics.Process.Start(ExcelCommand(exe, path))) return;
        }
        throw new IOException("데스크톱 Excel을 찾을 수 없습니다. Excel 설치 상태를 확인하세요.");
    }

    internal static System.Diagnostics.ProcessStartInfo ExcelCommand(string exe, string path)
    {
        return new System.Diagnostics.ProcessStartInfo(exe, "\"" + path + "\"") {
            UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(exe)
        };
    }

    public string Choose(Launcher.Turn busy, string exactRead, Func<Task<string>> wait)
    {
        string choice = null;
        using (var dialog = Panel("다른 작업이 끝나면 최신본을 열 수 있습니다", Description(busy, DateTimeOffset.UtcNow)))
        using (var timer = new Timer { Interval = 200 })
        {
            var start = ActionButton(dialog, "편집 대기", 40, 112);
            start.BackColor = Color.FromArgb(18,104,75);
            start.ForeColor = Color.White;
            start.FlatStyle = FlatStyle.Flat;
            var read = ActionButton(dialog, exactRead == null ? "읽기 전용 열기" : "선택한 파일 읽기 전용", 162, 198);
            var cancel = ActionButton(dialog, "취소", 370, 94);
            dialog.AcceptButton = start;
            dialog.CancelButton = cancel;
            dialog.ActiveControl = start;
            Task<string> next = null;
            start.Click += delegate {
                start.Enabled = read.Enabled = false;
                dialog.AcceptButton = null;
                dialog.Controls["title"].Text = "최신본을 기다리는 중입니다";
                next = wait();
            };
            read.Click += delegate { choice = "read"; dialog.Close(); };
            cancel.Click += delegate { dialog.Close(); };
            timer.Tick += delegate {
                if (next != null && next.IsCompleted)
                {
                    choice = next.GetAwaiter().GetResult() ?? "";
                    dialog.Close();
                }
                else if (busy.holder != null)
                {
                    string text = Description(busy, DateTimeOffset.UtcNow).Replace("\n","\r\n");
                    if (dialog.Controls["detail"].Text != text) dialog.Controls["detail"].Text = text;
                }
            };
            timer.Start();
            dialog.ShowDialog();
        }
        return choice;
    }

    public string Open(string selected, string basis, string path, bool readOnly, Launcher.Checkpoints checkpoints = null)
    {
        string heading = readOnly ? "읽기 전용으로 엽니다" : "최신본의 작업 사본을 엽니다";
        string names = "선택한 파일   " + Path.GetFileName(selected);
        if (readOnly) names += "\n열 파일   " + Path.GetFileName(path);
        else names += "\n최신본   " + Path.GetFileName(basis) + "\n편집할 파일   " + Path.GetFileName(path);
        using (var dialog = Panel(heading, names))
        {
            if (readOnly) dialog.Text = "xllock으로 둘러보기";
            dialog.ControlBox = false;
            dialog.Controls.Add(new Label {
                Bounds = new Rectangle(22,164,442,55),
                Text = readOnly ? "편집 순서를 예약하지 않습니다.\n새 버전이 생겨도 이 창에는 반영되지 않습니다." :
                    checkpoints == null ? "Ctrl+S로 저장한 뒤 통합 문서를 닫으면 새 버전이 됩니다.\n다른 이름으로 저장한 파일은 별도로 관리하세요." :
                    "Ctrl+S로 저장한 뒤 통합 문서를 닫으면 새 버전이 됩니다.\nF12(다른 이름으로 저장)로 닫지 않고 버전을 남길 수 있습니다."
            });
            dialog.Show();
            dialog.Refresh();
            using (var excel = new ExcelSession(path, readOnly, checkpoints != null))
            using (var timer = new Timer { Interval = 600 })
            using (var notices = readOnly || !Registration.NoticesEnabled() ? null : new WaitNotices(directory, selected, path))
            {
                dialog.Controls["title"].Text = readOnly ? "읽기 전용으로 열었습니다" : "Excel에서 편집 중입니다";
                if (excel.PersonalUnavailable)
                    dialog.Controls["title"].Text = "편집 중 - PERSONAL.xlsb를 열지 못했습니다";
                // Keep the source and destination visible on stale selections.
                // A timer pumps the STA between COM calls, including modal saves.
                dialog.TopMost = true;
                int ticks = 0;
                bool lost = false;
                bool closed = false;
                Exception failure = null;
                timer.Tick += delegate {
                    timer.Stop();
                    if (++ticks == 10) dialog.Hide();
                    if (!readOnly && !lost && !reserved())
                    {
                        lost = true;
                        excel.Intercepting = false;
                        if (notices != null) notices.Dispose();
                        Warn("편집 예약이 끊겨 자동 게시가 중단됐습니다. 작업 사본을 저장하고 닫은 뒤 최신본과 비교하세요.\n" + path);
                    }
                    try
                    {
                        if (excel.SaveAsRequested && !lost) SaveAsChoice(excel, checkpoints);
                        closed = excel.Closed();
                    }
                    catch (Exception e) { failure = e; }
                    if (closed || failure != null) { dialog.Close(); Application.ExitThread(); }
                    else
                    {
                        if (notices != null && !lost) notices.Tick();
                        timer.Start();
                    }
                };
                timer.Start();
                Application.Run();
                if (failure != null) throw failure;
                if (!closed) throw new IOException("통합 문서가 닫혔는지 확인하지 못했습니다.");
                return excel.LastPath;
            }
        }
    }

    internal enum SaveAsAnswer { Cancel, Checkpoint, SaveAs }

    // Runs on a poll after Excel's BeforeSave was cancelled, never inside it.
    // Excel stays usable meanwhile. Only one prompt exists at a time: F12
    // again just brings it forward, and closing the workbook dismisses it.
    void SaveAsChoice(ExcelSession excel, Launcher.Checkpoints checkpoints)
    {
        excel.SaveAsRequested = false;
        SaveAsAnswer answer;
        using (var dialog = SaveAsPanel())
        using (var watch = new Timer { Interval = 300 })
        {
            watch.Tick += delegate {
                if (!excel.Present()) dialog.Close();
                else if (excel.SaveAsRequested) { excel.SaveAsRequested = false; Forward(dialog); }
            };
            dialog.Shown += delegate { Forward(dialog); watch.Start(); };
            var result = dialog.ShowDialog(new Owner(excel.Window));
            answer = result == DialogResult.Yes ? SaveAsAnswer.Checkpoint :
                result == DialogResult.No ? SaveAsAnswer.SaveAs : SaveAsAnswer.Cancel;
        }
        excel.SaveAsRequested = false;
        if (answer == SaveAsAnswer.Cancel || !excel.Present()) return;
        if (answer == SaveAsAnswer.SaveAs)
        {
            // Excel rejects calls while a cell is being edited. The edit
            // and both locks must outlive a refused dialog.
            try { excel.SaveAs(); }
            catch (COMException) { Warn("Excel이 지금 대화 상자를 열 수 없습니다.\n셀 편집을 마친 뒤 F12를 다시 누르세요."); }
            return;
        }
        string published;
        try
        {
            excel.Save();
            published = checkpoints.Publish();
        }
        catch (COMException)
        {
            Warn("Excel이 지금 저장할 수 없어 새 버전을 남기지 않았습니다.\n셀 편집이나 열린 창을 마친 뒤 다시 시도하세요.");
            return;
        }
        catch (Exception e)
        {
            // Never end the edit over a checkpoint: the working copy is intact.
            Warn(e.Message);
            return;
        }
        Show(new Notice(published == null ?
            "마지막 버전 이후 바뀐 내용이 없어\n새 버전을 만들지 않았습니다." :
            "새 버전으로 남겼습니다. 계속 편집하세요.\n" + published));
    }

    // Sized to its text: no caption or line is wrapped or cut at any DPI.
    internal static Form SaveAsPanel()
    {
        var dialog = new Form {
            Text = "xllock - 다른 이름으로 저장", StartPosition = FormStartPosition.CenterScreen,
            FormBorderStyle = FormBorderStyle.FixedDialog, MaximizeBox = false, MinimizeBox = false,
            Font = new Font("Malgun Gothic", 10), AutoScaleMode = AutoScaleMode.Dpi,
            AutoScaleDimensions = new SizeF(96, 96), BackColor = Color.White, TopMost = true,
            ShowInTaskbar = true, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink,
            Padding = new Padding(20, 16, 20, 16)
        };
        var layout = new FlowLayoutPanel {
            FlowDirection = FlowDirection.TopDown, WrapContents = false, AutoSize = true,
            AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = Padding.Empty,
            // The form's padding only pads its right and bottom edges here.
            Location = new Point(dialog.Padding.Left, dialog.Padding.Top)
        };
        layout.Controls.Add(new Label {
            Text = "새 버전으로 남길까요?", Name = "title", AutoSize = true, UseMnemonic = false,
            Font = new Font(dialog.Font.FontFamily, 13, FontStyle.Bold),
            ForeColor = Color.FromArgb(18,87,65), Margin = new Padding(0, 0, 0, 10)
        });
        layout.Controls.Add(new Label {
            Name = "detail", AutoSize = true, UseMnemonic = false, Margin = new Padding(2, 0, 0, 18),
            Text = "지금 내용을 저장해 다음 버전으로 등록하고, 이 창에서 계속 편집합니다.\n" +
                "다른 이름으로 저장하면 이 편집은 새 버전으로 등록되지 않습니다."
        });
        var buttons = new FlowLayoutPanel {
            FlowDirection = FlowDirection.LeftToRight, WrapContents = false, AutoSize = true,
            AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = Padding.Empty
        };
        Func<string, DialogResult, Button> add = (caption, result) => {
            var button = new Button {
                Text = caption, DialogResult = result, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink,
                MinimumSize = new Size(80, 36), Padding = new Padding(10, 0, 10, 0), Margin = new Padding(0, 0, 10, 0)
            };
            buttons.Controls.Add(button);
            return button;
        };
        var keep = add("새 버전으로 남기고 계속 편집", DialogResult.Yes);
        add("다른 이름으로 저장", DialogResult.No);
        var cancel = add("취소", DialogResult.Cancel);
        cancel.Margin = Padding.Empty;
        layout.Controls.Add(buttons);
        dialog.Controls.Add(layout);
        dialog.AcceptButton = keep;
        dialog.CancelButton = cancel;
        dialog.ActiveControl = keep;
        return dialog;
    }

    [DllImport("user32.dll")]
    static extern bool SetForegroundWindow(IntPtr window);

    // Excel was the foreground window when the person pressed F12, and the
    // prompt is owned by Excel's window, so Windows lets it take focus.
    static void Forward(Form dialog)
    {
        SetForegroundWindow(dialog.Handle);
        dialog.Activate();
    }

    static void Show(Notice notice)
    {
        // Not modal: it closes and disposes itself while editing continues.
        notice.Show();
    }

    sealed class Owner : IWin32Window
    {
        readonly IntPtr handle;
        internal Owner(IntPtr handle) { this.handle = handle; }
        public IntPtr Handle { get { return handle; } }
    }

    internal sealed class Notice : Form
    {
        protected override bool ShowWithoutActivation { get { return true; } }

        protected override CreateParams CreateParams
        {
            get
            {
                // Form.TopMost activates the window during handle creation on .NET Framework.
                const int WS_EX_TOPMOST = 0x00000008, WS_EX_NOACTIVATE = 0x08000000;
                var parameters = base.CreateParams;
                parameters.ExStyle |= WS_EX_TOPMOST | WS_EX_NOACTIVATE;
                return parameters;
            }
        }

        internal Notice(string message)
        {
            // A notice expires independently of Excel's polling timer and
            // continues to do so even inside a modal warning's message loop.
            var lifetime = new Timer { Interval = 3000 };
            lifetime.Tick += delegate { Close(); };
            HandleCreated += delegate { lifetime.Start(); };
            Disposed += delegate { lifetime.Dispose(); };
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
            BackColor = Color.FromArgb(18, 87, 65);
            Controls.Add(new Label {
                AutoSize = true, Padding = new Padding(18, 14, 18, 14), UseMnemonic = false,
                MaximumSize = new Size(480, 150), AutoEllipsis = true,
                Font = new Font("Malgun Gothic", 11), ForeColor = Color.White,
                Text = message
            });
        }

        protected override void OnLoad(EventArgs e)
        {
            base.OnLoad(e);
            ClientSize = Controls[0].PreferredSize;
            var area = Screen.FromPoint(Cursor.Position).WorkingArea;
            Location = new Point(area.Right - Width - 16, area.Bottom - Height - 16);
        }
    }

    public void SavedAs()
    {
        using (var notice = new Notice("다른 이름으로 저장했습니다.\n기존 작업 사본은 새 버전으로 등록하지 않았습니다."))
            Application.Run(notice);
    }

    public void Warn(string text)
    {
        MessageBox.Show(text, Title, MessageBoxButtons.OK, MessageBoxIcon.Warning);
    }
}

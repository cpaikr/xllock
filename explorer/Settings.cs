using System;
using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;
using Microsoft.Win32;

internal sealed class Settings : Form
{
    static readonly Color Green = Color.FromArgb(18, 104, 75);

    CheckBox Option(string title, string detail, int top, CheckState state)
    {
        var option = new CheckBox {
            Text = title, CheckState = state, Bounds = new Rectangle(24, top, 440, 29),
            Font = new Font(Font, FontStyle.Bold)
        };
        Controls.Add(option);
        Controls.Add(new Label {
            Bounds = new Rectangle(43, top + 30, 420, 50),
            Text = detail, ForeColor = Color.FromArgb(69, 82, 77)
        });
        return option;
    }

    internal Settings(CheckState menuState, CheckState appState, CheckState exploreState, bool noticesEnabled,
        Action<bool?, bool?, bool?, bool?> apply, bool removalOnly = false,
        bool refreshMenu = false, bool refreshExplore = false)
    {
        Text = "xllock 설정";
        StartPosition = FormStartPosition.CenterScreen;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = MinimizeBox = false;
        Font = new Font("Malgun Gothic", 10);
        AutoScaleMode = AutoScaleMode.Dpi;
        AutoScaleDimensions = new SizeF(96, 96);
        ClientSize = new Size(494, 460);
        BackColor = Color.White;
        Controls.Add(new Label {
            Bounds = new Rectangle(21, 17, 458, 35), ForeColor = Green,
            Font = new Font(Font.FontFamily, 13, FontStyle.Bold), Text = "Excel 파일 열기"
        });
        var menu = Option("탐색기에 ‘xllock으로 편집’과 ‘xllock 작업 현황’ 추가",
            "마우스 오른쪽 단추로 편집하거나 대기 목록을 확인합니다.\n메뉴가 보이지 않으면 ‘더 많은 옵션 표시’를 선택하세요.", 60, menuState);
        // Older installs already have Edit. Offer the missing activity menu on Apply.
        if (!removalOnly && menuState == CheckState.Indeterminate) menu.CheckState = CheckState.Checked;
        var explore = Option("탐색기에 ‘xllock으로 둘러보기’ 추가",
            "선택한 파일을 읽기 전용으로 엽니다.\n편집 순서를 기다리거나 새 버전을 만들지 않습니다.", 148, exploreState);
        var app = Option("Windows 기본 앱 목록에 xllock 등록",
            "등록 후 Windows 설정에서 .xlsx, .xlsm, .xlsb 중\n두 번 클릭해 열 형식의 기본 앱을 직접 선택하세요.", 236, appState);
        var notices = new CheckBox {
            Bounds = new Rectangle(24, 317, 450, 29), Checked = noticesEnabled,
            Text = "편집 중 다른 작업이 대기를 시작하면 잠시 알림 표시"
        };
        var status = new Label { Bounds = new Rectangle(22, 361, 450, 37), ForeColor = Green };
        var windows = new Button { Bounds = new Rectangle(22, 402, 184, 37), Text = "Windows 기본 앱 열기" };
        var save = new Button {
            Bounds = new Rectangle(274, 402, 96, 37), Text = "적용",
            BackColor = Green, ForeColor = Color.White, FlatStyle = FlatStyle.Flat
        };
        var close = new Button { Bounds = new Rectangle(378, 402, 94, 37), Text = "닫기", DialogResult = DialogResult.Cancel };
        Controls.AddRange(new Control[] { windows, save, close, status, notices });
        AcceptButton = save;
        CancelButton = close;
        Action refresh = () => {
            notices.Enabled = !removalOnly && (menu.Checked || app.Checked);
            if (removalOnly)
            {
                menu.Enabled = menuState != CheckState.Unchecked;
                explore.Enabled = exploreState != CheckState.Unchecked;
                app.Enabled = appState != CheckState.Unchecked;
                status.Text = "설치를 확인할 수 없습니다. 기존 설정만 해제할 수 있습니다.";
                save.Enabled = menuState != menu.CheckState && !menu.Checked ||
                               exploreState != explore.CheckState && !explore.Checked ||
                               appState != app.CheckState && !app.Checked;
                return;
            }
            save.Enabled = refreshMenu || refreshExplore || menu.CheckState != menuState || app.CheckState != appState ||
                explore.CheckState != exploreState || notices.Checked != noticesEnabled;
            status.Text = menuState == CheckState.Indeterminate && menu.Checked ? "적용을 누르면 빠진 편집 메뉴와 작업 현황을 추가합니다." :
                app.CheckState == CheckState.Indeterminate ||
                explore.CheckState == CheckState.Indeterminate
                ? "일부만 등록된 항목은 체크 후 적용하면 복구됩니다."
                : (refreshMenu && menu.Checked || refreshExplore && explore.Checked) ? "적용을 누르면 탐색기 메뉴에 바로 가기 키를 추가합니다."
                : (app.Checked && appState != CheckState.Checked ? "먼저 적용한 뒤 Windows 기본 앱을 여세요."
                   : "현재 Windows 계정에만 적용됩니다.");
        };
        menu.CheckStateChanged += delegate { refresh(); };
        explore.CheckStateChanged += delegate { refresh(); };
        app.CheckStateChanged += delegate { refresh(); };
        notices.CheckedChanged += delegate { refresh(); };
        refresh();
        save.Click += delegate {
            try
            {
                bool notify = notices.Checked || (!menu.Checked && !app.Checked);
                apply(!refreshMenu && menu.CheckState == menuState ? (bool?)null : menu.Checked,
                      app.CheckState == appState ? (bool?)null : app.Checked,
                      !refreshExplore && explore.CheckState == exploreState ? (bool?)null : explore.Checked,
                      notify == noticesEnabled ? (bool?)null : notify);
                refreshMenu = refreshExplore = false;
                exploreState = explore.CheckState;
                menuState = menu.CheckState;
                appState = app.CheckState;
                notices.Checked = noticesEnabled = notify;
                refresh();
                status.Text = "설정을 적용했습니다.";
            }
            catch (Exception error) { MessageBox.Show(this, error.Message, Text, MessageBoxButtons.OK, MessageBoxIcon.Warning); }
        };
        windows.Click += delegate {
            try { OpenDefaults(appState == CheckState.Checked); }
            catch (Exception) { MessageBox.Show(this, "Windows 설정에서 앱 > 기본 앱을 여세요.", Text); }
        };
    }

    static void OpenDefaults(bool registered)
    {
        const string uri = "ms-settings:defaultapps";
        int build;
        if (registered && Int32.TryParse(Registry.GetValue(
            @"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber", null) as string,
            out build) && build >= 22000)
        {
            try
            {
                Process.Start(new ProcessStartInfo(uri + "?registeredAppUser=xllock") { UseShellExecute = true });
                return;
            }
            catch (System.ComponentModel.Win32Exception) { }
        }
        Process.Start(new ProcessStartInfo(uri) { UseShellExecute = true });
    }
}

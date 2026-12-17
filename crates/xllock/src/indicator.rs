//! A visible hint for Explorer. Only the series lock decides who may edit.

use std::fs::File;
use std::io::Write as _;

use crate::activity::create_temporary;
use crate::lock::HolderRecord;
use crate::series::SeriesRef;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Editor {
    Explorer,
    Cli,
}

impl Editor {
    // A caller's label can contain private details or path components. Only
    // recognized tool names go into a public filename. A CLI flag can never
    // identify its caller as a person editing through Explorer.
    fn label(self, holder: Option<&str>) -> &'static str {
        if matches!(self, Self::Explorer) {
            return "사용자";
        }
        let tool = holder.unwrap_or_default().trim().split(|c: char| !c.is_ascii_alphanumeric()).next();
        match tool {
            Some(name) if name.eq_ignore_ascii_case("codex") => "Codex",
            Some(name) if name.eq_ignore_ascii_case("claude") => "Claude",
            _ => "CLI",
        }
    }

    pub(crate) fn show(self, series: &SeriesRef, record: &HolderRecord) -> Option<File> {
        let label = self.label(record.label.as_deref());
        let (stem, _) = record.output.rsplit_once('.')?;
        // Equal stems with different workbook extensions have separate locks.
        let name = match series.extension() {
            "xlsx" => format!("{stem} [편집중 - {label}].txt"),
            ext => format!("{stem} [편집중 - {label}, {ext}].txt"),
        };
        // Never replace a pre-existing file. A collision, long name or ACL
        // can hide the indicator, but must not block an otherwise valid edit.
        let mut file = create_temporary(&series.dir().join(name)).ok()?;
        let hint = "xllock 편집 중입니다.\r\n통합 문서를 우클릭하고 ‘xllock 작업 현황’을 선택하세요.\r\n";
        file.write_all(hint.as_bytes()).ok()?;
        Some(file)
    }
}

#[cfg(test)]
mod tests {
    use super::Editor;

    #[test]
    fn only_tool_names_are_disclosed() {
        for (holder, label) in [
            ("Codex-Terminal", "Codex"),
            (" claude Code", "Claude"),
            ("CLAUDE-1", "Claude"),
            ("other\\..\\name", "CLI"),
            ("Explorer", "CLI"),
            ("codexlike", "CLI"),
        ] {
            assert_eq!(Editor::Cli.label(Some(holder)), label);
        }
        assert_eq!(Editor::Cli.label(None), "CLI");
        assert_eq!(Editor::Explorer.label(None), "사용자");
    }
}

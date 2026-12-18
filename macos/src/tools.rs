//! Сравнение файлов (⇧⌘D), проверка по схеме (⇧⌘V), создание схемы.
//! Результаты — в списке снизу окна, щелчок переходит к узлу.

use crate::ui::{alert, open_panel, save_panel};
use crate::viewer::Viewer;
use jview_core::{diff, infer, tr, validate, Document, OpenOptions};
use objc2::MainThreadOnly;
use std::path::PathBuf;

/// Не больше стольких отличий / проблем в списке.
const MAX_ROWS: usize = 20_000;

type Rows = Vec<(String, String, u64)>;

impl Viewer {
    pub(crate) fn compare_with(&self) {
        let mtm = self.mtm();
        let Some(doc) = self.doc() else { return };
        let Some(other) = open_panel(mtm, &tr!("З яким файлом порівняти?", "С каким файлом сравнить?", "Compare with which file?")) else { return };
        self.start_job(
            tr!("Порівняння…", "Сравнение…", "Comparing…"),
            move |progress| -> Result<Option<(Rows, String)>, String> {
                let right = Document::open(&other, &OpenOptions::default(), &mut |_, d, t| progress(&tr!("Відкриття…", "Открытие…", "Opening…"), d, t))
                    .map_err(|e| e.to_string())?;
                let r = diff::diff(&doc.view(), &right.view(), &diff::DiffOptions { max: MAX_ROWS }, &mut |d, t| {
                    progress(&tr!("Порівняння…", "Сравнение…", "Comparing…"), d, t)
                });
                let Ok(res) = r else { return Ok(None) };
                let summary = diff::summary(&res);
                let rows = res
                    .diffs
                    .iter()
                    .map(|d| {
                        let text = match d.kind {
                            diff::DiffKind::Added => d.right_text.clone(),
                            diff::DiffKind::Removed => d.left_text.clone(),
                            diff::DiffKind::Changed => format!("{}  →  {}", d.left_text, d.right_text),
                        };
                        (format!("{} {}", diff::sign(d.kind), d.path), text.replace(['\t', '\n', '\r'], " "), d.left)
                    })
                    .collect();
                Ok(Some((rows, summary)))
            },
            |v, r| match r {
                Ok(Some((rows, summary))) => {
                    let n = rows.len();
                    v.show_results(&tr!("Відмінність", "Отличие", "Difference"), &tr!("Було → стало", "Было → стало", "Was → now"), rows, Vec::new());
                    v.set_status(&summary);
                    if n == 0 {
                        alert(v.mtm(), &tr!("Порівняння", "Сравнение", "Comparison"), &summary, false);
                    }
                }
                Ok(None) => {}
                Err(e) => alert(v.mtm(), &tr!("Не вдалося відкрити файл", "Не удалось открыть файл", "Cannot open the file"), &e, true),
            },
        );
    }

    pub(crate) fn validate_schema(&self) {
        let mtm = self.mtm();
        let Some(doc) = self.doc() else { return };
        let Some(path) = open_panel(
            mtm,
            &tr!(
                "Файл схеми: JSON Schema (.json) або XSD (.xsd)",
                "Файл схемы: JSON Schema (.json) или XSD (.xsd)",
                "Schema file: JSON Schema (.json) or XSD (.xsd)"
            ),
        ) else {
            return;
        };
        let schema = match validate::Schema::load(&path) {
            Ok(s) => s,
            Err(e) => {
                alert(mtm, &tr!("Не вдалося прочитати схему", "Не удалось прочитать схему", "Cannot read the schema"), &e, true);
                return;
            }
        };
        self.start_job(
            tr!("Перевірка за схемою…", "Проверка по схеме…", "Validating…"),
            move |progress| {
                validate::validate(&doc.view(), &schema, MAX_ROWS, &mut |d, t| progress("", d, t)).ok().map(|rep| {
                    let summary = validate::summary(&rep);
                    let rows: Rows = rep.problems.into_iter().map(|p| (p.path, p.message.replace(['\t', '\n', '\r'], " "), p.offset)).collect();
                    (rows, summary)
                })
            },
            |v, r| {
                if let Some((rows, summary)) = r {
                    let n = rows.len();
                    v.show_results(&tr!("Шлях", "Путь", "Path"), &tr!("Проблема", "Проблема", "Problem"), rows, Vec::new());
                    v.set_status(&summary);
                    if n == 0 {
                        alert(v.mtm(), &tr!("Перевірка за схемою", "Проверка по схеме", "Schema validation"), &summary, false);
                    }
                }
            },
        );
    }

    pub(crate) fn make_schema(&self) {
        let mtm = self.mtm();
        let Some(doc) = self.doc() else { return };
        let src = doc.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "data.json".into());
        let name = infer::suggested_name(&src, doc.index.xml);
        let Some(dest) = save_panel(mtm, &name) else { return };
        let title = doc.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        self.start_job(
            tr!("Створення схеми…", "Создание схемы…", "Building the schema…"),
            move |progress| -> Result<Option<PathBuf>, String> {
                match infer::infer(&doc.view(), &title, &mut |d, t| progress("", d, t)) {
                    Ok(text) => std::fs::write(&dest, text).map(|_| Some(dest)).map_err(|e| e.to_string()),
                    Err(_) => Ok(None),
                }
            },
            |v, r| match r {
                Ok(Some(dest)) => {
                    let d = dest.display();
                    v.set_status(&tr!("Схему збережено: {d}", "Схема сохранена: {d}", "Schema saved: {d}"));
                }
                Ok(None) => {}
                Err(e) => alert(v.mtm(), &tr!("Не вдалося зберегти схему", "Не удалось сохранить схему", "Cannot save the schema"), &e, true),
            },
        );
    }
}

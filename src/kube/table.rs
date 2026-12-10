use std::collections::BTreeMap;

use anyhow::Result;
use ratatui::style::Style;
use regex::Regex;

use crate::kube::{
    apis::v1_table::{Table, TableRow},
    KubeClient,
    KubeClientRequest as _,
};

#[derive(Debug, Default)]
pub struct KubeTableRow {
    pub namespace: String,
    pub name: String,
    pub metadata: Option<BTreeMap<String, String>>,
    pub row: Vec<String>,
}

#[derive(Debug, Default)]
pub struct KubeTable {
    pub header: Vec<String>,
    pub rows: Vec<KubeTableRow>,
}

#[allow(dead_code)]
impl KubeTable {
    pub fn header(&self) -> &Vec<String> {
        &self.header
    }

    pub fn rows(&self) -> &Vec<KubeTableRow> {
        &self.rows
    }

    pub fn push_row(&mut self, row: impl Into<KubeTableRow>) {
        let row = row.into();

        debug_assert!(
            self.header.len() == row.row.len(),
            "Mismatch header({}) != row({})",
            self.header.len(),
            row.row.len()
        );

        self.rows.push(row);
    }

    pub fn update_rows(&mut self, rows: Vec<KubeTableRow>) {
        if !rows.is_empty() {
            for row in rows.iter() {
                debug_assert!(
                    self.header.len() == row.row.len(),
                    "Mismatch header({}) != row({})",
                    self.header.len(),
                    row.row.len()
                );
            }
        }

        self.rows = rows;
    }
}

#[allow(dead_code)]
pub fn insert_namespace_index(index: usize, len: usize) -> Option<usize> {
    if len != 1 {
        Some(index)
    } else {
        None
    }
}

pub fn insert_ns(namespaces: &[String]) -> bool {
    namespaces.len() != 1
}

/// Target attribute of a row highlight rule.
///
/// Values are resolved from the raw table response, independently of which
/// columns are displayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HighlightTarget {
    /// A server-side table column, referenced by its name in the table
    /// response (e.g. `"Status"`). The value is read from `row.cells`
    /// regardless of the displayed column set.
    Column(String),
    /// A metadata label key. The value is read from the object metadata
    /// embedded in the table response.
    Label(String),
}

/// A row coloring rule: rows whose target value matches `regex` are rendered
/// with `style`.
#[derive(Debug, Clone)]
pub struct HighlightRule {
    pub target: HighlightTarget,
    pub regex: Regex,
    pub style: Style,
}

/// Extract a label value from the object metadata embedded in a table row.
pub fn row_label_value<'a>(row: &'a TableRow, key: &str) -> Option<&'a str> {
    row.object
        .as_ref()?
        .0
        .get("metadata")?
        .get("labels")?
        .get(key)?
        .as_str()
}

/// Extend a fetch column list with the builtin columns referenced by
/// highlight rules, returning per-rule positions in the extended list.
///
/// Highlight targets are matched against the raw table response, so columns
/// that rules reference must be resolved even when they are not displayed.
/// `Column` targets already present in the list reuse their position;
/// missing ones are appended. `Label` targets do not need a column (their
/// value comes from object metadata) and yield `None`.
///
/// Rule targets are validated against the builtin column enums at config
/// load time, so every `Column` target names a column the server is expected
/// to return.
pub fn extend_columns_with_highlight_targets<'a>(
    columns: &mut Vec<&'a str>,
    rules: &'a [HighlightRule],
) -> Vec<Option<usize>> {
    rules
        .iter()
        .map(|rule| {
            match &rule.target {
                HighlightTarget::Column(name) => {
                    let pos = match columns.iter().position(|c| *c == name) {
                        Some(pos) => pos,
                        None => {
                            columns.push(name);
                            columns.len() - 1
                        }
                    };
                    Some(pos)
                }
                HighlightTarget::Label(_) => None,
            }
        })
        .collect()
}

/// Style of the first highlight rule matching the row, if any.
///
/// `column_positions` are the per-rule positions in the fetch column list as
/// returned by [`extend_columns_with_highlight_targets`], and `indexes` maps
/// those positions into `row.cells` (see [`Table::find_indexes`]).
pub fn matched_highlight_style(
    rules: &[HighlightRule],
    column_positions: &[Option<usize>],
    indexes: &[usize],
    row: &TableRow,
) -> Option<Style> {
    rules.iter().zip(column_positions).find_map(|(rule, pos)| {
        let value = match &rule.target {
            HighlightTarget::Column(_) => pos.map(|p| row.cells[indexes[p]].to_string()),
            HighlightTarget::Label(key) => row_label_value(row, key).map(str::to_string),
        };

        value.filter(|v| rule.regex.is_match(v)).map(|_| rule.style)
    })
}

pub async fn get_resource_per_namespace<F>(
    client: &KubeClient,
    path: String,
    target_values: &[&str],
    create_cells: F,
) -> Result<Vec<KubeTableRow>>
where
    F: Fn(&TableRow, &[usize]) -> KubeTableRow,
{
    let table: Table = client.request_table(&path).await?;

    let indexes = table.find_indexes(target_values)?;

    Ok(table
        .rows
        .iter()
        .map(|row| (create_cells)(row, &indexes))
        .collect())
}

#[cfg(test)]
mod highlight_tests {
    use super::*;
    use crate::kube::apis::v1_table::Value;
    use k8s_openapi::apimachinery::pkg::runtime::RawExtension;
    use ratatui::style::Color;
    use serde_json::Value as JsonValue;

    fn make_row(cells: &[&str]) -> TableRow {
        TableRow {
            cells: cells
                .iter()
                .map(|c| Value(JsonValue::String(c.to_string())))
                .collect(),
            ..Default::default()
        }
    }

    fn make_row_with_labels(cells: &[&str], labels: &[(&str, &str)]) -> TableRow {
        let labels_json: serde_json::Map<String, JsonValue> = labels
            .iter()
            .map(|(k, v)| (k.to_string(), JsonValue::String(v.to_string())))
            .collect();
        let object = serde_json::json!({ "metadata": { "labels": labels_json } });
        TableRow {
            object: Some(RawExtension(object)),
            ..make_row(cells)
        }
    }

    fn column_rule(column: &str, pattern: &str, color: Color) -> HighlightRule {
        HighlightRule {
            target: HighlightTarget::Column(column.to_string()),
            regex: Regex::new(pattern).unwrap(),
            style: Style::default().fg(color),
        }
    }

    fn label_rule(key: &str, pattern: &str, color: Color) -> HighlightRule {
        HighlightRule {
            target: HighlightTarget::Label(key.to_string()),
            regex: Regex::new(pattern).unwrap(),
            style: Style::default().fg(color),
        }
    }

    mod extend_columns_with_highlight_targets {
        use super::*;

        #[test]
        fn 表示列にない列が末尾に追加される() {
            let rules = vec![column_rule("Status", "x", Color::Red)];
            let mut columns = vec!["Name"];

            let positions = extend_columns_with_highlight_targets(&mut columns, &rules);

            assert_eq!(columns, vec!["Name", "Status"]);
            assert_eq!(positions, vec![Some(1)]);
        }

        #[test]
        fn 表示列に既にある列はその位置を再利用する() {
            let rules = vec![column_rule("Status", "x", Color::Red)];
            let mut columns = vec!["Name", "Status"];

            let positions = extend_columns_with_highlight_targets(&mut columns, &rules);

            assert_eq!(columns, vec!["Name", "Status"]);
            assert_eq!(positions, vec![Some(1)]);
        }

        #[test]
        fn 複数ルールで同じ列を重複追加しない() {
            let rules = vec![
                column_rule("Status", "x", Color::Red),
                column_rule("Status", "y", Color::Blue),
            ];
            let mut columns = vec!["Name"];

            let positions = extend_columns_with_highlight_targets(&mut columns, &rules);

            assert_eq!(columns, vec!["Name", "Status"]);
            assert_eq!(positions, vec![Some(1), Some(1)]);
        }

        #[test]
        fn ラベルターゲットは列を追加しない() {
            let rules = vec![label_rule("app", "x", Color::Red)];
            let mut columns = vec!["Name"];

            let positions = extend_columns_with_highlight_targets(&mut columns, &rules);

            assert_eq!(columns, vec!["Name"]);
            assert_eq!(positions, vec![None]);
        }
    }

    mod matched_highlight_style {
        use super::*;

        #[test]
        fn 表示列に含まれなくてもサーバ応答の列値でマッチする() {
            // Regression test for the display-dependence bug: the rule must
            // match on raw response data even when Status is not displayed.
            let rules = vec![column_rule("Status", "Err", Color::Red)];
            let mut columns = vec!["Name"];
            let positions = extend_columns_with_highlight_targets(&mut columns, &rules);

            // Server response: Name=cell[0], Status=cell[1]
            let row = make_row(&["web", "ErrImagePull"]);
            let indexes = [0, 1];

            let style = matched_highlight_style(&rules, &positions, &indexes, &row);

            assert_eq!(style, Some(Style::default().fg(Color::Red)));
        }

        #[test]
        fn マッチしなければnone() {
            let rules = vec![column_rule("Status", "Err", Color::Red)];
            let positions = vec![Some(0)];
            let row = make_row(&["Running"]);
            let indexes = [0];

            assert_eq!(
                matched_highlight_style(&rules, &positions, &indexes, &row),
                None
            );
        }

        #[test]
        fn ラベルの値でマッチする() {
            let rules = vec![label_rule(
                "app.kubernetes.io/version",
                "^v0\\.",
                Color::Yellow,
            )];
            let positions = vec![None];
            let row = make_row_with_labels(&["web"], &[("app.kubernetes.io/version", "v0.9.1")]);
            let indexes: [usize; 1] = [0];

            let style = matched_highlight_style(&rules, &positions, &indexes, &row);

            assert_eq!(style, Some(Style::default().fg(Color::Yellow)));
        }

        #[test]
        fn ラベルが存在しなければマッチしない() {
            let rules = vec![label_rule("missing", "x", Color::Yellow)];
            let positions = vec![None];
            let row = make_row_with_labels(&["web"], &[("app", "x")]);
            let indexes: [usize; 1] = [0];

            assert_eq!(
                matched_highlight_style(&rules, &positions, &indexes, &row),
                None
            );
        }

        #[test]
        fn 先にマッチしたルールが優先される() {
            let rules = vec![
                column_rule("Status", "Err", Color::Red),
                column_rule("Status", "o", Color::Blue),
            ];
            let positions = vec![Some(0), Some(0)];
            let row = make_row(&["Error"]);
            let indexes = [0];

            let style = matched_highlight_style(&rules, &positions, &indexes, &row);

            assert_eq!(style, Some(Style::default().fg(Color::Red)));
        }
    }
}

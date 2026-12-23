//! 変換中の文字（IME の前編集）の並べ方。
//!
//! 変換中の文字は確定するまで PTY へ送らないので、端末のグリッドには無い。カーソルの位置から、端末と
//! 同じ数え方（全角 = 2 セル・幅 0 の文字は前の文字に重ねる）で並べ、右端で折り返す。下へはみ出す分は
//! 全体を上へずらす（プロンプトは画面の下端にあることが多く、そのままでは打っている文字が外へ出る）。
//!
//! 描く位置（`element`）と OS へ答える位置（候補の窓や予測を出す所・`bounds_for_range`）は、どちらも
//! ここで決める。
//!
//! Claude CLI は画面を描くたびに、本物のカーソルを入力欄のキャレットへ置いてから見せる
//! （`CSI 28;12H` `CSI ?25h`・2026-12-23 に pty で録って確認）。カーソルの位置に描けば入力欄に重なる。

use std::ops::Range;

use unicode_width::UnicodeWidthChar as _;

/// 変換中の 1 文字（幅 0 の文字は前の文字に付ける）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreeditCell {
    /// 表示の行（画面の先頭 = 0）と列。
    pub(crate) row: i32,
    pub(crate) column: usize,
    /// 使うセルの数（1 か 2）。
    pub(crate) width: usize,
    pub(crate) text: String,
    /// 変換中の文字列の中の位置（UTF-16）。
    utf16: Range<usize>,
}

/// 同じ行に続くセルの帯（面と下線を描く単位）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreeditSpan {
    pub(crate) row: i32,
    pub(crate) column: usize,
    pub(crate) width: usize,
}

impl PreeditSpan {
    pub(crate) fn contains(&self, row: i32, column: usize) -> bool {
        self.row == row && (self.column..self.column + self.width).contains(&column)
    }
}

/// 変換中の文字列の配置。画面に見えている行の分だけを持つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preedit {
    cells: Vec<PreeditCell>,
    /// 最後の文字の次の位置（行・列）。
    end: (i32, usize),
    /// IME が選んでいる文節。空なら変換中のカーソルの位置（どちらも UTF-16）。
    selection: Range<usize>,
    /// 画面の最後の行。
    last_row: i32,
}

impl Preedit {
    /// `cursor` = カーソルのセル（表示の行・列）から `text` を並べる。
    pub(crate) fn layout(
        text: &str,
        selection: Range<usize>,
        cursor: (i32, usize),
        lines: usize,
        columns: usize,
    ) -> Self {
        let last_row = lines.max(1) as i32 - 1;
        let columns = columns.max(2);
        let (cursor_row, cursor_column) = cursor;
        let mut cells: Vec<PreeditCell> = Vec::new();
        let mut row = cursor_row;
        let mut column = cursor_column.min(columns - 1);
        let mut offset = 0;
        for character in text.chars() {
            let start = offset;
            offset += character.len_utf16();
            // 制御文字（幅なし）は端末も描かない。
            let Some(width) = character.width() else {
                continue;
            };
            if width == 0 {
                if let Some(previous) = cells.last_mut() {
                    previous.text.push(character);
                    previous.utf16.end = offset;
                }
                continue;
            }
            if column + width > columns {
                row += 1;
                column = 0;
            }
            cells.push(PreeditCell {
                row,
                column,
                width,
                text: character.to_string(),
                utf16: start..offset,
            });
            column += width;
        }
        // 行がちょうど埋まったら、次の文字は次の行の頭に入る。
        if column >= columns {
            row += 1;
            column = 0;
        }
        // カーソルが画面の外（スクロールバックを見ている間）なら動かさない＝カーソルと同じく見えない。
        let overflow = row - last_row;
        if overflow > 0 && cursor_row <= last_row {
            for cell in &mut cells {
                cell.row -= overflow;
            }
            row -= overflow;
        }
        cells.retain(|cell| (0..=last_row).contains(&cell.row));
        Self {
            cells,
            end: (row, column),
            selection,
            last_row,
        }
    }

    pub(crate) fn cells(&self) -> &[PreeditCell] {
        &self.cells
    }

    /// 変換中の文字全体を、行ごとの帯にする。
    pub(crate) fn spans(&self) -> Vec<PreeditSpan> {
        spans_of(self.cells.iter())
    }

    /// IME が選んでいる文節を、行ごとの帯にする（選んでいなければ空）。
    pub(crate) fn clause_spans(&self) -> Vec<PreeditSpan> {
        spans_of(self.cells_in(&self.selection))
    }

    /// 変換中のカーソルの位置（行・列）。文節を選んでいる間は無い（文節の下線を太くして示す）。
    pub(crate) fn caret(&self) -> Option<(i32, usize)> {
        if !self.selection.is_empty() {
            return None;
        }
        let (row, column) = self.position(self.selection.start);
        (0..=self.last_row).contains(&row).then_some((row, column))
    }

    /// `range`（UTF-16）の文字がある所。行をまたぐ時は最初の行の分、空の範囲は幅 0（文字の間）。
    pub(crate) fn span(&self, range: Range<usize>) -> PreeditSpan {
        let (row, column) = self.position(range.start);
        let width = self
            .cells_in(&range)
            .filter(|cell| cell.row == row)
            .map(|cell| cell.width)
            .sum();
        PreeditSpan { row, column, width }
    }

    /// UTF-16 の位置にある文字の頭（行・列）。最後の文字より後ろは、その次の位置。
    fn position(&self, offset: usize) -> (i32, usize) {
        self.cells
            .iter()
            .find(|cell| offset < cell.utf16.end)
            .map_or(self.end, |cell| (cell.row, cell.column))
    }

    fn cells_in<'a>(&'a self, range: &Range<usize>) -> impl Iterator<Item = &'a PreeditCell> {
        let range = range.clone();
        self.cells.iter().filter(move |cell| {
            !range.is_empty() && cell.utf16.start < range.end && range.start < cell.utf16.end
        })
    }
}

fn spans_of<'a>(cells: impl Iterator<Item = &'a PreeditCell>) -> Vec<PreeditSpan> {
    let mut spans: Vec<PreeditSpan> = Vec::new();
    for cell in cells {
        match spans.last_mut() {
            Some(span) if span.row == cell.row => {
                span.width = cell.column + cell.width - span.column;
            }
            _ => spans.push(PreeditSpan {
                row: cell.row,
                column: cell.column,
                width: cell.width,
            }),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(text: &str, cursor: (i32, usize), lines: usize, columns: usize) -> Preedit {
        let length = text.encode_utf16().count();
        Preedit::layout(text, length..length, cursor, lines, columns)
    }

    fn placed(preedit: &Preedit) -> Vec<(i32, usize, &str)> {
        preedit
            .cells()
            .iter()
            .map(|cell| (cell.row, cell.column, cell.text.as_str()))
            .collect()
    }

    fn span(row: i32, column: usize, width: usize) -> PreeditSpan {
        PreeditSpan { row, column, width }
    }

    #[test]
    fn full_width_characters_take_two_cells() {
        let preedit = layout("にほn", (5, 2), 10, 40);
        assert_eq!(placed(&preedit), [(5, 2, "に"), (5, 4, "ほ"), (5, 6, "n")]);
        assert_eq!(preedit.spans(), [span(5, 2, 5)]);
        assert_eq!(preedit.caret(), Some((5, 7)));
        assert!(preedit.spans()[0].contains(5, 6));
        assert!(!preedit.spans()[0].contains(5, 7));
    }

    #[test]
    fn long_text_wraps_at_the_right_edge() {
        // 残り 1 セルに全角は入らないので、次の行の頭へ送る。
        let preedit = layout("あいう", (0, 5), 10, 8);
        assert_eq!(placed(&preedit), [(0, 5, "あ"), (1, 0, "い"), (1, 2, "う")]);
        assert_eq!(preedit.spans(), [span(0, 5, 2), span(1, 0, 4)]);
        // 行がちょうど埋まったら、カーソルは次の行の頭。
        assert_eq!(layout("あい", (0, 4), 10, 8).caret(), Some((1, 0)));
    }

    #[test]
    fn text_past_the_bottom_moves_up() {
        let preedit = layout("あいう", (3, 6), 4, 8);
        assert_eq!(placed(&preedit), [(2, 6, "あ"), (3, 0, "い"), (3, 2, "う")]);
        assert_eq!(preedit.caret(), Some((3, 4)));
        // 画面より長ければ、終わり（打っている所）を残す。
        let preedit = layout("あいうえおか", (1, 0), 2, 4);
        assert_eq!(
            placed(&preedit),
            [(0, 0, "お"), (0, 2, "か")],
            "埋まった行の次の行にカーソルが来る"
        );
        assert_eq!(preedit.caret(), Some((1, 0)));
    }

    #[test]
    fn nothing_is_drawn_while_the_cursor_is_scrolled_out() {
        let preedit = layout("あ", (12, 0), 10, 8);
        assert!(preedit.cells().is_empty());
        assert!(preedit.spans().is_empty());
        assert_eq!(preedit.caret(), None);
    }

    #[test]
    fn positions_follow_utf16_offsets() {
        // 🐱 は UTF-16 で 2 つ。間を聞かれたら文字の頭を答える。
        let preedit = layout("猫🐱a", (0, 0), 10, 40);
        assert_eq!(preedit.span(0..1), span(0, 0, 2));
        assert_eq!(preedit.span(1..1), span(0, 2, 0));
        assert_eq!(preedit.span(2..2), span(0, 2, 0));
        assert_eq!(preedit.span(1..4), span(0, 2, 3));
        assert_eq!(preedit.span(4..4), span(0, 5, 0));
        assert_eq!(preedit.span(99..99), span(0, 5, 0));
        // 行をまたぐ範囲は、最初の行の分だけ。
        assert_eq!(layout("あいう", (0, 5), 10, 8).span(0..3), span(0, 5, 2));
    }

    #[test]
    fn combining_marks_stay_on_their_character() {
        // 「か」+ 結合の濁点。制御文字は端末と同じく置かない。
        let preedit = layout("か\u{3099}\u{7}き", (0, 0), 10, 40);
        assert_eq!(placed(&preedit), [(0, 0, "か\u{3099}"), (0, 2, "き")]);
        assert_eq!(preedit.span(3..4), span(0, 2, 2));
    }

    #[test]
    fn the_selected_clause_replaces_the_caret() {
        let preedit = Preedit::layout("今日は天気が", 3..5, (0, 0), 10, 40);
        assert_eq!(preedit.clause_spans(), [span(0, 6, 4)]);
        assert_eq!(preedit.caret(), None);
        let preedit = Preedit::layout("今日は", 1..1, (0, 0), 10, 40);
        assert!(preedit.clause_spans().is_empty());
        assert_eq!(preedit.caret(), Some((0, 2)));
    }
}

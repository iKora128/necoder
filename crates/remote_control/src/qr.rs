//! ペアリングの QR（旧ホストの npm `qrcode` の代わり）。
//!
//! - 誤り訂正は M（npm `qrcode` の既定・`pair-json` も `pair` も同じ）
//! - `pair-json` は設定画面へ「1 辺のモジュール数」と「行優先の 0/1 の列」を渡す（`settings::remote` が描く）
//! - `pair` は端末へ半角ブロックで描く（npm `qrcode` の `terminal` + `small` と同じ描き方・同じ色の指定）

use anyhow::{anyhow, Result};
use qrcode::{Color, EcLevel, QrCode};

/// QR のモジュール（行優先・`true` が暗）。
pub(crate) struct Matrix {
    pub(crate) size: usize,
    pub(crate) modules: Vec<bool>,
}

impl Matrix {
    /// `text` を誤り訂正 M で符号化する。
    pub(crate) fn encode(text: &str) -> Result<Matrix> {
        let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
            .map_err(|error| anyhow!("qr: {error:?}"))?;
        Ok(Matrix {
            size: code.width(),
            modules: code
                .to_colors()
                .into_iter()
                .map(|color| color == Color::Dark)
                .collect(),
        })
    }

    /// 設定画面へ渡す `0` / `1` の列（npm `qrcode` の `modules.data` と同じ並び）。
    pub(crate) fn bits(&self) -> String {
        self.modules
            .iter()
            .map(|dark| if *dark { '1' } else { '0' })
            .collect()
    }

    /// 端末用の文字列（上下 2 モジュールを 1 文字に詰め、周りに 1 モジュールの白枠を付ける）。
    /// npm `qrcode` の `lib/renderer/terminal/terminal-small.js` と同じ出力。
    pub(crate) fn terminal(&self) -> String {
        const BACKGROUND_WHITE: &str = "\x1b[47m";
        const FOREGROUND_WHITE: &str = "\x1b[37m";
        const FOREGROUND_BLACK: &str = "\x1b[30m";
        const RESET: &str = "\x1b[0m";
        let line_setup = format!("{BACKGROUND_WHITE}{FOREGROUND_BLACK}");
        let size = self.size as i64;
        // 0 = 透明（枠の外）・1 = 白・2 = 黒。
        let pixel = |x: i64, y: i64| -> u8 {
            if x > size || y > size || x < -1 || y < -1 {
                0
            } else if x >= size || y >= size || x < 0 || y < 0 {
                1
            } else if self.modules[(y * size + x) as usize] {
                2
            } else {
                1
            }
        };
        let cell = |top: u8, bottom: u8| -> String {
            match (top, bottom) {
                (0, 0) => format!("{RESET} {line_setup}"),
                (0, 1) => format!("{RESET}{FOREGROUND_WHITE}▄{line_setup}"),
                (0, _) => format!("{RESET}{FOREGROUND_BLACK}▄{line_setup}"),
                (1, 0) => format!("{RESET}{FOREGROUND_WHITE}▀{line_setup}"),
                (1, 1) => " ".to_owned(),
                (1, _) => "▄".to_owned(),
                (_, 0) => format!("{RESET}{FOREGROUND_BLACK}▀{line_setup}"),
                (_, 1) => "▀".to_owned(),
                _ => "█".to_owned(),
            }
        };
        let mut output = line_setup.clone();
        let mut y = -1;
        while y < size + 1 {
            for x in -1..size {
                output.push_str(&cell(pixel(x, y), pixel(x, y + 1)));
            }
            output.push_str(&cell(pixel(size, y), pixel(size, y + 1)));
            output.push_str(RESET);
            output.push('\n');
            output.push_str(&line_setup);
            y += 2;
        }
        output.push_str(RESET);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// 作った QR を読み取ると、元の URL に戻る（実際のペアリング URL と同じ長さ・文字種）。
    #[test]
    fn pairing_urls_decode_back() {
        let url = format!(
            "https://control.necoder.com/#room={}&token={}&secret={}&expires=1765000300000",
            "aB3-_".repeat(8) + "aB3",
            "Zz9_-".repeat(8) + "Zz9",
            "Q0-_q".repeat(8) + "Q0-"
        );
        let matrix = Matrix::encode(&url).expect("encode");
        assert!((21..=177).contains(&matrix.size));
        assert_eq!(matrix.bits().len(), matrix.size * matrix.size);
        let grid =
            rqrr::SimpleGrid::from_func(matrix.size, |x, y| matrix.modules[y * matrix.size + x]);
        let (_meta, decoded) = rqrr::Grid::new(grid).decode().expect("decode");
        assert_eq!(decoded, url);
    }

    /// 端末の描き方は npm `qrcode`（terminal・small）と同じ文字列になる。
    #[test]
    fn terminal_rendering_matches_npm_qrcode() {
        let vectors: Value =
            serde_json::from_str(include_str!("../testdata/vectors.json")).expect("vectors.json");
        let case = &vectors["qr_terminal"];
        let size = case["size"].as_u64().expect("size") as usize;
        let modules: Vec<bool> = case["modules"]
            .as_str()
            .expect("modules")
            .bytes()
            .map(|byte| byte == b'1')
            .collect();
        let matrix = Matrix { size, modules };
        assert_eq!(
            matrix.terminal(),
            case["terminal"].as_str().expect("terminal")
        );
    }
}

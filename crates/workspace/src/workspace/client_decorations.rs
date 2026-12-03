//! Linux の窓の縁（client-side decorations）。
//!
//! necoder は自前の titlebar（UI-SPEC §3）を描く。mac は `appears_transparent` で OS の titlebar が
//! 消えるが、Linux（X11 / Wayland）の gpui は既定で **サーバー側の飾り**（GNOME などの titlebar）を
//! 付けるので、何もしないと titlebar が 2 段になり、閉じる/最小化も 2 組出る（2026-12-02 Ubuntu 実機で確認）。
//!
//! そこで Linux だけ `WindowDecorations::Client` を頼み、OS の飾りを外す。引き換えに失う
//! 「縁を掴んで大きさを変える」をここで持つ:
//!
//! - 窓の外周に透明な帯（[`RESIZE_GUTTER`]）を残し、`set_client_inset` で OS に「ここは窓の中身ではない」
//!   と伝える（X11 は `_GTK_FRAME_EXTENTS`＝スナップ・最大化の寸法が帯を除いた中身で合う）。
//! - 帯の上で押されたら `start_window_resize(辺)` で OS に大きさ変更を任せる（ドラッグ追従は OS 側）。
//! - 最大化・画面端へのタイル・全画面では、その辺の帯を消す（端に隙間を作らない）。
//!
//! 合成マネージャの無い X11 では gpui がサーバー側の飾りに戻すので、その時は何もしない
//! （`window_decorations()` が `Server` を返す）。mac / Windows では呼ばれても `Server` が返る。
//!
//! 実装は gpui の公開 API だけで組んだ独立実装（Zed の workspace crate のコードは参照・複製していない）。

use gpui::{
    div, prelude::*, px, AnyElement, CursorStyle, Decorations, MouseButton, ResizeEdge, Tiling,
    Window, WindowBackgroundAppearance, WindowDecorations,
};

/// 窓の外周に残す透明な掴み帯の幅（論理 px）。GNOME の GTK4 アプリの見えない縁と同程度。
pub(crate) const RESIZE_GUTTER: f32 = 6.0;
/// 角は辺より広く取る（斜めの大きさ変更を掴みやすく）。
const CORNER_GRIP: f32 = 12.0;
/// 窓の角丸（UI-SPEC §1.4）。root と同じ値。
pub(crate) const WINDOW_RADIUS: f32 = 10.0;

/// 窓を開くときの `WindowOptions::window_decorations`。**Linux だけ Client**（他 OS では gpui が読まない）。
pub const WINDOW_DECORATIONS: Option<WindowDecorations> = if cfg!(target_os = "linux") {
    Some(WindowDecorations::Client)
} else {
    None
};

/// 窓を開くときの `WindowOptions::window_background`。Linux は角丸の外と掴み帯を透かすため透明。
/// mac / Windows は従来どおり既定（不透明）＝挙動を変えない。
pub const WINDOW_BACKGROUND: WindowBackgroundAppearance = if cfg!(target_os = "linux") {
    WindowBackgroundAppearance::Transparent
} else {
    WindowBackgroundAppearance::Opaque
};

/// Linux で窓が名乗る ID（Wayland の app_id / X11 の WM_CLASS）。GNOME などはこれと同じ名前の
/// `.desktop` を引いてドックの名前とアイコンを決める（`necoder` crate の `desktop_entry.rs` が置く）。
/// `set_app_identity` / bundle-mac.sh の CFBundleIdentifier と同じ値。
pub const APP_ID: &str = "dev.necoder.editor";

/// 窓を開くときの `WindowOptions::app_id`（Wayland は作る時に渡す必要がある）。Linux 以外は `None`。
pub fn window_app_id() -> Option<String> {
    cfg!(target_os = "linux").then(|| APP_ID.to_string())
}

/// 開いた窓に ID を付ける。X11 は `WindowOptions::app_id` を読まないので、窓ができた後に
/// `set_app_id`（WM_CLASS）で付ける。Linux 以外では何もしない。
pub fn identify_window(window: &mut Window) {
    if cfg!(target_os = "linux") {
        window.set_app_id(APP_ID);
    }
}

/// 今の窓の飾りの状態。`None` = OS が飾る（mac / Windows / 合成マネージャの無い X11）。
pub(crate) fn client_tiling(window: &Window) -> Option<Tiling> {
    match window.window_decorations() {
        Decorations::Client { tiling } => Some(tiling),
        Decorations::Server => None,
    }
}

/// root の角丸。タイルされた辺に接する角は四角にする（画面端に隙間の三角を作らない）。
pub(crate) fn root_corner_radius(tiling: Option<Tiling>) -> f32 {
    match tiling {
        Some(tiling) if tiling.top || tiling.bottom || tiling.left || tiling.right => 0.0,
        _ => WINDOW_RADIUS,
    }
}

/// root を掴み帯で包む。`Server` のときは中身をそのまま返す。
pub(crate) fn wrap(content: impl IntoElement, window: &mut Window) -> AnyElement {
    let Some(tiling) = client_tiling(window) else {
        return content.into_any_element();
    };
    window.set_client_inset(px(RESIZE_GUTTER));
    let gutter = px(RESIZE_GUTTER);
    let corner = px(CORNER_GRIP);
    let edge = |id: &'static str, resize: ResizeEdge, cursor: CursorStyle| {
        div().id(id).absolute().cursor(cursor).on_mouse_down(
            MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(resize);
            },
        )
    };
    let mut frame = div()
        .size_full()
        .relative()
        .when(!tiling.top, |frame| frame.pt(gutter))
        .when(!tiling.bottom, |frame| frame.pb(gutter))
        .when(!tiling.left, |frame| frame.pl(gutter))
        .when(!tiling.right, |frame| frame.pr(gutter))
        .child(content);
    // 辺（帯の内側だけ。角は後で重ねるので両端を角の分だけ空ける）。
    if !tiling.top {
        frame = frame.child(
            edge("resize-top", ResizeEdge::Top, CursorStyle::ResizeUpDown)
                .top_0()
                .left(corner)
                .right(corner)
                .h(gutter),
        );
    }
    if !tiling.bottom {
        frame = frame.child(
            edge(
                "resize-bottom",
                ResizeEdge::Bottom,
                CursorStyle::ResizeUpDown,
            )
            .bottom_0()
            .left(corner)
            .right(corner)
            .h(gutter),
        );
    }
    if !tiling.left {
        frame = frame.child(
            edge(
                "resize-left",
                ResizeEdge::Left,
                CursorStyle::ResizeLeftRight,
            )
            .left_0()
            .top(corner)
            .bottom(corner)
            .w(gutter),
        );
    }
    if !tiling.right {
        frame = frame.child(
            edge(
                "resize-right",
                ResizeEdge::Right,
                CursorStyle::ResizeLeftRight,
            )
            .right_0()
            .top(corner)
            .bottom(corner)
            .w(gutter),
        );
    }
    // 角（両辺とも空いている時だけ）。L 字にせず正方形で取る — 帯の外の角は透明なので中身を覆わない
    // 範囲は帯の幅だけ。正方形の内側（中身に食い込む部分）は角丸で中身が描かれない場所に収まる。
    let corners = [
        (
            !tiling.top && !tiling.left,
            "resize-top-left",
            ResizeEdge::TopLeft,
            CursorStyle::ResizeUpLeftDownRight,
        ),
        (
            !tiling.top && !tiling.right,
            "resize-top-right",
            ResizeEdge::TopRight,
            CursorStyle::ResizeUpRightDownLeft,
        ),
        (
            !tiling.bottom && !tiling.left,
            "resize-bottom-left",
            ResizeEdge::BottomLeft,
            CursorStyle::ResizeUpRightDownLeft,
        ),
        (
            !tiling.bottom && !tiling.right,
            "resize-bottom-right",
            ResizeEdge::BottomRight,
            CursorStyle::ResizeUpLeftDownRight,
        ),
    ];
    for (open, id, resize, cursor) in corners {
        if !open {
            continue;
        }
        let grip = edge(id, resize, cursor).size(corner);
        let grip = match resize {
            ResizeEdge::TopLeft => grip.top_0().left_0(),
            ResizeEdge::TopRight => grip.top_0().right_0(),
            ResizeEdge::BottomLeft => grip.bottom_0().left_0(),
            _ => grip.bottom_0().right_0(),
        };
        frame = frame.child(grip);
    }
    frame.into_any_element()
}

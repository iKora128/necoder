//! いま電池で動いているか（`keep_awake.rs` が、待つだけの間も起こしておくかを決める時に聞く）。
//!
//! どの OS も子プロセスを起こさずに聞く（前景スレッドから呼ぶ。mac で 1 回 0.04 ms・実測 2026-12-25）。
//! 分からない時は「電源につないでいる」に倒す。電池の無い機械で、待っている間だけ黙って寝るのを避ける
//! （スマホ連携のホストの `remote_control::power` と同じ倒し方。あちらは GUI を持たない別プロセスなので、
//! `pmset` を起こして読む）。

/// 電池（か UPS）だけで動いているか。
#[cfg(target_os = "macos")]
pub(crate) fn on_battery() -> bool {
    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        /// 電池が空になるまでの秒数の見積もり（`IOKit/ps/IOPowerSources.h`・macOS 10.7 から）。
        fn IOPSGetTimeRemainingEstimate() -> f64;
    }
    // SAFETY: 引数は無く、数を 1 つ返すだけ（受け渡す物が無い）。
    is_battery_estimate(unsafe { IOPSGetTimeRemainingEstimate() })
}

/// 電池が空になるまでの見積もりから、電池で動いているかを読む。外の電源につないでいれば -2
/// （`kIOPSTimeRemainingUnlimited`）、電池だがまだ見積もれていなければ -1（`kIOPSTimeRemainingUnknown`）、
/// 見積もれていれば 0 以上の秒数が返る。
#[cfg(any(target_os = "macos", test))]
fn is_battery_estimate(seconds: f64) -> bool {
    seconds > -1.5
}

/// 電池だけで動いているか。
#[cfg(windows)]
pub(crate) fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: 渡すのは、呼び出しの間だけ使われる自分の変数。
    let answered = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    // ACLineStatus: 0 = 電池・1 = 電源につないでいる・255 = 分からない。
    answered && status.ACLineStatus == 0
}

/// 電池だけで動いているか。
#[cfg(target_os = "linux")]
pub(crate) fn on_battery() -> bool {
    drains_battery(std::path::Path::new("/sys/class/power_supply"))
}

/// Linux の電源の一覧（1 台 1 フォルダ・カーネルの sysfs-class-power）を読む。減っている電池があり、
/// つながっている外の電源が 1 つも無ければ、電池で動いている。
#[cfg(any(target_os = "linux", test))]
fn drains_battery(supplies: &std::path::Path) -> bool {
    // 項目は機種によって無いことがある（無い物は空として読む）。
    let read = |supply: &std::path::Path, item: &str| {
        std::fs::read_to_string(supply.join(item))
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    };
    let Ok(supplies) = std::fs::read_dir(supplies) else {
        return false;
    };
    let mut draining = false;
    for supply in supplies.flatten().map(|entry| entry.path()) {
        // マウスやヘッドホンの電池は、コンピュータを動かしていない。
        if read(&supply, "scope") == "Device" {
            continue;
        }
        if read(&supply, "type") == "Battery" {
            draining |= read(&supply, "status") == "Discharging";
        } else if matches!(read(&supply, "online").as_str(), "1" | "2") {
            return false;
        }
    }
    draining
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn on_battery() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mac_estimate_tells_battery_from_mains() {
        assert!(!is_battery_estimate(-2.0), "外の電源につないでいる");
        assert!(
            is_battery_estimate(-1.0),
            "抜いたばかりで、まだ見積もれない"
        );
        assert!(is_battery_estimate(5_400.0), "あと 1 時間半");
        assert!(is_battery_estimate(0.0));
    }

    /// Linux の電源の一覧を、フォルダに書いて読ませる。
    #[test]
    fn linux_runs_on_battery_only_when_nothing_is_plugged_in() {
        let folder =
            std::env::temp_dir().join(format!("necoder_power_source_{}", std::process::id()));
        let drains = |name: &str, supplies: &[(&str, &[(&str, &str)])]| {
            let class = folder.join(name);
            for (supply, items) in supplies {
                let supply = class.join(supply);
                std::fs::create_dir_all(&supply).expect("電源のフォルダを作れる");
                for (item, value) in *items {
                    // 実物と同じく、値の後ろに改行が付く。
                    std::fs::write(supply.join(item), format!("{value}\n")).expect("項目を書ける");
                }
            }
            drains_battery(&class)
        };
        let unplugged: (&str, &[(&str, &str)]) = ("AC", &[("type", "Mains"), ("online", "0")]);
        let plugged: (&str, &[(&str, &str)]) = ("AC", &[("type", "Mains"), ("online", "1")]);
        let draining: (&str, &[(&str, &str)]) =
            ("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        let charging: (&str, &[(&str, &str)]) =
            ("BAT0", &[("type", "Battery"), ("status", "Charging")]);
        let mouse: (&str, &[(&str, &str)]) = (
            "hidpp_battery_0",
            &[
                ("type", "Battery"),
                ("status", "Discharging"),
                ("scope", "Device"),
            ],
        );

        assert!(drains("unplugged", &[unplugged, draining]));
        assert!(!drains("charging", &[plugged, charging]));
        assert!(
            !drains("weak-charger", &[plugged, draining]),
            "つないでいるが、使う量に充電が追いつかない"
        );
        assert!(
            !drains(
                "usb-c",
                &[
                    ("ucsi", &[("type", "USB"), ("online", "2")]),
                    unplugged,
                    draining
                ]
            ),
            "USB-C で給電している"
        );
        assert!(!drains("desktop", &[mouse]), "電池はマウスの物だけ");
        assert!(
            !drains("empty", &[]),
            "一覧が無い（電池の無い機械・仮想マシン）"
        );
        std::fs::remove_dir_all(&folder).expect("テスト用のフォルダを消せる");
    }

    /// この機械で実際に聞ける（どちらの答えでもよい）。
    #[test]
    fn asking_this_computer_does_not_fail() {
        let _answer: bool = on_battery();
    }
}

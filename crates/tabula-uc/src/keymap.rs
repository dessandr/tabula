//! 리눅스 evdev 키코드 → USB HID 키보드 usage. libei가 evdev 코드로 주니까 그대로 바꿈.

// 자주 쓰는 evdev 코드 (linux/input-event-codes.h)
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_SPACE: u32 = 57;
pub const KEY_RIGHTSHIFT: u32 = 54;
pub const KEY_RIGHTCTRL: u32 = 97;
pub const KEY_RIGHTALT: u32 = 100;
pub const KEY_LEFT: u32 = 105;
pub const KEY_HANGEUL: u32 = 122;
pub const KEY_LEFTMETA: u32 = 125;
pub const KEY_RIGHTMETA: u32 = 126;

// HID 수정키 비트
pub const MOD_LCTRL: u8 = 0x01;
pub const MOD_LSHIFT: u8 = 0x02;
pub const MOD_LALT: u8 = 0x04;
pub const MOD_LMETA: u8 = 0x08;
pub const MOD_RCTRL: u8 = 0x10;
pub const MOD_RSHIFT: u8 = 0x20;
pub const MOD_RALT: u8 = 0x40;
pub const MOD_RMETA: u8 = 0x80;

pub const HID_SPACE: u8 = 0x2C;

/// 수정키면 그 비트.
pub fn modifier_bit(code: u32) -> Option<u8> {
    Some(match code {
        KEY_LEFTCTRL => MOD_LCTRL,
        KEY_LEFTSHIFT => MOD_LSHIFT,
        KEY_LEFTALT => MOD_LALT,
        KEY_LEFTMETA => MOD_LMETA,
        KEY_RIGHTCTRL => MOD_RCTRL,
        KEY_RIGHTSHIFT => MOD_RSHIFT,
        KEY_RIGHTALT => MOD_RALT,
        KEY_RIGHTMETA => MOD_RMETA,
        _ => return None,
    })
}

/// 일반 키의 HID usage. 모르는 키(전원 등 일부러 뺀 것 포함)는 `None`.
pub fn usage(code: u32) -> Option<u8> {
    let u = match code {
        1 => 0x29,                         // Esc
        2..=10 => 0x1E + (code - 2) as u8, // 1..9
        11 => 0x27,                        // 0
        12 => 0x2D,                        // -
        13 => 0x2E,                        // =
        14 => 0x2A,                        // Backspace
        15 => 0x2B,                        // Tab
        16 => 0x14,                        // Q
        17 => 0x1A,                        // W
        18 => 0x08,                        // E
        19 => 0x15,                        // R
        20 => 0x17,                        // T
        21 => 0x1C,                        // Y
        22 => 0x18,                        // U
        23 => 0x0C,                        // I
        24 => 0x12,                        // O
        25 => 0x13,                        // P
        26 => 0x2F,                        // [
        27 => 0x30,                        // ]
        28 => 0x28,                        // Enter
        30 => 0x04,                        // A
        31 => 0x16,                        // S
        32 => 0x07,                        // D
        33 => 0x09,                        // F
        34 => 0x0A,                        // G
        35 => 0x0B,                        // H
        36 => 0x0D,                        // J
        37 => 0x0E,                        // K
        38 => 0x0F,                        // L
        39 => 0x33,                        // ;
        40 => 0x34,                        // '
        41 => 0x35,                        // `
        43 => 0x31,                        // \
        44 => 0x1D,                        // Z
        45 => 0x1B,                        // X
        46 => 0x06,                        // C
        47 => 0x19,                        // V
        48 => 0x05,                        // B
        49 => 0x11,                        // N
        50 => 0x10,                        // M
        51 => 0x36,                        // ,
        52 => 0x37,                        // .
        53 => 0x38,                        // /
        55 => 0x55,                        // 키패드 *
        57 => HID_SPACE,
        58 => 0x39,                             // Caps Lock
        59..=68 => 0x3A + (code - 59) as u8,    // F1..F10
        69 => 0x53,                             // Num Lock
        70 => 0x47,                             // Scroll Lock
        71 => 0x5F,                             // 키패드 7
        72 => 0x60,                             // 키패드 8
        73 => 0x61,                             // 키패드 9
        74 => 0x56,                             // 키패드 -
        75 => 0x5C,                             // 키패드 4
        76 => 0x5D,                             // 키패드 5
        77 => 0x5E,                             // 키패드 6
        78 => 0x57,                             // 키패드 +
        79 => 0x59,                             // 키패드 1
        80 => 0x5A,                             // 키패드 2
        81 => 0x5B,                             // 키패드 3
        82 => 0x62,                             // 키패드 0
        83 => 0x63,                             // 키패드 .
        86 => 0x64,                             // 102번째 키 (\|)
        87 => 0x44,                             // F11
        88 => 0x45,                             // F12
        89 => 0x87,                             // Ro
        92 => 0x8A,                             // Henkan
        93 => 0x88,                             // Katakana/Hiragana
        94 => 0x8B,                             // Muhenkan
        95 => 0x8C,                             // 키패드 JP 쉼표
        96 => 0x58,                             // 키패드 Enter
        98 => 0x54,                             // 키패드 /
        99 => 0x46,                             // PrintScreen/SysRq
        102 => 0x4A,                            // Home
        103 => 0x52,                            // ↑
        104 => 0x4B,                            // Page Up
        KEY_LEFT => 0x50,                       // ←
        106 => 0x4F,                            // →
        107 => 0x4D,                            // End
        108 => 0x51,                            // ↓
        109 => 0x4E,                            // Page Down
        110 => 0x49,                            // Insert
        111 => 0x4C,                            // Delete
        113 => 0x7F,                            // 음소거
        114 => 0x81,                            // 볼륨 -
        115 => 0x80,                            // 볼륨 +
        117 => 0x67,                            // 키패드 =
        119 => 0x48,                            // Pause
        121 => 0x85,                            // 키패드 쉼표
        KEY_HANGEUL => 0x90,                    // LANG1 (보통은 Ctrl+Space로 바꿔 보냄)
        123 => 0x91,                            // 한자 (LANG2)
        124 => 0x89,                            // Yen
        127 => 0x65,                            // Compose/Menu
        183..=194 => 0x68 + (code - 183) as u8, // F13..F24
        _ => return None,
    };
    Some(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_specials() {
        // A, Z, 1, 0, Enter, F1, F12, ←
        assert_eq!(usage(30), Some(0x04));
        assert_eq!(usage(44), Some(0x1D));
        assert_eq!(usage(2), Some(0x1E));
        assert_eq!(usage(11), Some(0x27));
        assert_eq!(usage(28), Some(0x28));
        assert_eq!(usage(59), Some(0x3A));
        assert_eq!(usage(88), Some(0x45));
        assert_eq!(usage(KEY_LEFT), Some(0x50));
        assert_eq!(usage(116), None, "power must not reach the tablet");
    }

    #[test]
    fn all_letters_are_distinct() {
        let qwerty = [
            16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 30, 31, 32, 33, 34, 35, 36, 37, 38, 44, 45, 46,
            47, 48, 49, 50,
        ];
        let mut got: Vec<u8> = qwerty.iter().map(|&c| usage(c).unwrap()).collect();
        got.sort();
        let want: Vec<u8> = (0x04..=0x1D).collect(); // HID A..Z
        assert_eq!(got, want);
    }

    #[test]
    fn modifiers_are_not_keys() {
        for c in [KEY_LEFTCTRL, KEY_RIGHTALT, KEY_LEFTMETA] {
            assert!(modifier_bit(c).is_some());
            assert_eq!(usage(c), None);
        }
    }
}

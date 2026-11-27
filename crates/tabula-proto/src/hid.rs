//! UC용 가상 HID 장치 정의와 리포트.
//!
//! 태블릿 쪽 shell 권한 주입기가 이 디스크립터로 `/dev/uhid` 장치를 만들고, 리포트를 그대로 씀.
//! 노트북은 의미 단위 메시지([`crate::InputMsg`])만 보내고 바이트는 태블릿이 여기서 만듦.

/// 상대이동 마우스: 버튼 5개, X·Y 16비트, 세로 휠, 가로 휠(AC Pan). 리포트 ID 없음.
pub const MOUSE_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xA1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x05, //     Usage Maximum (5)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x05, //     Report Count (5)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Var, Abs)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x03, //     Report Size (3)
    0x81, 0x01, //     Input (Const) — 패딩
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x16, 0x01, 0x80, //     Logical Minimum (-32767)
    0x26, 0xFF, 0x7F, //     Logical Maximum (32767)
    0x75, 0x10, //     Report Size (16)
    0x95, 0x02, //     Report Count (2)
    0x81, 0x06, //     Input (Data, Var, Rel)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-127)
    0x25, 0x7F, //     Logical Maximum (127)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x01, //     Report Count (1)
    0x81, 0x06, //     Input (Data, Var, Rel)
    0x05, 0x0C, //     Usage Page (Consumer)
    0x0A, 0x38, 0x02, //     Usage (AC Pan)
    0x95, 0x01, //     Report Count (1)
    0x81, 0x06, //     Input (Data, Var, Rel)
    0xC0, //   End Collection
    0xC0, // End Collection
];

/// 부트 키보드: 수정키 8비트 + 예약 1바이트 + 동시 6키. 키 usage는 0..=255 전부 받음.
/// LED 출력 리포트도 선언해야 안드가 진짜 키보드로 봄 (내용은 안 씀).
pub const KEYBOARD_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0, //   Usage Minimum (Left Control)
    0x29, 0xE7, //   Usage Maximum (Right GUI)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x81, 0x02, //   Input (Data, Var, Abs) — 수정키
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x01, //   Input (Const) — 예약
    0x95, 0x05, //   Report Count (5)
    0x75, 0x01, //   Report Size (1)
    0x05, 0x08, //   Usage Page (LEDs)
    0x19, 0x01, //   Usage Minimum (Num Lock)
    0x29, 0x05, //   Usage Maximum (Kana)
    0x91, 0x02, //   Output (Data, Var, Abs)
    0x95, 0x01, //   Report Count (1)
    0x75, 0x03, //   Report Size (3)
    0x91, 0x01, //   Output (Const) — 패딩
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0x00, //   Usage Minimum (0)
    0x2A, 0xFF, 0x00, //   Usage Maximum (255)
    0x81, 0x00, //   Input (Data, Array, Abs) — 눌린 키
    0xC0, // End Collection
];

/// 마우스 리포트 (7바이트). 휠은 양수가 위, 가로 휠은 양수가 오른쪽.
pub fn mouse_report(buttons: u8, dx: i16, dy: i16, wheel: i8, hwheel: i8) -> [u8; 7] {
    let [x0, x1] = dx.max(-32767).to_le_bytes();
    let [y0, y1] = dy.max(-32767).to_le_bytes();
    [
        buttons & 0x1f,
        x0,
        x1,
        y0,
        y1,
        wheel.max(-127) as u8,
        hwheel.max(-127) as u8,
    ]
}

/// 키보드 리포트 (8바이트).
pub fn keyboard_report(modifiers: u8, keys: [u8; 6]) -> [u8; 8] {
    let [k0, k1, k2, k3, k4, k5] = keys;
    [modifiers, 0, k0, k1, k2, k3, k4, k5]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_report_layout() {
        assert_eq!(
            mouse_report(0b1_0001, -2, 300, 1, -1),
            [0x11, 0xFE, 0xFF, 0x2C, 0x01, 0x01, 0xFF]
        );
        // -32768은 디스크립터 범위 밖이라 -32767로
        assert_eq!(mouse_report(0, i16::MIN, 0, i8::MIN, 0)[1..3], [0x01, 0x80]);
        assert_eq!(mouse_report(0, 0, 0, i8::MIN, 0)[5], 0x81);
    }

    #[test]
    fn keyboard_report_layout() {
        assert_eq!(
            keyboard_report(0x02, [0x04, 0x05, 0, 0, 0, 0]),
            [0x02, 0, 0x04, 0x05, 0, 0, 0, 0]
        );
    }

    #[test]
    fn descriptors_are_balanced() {
        for d in [MOUSE_DESCRIPTOR, KEYBOARD_DESCRIPTOR] {
            let opens = d.windows(2).filter(|w| w[0] == 0xA1).count();
            let closes = d.iter().filter(|&&b| b == 0xC0).count();
            assert_eq!(opens, closes);
        }
    }
}

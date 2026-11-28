//! 스파이크 1 (설계 문서 "리스크와 스파이크"): 노트북에 uinput 가상 펜 태블릿을 만들고
//! 필압·기울기가 있는 획을 그어봄. 그놈이 태블릿으로 받는지, 앱까지 필압이 가는지 확인용.
//!
//! ```text
//! cargo run -p tabula-pen --example pen_probe -- [끝나고 장치를 유지할 초]
//! ```
//! `/dev/uinput` 권한이 필요함 (`packaging/60-tabula-uinput.rules`).
//! 같이 띄울 확인 창: `gjs -m crates/tabula-pen/examples/pen_view.js`

use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result};
use evdev::uinput::VirtualDevice;
use evdev::{
    AbsInfo, AbsoluteAxisCode as Abs, AttributeSet, BusType, EventType, InputEvent, InputId,
    KeyCode as Key, PropType, UinputAbsSetup,
};

/// 좌표 범위. 매핑된 모니터 전체가 0..=MAX_XY
const MAX_XY: i32 = 32767;
const MAX_PRESSURE: i32 = 4095;
const STEP: Duration = Duration::from_millis(8);

fn abs(code: Abs, min: i32, max: i32, resolution: i32) -> UinputAbsSetup {
    UinputAbsSetup::new(code, AbsInfo::new(0, min, max, 0, 0, resolution))
}

fn ev_abs(code: Abs, v: i32) -> InputEvent {
    InputEvent::new(EventType::ABSOLUTE.0, code.0, v)
}

fn ev_key(code: Key, down: bool) -> InputEvent {
    InputEvent::new(EventType::KEY.0, code.0, down as i32)
}

fn main() -> Result<()> {
    let hold: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(3);

    let mut keys = AttributeSet::<Key>::new();
    for k in [
        Key::BTN_TOOL_PEN,
        Key::BTN_TOOL_RUBBER,
        Key::BTN_TOUCH,
        Key::BTN_STYLUS,
        Key::BTN_STYLUS2,
    ] {
        keys.insert(k);
    }
    let mut props = AttributeSet::<PropType>::new();
    // 화면 위에 직접 그리는 액정 태블릿 (판타블렛이면 빼야 함)
    props.insert(PropType::DIRECT);

    let mut pen = VirtualDevice::builder()
        .context("open /dev/uinput (udev rule installed?)")?
        .name("tabula pen")
        .input_id(InputId::new(BusType::BUS_VIRTUAL, 0x1209, 0x7ab1, 1))
        .with_keys(&keys)?
        .with_properties(&props)?
        // 해상도: 좌표 100단위/mm (약 33cm 폭), 기울기 57단위/라디안(= 도)
        .with_absolute_axis(&abs(Abs::ABS_X, 0, MAX_XY, 100))?
        .with_absolute_axis(&abs(Abs::ABS_Y, 0, MAX_XY, 100))?
        .with_absolute_axis(&abs(Abs::ABS_PRESSURE, 0, MAX_PRESSURE, 0))?
        .with_absolute_axis(&abs(Abs::ABS_TILT_X, -90, 90, 57))?
        .with_absolute_axis(&abs(Abs::ABS_TILT_Y, -90, 90, 57))?
        .build()
        .context("create virtual pen")?;
    let node = pen
        .enumerate_dev_nodes_blocking()?
        .flatten()
        .next()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    println!("가상 펜 만듦: 'tabula pen' {node}");
    // 컴포지터가 새 장치를 알아챌 시간
    sleep(Duration::from_secs(2));

    // 화면 가운데 세 줄. 획마다 필압은 0→최대→0, 기울기는 왼쪽→오른쪽
    for (i, y_frac) in [0.40, 0.50, 0.60].into_iter().enumerate() {
        let y = (MAX_XY as f64 * y_frac) as i32;
        let x0 = (MAX_XY as f64 * 0.30) as i32;
        let x1 = (MAX_XY as f64 * 0.70) as i32;
        let steps = 120;
        pen.emit(&[
            ev_abs(Abs::ABS_X, x0),
            ev_abs(Abs::ABS_Y, y),
            ev_key(Key::BTN_TOOL_PEN, true),
        ])?;
        sleep(STEP * 5);
        pen.emit(&[ev_key(Key::BTN_TOUCH, true), ev_abs(Abs::ABS_PRESSURE, 1)])?;
        let mut peak = 0;
        for s in 0..=steps {
            let t = s as f64 / steps as f64;
            let pressure = ((t * std::f64::consts::PI).sin() * MAX_PRESSURE as f64) as i32;
            let tilt = (-40.0 + 80.0 * t) as i32;
            peak = peak.max(pressure);
            pen.emit(&[
                ev_abs(Abs::ABS_X, x0 + ((x1 - x0) as f64 * t) as i32),
                ev_abs(Abs::ABS_PRESSURE, pressure.max(1)),
                ev_abs(Abs::ABS_TILT_X, tilt),
                ev_abs(Abs::ABS_TILT_Y, (i as i32 - 1) * 20),
            ])?;
            sleep(STEP);
        }
        pen.emit(&[ev_abs(Abs::ABS_PRESSURE, 0), ev_key(Key::BTN_TOUCH, false)])?;
        sleep(STEP * 5);
        pen.emit(&[ev_key(Key::BTN_TOOL_PEN, false)])?;
        println!(
            "획 {}: y={:.0}%  필압 최대 {peak}/{MAX_PRESSURE}, 기울기 X -40→40°, Y {}°",
            i + 1,
            y_frac * 100.0,
            (i as i32 - 1) * 20
        );
        sleep(Duration::from_millis(400));
    }

    println!("{hold}초 뒤 가상 펜을 지움");
    sleep(Duration::from_secs(hold));
    Ok(())
}

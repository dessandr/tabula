//! 유니버설 컨트롤 판단: 가로챈 노트북 입력을 태블릿용 입력 메시지로 바꾸고, 언제 노트북으로
//! 돌아올지 정함. 입출력이 없는 순수 상태머신이라 데몬이 이벤트를 넣고 결과를 보내기만 함.
//!
//! 엣지 복귀는 설계 문서의 데드레코닝을 따름 (`docs/design.md` "UC 상세"):
//! - (a) 넘어갈 때 `EdgeReset`으로 태블릿 커서를 왼쪽 벽에 붙이고 추정 x̂ = 0
//! - x̂ = clip(x̂ + Δx, 0, W). 벽에 붙은 채 왼쪽으로 더 민 양 S가 P 이상이면 복귀
//! - 오른쪽으로 움직이면 S = 0
//!
//! 태블릿 포인터 가속을 끌 수 없어서(가속 최대 3배) x̂와 실제 커서는 어긋날 수 있음.
//! 그래서 P를 넉넉히 두고 강제 복귀 단축키(Ctrl+Alt+←)를 같이 둠.

pub mod keymap;

use keymap::*;
use tabula_proto::InputMsg;

/// 가로챈 입력 하나 (libei 이벤트를 데몬이 이걸로 바꿔 넣음).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// 상대이동 (논리 px)
    Motion { dx: f32, dy: f32 },
    /// evdev 버튼 코드 (BTN_LEFT = 0x110 …)
    Button { code: u32, pressed: bool },
    /// 칸 단위 휠, 한 칸 = 120. 양수가 아래·오른쪽 (libei 규칙)
    ScrollDiscrete { dx: i32, dy: i32 },
    /// 부드러운 스크롤 (터치패드, 논리 px). 양수가 아래·오른쪽
    Scroll { dx: f32, dy: f32 },
    /// evdev 키코드
    Key { code: u32, pressed: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// 태블릿에 보낼 입력
    Send(InputMsg),
    /// 노트북으로 돌아가야 함. 데몬은 [`Uc::leave`] 결과를 보내고 포털에 Release를 부름
    Return(ReturnReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnReason {
    /// 왼쪽 벽을 P 이상 더 밀었음
    PushedLeftEdge,
    /// Ctrl+Alt+←
    Shortcut,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// 태블릿 화면 폭(px) = 추정 x̂의 상한 W
    pub tablet_width: f32,
    /// 왼쪽 벽에 붙은 뒤 이만큼 더 밀면 복귀 (설계 문서의 P, 노트북 논리 px)
    pub push_to_return: f32,
    /// 오른쪽 Alt를 한/영 키로 씀 (우분투 `kr104` 배치). 태블릿엔 Ctrl+Space로 보냄
    pub ralt_is_hangul: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            tablet_width: 2560.0,
            push_to_return: 400.0,
            ralt_is_hangul: false,
        }
    }
}

const BTN_LEFT: u32 = 0x110;
/// 부드러운 스크롤 이만큼(px)을 휠 한 칸으로
const SCROLL_PX_PER_NOTCH: f32 = 30.0;
const NOTCH: i32 = 120;

pub struct Uc {
    cfg: Config,
    /// 태블릿 위 추정 커서 x
    x_hat: f32,
    /// 왼쪽 벽에 붙은 뒤 더 민 양 S
    push: f32,
    buttons: u8,
    mods: u8,
    /// 눌린 HID 키 (최대 6개, 부트 키보드 한계)
    keys: Vec<u8>,
    /// 정수로 못 보낸 이동 나머지
    rem: (f32, f32),
    /// 아직 한 칸이 안 된 스크롤
    smooth_rem: (f32, f32),
    discrete_rem: (i32, i32),
}

impl Uc {
    pub fn new(cfg: Config) -> Uc {
        Uc {
            cfg,
            x_hat: 0.0,
            push: 0.0,
            buttons: 0,
            mods: 0,
            keys: Vec::new(),
            rem: (0.0, 0.0),
            smooth_rem: (0.0, 0.0),
            discrete_rem: (0, 0),
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// 태블릿이 회전하면 폭이 바뀜
    pub fn set_tablet_width(&mut self, width: f32) {
        self.cfg.tablet_width = width.max(1.0);
        self.x_hat = self.x_hat.min(self.cfg.tablet_width);
    }

    /// 추정 커서 x (시험·로그용)
    pub fn x_hat(&self) -> f32 {
        self.x_hat
    }

    /// 태블릿으로 넘어갈 때. 태블릿 커서를 왼쪽 벽에 붙여서 추정 오차를 0으로 만듦 (설계 (a)).
    pub fn enter(&mut self) -> Vec<InputMsg> {
        self.reset();
        vec![InputMsg::EdgeReset]
    }

    /// 노트북으로 돌아갈 때. 태블릿에 눌린 버튼·키를 다 뗌 (안 하면 Ctrl 등이 눌린 채 남음).
    pub fn leave(&mut self) -> Vec<InputMsg> {
        let mut out = Vec::new();
        if self.buttons != 0 {
            out.push(mouse(0, 0, 0, 0, 0));
        }
        if self.mods != 0 || !self.keys.is_empty() {
            out.push(InputMsg::Keyboard {
                modifiers: 0,
                keys: [0; 6],
            });
        }
        self.reset();
        out
    }

    pub fn handle(&mut self, input: Input) -> Vec<Action> {
        match input {
            Input::Motion { dx, dy } => self.motion(dx, dy),
            Input::Button { code, pressed } => {
                let Some(bit) = code.checked_sub(BTN_LEFT).filter(|b| *b < 5) else {
                    return Vec::new();
                };
                if pressed {
                    self.buttons |= 1 << bit;
                } else {
                    self.buttons &= !(1 << bit);
                }
                send(mouse(self.buttons, 0, 0, 0, 0))
            }
            Input::ScrollDiscrete { dx, dy } => {
                self.discrete_rem.0 += dx;
                self.discrete_rem.1 += dy;
                let sx = self.discrete_rem.0 / NOTCH;
                let sy = self.discrete_rem.1 / NOTCH;
                self.discrete_rem.0 -= sx * NOTCH;
                self.discrete_rem.1 -= sy * NOTCH;
                self.wheel(sx, sy)
            }
            Input::Scroll { dx, dy } => {
                self.smooth_rem.0 += dx;
                self.smooth_rem.1 += dy;
                let sx = (self.smooth_rem.0 / SCROLL_PX_PER_NOTCH).trunc();
                let sy = (self.smooth_rem.1 / SCROLL_PX_PER_NOTCH).trunc();
                self.smooth_rem.0 -= sx * SCROLL_PX_PER_NOTCH;
                self.smooth_rem.1 -= sy * SCROLL_PX_PER_NOTCH;
                self.wheel(sx as i32, sy as i32)
            }
            Input::Key { code, pressed } => self.key(code, pressed),
        }
    }

    fn reset(&mut self) {
        self.x_hat = 0.0;
        self.push = 0.0;
        self.buttons = 0;
        self.mods = 0;
        self.keys.clear();
        self.rem = (0.0, 0.0);
        self.smooth_rem = (0.0, 0.0);
        self.discrete_rem = (0, 0);
    }

    fn motion(&mut self, dx: f32, dy: f32) -> Vec<Action> {
        // 데드레코닝 (게인 α = 1)
        let next = self.x_hat + dx;
        if next < 0.0 {
            self.push += -next;
            self.x_hat = 0.0;
        } else {
            if dx > 0.0 {
                self.push = 0.0;
            }
            self.x_hat = next.min(self.cfg.tablet_width);
        }
        // 드래그 중엔 안 돌아감 (끌던 게 노트북으로 튕기면 곤란)
        if self.push >= self.cfg.push_to_return && self.buttons == 0 {
            return vec![Action::Return(ReturnReason::PushedLeftEdge)];
        }

        let fx = dx + self.rem.0;
        let fy = dy + self.rem.1;
        let (mut ix, mut iy) = (fx.trunc() as i64, fy.trunc() as i64);
        self.rem = (fx - fx.trunc(), fy - fy.trunc());
        let mut out = Vec::new();
        // 16비트 범위를 넘으면 나눠 보냄
        while ix != 0 || iy != 0 {
            let cx = ix.clamp(-32767, 32767);
            let cy = iy.clamp(-32767, 32767);
            out.push(Action::Send(mouse(
                self.buttons,
                cx as i16,
                cy as i16,
                0,
                0,
            )));
            ix -= cx;
            iy -= cy;
        }
        out
    }

    fn wheel(&mut self, sx: i32, sy: i32) -> Vec<Action> {
        if sx == 0 && sy == 0 {
            return Vec::new();
        }
        // HID 휠은 양수가 위, libei는 양수가 아래라서 세로만 뒤집음
        let wheel = (-sy).clamp(-127, 127) as i8;
        let hwheel = sx.clamp(-127, 127) as i8;
        send(mouse(self.buttons, 0, 0, wheel, hwheel))
    }

    fn key(&mut self, code: u32, pressed: bool) -> Vec<Action> {
        let ctrl = self.mods & (MOD_LCTRL | MOD_RCTRL) != 0;
        // 오른쪽 Alt가 한/영이면 단축키의 Alt는 왼쪽 것만 셈
        let alt_mask = if self.cfg.ralt_is_hangul {
            MOD_LALT
        } else {
            MOD_LALT | MOD_RALT
        };
        if pressed && code == KEY_LEFT && ctrl && self.mods & alt_mask != 0 {
            return vec![Action::Return(ReturnReason::Shortcut)];
        }

        let hangul = code == KEY_HANGEUL || (self.cfg.ralt_is_hangul && code == KEY_RIGHTALT);
        if hangul {
            // 태블릿(Gboard)은 실물 키보드 언어 전환을 Ctrl+Space로만 받음
            if !pressed {
                return Vec::new();
            }
            let base = self.mods;
            let held = self.keys_array();
            let mut with_space = self.keys.clone();
            with_space.push(HID_SPACE);
            with_space.truncate(6);
            return [
                (base | MOD_LCTRL, held),
                (base | MOD_LCTRL, to_array(&with_space)),
                (base | MOD_LCTRL, held),
                (base, held),
            ]
            .into_iter()
            .map(|(modifiers, keys)| Action::Send(InputMsg::Keyboard { modifiers, keys }))
            .collect();
        }

        if let Some(bit) = modifier_bit(code) {
            if pressed {
                self.mods |= bit;
            } else {
                self.mods &= !bit;
            }
        } else if let Some(u) = usage(code) {
            if pressed {
                if !self.keys.contains(&u) && self.keys.len() < 6 {
                    self.keys.push(u);
                }
            } else {
                self.keys.retain(|&k| k != u);
            }
        } else {
            return Vec::new();
        }
        send(InputMsg::Keyboard {
            modifiers: self.mods,
            keys: self.keys_array(),
        })
    }

    fn keys_array(&self) -> [u8; 6] {
        to_array(&self.keys)
    }
}

fn to_array(keys: &[u8]) -> [u8; 6] {
    let mut a = [0u8; 6];
    for (dst, src) in a.iter_mut().zip(keys) {
        *dst = *src;
    }
    a
}

fn mouse(buttons: u8, dx: i16, dy: i16, wheel: i8, hwheel: i8) -> InputMsg {
    InputMsg::Mouse {
        buttons,
        dx,
        dy,
        wheel,
        hwheel,
    }
}

fn send(m: InputMsg) -> Vec<Action> {
    vec![Action::Send(m)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uc() -> Uc {
        let mut u = Uc::new(Config {
            tablet_width: 1000.0,
            push_to_return: 300.0,
            ralt_is_hangul: true,
        });
        assert_eq!(u.enter(), vec![InputMsg::EdgeReset]);
        u
    }

    fn sent(actions: Vec<Action>) -> Vec<InputMsg> {
        actions
            .into_iter()
            .map(|a| match a {
                Action::Send(m) => m,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    fn key(u: &mut Uc, code: u32, pressed: bool) -> Vec<Action> {
        u.handle(Input::Key { code, pressed })
    }

    fn kb(modifiers: u8, keys: &[u8]) -> InputMsg {
        InputMsg::Keyboard {
            modifiers,
            keys: to_array(keys),
        }
    }

    #[test]
    fn pushing_past_left_wall_returns() {
        let mut u = uc();
        assert_eq!(
            sent(u.handle(Input::Motion { dx: 100.0, dy: 5.0 })),
            vec![mouse(0, 100, 5, 0, 0)]
        );
        assert_eq!(u.x_hat(), 100.0);
        // 벽까지 100, 벽을 200 더 밂 → 아직 (S = 200 < 300)
        assert!(!u
            .handle(Input::Motion {
                dx: -300.0,
                dy: 0.0
            })
            .contains(&Action::Return(ReturnReason::PushedLeftEdge)));
        assert_eq!(u.x_hat(), 0.0);
        // 100 더 → S = 300 → 복귀
        assert_eq!(
            u.handle(Input::Motion {
                dx: -100.0,
                dy: 0.0
            }),
            vec![Action::Return(ReturnReason::PushedLeftEdge)]
        );
    }

    #[test]
    fn moving_right_resets_the_push() {
        let mut u = uc();
        u.handle(Input::Motion {
            dx: -250.0,
            dy: 0.0,
        });
        u.handle(Input::Motion { dx: 10.0, dy: 0.0 });
        // 다시 벽까지 10, 벽 밀기는 0부터 → 250 더 밀어도 안 돌아감
        assert!(u
            .handle(Input::Motion {
                dx: -260.0,
                dy: 0.0
            })
            .iter()
            .all(|a| matches!(a, Action::Send(_))));
    }

    #[test]
    fn no_return_while_dragging() {
        let mut u = uc();
        u.handle(Input::Button {
            code: BTN_LEFT,
            pressed: true,
        });
        assert!(u
            .handle(Input::Motion {
                dx: -1000.0,
                dy: 0.0
            })
            .iter()
            .all(|a| matches!(a, Action::Send(_))));
        // 떼고 나서 조금 더 밀면 돌아감 (S는 계속 쌓여 있었음)
        u.handle(Input::Button {
            code: BTN_LEFT,
            pressed: false,
        });
        assert_eq!(
            u.handle(Input::Motion { dx: -1.0, dy: 0.0 }),
            vec![Action::Return(ReturnReason::PushedLeftEdge)]
        );
    }

    #[test]
    fn x_hat_is_clipped_to_tablet_width() {
        let mut u = uc();
        u.handle(Input::Motion {
            dx: 5000.0,
            dy: 0.0,
        });
        assert_eq!(u.x_hat(), 1000.0);
        u.set_tablet_width(600.0);
        assert_eq!(u.x_hat(), 600.0);
    }

    #[test]
    fn fractions_accumulate_and_big_moves_split() {
        let mut u = uc();
        let mut total = 0i32;
        for _ in 0..5 {
            for m in sent(u.handle(Input::Motion { dx: 0.4, dy: 0.0 })) {
                if let InputMsg::Mouse { dx, .. } = m {
                    total += dx as i32;
                }
            }
        }
        assert_eq!(total, 2); // 0.4 × 5 = 2.0

        let parts = sent(u.handle(Input::Motion {
            dx: 70000.0,
            dy: -40000.0,
        }));
        let sum: (i64, i64) = parts.iter().fold((0, 0), |acc, m| match m {
            InputMsg::Mouse { dx, dy, .. } => (acc.0 + *dx as i64, acc.1 + *dy as i64),
            _ => acc,
        });
        assert_eq!(sum, (70000, -40000));
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn buttons_and_wheel() {
        let mut u = uc();
        assert_eq!(
            sent(u.handle(Input::Button {
                code: BTN_LEFT + 1,
                pressed: true
            })),
            vec![mouse(0b10, 0, 0, 0, 0)]
        );
        // 아래로 한 칸 → HID 휠 -1 (버튼 상태 유지)
        assert_eq!(
            sent(u.handle(Input::ScrollDiscrete { dx: 0, dy: 120 })),
            vec![mouse(0b10, 0, 0, -1, 0)]
        );
        // 반 칸씩 두 번 → 한 칸
        assert!(u
            .handle(Input::ScrollDiscrete { dx: 0, dy: -60 })
            .is_empty());
        assert_eq!(
            sent(u.handle(Input::ScrollDiscrete { dx: 0, dy: -60 })),
            vec![mouse(0b10, 0, 0, 1, 0)]
        );
        // 터치패드 45px 오른쪽 → 가로 한 칸, 나머지 15px
        assert_eq!(
            sent(u.handle(Input::Scroll { dx: 45.0, dy: 0.0 })),
            vec![mouse(0b10, 0, 0, 0, 1)]
        );
        assert!(u.handle(Input::Scroll { dx: 14.0, dy: 0.0 }).is_empty());
        assert_eq!(
            sent(u.handle(Input::Scroll { dx: 1.0, dy: 0.0 })),
            vec![mouse(0b10, 0, 0, 0, 1)]
        );
        // 이상한 버튼은 무시
        assert!(u
            .handle(Input::Button {
                code: 0x200,
                pressed: true
            })
            .is_empty());
    }

    #[test]
    fn typing_with_shift() {
        let mut u = uc();
        assert_eq!(
            sent(key(&mut u, KEY_LEFTSHIFT, true)),
            vec![kb(MOD_LSHIFT, &[])]
        );
        assert_eq!(sent(key(&mut u, 30, true)), vec![kb(MOD_LSHIFT, &[0x04])]); // A
        assert_eq!(
            sent(key(&mut u, 48, true)),
            vec![kb(MOD_LSHIFT, &[0x04, 0x05])]
        ); // B
        assert_eq!(sent(key(&mut u, 30, false)), vec![kb(MOD_LSHIFT, &[0x05])]);
        assert_eq!(
            sent(key(&mut u, KEY_LEFTSHIFT, false)),
            vec![kb(0, &[0x05])]
        );
        assert!(key(&mut u, 116, true).is_empty(), "power key is dropped");
    }

    #[test]
    fn only_six_keys_at_once() {
        let mut u = uc();
        for code in [30, 31, 32, 33, 34, 35, 36] {
            key(&mut u, code, true);
        }
        assert_eq!(
            sent(key(&mut u, 37, true)),
            vec![kb(0, &[0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B])]
        );
    }

    #[test]
    fn hangul_key_becomes_ctrl_space() {
        let expect = |mods: u8, held: &[u8]| {
            let mut with = held.to_vec();
            with.push(HID_SPACE);
            vec![
                kb(mods | MOD_LCTRL, held),
                kb(mods | MOD_LCTRL, &with),
                kb(mods | MOD_LCTRL, held),
                kb(mods, held),
            ]
        };
        let mut u = uc();
        assert_eq!(sent(key(&mut u, KEY_HANGEUL, true)), expect(0, &[]));
        assert!(key(&mut u, KEY_HANGEUL, false).is_empty());
        // kr104: 오른쪽 Alt = 한/영
        assert_eq!(sent(key(&mut u, KEY_RIGHTALT, true)), expect(0, &[]));
        assert!(key(&mut u, KEY_RIGHTALT, false).is_empty());

        // kr104가 아니면 오른쪽 Alt는 그냥 Alt
        let mut plain = Uc::new(Config::default());
        plain.enter();
        assert_eq!(
            sent(key(&mut plain, KEY_RIGHTALT, true)),
            vec![kb(MOD_RALT, &[])]
        );
    }

    #[test]
    fn ctrl_alt_left_forces_return_and_leave_releases_everything() {
        let mut u = uc();
        key(&mut u, KEY_LEFTCTRL, true);
        key(&mut u, KEY_LEFTALT, true);
        u.handle(Input::Button {
            code: BTN_LEFT,
            pressed: true,
        });
        assert_eq!(
            key(&mut u, KEY_LEFT, true),
            vec![Action::Return(ReturnReason::Shortcut)]
        );
        assert_eq!(u.leave(), vec![mouse(0, 0, 0, 0, 0), kb(0, &[])]);
        // 다 뗀 다음엔 보낼 게 없음
        assert!(u.leave().is_empty());
        // ←만 누르면 그냥 화살표
        u.enter();
        assert_eq!(sent(key(&mut u, KEY_LEFT, true)), vec![kb(0, &[0x50])]);
    }

    #[test]
    fn right_alt_does_not_count_for_shortcut_on_kr104() {
        let mut u = uc(); // ralt_is_hangul
        key(&mut u, KEY_LEFTCTRL, true);
        key(&mut u, KEY_RIGHTALT, true); // 한/영
        assert!(key(&mut u, KEY_LEFT, true)
            .iter()
            .all(|a| matches!(a, Action::Send(_))));
    }
}

//! 와이파이가 몰아서 넘긴 마우스 이동을 리포트 하나로 합침.
//!
//! 이동 하나를 가상 마우스 리포트 하나로 그대로 넣으면, 와이파이가 모았다가 한꺼번에 넘긴 이동
//! 수십 개가 1 ms 안에 들어감. 안드로이드는 리포트 시각으로 속도를 재서 이걸 아주 빠른 이동으로
//! 보고 포인터 가속을 걸어서 커서가 멀리 튐. 그래서 [`MERGE_WINDOW`] 안에 온 이동은 합쳐서
//! 넣음 (합친 리포트는 앞 리포트와의 실제 시간 간격으로 속도가 재짐).
//!
//! 버튼이 바뀌는 리포트는 그 위치에서 눌려야 하니 합치지 않고, 쌓인 이동을 먼저 내보낸 뒤 바로 보냄.
//! 키보드·`EdgeReset`도 마찬가지 (순서 유지).

use std::time::{Duration, Instant};

use tabula_proto::InputMsg;

/// 첫 이동을 받고 이만큼 더 모았다가 내보냄. 버스트는 거의 한 번에 도착해서 이 정도면 다 잡힘.
/// 꾸준히 움직일 땐 리포트가 최대 250 Hz가 됨 (화면 주사율보다 높음).
pub(crate) const MERGE_WINDOW: Duration = Duration::from_millis(4);
/// 창 하나에 이만큼 이상 모이면 몰려 온 것으로 셈. 1000 Hz 마우스도 4 ms에 4~5개라서
/// 이보다 많으면 네트워크가 묶어서 넘긴 것.
const BURST: u32 = 8;

const DELTA_MAX: i32 = 32767; // hid::mouse_report가 -32767..=32767로 자름
const WHEEL_MAX: i32 = 127;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MergeStats {
    /// 받은 마우스 메시지
    pub msgs: u32,
    /// 주입한 마우스 리포트
    pub reports: u32,
    /// 리포트 하나에 합친 최대 메시지 수
    pub max_merged: u32,
    /// [`BURST`]개 이상 몰려 온 횟수
    pub bursts: u32,
}

struct Pending {
    dx: i32,
    dy: i32,
    wheel: i32,
    hwheel: i32,
    count: u32,
    since: Instant,
}

impl Pending {
    fn fits(&self, dx: i16, dy: i16, wheel: i8, hwheel: i8) -> bool {
        (self.dx + dx as i32).abs() <= DELTA_MAX
            && (self.dy + dy as i32).abs() <= DELTA_MAX
            && (self.wheel + wheel as i32).abs() <= WHEEL_MAX
            && (self.hwheel + hwheel as i32).abs() <= WHEEL_MAX
    }
}

#[derive(Default)]
pub(crate) struct MouseMerger {
    /// 마지막으로 내보낸 버튼 상태
    buttons: u8,
    pending: Option<Pending>,
    stats: MergeStats,
}

impl MouseMerger {
    /// 받은 메시지를 넣고, 지금 바로 주입할 것들을 순서대로 돌려줌.
    /// 합치는 중인 이동은 [`Self::deadline`]에 [`Self::flush`]로 꺼냄.
    pub fn push(&mut self, m: InputMsg, now: Instant) -> Vec<InputMsg> {
        let mut out = Vec::new();
        match m {
            InputMsg::Mouse {
                buttons,
                dx,
                dy,
                wheel,
                hwheel,
            } if buttons == self.buttons => {
                self.stats.msgs += 1;
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| !p.fits(dx, dy, wheel, hwheel))
                {
                    out.extend(self.flush());
                }
                let p = self.pending.get_or_insert(Pending {
                    dx: 0,
                    dy: 0,
                    wheel: 0,
                    hwheel: 0,
                    count: 0,
                    since: now,
                });
                p.dx += dx as i32;
                p.dy += dy as i32;
                p.wheel += wheel as i32;
                p.hwheel += hwheel as i32;
                p.count += 1;
            }
            other => {
                out.extend(self.flush());
                match other {
                    InputMsg::Mouse { buttons, .. } => {
                        self.buttons = buttons;
                        self.stats.msgs += 1;
                        self.stats.reports += 1;
                        self.stats.max_merged = self.stats.max_merged.max(1);
                    }
                    // 주입기가 버튼 0으로 왼쪽 벽에 붙임
                    InputMsg::EdgeReset => self.buttons = 0,
                    InputMsg::Keyboard { .. } => {}
                }
                out.push(other);
            }
        }
        out
    }

    /// 합치는 중인 이동을 내보낼 시각.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.since + MERGE_WINDOW)
    }

    /// 합치는 중인 이동을 리포트 하나로 꺼냄.
    pub fn flush(&mut self) -> Option<InputMsg> {
        let p = self.pending.take()?;
        self.stats.reports += 1;
        self.stats.max_merged = self.stats.max_merged.max(p.count);
        if p.count >= BURST {
            self.stats.bursts += 1;
        }
        Some(InputMsg::Mouse {
            buttons: self.buttons,
            dx: p.dx as i16,
            dy: p.dy as i16,
            wheel: p.wheel as i8,
            hwheel: p.hwheel as i8,
        })
    }

    /// 지금까지의 통계를 꺼내고 0으로 되돌림.
    pub fn take_stats(&mut self) -> MergeStats {
        std::mem::take(&mut self.stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(buttons: u8, dx: i16, dy: i16) -> InputMsg {
        InputMsg::Mouse {
            buttons,
            dx,
            dy,
            wheel: 0,
            hwheel: 0,
        }
    }

    #[test]
    fn burst_becomes_one_report() {
        let mut m = MouseMerger::default();
        let t = Instant::now();
        for _ in 0..20 {
            assert!(m.push(mv(0, 3, -1), t).is_empty());
        }
        assert_eq!(m.deadline(), Some(t + MERGE_WINDOW));
        assert_eq!(m.flush(), Some(mv(0, 60, -20)));
        assert_eq!(m.deadline(), None);
        let s = m.take_stats();
        assert_eq!((s.msgs, s.reports, s.max_merged, s.bursts), (20, 1, 20, 1));
        assert_eq!(m.take_stats(), MergeStats::default());
    }

    #[test]
    fn button_change_flushes_first_and_goes_out_alone() {
        let mut m = MouseMerger::default();
        let t = Instant::now();
        m.push(mv(0, 5, 0), t);
        m.push(mv(0, 5, 0), t);
        // 누름: 쌓인 이동 → 누름 리포트 (그 자리에서 눌려야 함)
        assert_eq!(m.push(mv(1, 1, 0), t), vec![mv(0, 10, 0), mv(1, 1, 0)]);
        assert_eq!(m.deadline(), None);
        // 누른 채 끌기는 다시 합침
        assert!(m.push(mv(1, 2, 2), t).is_empty());
        assert!(m.push(mv(1, 2, 2), t).is_empty());
        assert_eq!(m.push(mv(0, 0, 0), t), vec![mv(1, 4, 4), mv(0, 0, 0)]);
    }

    #[test]
    fn keyboard_and_edge_reset_keep_order() {
        let mut m = MouseMerger::default();
        let t = Instant::now();
        m.push(mv(0, 7, 0), t);
        let key = InputMsg::Keyboard {
            modifiers: 0,
            keys: [4, 0, 0, 0, 0, 0],
        };
        assert_eq!(m.push(key.clone(), t), vec![mv(0, 7, 0), key]);
        m.push(mv(1, 0, 0), t);
        assert_eq!(m.push(InputMsg::EdgeReset, t), vec![InputMsg::EdgeReset]);
        // EdgeReset 뒤엔 버튼이 0이라 버튼 0 이동은 합쳐짐
        assert!(m.push(mv(0, 1, 0), t).is_empty());
    }

    #[test]
    fn splits_before_overflow() {
        let mut m = MouseMerger::default();
        let t = Instant::now();
        m.push(mv(0, 30000, 0), t);
        assert_eq!(m.push(mv(0, 30000, 0), t), vec![mv(0, 30000, 0)]);
        assert_eq!(m.flush(), Some(mv(0, 30000, 0)));
    }
}

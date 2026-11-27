# tabula

우분투(GNOME, Wayland) 노트북으로 안드 태블릿을 애플 생태계처럼 쓰는 패키지.
유니버설 컨트롤 → 사이드카 → 액정 타블렛 순서로 만듦. 설계와 로드맵은 Claude 문서
「태블릿 연속성 패키지 — 설계 & 로드맵」 참고.

## 지금 되는 것 (M0 진행 중)

- `tabula-proto`: 와이어 포맷 (postcard 프레임)
- `tabula-net`: 인증서 지문 핀닝 + QR 일회용 토큰 페어링 + QUIC 제어 채널 + mDNS
- `tabulad`: 데몬, D-Bus 인터페이스 `org.tabula.Daemon1`, CLI, 가짜 태블릿(`dev-client`)

## 빠른 확인 (안드 앱 없이)

```bash
cargo install --path crates/tabulad        # ~/.cargo/bin/tabulad

tabulad run                                 # 터미널 1: 데몬
tabulad pair                                # 터미널 2: QR + URI 출력, 페어링 기다림
tabulad dev-client 'tabula://pair?...'      # 터미널 3: 가짜 태블릿으로 첫 페어링
tabulad mode uc                             # 터미널 3에 "모드 변경: uc"가 찍히면 성공
tabulad status
tabulad dev-client                          # 다음부턴 토큰 없이 재연결
```

방화벽을 쓰면 `sudo ufw allow 47800/udp` 와 mDNS(`5353/udp`)를 열어야 태블릿이 붙음.

## 파일 위치

| 무엇 | 경로 |
| --- | --- |
| 노트북 인증서·키 | `~/.local/share/tabula/host.{crt,key}.der` |
| 페어링된 기기 | `~/.config/tabula/paired.json` |
| dev-client 상태 | `~/.local/share/tabula/dev-client/` |

## 레포 구조

```text
crates/tabula-proto     와이어 포맷 (노트북·태블릿 공용)
crates/tabula-net       페어링, QUIC, mDNS
crates/tabulad          데몬 + CLI
crates/tabula-capture   InputCapture + libei          (M1)
crates/tabula-uc        UC 상태머신, 데드레코닝       (M1–M2)
crates/tabula-display   가상 모니터 + 인코딩          (M3)
crates/tabula-pen       uinput 가상 펜                (M4, M6)
crates/tabula-clip      클립보드, 파일                (M2, M5)
android/                Kotlin 앱 + Rust 코어(uniffi)  (M0 진행 예정)
gnome-extension/        빠른 설정 토글                (M0 진행 예정)
packaging/              systemd 유저 서비스
scripts/check-env.sh    개발 환경 점검
```

라이선스: GPL-3.0-or-later

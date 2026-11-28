# tabula

우분투(GNOME, Wayland) 노트북으로 안드 태블릿을 애플 생태계처럼 쓰는 패키지.
유니버설 컨트롤 → 사이드카 → 액정 타블렛 순서로 만듦. 설계와 로드맵은 [`docs/design.md`](docs/design.md)
(원본은 Claude 문서 「태블릿 연속성 패키지 — 설계 & 로드맵」).

## 지금 되는 것 (M0 완료, M1 진행 중)

- `tabula-proto`: 와이어 포맷 (postcard 프레임)
- `tabula-net`: 인증서 지문 핀닝 + QR 일회용 토큰 페어링 + QUIC 제어 채널 + mDNS
- `tabulad`: 데몬, D-Bus 인터페이스 `org.tabula.Daemon1`, CLI, 가짜 태블릿(`dev-client`)
- `tabula-mobile` + `android/`: 태블릿 앱. QR(또는 기본 카메라 딥링크)로 페어링, 백그라운드
  연결 유지·재접속, 노트북 모드·지연 표시, 배터리·화면 회전 전달
- **유니버설 컨트롤**: 노트북 커서를 화면 오른쪽 끝 밖으로 밀면 노트북 키보드·마우스로 태블릿을
  조작함. 태블릿 왼쪽 끝을 더 밀거나 Ctrl+Alt+←로 돌아옴. 한/영 키(kr104의 오른쪽 Alt)는
  태블릿에 Ctrl+Space로 보냄
  - `tabula-capture`: InputCapture 포털 + libei로 화면 끝에서 입력 가로채기
  - `tabula-uc`: 커서 위치 추정(데드레코닝)·복귀 판단, evdev → HID 키 변환
  - `android/privileged`: shell 권한 입력 주입기(`/dev/uhid` 가상 마우스·키보드). 지금은
    Shizuku로 띄우거나, 없으면 노트북이 adb로 띄움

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

## 안드 앱 빌드

한 번만 준비 (sudo 필요 없음, JDK도 Gradle이 알아서 받음):

```bash
rustup target add aarch64-linux-android
cargo install cargo-ndk
# Android SDK: https://developer.android.com/studio#command-tools 의 cmdline-tools를
# ~/Android/Sdk/cmdline-tools/latest 에 풀고
~/Android/Sdk/cmdline-tools/latest/bin/android --sdk=$HOME/Android/Sdk sdk install \
  platforms/android-37.2 build-tools/37.0.0 ndk/30.0.16248370
echo "sdk.dir=$HOME/Android/Sdk" > android/local.properties
```

빌드·설치 (Rust 코어 크로스컴파일과 Kotlin 바인딩 생성까지 Gradle이 같이 함):

```bash
cd android
./gradlew assembleDebug                     # app/build/outputs/apk/debug/app-debug.apk
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb logcat -s tabula                        # Rust 코어와 앱 로그
```

태블릿에서 앱을 열고 노트북의 `tabulad pair` QR을 스캔하면 페어링됨. Android 17 이상은
"근처 기기(로컬 네트워크)" 권한을 허용해야 노트북에 붙음.

## 유니버설 컨트롤 쓰기

태블릿에 입력을 넣는 shell 권한 주입기를 띄우는 길은 둘 (설계 결정 1):

- **Shizuku (메인, 노트북 adb 필요 없음)**: 태블릿에 [Shizuku](https://shizuku.rikka.app/)를 깔고
  "무선 디버깅으로 시작"(재부팅마다 다시) → tabula 앱의 "Shizuku 권한 허용". 앱 화면에
  `입력: Shizuku`가 뜨면 끝. adb가 붙어 있으면 노트북에서 시작해도 됨:
  `adb shell "$(adb shell pm path moe.shizuku.privileged.api | sed 's/package://; s#/base.apk##')/lib/arm64/libshizuku.so"`
- **노트북 adb (백업)**: Shizuku가 없으면 노트북이 adb(USB 또는 `adb connect`)로 주입기를 띄움


```bash
tabulad mode uc        # 노트북에 "입력 캡처 허용" 창이 뜨면 허용 (데몬을 새로 띄울 때마다 뜸)
tabulad mode off       # 끔 (태블릿의 가상 마우스·키보드도 사라짐)
```

태블릿이 주입기에 붙어서(Shizuku 또는 노트북 adb) 준비됐다고 알리면 화면 오른쪽 끝 경계를 켬.
adb 경로에서 adb 기기가 여러 대면 `TABULA_ADB_SERIAL`로 고름.
터치패드 세 손가락 제스처는 그놈이 직접 처리해서 태블릿으로 안 넘어감.
태블릿 포인터 가속(빠르면 최대 3배 이상)을 끌 수 없어서, 특히 무선에선 커서가 아직 왼쪽 끝에
안 닿았는데 노트북으로 돌아올 수 있음. 그럴 땐 Ctrl+Alt+←를 같이 씀. (레노버 태블릿의 커서
위치 API `IInputManager.registerPointerPositionChangedListener`·`setPointerPosition`은
`com.motorola.permission.POINTER_CONTROL` 권한이 필요해서 shell 권한으로도 못 씀.)

## 그놈 빠른 설정 토글

```bash
ln -sfn "$PWD/gnome-extension" ~/.local/share/gnome-shell/extensions/tabula@dessandr.github.io
# 웨이랜드는 새 확장을 읽으려면 로그아웃했다 들어와야 함
gnome-extensions enable tabula@dessandr.github.io
```

빠른 설정에 **tabula** 버튼이 생김: 누르면 끔 ↔ 마지막 모드, 펼치면 끔 / 유니버설 컨트롤 /
사이드카(준비 중). 부제목에 모드와 연결된 태블릿이 보이고, 켜져 있으면 상단 막대에 아이콘이 뜸.

로그아웃 없이 고쳐보려면 창 안에 시험용 셸을 띄움 (`sudo apt install mutter-dev-bin`):

```bash
GSETTINGS_BACKEND=memory dbus-run-session -- bash -c \
  'tabulad run & gnome-shell --devkit --wayland & sleep 5; gnome-extensions enable tabula@dessandr.github.io; wait'
```

## 스파이크 1 결과: 그놈에서 가상 펜 필압 (2026-11-28, 통과)

설계 문서의 최대 리스크("GNOME이 uinput 가상 펜을 가상 모니터에 매핑 못 함")를 확인함. 노트북만으로 함
(`/dev/uinput` 권한: `packaging/60-tabula-uinput.rules`).

| 확인 | 결과 |
| --- | --- |
| 그놈이 uinput 가상 펜(`INPUT_PROP_DIRECT`)을 태블릿 펜으로 받음 | 통과 (GTK 도구 종류 = 펜) |
| 필압·기울기가 앱까지 감 (웨이랜드 태블릿 프로토콜 → GTK4) | 통과 (필압 4095 → 1.00, 기울기 ±40° → ±0.44) |
| `RecordVirtual` 가상 모니터에 매핑 (그놈 설정 `output` = EDID `MetaVendor`/`Virtual remote monitor`) | 통과 |
| 노트북 실제 모니터에 명시 매핑 (M6 미러·판타블렛용) | 통과 |

```bash
cargo run -p tabula-pen --example pen_probe -- 5        # 가상 펜으로 필압·기울기 획 세 번
gjs -m crates/tabula-pen/examples/pen_view.js [Meta-0]   # 받은 필압·기울기를 찍는 확인 창
gjs -m crates/tabula-pen/examples/vmon.js                # 가상 모니터 만들기 (PipeWire 노드 출력)
```

가상 모니터 영상은 Mutter가 프레임 수 가변(`framerate=0/1`)으로 내줘서, `pipewiresrc` caps에 고정
프레임을 넣으면 협상이 실패함 (크기만 지정).

## 파일 위치

| 무엇 | 경로 |
| --- | --- |
| 노트북 인증서·키 | `~/.local/share/tabula/host.{crt,key}.der` |
| 페어링된 기기 | `~/.config/tabula/paired.json` |
| dev-client 상태 | `~/.local/share/tabula/dev-client/` |
| 태블릿 인증서·노트북 정보 | 앱 전용 저장소 `files/device.{crt,key}.der`, `files/host.json` (백업·기기 이전 안 됨) |

## 레포 구조

```text
crates/tabula-proto     와이어 포맷 (노트북·태블릿 공용)
crates/tabula-net       페어링, QUIC, mDNS
crates/tabulad          데몬 + CLI
crates/tabula-capture   InputCapture + libei 입력 가로채기
crates/tabula-uc        UC 판단: 데드레코닝 복귀, evdev→HID 키 변환
crates/tabula-display   가상 모니터 + 인코딩          (M3)
crates/tabula-pen       uinput 가상 펜                (M4, M6)
crates/tabula-clip      클립보드, 파일                (M2, M5)
crates/tabula-mobile    태블릿 쪽 Rust 코어 (uniffi로 Kotlin에 노출)
crates/uniffi-bindgen   Kotlin 바인딩 생성기 (호스트 전용)
android/app             Kotlin 앱 (Compose, 포그라운드 서비스)
android/privileged      shell 권한 입력 주입기 (Shizuku 서비스·adb 진입점 공용)
docs/design.md          설계 & 로드맵 (Claude 문서 사본)
scripts/build-android-core.sh  .so + 바인딩 빌드 (Gradle이 부름)
gnome-extension/        그놈 빠른 설정 토글 (GJS, GNOME 50)
packaging/              systemd 유저 서비스, uinput udev 규칙
scripts/check-env.sh    개발 환경 점검
```

라이선스: GPL-3.0-or-later

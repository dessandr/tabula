<!-- 사본: 원본은 Claude 문서 「태블릿 연속성 패키지 — 설계 & 로드맵」(https://claude.ai/artifact/Bkwj7HHkmAp1ftGxuTAbps). 2026-11-28에 붙여넣은 내용 그대로. 원본이 바뀌면 다시 붙여넣을 것. -->

# 태블릿 연속성 패키지 — 설계 & 로드맵

Nov 27, 2026 · @Jeongmin

## 목표와 범위

우분투 26.04 노트북(GNOME 50, Wayland 전용) 하나로 안드 태블릿을 애플 생태계처럼 쓰는 패키지를 만듦. 태블릿이 메인이고 폰은 부차적임.

- **모드 1 — 유니버설 컨트롤(UC)**: 노트북 키보드·마우스가 화면 경계를 넘어가서 태블릿(안드 그대로)을 조작함. **이걸 먼저 만듦.**
- **모드 2 — 사이드카**: 태블릿이 우분투의 확장 모니터가 되고, S펜 필압·기울기·지우개까지 우분투로 넘김.
- **모드 3 — 액정 타블렛 (마지막 단계)**: 확장·미러 액정과 판타블렛 모드, 그림용 기능(펜 버튼, 필압 곡선, 화면 익스프레스키).
- **공통 기능**: 클립보드 양방향, 파일 보내기, 자동 재연결, GNOME 빠른 설정 토글(끔 / UC / 사이드카).
- **전제**: 연결은 와이파이 위주이고 USB가 꽂히면 자동으로 승격함. 스택은 Rust 데몬 + Kotlin 안드 앱 + GNOME Shell 확장.

**안 만드는 것**: 문자·전화·알림 미러링(GSConnect랑 같이 씀), iOS 지원, X11 세션 지원.

## 전체 아키텍처

노트북 데몬(Rust) 하나가 입력 캐프처, 화면, 펜, 클립보드, 연결을 다 맡음. 태블릿은 화면 표시, 입력 수집, shell 권한 서비스만 맡고, UI는 GNOME Shell 확장이 D-Bus로 데몬을 조종함.

&#91;embedded content: 패키지 구성 · 노트북 데몬 모듈 4개 + 태블릿 구성요소 2개\]

모든 데이터는 연결 계층의 QUIC 연결 하나로 오감. 태블릿에선 앱이 받아서 바인더로 shell 권한 서비스에 넘김.

## 핵심 설계 결정

구조를 정하는 결정은 7개임. 제일 큰 미지수는 4번(GNOME에서 필압 매핑)이고, 1번은 외부 정책 리스크가 있음.

| # | 결정 | 선택 | 이유 / 주의 |
| --- | --- | --- | --- |
| 1 | 안드 shell 권한 | Shizuku UserService가 메인, 노트북이 adb로 띄우는 서버가 백업 | 와이파이 위주라 태블릿 앱이 권한을 직접 들고 있는 게 깔끔함. 단, 무선 디버깅으로 시작하면 재부팅마다 다시 해야 하고([Shizuku 가이드](https://shizuku.rikka.app/guide/setup/)), 구글이 adbd 루프백 차단을 논의 중임([Android Authority](https://androidauthority.com/google-android-on-device-adb-changes-discussion-3691371)) |
| 2 | UC 입력 주입 | `/dev/uhid` 가상 마우스·키보드(상대이동) | 안드가 진짜 HID로 인식해서 네이티브 커서·스크롤·단축키가 다 됨. 대신 호스트가 커서 위치를 모르니 엣지 복귀는 데드레코닝으로 풀어야 함(UC 상세) |
| 3 | 가상 모니터 | Mutter ScreenCast `RecordVirtual` → PipeWire | GNOME Wayland에서 TethrLink가 같은 방식으로 동작함([TethrLink](https://snapupdates.popey.com/snap/tethrlink)). EVDI 커널 모듈은 안 씀 |
| 4 | 펜 필압 | uinput 가상 펜 태블릿 + GNOME 태블릿→모니터 매핑 | libei엔 펜(태블릿 툴) 인터페이스가 없는 걸로 알고 있음(확인 필요). UScreen이 필압·기울기·지우개를 넘기는 데 성공했지만 KDE + EVDI 기준임([UScreen](https://github.com/majmichu1/UScreen/releases)). GNOME은 미검증 |
| 5 | 클립보드 | InputCapture 포털 V2 클립보드 | GNOME 50+에서 지원함([Deskflow 논의](https://github.com/deskflow/deskflow/discussions/7499)). 안드는 백그라운드 앱의 클립보드 읽기가 막혀 있어서 shell 권한 서비스에서 처리함 |
| 6 | 배포 | .deb + systemd 유저 서비스, APK | TethrLink snap은 VA-API를 못 써서 소프트웨어 인코딩만 되고, snap 권한 문제로 터치도 막혀 있음 |
| 7 | 라이선스 | GPL-3.0 | TethrLink가 GPL-3.0이라 코드를 가져오려면 맞춰야 함 |

## UC 상세

노트북이 화면 경계에서 입력을 잡아 태블릿의 가상 HID로 보내고, 태블릿 왼쪽 끝을 더 밀면 돌아옴. 아래는 태블릿을 노트북 오른쪽에 둔다고 가정함.

1. 데몬이 InputCapture 세션을 만들고 노트북 화면 오른쪽 끝에 barrier를 둠. 처음엔 권한 다이얼로그를 승인해야 함.
2. 커서가 barrier에 닿으면 포털이 Activated를 보냄. 그때부터 입력은 libei로 데몬에 들어오고 노트북 커서는 멈춤.
3. 데몬이 libei 이벤트(상대이동, 버튼, 휠, 키)를 HID 리포트로 바꿔서 QUIC 입력 스트림으로 보냄.
4. 태블릿의 shell 권한 서비스가 UHID 마우스·키보드에 리포트를 씀. 안드 화면에 네이티브 커서가 뜸.
5. 복귀 조건(아래)이 맞으면 데몬이 Release를 호출하고, 커서 위치 힌트로 노트북 화면 오른쪽 끝에 커서를 돌려놓음.
6. 복귀 단축키로 언제든 강제 복귀할 수 있음.

키보드는 evdev 키코드를 HID usage로 바꾸는 매핑 테이블이 필요함. 한/영 전환이 어떤 키 조합으로 먹히는지는 태블릿에서 테스트해야 함.

### 엣지 복귀: 데드레코닝

UHID는 상대이동이라 호스트가 안드 커서의 실제 위치를 모름. 그래서 추정 좌표를 따로 들고 있다가 복귀를 판정함. 호스트 추정 x̂과 실제 커서 x는 이렇게 움직임.

```latex
\hat x_{k+1}=\operatorname{clip}_{[0,W]}\left(\hat x_k+\alpha\,\Delta x_k\right),\qquad x_{k+1}=\operatorname{clip}_{[0,W]}\left(x_k+g(v_k)\,\Delta x_k\right)
```

Δx는 HID 카운트, W는 태블릿 화면 폭(px), α는 호스트 게인, g(v)는 속도에 따라 변하는 안드 포인터 가속 게인이고 g\_min ≤ g ≤ g\_max임.

**(a) 진입할 때 오차 리셋.** 넘어가는 순간 Δx = −M (M ≥ W / g\_min)을 보내면 커서가 벽에 박혀서 오차가 0이 됨. 리포트 하나의 최대 이동량을 넘으면 여러 리포트로 나눠 보냄.

```latex
x=\max\left(0,\;x-gM\right)=0\quad\left(\because\;gM\ge g_{\min}M\ge W\ge x\right),\qquad \hat x\leftarrow 0\;\Rightarrow\; e\equiv x-\hat x=0
```

**(b) 오차 상한.** 두 좌표 모두 \[0, W\] 안에 갇혀 있어서 항상 |e\_k| ≤ W임.

**(c) 복귀 판정.** x̂가 0에 붙은 시점을 k₀라 하고, 그때부터 왼쪽으로 더 민 누적량을 S로 둠. 중간에 오른쪽으로 움직이면 S = 0으로 리셋함. 이 구간에서 실제 커서는 매 스텝 최소 g\_min |Δx|씩 왼쪽으로 감.

```latex
S=\sum_{j\ge k_0}\lvert\Delta x_j\rvert,\qquad x\le\max\left(0,\;x_{k_0}-g_{\min}S\right),\qquad x_{k_0}=e_{k_0}+\underbrace{\hat x_{k_0}}_{=0}\le W
```

```latex
\therefore\quad S\ge P\equiv\frac{W}{g_{\min}}\;\Longrightarrow\;x=0\ \text{(보장)}
```

문제는 화면 한 폭만큼 벽을 더 밀어야 해서 UX가 나쁘다는 거임.

**(d) 가속을 끄면 오차가 사라짐.** g ≡ α이면 두 점화식은 초기값, 입력, clip까지 같아서 귀납적으로 모든 k에 대해 x\_k = x̂\_k가 됨. 그러면 P는 손떨림 방지용 몇 카운트면 충분함.

- 태블릿에 포인터 가속 끄는 설정이 있으면 끄고, α = W / N으로 캨리브레이션함. N은 커서를 왼쪽 끝에서 오른쪽 끝까지 미는 데 든 카운트임.
- 못 끄면 P를 타협값으로 두고 복귀 단축키를 같이 씀.

## 사이드카 상세

우분투가 가상 모니터를 하나 만들고, 그 화면을 H.264로 태블릿에 보내고, 태블릿의 펜·터치를 다시 그 모니터 좌표로 돌려줌. 와이파이 위주라 지연 관리가 제일 중요함.

### 화면 (노트북 → 태블릿)

1. Mutter ScreenCast D-Bus에서 CreateSession → RecordVirtual을 부르고, PipewireStreamAdded 시그널로 스트림 ID를 받은 다음 Start함([Mirror Hall, FOSDEM 2025](https://fosdem.org/2025/events/attachments/fosdem-2025-4527-mirror-hall-building-virtual-network-displays-to-bridge-mobile-and-desktop/slides/237069/Mirror_Ha_YdapQ69.pdf)).
2. 해상도는 PipeWire 포맷 협상으로 정함. Mirror Hall 예시는 PipeWire 소스에 1280x720 caps 필터를 걸고, TethrLink는 높이를 노트북 모니터에, 비율을 태블릿 패널에 맞춤([TethrLink](https://snapupdates.popey.com/snap/tethrlink)).
3. gstreamer-rs 파이프라인: pipewiresrc → VA-API H.264 저지연 인코딩(B프레임 끄고 인트라 리프레시) → QUIC 영상 스트림. 하드웨어 인코더가 없으면 소프트웨어로 내려감.
4. 태블릿은 MediaCodec 저지연 디코딩 → SurfaceView로 표시함.

### 입력 (태블릿 → 노트북)

- **손가락 터치**: 가상 모니터 기준 절대좌표 포인터/터치로 주입함.
- **S펜**: MotionEvent에서 필압, 기울기, 지우개, 호버, 버튼을 뽑아 uinput 가상 펜에 씀. GNOME 태블릿 설정으로 가상 모니터에 매핑함.
- **팜 리젝션**: 펜이 가까이 있으면 손가락을 무시함. 안드가 제스처 도중 손가락을 손바닥으로 재분류하면 호스트 쪽 눌림을 떼줘야 함. UScreen도 1.2.5에서 같은 버그를 고쳤음([UScreen](https://github.com/majmichu1/UScreen/releases)).

### 지연 예산

UScreen 실측으로 와이파이 중앙값은 USB와 비슷하지만, p95는 약 78.6 ms로 USB(25.3 ms)보다 훨씬 나쁨. 60 fps 프레임으로 바꾸면 이렇게 됨.

```latex
\frac{78.6\ \text{ms}}{16.7\ \text{ms/frame}}\approx 4.7\ \text{frame}\qquad\text{vs}\qquad\frac{25.3\ \text{ms}}{16.7\ \text{ms/frame}}\approx 1.5\ \text{frame}
```

느린 5% 프레임에서 펜 끝이 4\~5프레임 늦게 따라옴. 필기할 때 바로 체감되니까 대책을 처음부터 넣음.

- **입력 우선**: 입력 스트림을 영상과 분리해서 최우선으로 보냄.
- **로컬 잉크 프리뷰**: 태블릿이 펜 궁적을 임시로 먼저 그려두고, 노트북 프레임이 도착하면 지움.
- **UDP 계열 전송**: Mirror Hall도 UDP가 TCP보다 지연이 낮지만 연결이 나빠지면 깨짐이 생긴다고 정리함. 그래서 영상은 QUIC datagram으로 보내고 손실은 인트라 리프레시로 복구함.
- **네트워크 세팅**: 5/6 GHz를 쓰고, 태블릿 와이파이 절전을 끄고, USB가 꽂히면 자동 승격함.

## 액정 타블렛 모드 (M6, 마지막 단계)

확장 액정은 사이드카(M3)와 S펜(M4)이 끝나면 이미 됨. M6에선 미러 액정과 판타블렛 모드를 추가하고, 그림 그리는 데 필요한 기능을 다듬음.

| 모드 | 태블릿 화면 | 펜 매핑 대상 | 구현 |
| --- | --- | --- | --- |
| 확장 액정 | 가상 모니터(새 화면) | 그 가상 모니터 | M3–M4에서 완성됨 |
| 미러 액정 | 노트북 화면 복제 | 노트북 화면 | RecordVirtual 대신 실제 모니터를 캐프처(Mutter ScreenCast RecordMonitor)하고 레터박스 좌표 변환 |
| 판타블렛 | 꺼짐 또는 검정 | 노트북 화면 | 영상 없이 펜만 보냄. 와이파이에서도 지연이 적음 |

### 미러 모드 좌표 변환

노트북 화면이 W\_l × H\_l, 태블릿이 W\_t × H\_t이면 비율을 유지한 채 가운데에 맞추고, 펜 좌표 (u, v)를 노트북 좌표로 바꿈. 레터박스 영역에 찍힌 입력은 버림.

```latex
s=\min\left(\frac{W_t}{W_l},\ \frac{H_t}{H_l}\right),\qquad o_x=\frac{W_t-sW_l}{2},\qquad o_y=\frac{H_t-sH_l}{2}
```

```latex
x=\frac{u-o_x}{s},\qquad y=\frac{v-o_y}{s}
```

예를 들어 노트북 1920×1080, 태블릿 2560×1600이면 s = min(1.333, 1.481) = 1.333, o\_x = 0, o\_y = (1600 − 1440)/2 = 80임. 그래서 위아래에 80 px씩 띠가 생김. 확장 모드는 가상 모니터 비율을 태블릿에 맞추니까 이 변환이 필요 없음.

### 그림용 기능

- **펜 버튼 매핑**: S펜 사이드 버튼을 우클릭이나 지우개 토글로 설정함. S펜은 지우개 끝이 없어서 버튼으로 대신함.
- **필압 곡선**: 앱에서 p′ = p^γ로 보정함. γ < 1이면 살살 눌러도 진하게 나옴. GNOME 와콤 설정은 libwacom이 아는 장치에만 적용돼서 직접 처리할 가능성이 큼.
- **화면 익스프레스키**: 태블릿 화면 옆에 실행취소, 브러시 크기 같은 단축키 버튼 바를 띄움.
- **회전**: 가로/세로를 바꾸면 화면 방향과 펜 좌표가 같이 돌아감.

**지연**: 그림 그릴 때는 USB를 권장 모드로 안내함. 와이파이 p95는 약 78.6 ms, USB는 25.3 ms라서([UScreen](https://github.com/majmichu1/UScreen/releases)) 브러시 작업에선 차이가 바로 느껴짐.

## 연결·페어링·보안

와이파이에서 mDNS로 찾고 QR로 한 번 페어링하면, 이후엔 자동으로 재연결함. 모든 트래픽은 페어링 때 교환한 키로 인증한 QUIC 연결 하나로 다님.

- **발견**: 데몬이 mDNS로 서비스를 광고하고 태블릿 앱이 찾음.
- **페어링**: 노트북이 QR(호스트 공개키 지문 + 일회용 토큰)을 띄우고 태블릿이 스캔함. 서로 공개키를 저장하고 이후엔 상호 인증함.
- **채널**: QUIC(quinn) 연결 하나에 스트림을 분리함.

| 스트림 | 내용 | 전송 방식 |
| --- | --- | --- |
| 제어 | 모드 전환, 화면 배치, 연결 상태, 배터리 | 신뢰 스트림 |
| 입력 | UC HID 리포트, 사이드카 펜·터치 | 신뢰 스트림, 최우선 |
| 영상 | 사이드카 H.264 | datagram |
| 클립보드·파일 | 텍스트, 이미지, 파일 | 신뢰 스트림, 낮은 우선순위 |

**네트워크 fallback**: 학교·회사 와이파이(eduroam 같은)는 기기 간 통신이나 mDNS를 막는 경우가 많음. 그래서 같은 AP → 노트북 핫스팟 → USB(adb reverse 또는 USB 테더링) 순으로 내려감. Wi-Fi Direct는 나중에 추가함.

**보안**

- 무선 ADB 인증을 우회하는 CVE-2026-0073은 2026년 5월 보안패치에서 막혔음([Android Authority](https://androidauthority.com/google-android-on-device-adb-changes-discussion-3691371)). 태블릿 보안패치가 그 이후인지 확인하고, 공용 와이파이에선 무선 디버깅을 켜두지 않음.
- Mirror Hall은 영상 스트림을 암호화하지 않으니 코드를 참고해도 전송부는 그대로 쓰지 않음.
- InputCapture·ScreenCast 포털 권한 다이얼로그는 GUI에서 승인해야 함. Deskflow 메인테이너도 26.04에서 같은 안내를 함([Deskflow 논의](https://github.com/deskflow/deskflow/discussions/7499)).

## 레포 구조

Rust 워크스페이스, 안드 프로젝트, GNOME 확장을 한 레포에 둠. 이름 `tabula`는 가칭임. 노트북과 태블릿이 같은 메시지 스키마(`proto/`)를 공유해서 프로토콜이 어긋나지 않게 함.

```text
tabula/
├── Cargo.toml              # Rust 워크스페이스
├── proto/                  # 와이어 포맷 정의 (예: protobuf) — Rust·Kotlin 공용
├── crates/
│   ├── tabula-proto/       # proto에서 생성한 메시지, 버전 협상
│   ├── tabula-net/         # mDNS, QR 페어링, QUIC(quinn) 채널
│   ├── tabula-capture/     # InputCapture 포털(ashpd) + libei(reis)
│   ├── tabula-uc/          # UC 상태머신, 화면 배치, 데드레코닝, HID 리포트
│   ├── tabula-display/     # Mutter RecordVirtual, gstreamer-rs 인코딩
│   ├── tabula-pen/         # uinput 가상 펜, GNOME 태블릿 매핑
│   ├── tabula-clip/        # 포털 클립보드, 파일 전송
│   └── tabulad/            # 데몬 바이너리, D-Bus 인터페이스
├── android/
│   ├── app/                # Kotlin UI, 페어링, 사이드카 렌더러, 펜 입력
│   └── privileged/         # Shizuku UserService·adb 서버 공용: UHID, 클립보드
├── gnome-extension/        # 빠른 설정 토글 (GJS, GNOME 50)
└── packaging/              # .deb, uinput udev 규칙, systemd 유저 유닛
```

`android/privileged/`는 Shizuku로 띄우든 노트북이 adb로 띄우든 같은 코드가 돌게 만듦. 권한 획득 경로만 갈아끼우면 됨.

## 로드맵

공통 골격(M0) → UC(M1–M2) → 사이드카(M3–M4) → 통합·배포(M5) → 액정 타블렛 모드(M6) 순서로 감. 날짜는 안 박고, 각 단계는 오른쪽 완료 기준을 통과해야 다음으로 넘어감.

&#91;embedded content: 로드맵 · 6단계, 단계별 완료 기준\]

펜 매핑은 M4 일이지만 제일 큰 리스크라서 M1 도중에 스파이크로 먼저 확인함. 여기서 막히면 M3–M4 설계를 바꿈.

## 리스크와 스파이크

제일 위험한 건 GNOME에서 펜 필압 매핑이 안 되는 경우임. 그래서 UC를 만드는 M1 도중에 스파이크 1을 먼저 돌려봄.

| 리스크 | 터지면 | 대응 |
| --- | --- | --- |
| GNOME이 uinput 가상 펜을 가상 모니터에 매핑 못 함 | 사이드카 필기가 안 됨 | **스파이크 1** (M1 중 1\~2일): uinput 펜 장치를 만들고 GNOME 설정에 태블릿으로 뜨는지, RecordVirtual 모니터에 매핑되는지 확인. 실패하면 필압 없는 절대좌표 모드로 타협하고 다른 경로를 조사함. M6 미러·판타블렛 모드를 위해 노트북 실제 모니터에 매핑되는지도 같이 봄 |
| 와이파이 꼬리 지연 | 펜 끝이 4\~5프레임 늦음 | **스파이크 2** (M3 초반): 펜 다운부터 프레임 도착까지 타임스탬프를 찍는 계측 도구를 먼저 만듦. 로컬 잉크, 입력 우선, USB 승격으로 대응함 |
| Shizuku 경로가 막힘(루프백 차단 정책) | 앱 혼자 shell 권한을 못 얻음 | 노트북이 adb로 띄우는 서버를 백업 경로로 계속 유지함 |
| 기기 간 통신을 막는 네트워크 | 연결 자체가 안 됨 | 핫스팟 → USB 순으로 fallback |
| 태블릿 포인터 가속을 못 끔 | 엣지 복귀를 잘못 판정함 | P를 타협값으로 두고 복귀 단축키를 같이 씀 |
| 제조사가 adb 권한을 제한함 | UHID 생성 실패 | MIUI·ColorOS 등은 개발자 옵션에 추가 설정이 필요함([Shizuku 가이드](https://shizuku.rikka.app/guide/setup/)). 갖고 있는 태블릿에서 먼저 확인함 |
| 포털 권한 다이얼로그가 세션마다 뜬 | 쓸 때마다 승인 눌러야 함 | 세션을 오래 유지하고, 권한 유지 방법은 M0에서 확인함 |

## 집에서 시작할 때 체크리스트

M0 들어가기 전에 환경부터 확인함. 위에서부터 차례대로 하면 됨.

**태블릿**

- [ ] 개발자 옵션과 무선 디버깅 켜기
- [ ] 보안패치 날짜가 2026년 5월 이후인지 확인
- [ ] Shizuku 설치하고 무선 디버깅으로 시작해보기
- [ ] 설정에 포인터 가속 끄는 옵션이 있는지 확인

**노트북**

- [ ] `echo $XDG_SESSION_TYPE` 결과가 `wayland`인지 확인
- [ ] 도구 설치: rustup, Android SDK + Gradle(또는 Android Studio), adb, GStreamer 개발 패키지(`libgstreamer1.0-dev`, `libgstreamer-plugins-base1.0-dev`), `vainfo`
- [ ] `vainfo`와 `gst-inspect-1.0 vah264enc`로 H.264 하드웨어 인코딩이 되는지 확인
- [ ] `scrcpy --no-video --no-audio -MK`로 UHID 조작 감 잡기

**네트워크**

- [ ] 집 와이파이에서 노트북↔태블릿 ping이 되는지, `avahi-browse -a`로 mDNS가 보이는지 확인
- [ ] 태블릿이 5 GHz 이상 대역에 붙어 있는지 확인

**시작**

- [ ] 레포 골격 만들기(레포 구조 참고) 후 M0 착수

## 참고 자료

- [Mirror Hall, FOSDEM 2025 슬라이드](https://fosdem.org/2025/events/attachments/fosdem-2025-4527-mirror-hall-building-virtual-network-displays-to-bridge-mobile-and-desktop/slides/237069/Mirror_Ha_YdapQ69.pdf): Mutter RecordVirtual로 가상 디스플레이를 만드는 D-Bus 호출 순서, GStreamer 인코딩
- [TethrLink](https://snapupdates.popey.com/snap/tethrlink): GNOME Wayland 가상 모니터 + H.264, USB 테더링, GPL-3.0
- [UScreen 릴리즈 노트](https://github.com/majmichu1/UScreen/releases): S펜 필압·기울기 전달, 와이파이와 USB 지연 실측 (KDE + EVDI)
- [Lan Mouse README](https://docs.rs/crate/lan-mouse/0.11.0/source/README.md): GNOME 45+에서 libei 캐프처, 원격 데스크톱 포털로 에뮬레이션
- [Shizuku 사용 설명서](https://shizuku.rikka.app/guide/setup/): 무선 디버깅 시작, 재부팅 후 재시작, 제조사별 adb 권한 제한
- [Android Authority: 온디바이스 ADB 제한 논의](https://androidauthority.com/google-android-on-device-adb-changes-discussion-3691371): 루프백 차단 제안, CVE-2026-0073
- [Deskflow 논의 #7499](https://github.com/deskflow/deskflow/discussions/7499): Wayland 요구사항, GNOME 50 InputCapture V2 클립보드, 26.04 권한 이슈

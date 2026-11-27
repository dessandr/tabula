#!/usr/bin/env bash
# tabula 개발 환경 점검.
# 호스트(우분투) 터미널에서 실행:  bash ~/projects/tabula/scripts/check-env.sh
# 결과는 레포 루트의 env-report.txt 에 저장됨 (git에는 안 올라감).
set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/env-report.txt"

section() { echo; echo "## $1"; }
# run "명령" [출력 줄 수]
run() {
  echo "\$ $1"
  bash -c "$1" 2>&1 | head -n "${2:-40}"
}

{
  echo "# tabula env report  $(date -Iseconds)"

  section "OS / 세션"
  run "grep -E '^(PRETTY_NAME|VERSION_ID)=' /etc/os-release"
  run "uname -r"
  echo "XDG_SESSION_TYPE=${XDG_SESSION_TYPE:-}"
  echo "XDG_CURRENT_DESKTOP=${XDG_CURRENT_DESKTOP:-}"
  run "gnome-shell --version"

  section "포털 인터페이스 버전 (InputCapture / ScreenCast / RemoteDesktop / Clipboard)"
  for iface in InputCapture ScreenCast RemoteDesktop Clipboard; do
    v=$(busctl --user get-property org.freedesktop.portal.Desktop \
          /org/freedesktop/portal/desktop org.freedesktop.portal.$iface version 2>&1)
    echo "$iface: $v"
  done
  run "dpkg-query -W -f='\${Package} \${Version}\n' xdg-desktop-portal xdg-desktop-portal-gnome 'libportal*' 'libei*' 2>/dev/null"

  section "Mutter ScreenCast (가상 모니터)"
  run "busctl --user introspect org.gnome.Mutter.ScreenCast /org/gnome/Mutter/ScreenCast" 20

  section "툴체인"
  run "rustc --version"
  run "cargo --version"
  run "rustup target list --installed"
  run "adb version" 5
  run "adb devices -l"
  run "scrcpy --version" 3
  run "java -version"
  echo "ANDROID_HOME=${ANDROID_HOME:-}  ANDROID_SDK_ROOT=${ANDROID_SDK_ROOT:-}"
  run "ls -d ~/Android/Sdk ~/Android/Sdk/ndk/* 2>&1"
  run "which cargo-ndk gradle protoc"

  section "GStreamer / VA-API"
  run "gst-inspect-1.0 --version" 3
  run "gst-inspect-1.0 vah264enc | head -n 12"
  run "gst-inspect-1.0 vah264lpenc | head -n 5"
  run "gst-inspect-1.0 pipewiresrc | head -n 5"
  run "vainfo" 60

  section "개발 패키지 (pkg-config)"
  for p in gstreamer-1.0 gstreamer-app-1.0 gstreamer-video-1.0 libpipewire-0.3 libei-1.0 dbus-1; do
    printf '%s: ' "$p"; pkg-config --modversion "$p" 2>&1
  done

  section "입력 장치 권한"
  run "ls -l /dev/uinput /dev/uhid"
  run "id"
  run "ls /dev/input/by-id 2>&1 | head -n 20"

  section "네트워크"
  run "ip -brief addr"
  run "nmcli -t -f DEVICE,TYPE,STATE,CONNECTION dev"
  run "nmcli -t -f ACTIVE,SSID,CHAN,FREQ,SIGNAL dev wifi 2>/dev/null | grep '^yes'"
  run "timeout 6 avahi-browse -a -t -p 2>&1 | head -n 20"

  section "GPU"
  run "lspci -nn | grep -Ei 'vga|3d|display'"
} > "$OUT" 2>&1

echo "리포트 저장: $OUT"

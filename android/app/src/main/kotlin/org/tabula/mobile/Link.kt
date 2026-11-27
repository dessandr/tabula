package org.tabula.mobile

import android.app.Application
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.tabula.mobile.core.CoreListener
import org.tabula.mobile.core.HostInfo
import org.tabula.mobile.core.HostMode
import org.tabula.mobile.core.LinkState
import org.tabula.mobile.core.TabulaCore

/**
 * 앱 전체에 하나. Rust 코어를 들고 있고 상태를 StateFlow로 내보냄.
 *
 * 연결 유지·재접속·저장은 전부 코어가 함. 여기선 콜백(Rust 스레드)을 StateFlow로 옮기기만 함.
 */
class Link(app: Application) : CoreListener {
  private val _state = MutableStateFlow<LinkState>(LinkState.Stopped)
  val state: StateFlow<LinkState> = _state.asStateFlow()

  private val _mode = MutableStateFlow(HostMode.OFF)
  val mode: StateFlow<HostMode> = _mode.asStateFlow()

  /** 마지막 왕복 시간(ms). 연결 안 돼 있으면 null. */
  private val _rtt = MutableStateFlow<Double?>(null)
  val rtt: StateFlow<Double?> = _rtt.asStateFlow()

  private val _host = MutableStateFlow<HostInfo?>(null)
  val host: StateFlow<HostInfo?> = _host.asStateFlow()

  /** 사용자가 "연결 끊기"를 눌렀으면 앱을 다시 열어도 자동으로 붙지 않음 (프로세스 동안만 기억) */
  @Volatile var userStopped = false

  val core: TabulaCore =
    TabulaCore(
      dataDir = app.filesDir.absolutePath,
      deviceName = DeviceInfo.name(app),
      appVersion = "android ${BuildConfig.VERSION_NAME}",
      screen = DeviceInfo.screen(app),
      listener = this,
    )

  init {
    _host.value = core.pairedHost()
  }

  // ── CoreListener (Rust 스레드에서 불림) ──

  override fun onState(state: LinkState) {
    Log.i(TAG, "state: $state")
    _state.value = state
    if (state !is LinkState.Connected) _rtt.value = null
    // 페어링 성공·해제 때 바뀜
    _host.value = core.pairedHost()
  }

  override fun onMode(mode: HostMode) {
    Log.i(TAG, "mode: $mode")
    _mode.value = mode
  }

  override fun onRtt(millis: Double) {
    _rtt.value = millis
  }

  companion object {
    const val TAG = "tabula"
  }
}

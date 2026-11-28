package org.tabula.mobile

import android.content.ComponentName
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.IBinder
import android.util.Log
import kotlin.concurrent.thread
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.tabula.mobile.privileged.IInjectorService
import org.tabula.mobile.privileged.InjectorUserService
import rikka.shizuku.Shizuku

/**
 * Shizuku로 shell 권한 입력 주입기를 띄움 (설계 결정 1의 메인 경로).
 *
 * Shizuku가 켜져 있고 권한을 받았으면 [InjectorUserService]를 shell 권한 프로세스로 띄우고,
 * 받은 포트·토큰을 Rust 코어에 넘김. 그러면 노트북 adb 없이도 유니버설 컨트롤이 됨.
 * Shizuku가 없거나 꺼져 있으면 노트북이 adb로 띄우는 백업 경로를 씀.
 */
object ShizukuBridge {
  enum class State {
    /** Shizuku가 안 깔렸거나 안 켜짐 (노트북 adb 경로를 씀) */
    NOT_RUNNING,
    /** Shizuku는 켜졌는데 이 앱에 권한을 안 줌 */
    NO_PERMISSION,
    CONNECTING,
    READY,
    FAILED,
  }

  private const val REQUEST_CODE = 4707
  private val _state = MutableStateFlow(State.NOT_RUNNING)
  val state: StateFlow<State> = _state.asStateFlow()

  private lateinit var link: Link
  private var bound = false

  private val args by lazy {
    Shizuku.UserServiceArgs(ComponentName(BuildConfig.APPLICATION_ID, InjectorUserService::class.java.name))
      .processNameSuffix("injector")
      // 앱이 죽으면 같이 끝나게 (만든 가상 장치도 사라짐)
      .daemon(false)
      .debuggable(BuildConfig.DEBUG)
      .version(BuildConfig.VERSION_CODE)
  }

  private val connection =
    object : ServiceConnection {
      override fun onServiceConnected(name: ComponentName, binder: IBinder?) {
        if (binder == null || !binder.pingBinder()) {
          fail("injector service binder is dead")
          return
        }
        val service = IInjectorService.Stub.asInterface(binder)
        // 다른 프로세스로 가는 호출이라 메인 스레드를 막지 않게
        thread(name = "shizuku-injector") {
          runCatching { service.start() }
            .onSuccess { reply ->
              val (port, token) = reply.trim().split(" ", limit = 2)
              link.core.useLocalInjector(port.toUShort(), token)
              Log.i(Link.TAG, "Shizuku injector on 127.0.0.1:$port")
              _state.value = State.READY
            }
            .onFailure { fail("injector start failed: $it") }
        }
      }

      override fun onServiceDisconnected(name: ComponentName) {
        Log.w(Link.TAG, "Shizuku injector service disconnected")
        bound = false
        link.core.clearLocalInjector()
        refresh()
      }
    }

  fun init(link: Link) {
    this.link = link
    Shizuku.addBinderReceivedListenerSticky { refresh() }
    Shizuku.addBinderDeadListener {
      bound = false
      link.core.clearLocalInjector()
      _state.value = State.NOT_RUNNING
    }
    Shizuku.addRequestPermissionResultListener { code, _ -> if (code == REQUEST_CODE) refresh() }
  }

  /** Shizuku 권한 창을 띄움 (권한이 없을 때 화면의 버튼이 부름) */
  fun requestPermission() {
    if (Shizuku.pingBinder()) Shizuku.requestPermission(REQUEST_CODE)
  }

  private fun refresh() {
    if (!Shizuku.pingBinder()) {
      _state.value = State.NOT_RUNNING
      return
    }
    if (Shizuku.isPreV11()) {
      fail("Shizuku is too old (pre-v11)")
      return
    }
    if (Shizuku.checkSelfPermission() != PackageManager.PERMISSION_GRANTED) {
      _state.value = State.NO_PERMISSION
      return
    }
    if (bound) return
    _state.value = State.CONNECTING
    bound = true
    runCatching { Shizuku.bindUserService(args, connection) }.onFailure {
      bound = false
      fail("bindUserService failed: $it")
    }
  }

  private fun fail(why: String) {
    Log.w(Link.TAG, "Shizuku: $why")
    _state.value = State.FAILED
  }
}

package org.tabula.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.hardware.display.DisplayManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.tabula.mobile.core.LinkState

/**
 * 노트북과의 연결을 백그라운드에서도 유지하는 포그라운드 서비스.
 *
 * 하는 일: 알림 띄우기, mDNS용 MulticastLock, 배터리·화면 회전·네트워크 변화를 코어에 전달.
 * 연결 자체는 코어가 함. 페어링이 풀리면 스스로 멈춤.
 */
class LinkService : Service() {
  private val scope = MainScope()
  private var multicast: WifiManager.MulticastLock? = null

  private val batteryReceiver =
    object : BroadcastReceiver() {
      override fun onReceive(context: Context, intent: Intent) {
        val (pct, charging) = DeviceInfo.battery(intent)
        link.core.setBattery(pct, charging)
      }
    }

  private val displayListener =
    object : DisplayManager.DisplayListener {
      override fun onDisplayChanged(displayId: Int) {
        val s = DeviceInfo.screen(this@LinkService)
        Log.d(Link.TAG, "display changed: $s")
        link.core.setScreen(s)
      }

      override fun onDisplayAdded(displayId: Int) {}

      override fun onDisplayRemoved(displayId: Int) {}
    }

  private val networkCallback =
    object : ConnectivityManager.NetworkCallback() {
      // 와이파이가 다시 붙으면 백오프 기다리지 말고 바로 시도
      override fun onAvailable(network: Network) = link.core.retryNow()
    }

  override fun onCreate() {
    super.onCreate()
    createChannel()
    startForeground(NOTIFICATION_ID, notification(link.state.value), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)

    multicast =
      getSystemService(WifiManager::class.java).createMulticastLock("tabula-mdns").apply {
        setReferenceCounted(false)
        acquire()
      }
    ContextCompat.registerReceiver(
        this,
        batteryReceiver,
        IntentFilter(Intent.ACTION_BATTERY_CHANGED),
        ContextCompat.RECEIVER_NOT_EXPORTED,
      )
      // sticky라 등록하자마자 현재 값이 옴
      ?.let { batteryReceiver.onReceive(this, it) }
    getSystemService(DisplayManager::class.java).registerDisplayListener(displayListener, Handler(Looper.getMainLooper()))
    getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(networkCallback)

    scope.launch {
      link.state.collect { state ->
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(state))
        if (state is LinkState.Unpaired) stopSelf()
      }
    }
    link.core.start()
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

  override fun onDestroy() {
    // 페어링이 풀려서 멈추는 거면 그 이유(상태)를 덮어쓰지 않음
    if (link.state.value !is LinkState.Unpaired) link.core.stop()
    scope.cancel()
    unregisterReceiver(batteryReceiver)
    getSystemService(DisplayManager::class.java).unregisterDisplayListener(displayListener)
    getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(networkCallback)
    multicast?.release()
    super.onDestroy()
  }

  override fun onBind(intent: Intent?): IBinder? = null

  private fun createChannel() {
    val ch = NotificationChannel(CHANNEL_ID, "노트북 연결", NotificationManager.IMPORTANCE_LOW)
    getSystemService(NotificationManager::class.java).createNotificationChannel(ch)
  }

  private fun notification(state: LinkState): Notification {
    val open =
      PendingIntent.getActivity(
        this,
        0,
        Intent(this, MainActivity::class.java),
        PendingIntent.FLAG_IMMUTABLE,
      )
    return Notification.Builder(this, CHANNEL_ID)
      .setSmallIcon(R.drawable.ic_launcher_foreground)
      .setContentTitle(stateTitle(state))
      .setContentText(stateDetail(state))
      .setContentIntent(open)
      .setOngoing(true)
      .build()
  }

  companion object {
    private const val CHANNEL_ID = "link"
    private const val NOTIFICATION_ID = 1

    fun start(ctx: Context) = ctx.startForegroundService(Intent(ctx, LinkService::class.java))

    fun stop(ctx: Context) = ctx.stopService(Intent(ctx, LinkService::class.java))
  }
}

fun stateTitle(s: LinkState): String =
  when (s) {
    is LinkState.Connected -> "${s.hostName}에 연결됨"
    is LinkState.Connecting -> "${s.hostName} 찾는 중…"
    is LinkState.Retrying -> "${s.hostName} 연결 안 됨"
    is LinkState.Unpaired -> "페어링된 노트북 없음"
    LinkState.Stopped -> "연결 꺼짐"
  }

fun stateDetail(s: LinkState): String? =
  when (s) {
    is LinkState.Retrying -> "${s.reason} · ${s.inSecs}초 뒤 다시 시도"
    is LinkState.Unpaired -> s.reason ?: "노트북에서 tabulad pair 후 QR을 스캔하세요"
    else -> null
  }

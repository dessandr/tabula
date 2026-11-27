package org.tabula.mobile

import android.content.Context
import android.content.Intent
import android.hardware.display.DisplayManager
import android.os.BatteryManager
import android.os.Build
import android.provider.Settings
import android.view.Display
import android.view.Surface
import org.tabula.mobile.core.Screen

/** 노트북에 알려줄 기기 정보. 서비스에서도 쓰니까 Activity 없이 구함. */
object DeviceInfo {
  /** 설정 > 휴대전화 정보의 기기 이름. 없으면 모델명. */
  fun name(ctx: Context): String =
    Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
      ?: Build.MODEL

  /** 지금 방향 기준의 화면 크기(px)와 회전. */
  fun screen(ctx: Context): Screen {
    val display = ctx.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
    val mode = display.mode // 물리 해상도, 기본 방향 기준
    val rotation = display.rotation
    val sideways = rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270
    val w = if (sideways) mode.physicalHeight else mode.physicalWidth
    val h = if (sideways) mode.physicalWidth else mode.physicalHeight
    return Screen(
      widthPx = w.toUInt(),
      heightPx = h.toUInt(),
      densityDpi = ctx.resources.configuration.densityDpi.toUInt(),
      rotationDeg = (rotation * 90).toUShort(),
    )
  }

  /** ACTION_BATTERY_CHANGED 인텐트에서 (퍼센트, 충전 중) */
  fun battery(intent: Intent): Pair<UByte?, Boolean> {
    val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
    val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
    val pct = if (level >= 0 && scale > 0) (level * 100 / scale).toUByte() else null
    val plugged = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0
    return pct to plugged
  }
}

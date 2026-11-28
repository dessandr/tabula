package org.tabula.mobile

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import org.tabula.mobile.core.CoreException
import org.tabula.mobile.core.HostMode
import org.tabula.mobile.core.LinkState

class MainActivity : ComponentActivity() {
  /** 권한 요청이 끝나면 할 일 (페어링 시작 또는 연결) */
  private var afterPermissions: (() -> Unit)? = null

  private val permissionLauncher =
    registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { granted ->
      if (granted[LOCAL_NETWORK] == false) {
        toast("로컬 네트워크 권한이 없으면 노트북에 연결할 수 없어요")
        afterPermissions = null
        return@registerForActivityResult
      }
      afterPermissions?.invoke()
      afterPermissions = null
    }

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    enableEdgeToEdge()
    setContent { TabulaTheme { MainScreen(onScan = ::scanQr, onPaste = ::pairWith) } }
    // 화면 회전 등으로 다시 만들어질 때(savedInstanceState != null)나 최근 앱에서 열 때도
    // 처음 열린 딥링크 인텐트가 그대로 다시 옴. 그때마다 페어링하면 안 됨.
    val fromHistory = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
    if (savedInstanceState == null && !fromHistory) handleDeepLink(intent)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    handleDeepLink(intent)
  }

  override fun onStart() {
    super.onStart()
    // 페어링돼 있으면 앱을 열 때마다 연결 확인 (재시도 대기 중이면 바로 시도).
    // 사용자가 직접 끊은 거면 그대로 둠.
    if (link.host.value != null && !link.userStopped && link.state.value !is LinkState.Connected) connect()
  }

  /** 기본 카메라로 QR을 찍으면 `tabula://pair?...`로 열림 */
  private fun handleDeepLink(intent: Intent?) {
    val uri = intent?.data ?: return
    if (uri.scheme == "tabula") pairWith(uri.toString())
  }

  private fun scanQr() {
    val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
    GmsBarcodeScanning.getClient(this, options)
      .startScan()
      .addOnSuccessListener { code -> code.rawValue?.let(::pairWith) }
      .addOnFailureListener { e -> toast("QR 스캐너를 열 수 없어요: ${e.message}") }
  }

  private fun pairWith(uri: String) =
    withPermissions {
      try {
        link.core.pair(uri.trim())
        link.userStopped = false
        LinkService.start(this)
      } catch (e: CoreException) {
        toast(e.message ?: "페어링 QR이 아니에요")
      }
    }

  fun connect() =
    withPermissions {
      link.userStopped = false
      LinkService.start(this)
      link.core.start()
    }

  private fun withPermissions(then: () -> Unit) {
    val missing = requiredPermissions().filter { ContextCompat.checkSelfPermission(this, it) != PackageManager.PERMISSION_GRANTED }
    if (missing.isEmpty()) {
      then()
    } else {
      afterPermissions = then
      permissionLauncher.launch(missing.toTypedArray())
    }
  }

  private fun toast(msg: String) = Toast.makeText(this, msg, Toast.LENGTH_LONG).show()

  companion object {
    /** Manifest.permission.ACCESS_LOCAL_NETWORK (API 37) */
    private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"

    private fun requiredPermissions(): List<String> = buildList {
      if (Build.VERSION.SDK_INT >= 33) add(Manifest.permission.POST_NOTIFICATIONS)
      if (Build.VERSION.SDK_INT >= 37) add(LOCAL_NETWORK)
    }
  }
}

@Composable
private fun MainScreen(onScan: () -> Unit, onPaste: (String) -> Unit) {
  val ctx = LocalContext.current
  val link = ctx.link
  val state by link.state.collectAsStateWithLifecycle()
  val mode by link.mode.collectAsStateWithLifecycle()
  val rtt by link.rtt.collectAsStateWithLifecycle()
  val host by link.host.collectAsStateWithLifecycle()
  val shizuku by ShizukuBridge.state.collectAsStateWithLifecycle()
  var pasting by remember { mutableStateOf(false) }
  var confirmingForget by remember { mutableStateOf(false) }

  Scaffold { padding ->
    Column(
      modifier = Modifier.fillMaxSize().padding(padding).padding(24.dp),
      horizontalAlignment = Alignment.CenterHorizontally,
      verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
      Text("tabula", style = MaterialTheme.typography.headlineMedium)

      Card(modifier = Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
          Text(stateTitle(state), style = MaterialTheme.typography.titleLarge)
          stateDetail(state)?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
          host?.let { Text("노트북: ${it.name} (지문 ${it.fingerprintShort})", style = MaterialTheme.typography.bodyMedium) }
          if (state is LinkState.Connected) {
            Text("모드: ${modeLabel(mode)}", style = MaterialTheme.typography.bodyMedium)
            rtt?.let { Text("지연: %.1f ms".format(it), style = MaterialTheme.typography.bodyMedium) }
          }
          if (host != null) {
            Text("입력: ${shizukuLabel(shizuku)}", style = MaterialTheme.typography.bodyMedium)
            if (shizuku == ShizukuBridge.State.NO_PERMISSION) {
              OutlinedButton(onClick = { ShizukuBridge.requestPermission() }) { Text("Shizuku 권한 허용") }
            }
          }
        }
      }

      Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Button(onClick = onScan) { Text(if (host == null) "QR 스캔해서 페어링" else "다른 노트북과 페어링") }
        OutlinedButton(onClick = { pasting = true }) { Text("URI 붙여넣기") }
      }

      if (host != null) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
          when (state) {
            LinkState.Stopped -> Button(onClick = { (ctx as MainActivity).connect() }) { Text("연결") }
            else ->
              OutlinedButton(
                onClick = {
                  link.userStopped = true
                  LinkService.stop(ctx)
                }
              ) {
                Text("연결 끊기")
              }
          }
          // "연결 끊기" 바로 옆이라 잘못 누르기 쉬워서 한 번 더 물어봄
          TextButton(onClick = { confirmingForget = true }) { Text("페어링 해제") }
        }
      }
    }
  }

  if (pasting) PasteDialog(onDismiss = { pasting = false }, onSubmit = { pasting = false; onPaste(it) })
  if (confirmingForget) {
    AlertDialog(
      onDismissRequest = { confirmingForget = false },
      title = { Text("페어링을 해제할까요?") },
      text = {
        Text(
          "이 태블릿에서 ${host?.name ?: "노트북"} 정보를 지워요. 다시 쓰려면 노트북에서 " +
            "tabulad pair로 QR을 새로 띄워야 해요. 노트북 쪽 목록은 tabulad forget으로 따로 지워요."
        )
      },
      confirmButton = {
        // Unpaired가 되면 서비스는 알아서 멈춤
        TextButton(
          onClick = {
            confirmingForget = false
            link.core.forget()
          }
        ) {
          Text("해제")
        }
      },
      dismissButton = { TextButton(onClick = { confirmingForget = false }) { Text("취소") } },
    )
  }
}

@Composable
private fun PasteDialog(onDismiss: () -> Unit, onSubmit: (String) -> Unit) {
  var text by remember { mutableStateOf("") }
  AlertDialog(
    onDismissRequest = onDismiss,
    title = { Text("페어링 URI") },
    text = {
      OutlinedTextField(
        value = text,
        onValueChange = { text = it },
        placeholder = { Text("tabula://pair?...") },
        singleLine = false,
      )
    },
    confirmButton = { TextButton(onClick = { onSubmit(text) }, enabled = text.isNotBlank()) { Text("페어링") } },
    dismissButton = { TextButton(onClick = onDismiss) { Text("취소") } },
  )
}

private fun shizukuLabel(s: ShizukuBridge.State) =
  when (s) {
    ShizukuBridge.State.READY -> "Shizuku (노트북 adb 필요 없음)"
    ShizukuBridge.State.CONNECTING -> "Shizuku 연결 중…"
    ShizukuBridge.State.NO_PERMISSION -> "Shizuku 권한이 필요해요"
    ShizukuBridge.State.FAILED -> "Shizuku 오류 — 노트북 adb로 대신"
    ShizukuBridge.State.NOT_RUNNING -> "노트북 adb (Shizuku가 꺼져 있음)"
  }

private fun modeLabel(m: HostMode) =
  when (m) {
    HostMode.OFF -> "꺼짐"
    HostMode.UNIVERSAL_CONTROL -> "유니버설 컨트롤"
    HostMode.SIDECAR -> "사이드카"
  }

@Composable
private fun TabulaTheme(content: @Composable () -> Unit) {
  val ctx = LocalContext.current
  val dark = isSystemInDarkTheme()
  val scheme =
    when {
      Build.VERSION.SDK_INT >= 31 -> if (dark) dynamicDarkColorScheme(ctx) else dynamicLightColorScheme(ctx)
      dark -> darkColorScheme()
      else -> lightColorScheme()
    }
  MaterialTheme(colorScheme = scheme, content = content)
}

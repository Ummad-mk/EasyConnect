package com.easysystem.easyconnect

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.*
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.composed
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.heightIn
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.Executors

data class PeerItem(
    val deviceId: String,
    val name: String,
    val os: String,
    val lastAddr: String?,
    val alwaysReceive: Boolean,
    val receiveText: Boolean,
)

private object EcPalette {
    val LightBgTop = Color(0xFFF7F8FA)
    val LightBgBot = Color(0xFFEDF5F9)
    val LightCard = Color(0xD2EDF4F9)
    val LightTile = Color(0xD9EAF3F7)
    val LightBorder = Color(0xF5FFFFFF)
    val LightText = Color(0xFF39414D)
    val LightSub = Color(0xFF666F82)
    val LightAccent = Color(0xFF007C80)

    val DarkBgTop = Color(0xFF0C181E)
    val DarkBgBot = Color(0xFF0A171D)
    val DarkCard = Color(0xEA182A32)
    val DarkTile = Color(0xE01D353F)
    val DarkBorder = Color(0x9BB5CCD7)
    val DarkText = Color(0xFFEDF5F6)
    val DarkSub = Color(0xFFCDD6DE)
    val DarkAccent = Color(0xFF008F95)
    val DarkAqua = Color(0xFF67E4DA)
}

class MainActivity : ComponentActivity() {
    private val worker = Executors.newSingleThreadExecutor()
    private var multicastLock: WifiManager.MulticastLock? = null
    private var sharedUrisState = mutableStateOf<List<Uri>>(emptyList())
    private var sharedTextState = mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        captureShareIntent(intent)

        val stateDir = File(filesDir, "easyconnect").apply { mkdirs() }.absolutePath
        val inboxDir = DownloadInbox.spool(this).absolutePath

        val prefs = getSharedPreferences("easyconnect_ui", Context.MODE_PRIVATE)
        val hasSavedTheme = prefs.contains("dark_mode")

        if (Build.VERSION.SDK_INT >= 31) {
            splashScreen.setOnExitAnimationListener { splash ->
                if (prefs.getBoolean("reduceMotion", false)) splash.remove()
                else splash.animate().alpha(0f).setDuration(140).withEndAction { splash.remove() }.start()
            }
        }
        setContent {
            val sysDark = isSystemInDarkTheme()
            var isDark by remember {
                mutableStateOf(if (hasSavedTheme) prefs.getBoolean("dark_mode", sysDark) else sysDark)
            }
            androidx.compose.runtime.SideEffect {
                val controller = androidx.core.view.WindowCompat.getInsetsController(window, window.decorView)
                controller.isAppearanceLightStatusBars = !isDark
                controller.isAppearanceLightNavigationBars = !isDark
            }
            val lightColors = lightColorScheme(
                primary = EcPalette.LightAccent,
                onPrimary = Color.White,
                secondary = EcPalette.LightAccent,
                background = EcPalette.LightBgBot,
                onBackground = EcPalette.LightText,
                surface = EcPalette.LightCard,
                onSurface = EcPalette.LightText,
                onSurfaceVariant = EcPalette.LightSub,
            )
            val darkColors = darkColorScheme(
                primary = EcPalette.DarkAccent,
                onPrimary = Color.White,
                secondary = EcPalette.DarkAqua,
                background = EcPalette.DarkBgBot,
                onBackground = EcPalette.DarkText,
                surface = EcPalette.DarkCard,
                onSurface = EcPalette.DarkText,
                onSurfaceVariant = EcPalette.DarkSub,
            )
            MaterialTheme(colorScheme = if (isDark) darkColors else lightColors) {
                EasyConnectScreen(
                    stateDir = stateDir,
                    inboxDir = inboxDir,
                    worker = worker,
                    isDark = isDark,
                    onToggleTheme = { next ->
                        isDark = next
                        prefs.edit().putBoolean("dark_mode", next).apply()
                    },
                    sharedUris = sharedUrisState.value,
                    sharedText = sharedTextState.value,
                    onClearShared = {
                        sharedUrisState.value = emptyList()
                        sharedTextState.value = null
                    },
                    onMulticastNeeded = { enable -> setMulticastLock(enable) },
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        captureShareIntent(intent)
    }

    private fun captureShareIntent(intent: Intent?) {
        when (intent?.action) {
            Intent.ACTION_SEND -> {
                val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (uri != null) {
                    sharedUrisState.value = listOf(uri)
                } else {
                    sharedTextState.value = intent.getStringExtra(Intent.EXTRA_TEXT)
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                if (!uris.isNullOrEmpty()) {
                    sharedUrisState.value = uris
                }
            }
        }
    }

    private fun setMulticastLock(enable: Boolean) {
        if (enable) {
            if (multicastLock == null) {
                val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                multicastLock = wm?.createMulticastLock("easyconnect-mdns")?.apply {
                    setReferenceCounted(false)
                }
            }
            multicastLock?.takeIf { !it.isHeld }?.acquire()
        } else {
            multicastLock?.takeIf { it.isHeld }?.release()
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        setMulticastLock(false)
        worker.shutdown()
    }
}

@Composable
private fun EasyConnectScreen(
    stateDir: String,
    inboxDir: String,
    worker: java.util.concurrent.ExecutorService,
    isDark: Boolean,
    onToggleTheme: (Boolean) -> Unit,
    sharedUris: List<Uri>,
    sharedText: String?,
    onClearShared: () -> Unit,
    onMulticastNeeded: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    var deviceId by remember { mutableStateOf("...") }
    var deviceName by remember { mutableStateOf(Build.MODEL ?: "Android") }
    var statusText by remember { mutableStateOf("Ready") }
    var listenerPort by remember { mutableIntStateOf(0) }
    val prefs = remember { context.getSharedPreferences("easyconnect_ui", Context.MODE_PRIVATE) }
    fun save(key: String, value: Boolean) = prefs.edit().putBoolean(key, value).apply()
    var receive by remember { mutableStateOf(prefs.getBoolean("receive", true)) }
    var background by remember { mutableStateOf(prefs.getBoolean("background", false)) }
    var performance by remember { mutableStateOf(prefs.getBoolean("fast", true)) }
    var internal by remember { mutableStateOf(prefs.getBoolean("internal", false)) }
    var alerts by remember { mutableStateOf(prefs.getBoolean("alerts", true)) }
    var clipboard by remember { mutableStateOf(prefs.getBoolean("clipboard", true)) }
    var reduceMotion by remember { mutableStateOf(prefs.getBoolean("reduceMotion", false)) }
    var settingsPanel by remember { mutableStateOf<String?>(null) }
    var renameId by remember { mutableStateOf<String?>(null) }
    var draft by remember { mutableStateOf("") }
    var codeInput by remember { mutableStateOf("") }
    var serverAddress by remember { mutableStateOf("") }
    var manual by remember { mutableStateOf(false) }
    var foreground by remember { mutableStateOf(true) }
    var initialized by remember { mutableStateOf(false) }
    var stats by remember { mutableStateOf<SendStats?>(null) }
    val destination = if (internal) File(context.filesDir, "Received").absolutePath else inboxDir
    var easyClipId by remember { mutableStateOf(prefs.getString("easyclipPeer", null)) }
    var downloadAccess by remember { mutableStateOf(Build.VERSION.SDK_INT >= 29 ||
        context.checkSelfPermission(android.Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
            android.content.pm.PackageManager.PERMISSION_GRANTED) }
    val storageRequest = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        downloadAccess = it
        if (!it) statusText = "Downloads access denied. Files will be kept in EasyConnect."
    }
    LaunchedEffect(internal) {
        if (!internal && !downloadAccess && Build.VERSION.SDK_INT < 29) {
            storageRequest.launch(android.Manifest.permission.WRITE_EXTERNAL_STORAGE)
        }
    }
    val lifecycle = (context as ComponentActivity).lifecycle
    androidx.compose.runtime.DisposableEffect(lifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            when (event) {
                androidx.lifecycle.Lifecycle.Event.ON_START -> foreground = true
                androidx.lifecycle.Lifecycle.Event.ON_STOP -> foreground = false
                else -> Unit
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(performance) {
        val enabled = performance
        worker.execute { NativeBridge.nativeSetHighPerformance(enabled) }
    }
    var peers by remember { mutableStateOf<List<PeerItem>>(emptyList()) }
    val syncPeer = peers.firstOrNull { it.deviceId == easyClipId }
    EasyClipSync(if (clipboard) syncPeer else null, stateDir) { statusText = it }
    var pendingTarget by remember { mutableStateOf<PeerItem?>(null) }
    var pairingActive by remember { mutableStateOf(false) }
    var pairPrompt by remember { mutableStateOf<Pair<String, String>?>(null) }
    var offerPrompt by remember { mutableStateOf<Triple<String, Int, Long>?>(null) }
    var activeTab by androidx.compose.runtime.saveable.rememberSaveable { mutableIntStateOf(2) } // 0=Activity, 1=Transfers, 2=Send, 3=Devices, 4=Settings
    var search by remember { mutableStateOf("") }
    var days by remember { mutableIntStateOf(7) }
    var direction by remember { mutableIntStateOf(0) }
    var completedOnly by remember { mutableStateOf(false) }
    var historyNotice by remember { mutableStateOf<String?>(null) }
    var activityRows by remember { mutableStateOf(emptyList<ActivityRow>()) }
    var sending by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(activeTab, statusText, peers) {
        if (activeTab == 0) {
            val names = peers.associate { it.deviceId to it.name }
            val result = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                runCatching { loadActivity(stateDir, names) }
            }
            activityRows = result.getOrDefault(emptyList())
            historyNotice = if (result.isFailure) "Could not read activity" else null
        }
    }
    val keystoreLabel = remember { KeystoreVault.statusLabel() }

    androidx.activity.compose.BackHandler(enabled = activeTab != 2) { activeTab = 2 }
    val cardBg = if (isDark) EcPalette.DarkCard else EcPalette.LightCard
    val tileBg = if (isDark) EcPalette.DarkTile else EcPalette.LightTile
    val borderCol = if (isDark) EcPalette.DarkBorder else EcPalette.LightBorder
    val txt = if (isDark) EcPalette.DarkText else EcPalette.LightText
    val sub = if (isDark) EcPalette.DarkSub else EcPalette.LightSub
    val accent = if (isDark) EcPalette.DarkAccent else EcPalette.LightAccent
    val aqua = if (isDark) EcPalette.DarkAqua else EcPalette.LightAccent

    var chosenId by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<String?>(null) }
    var pickingPeer by remember { mutableStateOf(false) }
    val primaryPeer = peers.firstOrNull { it.deviceId == chosenId }
        ?: peers.singleOrNull()?.takeIf { chosenId == null }

    if (pickingPeer) {
        AlertDialog(
            onDismissRequest = { pickingPeer = false },
            title = { Text("Send to") },
            text = {
                LazyColumn {
                    items(peers, key = { it.deviceId }) { peer ->
                        Text(peer.name, Modifier.fillMaxWidth().clickable {
                            chosenId = peer.deviceId
                            pickingPeer = false
                        }.padding(16.dp))
                    }
                }
            },
            confirmButton = { OutlinedButton(onClick = { pickingPeer = false }) { Text("Cancel") } },
        )
    }

    fun refreshPeers() {
        worker.execute {
            val raw = NativeBridge.nativeListPeers(stateDir)
            val parsed = parsePeers(raw)
            context.mainExecutor.execute { peers = parsed }
        }
    }

    val notificationPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (!it) statusText = "Enable EasyConnect notifications in Android settings to see transfer alerts."
    }
    fun requestNotifications() {
        if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            save("notificationPrompted", true)
            notificationPermission.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        }
    }
    var backgroundPrompt by remember { mutableStateOf(!prefs.contains("background")) }
    LaunchedEffect(initialized, foreground, backgroundPrompt) {
        if (initialized && foreground && !backgroundPrompt && (background || alerts) &&
            !prefs.getBoolean("notificationPrompted", false)) requestNotifications()
    }
    if (initialized && backgroundPrompt) {
        fun chooseBackground(enabled: Boolean) {
            background = enabled
            save("background", enabled)
            backgroundPrompt = false
        }
        AlertDialog(
            onDismissRequest = { chooseBackground(false) },
            title = { Text("Receive files in the background?") },
            text = { Text("EasyConnect can stay available when its window is closed. Android shows an ongoing notification while sharing is active.") },
            confirmButton = { Button(onClick = { chooseBackground(true) }) { Text("Enable background sharing") } },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { chooseBackground(false) }) { Text("Only while open") } },
        )
    }
    LaunchedEffect(initialized, foreground, receive, background, sending != null) {
        if (!initialized) return@LaunchedEffect
        if (foreground && (receive || sending != null)) {
            runCatching { SharingService.start(context, sending != null) }
                .onFailure { statusText = "Couldn’t start background sharing." }
        } else if ((!receive || !background) && sending == null) {
            context.stopService(Intent(context, SharingService::class.java))
        }
    }
    LaunchedEffect(initialized) {
        while (initialized) {
            listenerPort = SharingService.port
            kotlinx.coroutines.delay(500)
        }
    }
    LaunchedEffect(pairingActive) { onMulticastNeeded(pairingActive) }
    LaunchedEffect(sending, stats?.total) {
        var started = 0L
        var sampleAt = 0L
        var sampleBytes = 0L
        var liveRate = 0.0
        while (sending != null) {
            kotlinx.coroutines.delay(220)
            val current = stats ?: continue
            if (current.finished) break
            val sent = NativeBridge.nativeSentBytes()
            if (sent == 0L) continue
            val now = android.os.SystemClock.elapsedRealtime()
            // The first poll includes the initial QUIC queue and has no timed baseline.
            if (started == 0L || sent < sampleBytes) {
                started = now
                sampleAt = now
                sampleBytes = sent
                liveRate = 0.0
            } else if (now - sampleAt >= 600L) {
                val rate = (sent - sampleBytes) / ((now - sampleAt) * 1000.0)
                liveRate = if (liveRate == 0.0 || rate == 0.0) rate else (liveRate + rate) / 2
                sampleAt = now
                sampleBytes = sent
            }
            stats = current.copy(sent = sent, elapsed = now - started, speed = liveRate)
        }
    }

    fun sendUrisToPeer(peer: PeerItem, uris: List<Uri>) {
        if (sending != null) { activeTab = 1; return }
        stats = null
        val addr = peer.lastAddr
        if (addr.isNullOrBlank()) {
            statusText = "No cached address for ${peer.name}. Re-pair or start listener."
            return
        }
        sending = peer.name
        statusText = "Sending ${uris.size} item(s) to ${peer.name}..."
        worker.execute {
            val handles = ArrayList<android.os.ParcelFileDescriptor>(uris.size)
            val names = ArrayList<String>(uris.size)
            val sizes = ArrayList<Long>(uris.size)
            val fallbackFiles = ArrayList<File>()
            try {
                for (uri in uris) {
                    val meta = queryUriMeta(context, uri)
                    val pfd = runCatching { context.contentResolver.openFileDescriptor(uri, "r") }.getOrNull()
                    val size = pfd?.statSize?.takeIf { it >= 0L } ?: meta.second
                    if (pfd != null && size >= 0L) {
                        handles.add(pfd)
                        names.add(meta.first)
                        sizes.add(size)
                    } else {
                        pfd?.close()
                        val copied = copyUriToCache(context, uri)
                        if (copied == null) throw java.io.IOException("Could not open ${meta.first}")
                        fallbackFiles.add(copied)
                        handles.add(android.os.ParcelFileDescriptor.open(copied, android.os.ParcelFileDescriptor.MODE_READ_ONLY))
                        names.add(meta.first)
                        sizes.add(copied.length())
                    }
                }
                val total = sizes.sum()
                SharingService.outgoingBytes = total
                context.mainExecutor.execute { stats = SendStats(peer.name, total) }
                val rawJson = if (handles.isNotEmpty()) {
                    withUploadPower(context, performance && total >= 4L * 1024 * 1024) {
                        NativeBridge.nativeSendFds(
                            stateDir, addr, peer.deviceId,
                            handles.map { it.detachFd() }.toIntArray(), names.toTypedArray(), sizes.toLongArray(),
                        )
                    }
                } else {
                    """{"ok":false,"message":"Could not open selected file(s)"}"""
                }
                val res = JSONObject(rawJson)
                val msg = res.optString("message", "Done")

                context.mainExecutor.execute {
                    statusText = if (res.optBoolean("ok")) {
                        val bytes = res.optLong("bytes_sent", total)
                        val transferMs = (res.optLong("total_ms") - res.optLong("offer_ms") - res.optLong("connect_ms")).coerceAtLeast(0L)
                        val speed = if (transferMs > 0L) bytes / (transferMs * 1000.0) else 0.0
                        if (alerts) Notifications.notifyComplete(context, "Sent ${amount(bytes)} to ${peer.name}")
                        stats = SendStats(peer.name, total, bytes, speed, transferMs, true)
                        "Transfer complete"
                    } else {
                        stats = null
                        if (alerts) Notifications.notifyComplete(context, msg, failed = true)
                        "Send failed: $msg"
                    }
                    onClearShared()
                }
            } catch (e: Exception) {
                context.mainExecutor.execute {
                    stats = null
                    statusText = e.message ?: "Couldn’t send files"
                }
            } finally {
                SharingService.outgoingBytes = 0
                if ((!prefs.getBoolean("background", false) || !prefs.getBoolean("receive", true)) &&
                    !lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED)) {
                    context.stopService(Intent(context, SharingService::class.java))
                }
                handles.forEach { runCatching { it.close() } }
                context.mainExecutor.execute { sending = null }
                fallbackFiles.forEach { it.delete() }
            }
        }
    }

    fun sendClipboardToPeer(peer: PeerItem) {
        if (!clipboard) { settingsPanel = "Clipboard"; return }
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        val clip = sharedText ?: cm?.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()
        val addr = peer.lastAddr
        if (clip.isNullOrBlank()) {
            statusText = "Clipboard is empty"
            return
        }
        if (addr.isNullOrBlank()) {
            statusText = "No cached address for ${peer.name}"
            return
        }
        worker.execute {
            val res = JSONObject(NativeBridge.nativeSendClipboard(stateDir, addr, peer.deviceId, clip))
            context.mainExecutor.execute {
                statusText = res.optString("message")
                if (sharedText != null) onClearShared()
            }
        }
    }

    val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        val peer = pendingTarget
        if (uris.isNotEmpty() && peer != null) {
            sendUrisToPeer(peer, uris)
        } else if (uris.isNotEmpty()) {
            statusText = "Pair a device first to send files."
        }
    }

    fun chooseFiles(types: Array<String> = arrayOf("*/*")) {
        when {
            peers.isEmpty() -> activeTab = 3
            primaryPeer == null -> pickingPeer = true
            else -> {
                pendingTarget = primaryPeer
                filePicker.launch(types)
            }
        }
    }

    LaunchedEffect(Unit) {
        worker.execute {
            Notifications.ensureChannels(context.applicationContext)
            val initJson = JSONObject(NativeBridge.nativeInit(stateDir, deviceName))
            val id = initJson.optString("device_id", "unknown")
            val peersList = parsePeers(NativeBridge.nativeListPeers(stateDir))
            context.mainExecutor.execute {
                deviceId = id
                initialized = initJson.optBoolean("ok")
                deviceName = initJson.optString("device_name").ifBlank { deviceName }
                peers = peersList
                statusText = if (initialized) "Ready" else "Couldn’t start EasyConnect"
            }
        }
    }

    LaunchedEffect(pairingActive) {
        while (pairingActive) {
            val raw = NativeBridge.nativePendingPair()
            if (raw.isNotBlank()) {
                runCatching { JSONObject(raw) }.getOrNull()?.let {
                    pairPrompt = it.optString("peer_name") to it.optString("code")
                }
            }
            kotlinx.coroutines.delay(250)
        }
        pairPrompt = null
    }

    var pendingText by remember { mutableStateOf<Pair<String, String>?>(null) }
    LaunchedEffect(listenerPort, foreground, clipboard) {
        pendingText = null
        offerPrompt = null
        while (listenerPort > 0 && foreground) {
            if (clipboard) pendingText = NativeBridge.pendingText()
            offerPrompt = NativeBridge.nativePendingOffer().takeIf { it.isNotBlank() }
                ?.let { runCatching { JSONObject(it) }.getOrNull() }
                ?.let { Triple(it.optString("peer_name"), it.optInt("item_count"), it.optLong("total_bytes")) }
            kotlinx.coroutines.delay(500)
        }
    }

    pendingText?.let { (eventId, origin) ->
        val source = peers.find { it.deviceId == origin && it.receiveText }
        if (source != null && clipboard && foreground && offerPrompt == null) {
            fun consume(copy: Boolean) {
                pendingText = null
                val raw = NativeBridge.nativeIncomingText(eventId)
                if (!copy) return
                val text = runCatching { JSONObject(raw).getString("text") }.getOrNull()
                if (text == null) {
                    statusText = "Clipboard item expired or replaced"
                    return
                }
                context.getSystemService(ClipboardManager::class.java)
                    .setPrimaryClip(android.content.ClipData.newPlainText("EasyConnect received", text))
                statusText = "Copied text from ${source.name}"
            }
            AlertDialog(onDismissRequest = { consume(false) },
                title = { Text("Text from ${source.name}") },
                text = { Text("Replace the text on your phone’s clipboard?") },
                confirmButton = { Button(onClick = { consume(true) }) { Text("Copy") } },
                dismissButton = { androidx.compose.material3.TextButton(onClick = { consume(false) }) { Text("Dismiss") } })
        }
    }

    renameId?.let { id ->
        AlertDialog(
            onDismissRequest = { renameId = null },
            title = { Text(if (id.isEmpty()) "Rename this phone" else "Rename device") },
            text = {
                Column {
                    OutlinedTextField(draft, { if (it.length <= 64) draft = it }, singleLine = true,
                        label = { Text("Device name") })
                    Text(if (id.isEmpty()) "Shown when pairing new devices." else "Only changes the name on this phone.",
                        modifier = Modifier.padding(top = 10.dp), fontSize = 13.sp)
                }
            },
            confirmButton = { Button(enabled = draft.isNotBlank(), onClick = {
                val name = draft.trim()
                renameId = null
                worker.execute {
                    val result = JSONObject(NativeBridge.nativeRenameDevice(stateDir, id, name))
                    val updated = parsePeers(NativeBridge.nativeListPeers(stateDir))
                    context.mainExecutor.execute {
                        if (result.optBoolean("ok")) {
                            if (id.isEmpty()) deviceName = name
                            peers = updated
                        }
                        statusText = result.optString("message")
                    }
                }
            }) { Text("Save") } },
            dismissButton = { OutlinedButton(onClick = { renameId = null }) { Text("Cancel") } }
        )
    }

    settingsPanel?.let { panel ->
        AlertDialog(onDismissRequest = { settingsPanel = null }, title = { Text(panel) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    when (panel) {
                        "Appearance" -> {
                            OptionSwitch("Dark mode", isDark, onToggleTheme)
                            OptionSwitch("Reduce motion", reduceMotion) { reduceMotion = it; save("reduceMotion", it) }
                        }
                        "Performance" -> {
                            OptionSwitch("High Performance", performance) { performance = it; save("fast", it) }
                            Text(if (performance) "Send up to four files in parallel." else "Balanced mode sends one file at a time.")
                            Text(readThermalLabel(context))
                        }
                        "Storage" -> {
                            Text("Save new files in")
                            listOf(false to "Downloads", true to "Private internal storage").forEach { (choice, label) ->
                                Row(Modifier.fillMaxWidth().clickable {
                                    internal = choice; save("internal", choice)
                                }, verticalAlignment = Alignment.CenterVertically) {
                                    androidx.compose.material3.RadioButton(selected = internal == choice, onClick = null)
                                    Text(label, Modifier.padding(start = 10.dp))
                                }
                            }
                            Text(if (internal) destination else "Files → Downloads", fontSize = 12.sp)
                            Text("Existing files stay where they are. Private files are removed on uninstall.", fontSize = 13.sp)
                        }
                        "Startup & background" -> {
                            OptionSwitch("Background sharing", background) { background = it; save("background", it); if (it) requestNotifications() }
                            Text("Keep receiving when the window is closed and restore sharing after reboot. Force stopping EasyConnect pauses sharing until it opens again.")
                            OutlinedButton(onClick = {
                                context.startActivity(Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                    android.net.Uri.parse("package:${context.packageName}")))
                            }) { Text("Review battery and background permissions") }
                        }
                        "Privacy & visibility" -> {
                            OptionSwitch("Receive from paired devices", receive) { receive = it; save("receive", it) }
                            Text("You can still send when receiving is off.")
                            OutlinedButton(onClick = { settingsPanel = null; activeTab = 3 }) { Text("Device permissions") }
                        }
                        "Notifications" -> {
                            OptionSwitch("Transfer alerts", alerts) { alerts = it; save("alerts", it); if (it) requestNotifications() }
                            OutlinedButton(onClick = { context.startActivity(Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, context.packageName)) }) { Text("Android notification settings") }
                        }
                        "Clipboard" -> {
                            OptionSwitch("Allow clipboard sharing", clipboard) {
                                clipboard = it
                                save("clipboard", it)
                                NativeBridge.nativeEnableClipboard(it && receive)
                                if (!it) {
                                    easyClipId = null
                                    prefs.edit().remove("easyclipPeer").remove("easyclipSince").apply()
                                }
                            }
                            if (clipboard) {
                                Text("Receive text", fontWeight = FontWeight.Bold)
                                Text("Review the latest text before copying it. Unused text expires after five minutes.")
                                peers.forEach { peer ->
                                    OptionSwitch("Receive from ${peer.name}", peer.receiveText) { enabled ->
                                        worker.execute {
                                            val ok = NativeBridge.nativeSetReceivePermission(stateDir, peer.deviceId, enabled, true)
                                            val updated = parsePeers(NativeBridge.nativeListPeers(stateDir))
                                            context.mainExecutor.execute {
                                                peers = updated
                                                if (!ok) statusText = "Couldn’t change clipboard permission"
                                            }
                                        }
                                    }
                                }
                                Text("Send to EasyClip", fontWeight = FontWeight.Bold)
                                Text("New plain text goes to EasyClip when EasyConnect is in focus or you return to it. On the PC, enable Allow text in EasyClip for this phone.", fontSize = 14.sp)
                                Text("Avoid copying private text while sync is on. Android’s sensitive flag and short numeric codes are skipped.", fontSize = 12.sp)
                                val targets = peers.filter { it.os.equals("windows", true) }
                                if (targets.isEmpty()) Text("Pair a Windows PC first.")
                                targets.forEach { peer ->
                                    OptionSwitch(peer.name, easyClipId == peer.deviceId) { enabled ->
                                        easyClipId = if (enabled) peer.deviceId else null
                                        prefs.edit().putString("easyclipPeer", easyClipId)
                                            .putLong("easyclipSince", System.currentTimeMillis()).apply()
                                    }
                                }
                            }
                        }
                        "About" -> {
                            Text("EasyConnect " + context.packageManager.getPackageInfo(context.packageName, 0).versionName)
                            Text("$deviceName\nID: $deviceId\nKeys: $keystoreLabel")
                            OutlinedButton(onClick = { settingsPanel = null; draft = deviceName; renameId = "" }) { Text("Rename phone") }
                        }
                    }
                }
            }, confirmButton = { Button(onClick = { settingsPanel = null }) { Text("Done") } })
    }

    pairPrompt?.let { (peerName, code) ->
        AlertDialog(
            onDismissRequest = { NativeBridge.nativeConfirmPair(false); pairPrompt = null },
            title = { Text("Confirm Pairing Code") },
            text = { Text("Verify this 6-digit code matches '$peerName':\n\n$code") },
            confirmButton = {
                Button(onClick = { NativeBridge.nativeConfirmPair(true); pairPrompt = null }) { Text("Codes match") }
            },
            dismissButton = {
                OutlinedButton(onClick = { NativeBridge.nativeConfirmPair(false); pairPrompt = null }) { Text("Cancel") }
            },
        )
    }

    offerPrompt?.let { (peerName, count, totalBytes) ->
        val sizeMb = String.format("%.1f MB", totalBytes / 1_000_000.0)
        AlertDialog(
            onDismissRequest = { NativeBridge.nativeDecideOffer(false); offerPrompt = null },
            title = { Text("Incoming from $peerName") },
            text = { Text("Accept $count item(s) ($sizeMb)?") },
            confirmButton = {
                Button(onClick = { NativeBridge.nativeDecideOffer(true); offerPrompt = null }) { Text("Accept") }
            },
            dismissButton = {
                OutlinedButton(onClick = { NativeBridge.nativeDecideOffer(false); offerPrompt = null }) { Text("Decline") }
            },
        )
    }

    val launch = remember { androidx.compose.animation.core.Animatable(if (reduceMotion) 1f else 0f) }
    LaunchedEffect(reduceMotion) {
        if (reduceMotion) launch.snapTo(1f) else launch.animateTo(1f, tween(340, easing = androidx.compose.animation.core.FastOutSlowInEasing))
    }
    CompositionLocalProvider(LocalReduceMotion provides reduceMotion) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(
                Brush.verticalGradient(
                    listOf(
                        if (isDark) EcPalette.DarkBgTop else EcPalette.LightBgTop,
                        if (isDark) EcPalette.DarkBgBot else EcPalette.LightBgBot,
                    )
                )
            )
    ) {
        val wave = if (isDark) R.drawable.wave_dark else R.drawable.wave_light
        ReferenceArt(wave, Modifier.align(Alignment.TopEnd).padding(top = 76.dp).fillMaxWidth(.58f).aspectRatio(2.26f))
        // Blur only our own decorative layer behind the floating navigation.
        val underlay = Modifier.align(Alignment.BottomEnd).padding(bottom = 52.dp).fillMaxWidth(.8f).aspectRatio(2.8f)
        ReferenceArt(wave, if (Build.VERSION.SDK_INT >= 31) underlay.blur(3.dp) else underlay)
        Scaffold(
            containerColor = Color.Transparent,
            bottomBar = {
                Surface(
                    modifier = Modifier
                        .fillMaxWidth()
                        .navigationBarsPadding().padding(horizontal = 14.dp, vertical = 10.dp),
                    shape = RoundedCornerShape(20.dp),
                    color = Color.Transparent,
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .glassSurface(cardBg, borderCol, 20.dp)
                            .padding(horizontal = 6.dp, vertical = 6.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        BottomNavItem("Activity", activeTab == 0, aqua, sub) { activeTab = 0 }
                        BottomNavItem("Transfers", activeTab == 1, aqua, sub) { activeTab = 1 }
                        val sendInteraction = remember { MutableInteractionSource() }
                        val sendHaptic = LocalHapticFeedback.current
                        Box(
                            modifier = Modifier
                                .applePressScale(sendInteraction, pressedScale = 0.94f)
                                .clip(RoundedCornerShape(18.dp))
                                .background(if (activeTab == 2) tealFill() else Brush.verticalGradient(listOf(cardBg, tileBg)))
                                .clickable(interactionSource = sendInteraction, indication = null) {
                                    sendHaptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                    if (activeTab == 2 && peers.isNotEmpty()) {
                                        chooseFiles()
                                    } else {
                                        activeTab = 2
                                    }
                                }
                                .padding(horizontal = 16.dp, vertical = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                SendIcon(if (activeTab == 2) Color.White else aqua, 21.dp)
                                Text("Send", color = if (activeTab == 2) Color.White else txt, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                            }
                        }
                        BottomNavItem("Devices", activeTab == 3, aqua, sub) { activeTab = 3 }
                        BottomNavItem("Settings", activeTab == 4, aqua, sub) { activeTab = 4 }
                    }
                }
            }
        ) { padding ->
            AnimatedContent(targetState = activeTab, modifier = Modifier.padding(padding), label = "Page", transitionSpec = {
                val sign = if (targetState > initialState) 1 else -1
                if (reduceMotion) EnterTransition.None togetherWith ExitTransition.None
                else (slideInHorizontally(spring(dampingRatio = 1f, stiffness = 420f)) { sign * it / 10 } +
                    fadeIn(tween(180))) togetherWith (slideOutHorizontally(spring(dampingRatio = 1f, stiffness = 420f)) { -sign * it / 10 } +
                    fadeOut(tween(130)))
            }) { page ->
            LazyColumn(
                modifier = Modifier.fillMaxSize()
                    .padding(horizontal = 14.dp),
                verticalArrangement = Arrangement.spacedBy(if (page == 4 || page == 0) 7.dp else 16.dp),
            ) {

                item {
                    Spacer(Modifier.height(6.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Image(
                                painter = painterResource(id = R.drawable.easyconnect_logo),
                                contentDescription = "EasyConnect Logo",
                                modifier = Modifier
                                    .size(59.dp)
                                    .graphicsLayer {
                                        scaleX = .92f + .08f * launch.value
                                        scaleY = scaleX
                                        rotationZ = -6f * (1 - launch.value)
                                    },
                            )
                            Text("EasyConnect", fontSize = 22.sp, fontWeight = FontWeight.Bold, color = txt)
                        }
                        Box(
                            modifier = Modifier
                                .size(48.dp)
                                .clickable { activeTab = 3 },
                            contentAlignment = Alignment.Center,
                        ) {
                            QrIcon(aqua, 28.dp)
                        }
                    }
                }


                if (page == 2) {
                    item {
                        Column(Modifier.padding(start = 6.dp),verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text("Send files", fontSize = 33.sp, fontWeight = FontWeight.Bold, color = txt)
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(7.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(9.dp)
                                        .clip(CircleShape)
                                        .background(aqua)
                                )
                                Text(statusText, Modifier.animateContentSize(), fontSize = 16.sp, color = sub)
                            }
                        }
                    }



                    stats?.let { info -> item { SendBanner(info, cardBg, aqua, txt, sub) { stats = null; statusText = "Ready" } } }
                    if (primaryPeer != null) {
                        item {
                            GlassCard(cardBg, borderCol, onClick = {
                                if (peers.size > 1) pickingPeer = true
                                else if (sharedUris.isNotEmpty()) {
                                    sendUrisToPeer(primaryPeer, sharedUris)
                                } else {
                                    pendingTarget = primaryPeer
                                    filePicker.launch(arrayOf("*/*"))
                                }
                            }) {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 9.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        modifier = Modifier.weight(1f),
                                    ) {
                                        val phone = primaryPeer.os in listOf("android", "ios")
                                        if (phone) {
                                            ReferenceArt(if (isDark) R.drawable.phone_dark else R.drawable.phone_light,
                                                Modifier.width(61.dp).height(79.dp))
                                        } else {
                                            ReferenceArt(if (isDark) R.drawable.laptop_dark else R.drawable.laptop_light,
                                                Modifier.fillMaxWidth(.33f).aspectRatio(1.47f))
                                        }
                                        Column(Modifier.weight(1f)) {
                                            Text(primaryPeer.name, fontSize = 18.sp, fontWeight = FontWeight.Bold, color = txt,
                                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                                            val state = if (primaryPeer.lastAddr.isNullOrBlank()) "Paired" else "Ready"
                                            Text(
                                                "${primaryPeer.os.replaceFirstChar { it.uppercase() }} · $state",
                                                fontSize = 14.sp,
                                                color = sub,
                                            )
                                        }
                                    }
                                    ChevronIcon(sub, 16.dp)
                                }
                            }
                        }
                    }

                    if (primaryPeer == null && peers.isNotEmpty()) {
                        item {
                            GlassCard(cardBg, borderCol, onClick = { pickingPeer = true }) {
                                Text("Choose a device", Modifier.padding(18.dp), color = txt, fontSize = 18.sp)
                            }
                        }
                    }

                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 18.dp).padding(bottom = 22.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.Top,
                            ) {
                                ReferenceArt(if (isDark) R.drawable.folder_dark else R.drawable.folder_light,
                                    Modifier.fillMaxWidth().aspectRatio(1.94f))

                                Button(
                                    onClick = {
                                        val peer = primaryPeer
                                        if (sharedUris.isNotEmpty() && peer != null) {
                                            sendUrisToPeer(peer, sharedUris)
                                        } else {
                                            chooseFiles()
                                        }
                                    },
                                    modifier = Modifier
                                        .fillMaxWidth(.83f)
                                        .height(50.dp).background(tealFill(), CircleShape),
                                    shape = RoundedCornerShape(26.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = Color.Transparent),
                                ) {
                                    Text(
                                        if (sharedUris.isNotEmpty()) "Send ${sharedUris.size} item(s)" else "Choose files",
                                        fontSize = 20.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = Color.White,
                                    )
                                    Spacer(Modifier.width(8.dp))
                                    ChevronIcon(Color.White, 16.dp)
                                }
                                Spacer(Modifier.height(17.dp))

                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    QuickTile(
                                        modifier = Modifier.weight(1f),
                                        label = "Photos &\nvideos",
                                        bg = tileBg,
                                        border = borderCol,
                                        txt = txt,
                                        onClick = {
                                            chooseFiles(arrayOf("image/*", "video/*"))
                                        },
                                    ) { PhotoIcon(aqua, 27.dp) }
                                    QuickTile(
                                        modifier = Modifier.weight(1f),
                                        label = "Folders",
                                        bg = tileBg,
                                        border = borderCol,
                                        txt = txt,
                                        onClick = {
                                            chooseFiles()
                                        },
                                    ) { FolderSmallIcon(aqua, 27.dp) }
                                    QuickTile(
                                        modifier = Modifier.weight(1f),
                                        label = "Clipboard",
                                        bg = tileBg,
                                        border = borderCol,
                                        txt = txt,
                                        onClick = {
                                            val peer = primaryPeer
                                            if (peer != null) sendClipboardToPeer(peer)
                                            else if (peers.isEmpty()) activeTab = 3 else pickingPeer = true
                                        },
                                    ) { ClipIcon(aqua, 27.dp) }
                                }
                            }
                        }
                    }

                    // Pair a device row
                    item {
                        GlassCard(cardBg, borderCol, onClick = { activeTab = 3 }) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 18.dp, vertical = 16.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    LinkIcon(aqua, 20.dp)
                                    Text("Pair a device", fontSize = 15.sp, fontWeight = FontWeight.Medium, color = txt)
                                }
                                ChevronIcon(sub, 16.dp)
                            }
                        }
                    }
                }

                if (page == 0) {
                    item { PageHeader("Activity", statusText, txt, sub, aqua) }
                    item {
                        OutlinedTextField(search, { search = it }, Modifier.fillMaxWidth(),
                            singleLine = true, placeholder = { Text("Search activity") }, shape = RoundedCornerShape(14.dp))
                    }
                    item {
                        Row(Modifier.fillMaxWidth().glassSurface(cardBg, borderCol, 20.dp)) {
                            listOf("All", "Sent", "Received").forEachIndexed { index, name ->
                                val selected = direction == index
                                Text(name, Modifier.weight(1f).clip(CircleShape)
                                    .background(if (selected) accent else Color.Transparent)
                                    .clickable { direction = index }.padding(vertical = 10.dp),
                                    textAlign = TextAlign.Center, color = if (selected) Color.White else txt)
                            }
                        }
                    }
                    item {
                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            OutlinedButton(onClick = { completedOnly = !completedOnly }) {
                                Text(if (completedOnly) "Completed" else "All statuses", color = txt)
                            }
                            OutlinedButton(onClick = { days = when (days) {7 -> 1; 1 -> 3; else -> 7} }) {
                                Text(if (days == 1) "Last 24 hours" else "Last $days days", color = txt)
                            }
                        }
                    }
                    val recent = activityRows.filter {
                        (direction == 0 || it.sent == (direction == 1)) &&
                            (!completedOnly || it.status == "ok") &&
                            it.whenMs >= System.currentTimeMillis() - days * 86400000L &&
                            (it.peer + " " + it.status + " " + it.summary).contains(search, ignoreCase = true)
                    }
                    if (recent.isEmpty()) item { Text(historyNotice ?: "No matching transfers", color = sub) }
                    recent.groupBy { it.day }.forEach { (day, rows) ->
                        item { Text(day, fontSize = 17.sp, color = txt, fontWeight = FontWeight.Bold) }
                        items(rows) { row ->
                            GlassCard(cardBg, borderCol) {
                                Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                    if (row.sent) SendIcon(aqua, 20.dp) else FolderSmallIcon(aqua, 20.dp)
                                    Column(Modifier.weight(1f)) {
                                        Text(row.summary, color = txt, fontWeight = FontWeight.Bold)
                                        Text(row.peer, color = sub, fontSize = 13.sp)
                                        Text(row.time, color = sub, fontSize = 12.sp)
                                        if (row.status == "ok") Text(row.rate, color = aqua, fontSize = 12.sp)
                                    }
                                    Text(if (row.status == "ok") "✓ Completed" else row.status,
                                        Modifier.border(1.dp, aqua, CircleShape).padding(8.dp, 4.dp), fontSize = 12.sp, color = aqua)
                                }
                            }
                        }
                    }
                    item { Text("History is kept for 7 days.", Modifier.fillMaxWidth(), textAlign = TextAlign.Center, color = sub) }
                }

                // TRANSFERS TAB
                if (page == 1) {
                    item { Text("Active Transfers", fontSize = 29.sp, fontWeight = FontWeight.Bold, color = txt) }
                    item {
                        stats?.let { SendBanner(it, cardBg, aqua, txt, sub) { stats = null; statusText = "Ready" } }
                            ?: GlassCard(cardBg, borderCol) {
                                Text("No outgoing transfers", Modifier.padding(18.dp), color = txt, fontSize = 16.sp)
                            }
                    }
                    item {
                        GlassCard(cardBg, borderCol, onClick = { settingsPanel = "Privacy & visibility" }) {
                            Row(Modifier.fillMaxWidth().padding(17.dp), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                NavGlyph("Transfers", aqua, 24.dp)
                                Column(Modifier.weight(1f)) {
                                    Text(if (listenerPort > 0) "Ready to send and receive" else "Receiving off", color = txt, fontWeight = FontWeight.SemiBold)
                                    Text("Receiving permissions", color = sub, fontSize = 13.sp)
                                }
                                ChevronIcon(sub, 14.dp)
                            }
                        }
                    }
                }

                // DEVICES TAB
                if (page == 3) {
                    item { PageHeader("Devices", statusText, txt, sub, aqua) }
                    item {
                        GlassCard(cardBg, borderCol, onClick = { draft = deviceName; renameId = "" }) {
                            Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(deviceName, color = txt, fontWeight = FontWeight.SemiBold)
                                    Text("This phone", fontSize = 13.sp, color = sub)
                                }
                                Text("Rename", color = aqua)
                            }
                        }
                    }
                    items(peers, key = { it.deviceId }) { peer ->
                        var expanded by remember { mutableStateOf(false) }
                        GlassCard(cardBg, aqua, onClick = { expanded = !expanded }) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                    val phone = peer.os in listOf("android","ios")
                                    val art = if (phone) {
                                        if (isDark) R.drawable.phone_dark else R.drawable.phone_light
                                    } else if (isDark) R.drawable.laptop_dark else R.drawable.laptop_light
                                    ReferenceArt(art, Modifier.width(if (phone) 45.dp else 88.dp).height(60.dp))
                                    Column(Modifier.weight(1f)) {
                                        Text(peer.name, fontSize = 18.sp, fontWeight = FontWeight.Bold, color = txt)
                                        Text(peer.os.replaceFirstChar { it.uppercase() } + if (peer.alwaysReceive) " · Always receive" else " · Ask every time", color = sub)
                                    }
                                    ChevronIcon(aqua, 16.dp)
                                }
                                if (expanded) {
                                    Text("Incoming files", fontWeight = FontWeight.SemiBold, color = txt)
                                    listOf(false to "Ask every time", true to "Always receive").forEach { (allow, label) ->
                                        Row(Modifier.fillMaxWidth().clickable {
                                            worker.execute {
                                                val ok = NativeBridge.nativeSetReceivePermission(stateDir, peer.deviceId, allow)
                                                val updated = parsePeers(NativeBridge.nativeListPeers(stateDir))
                                                context.mainExecutor.execute {
                                                    peers = updated
                                                    statusText = if (ok) "Permissions saved" else "Couldn’t change permissions"
                                                }
                                            }
                                        }.padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                                            androidx.compose.material3.RadioButton(peer.alwaysReceive == allow, onClick = null)
                                            Text(label, Modifier.padding(start = 10.dp), color = txt)
                                        }
                                    }
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        OutlinedButton(onClick = { draft = peer.name; renameId = peer.deviceId }) { Text("Rename") }
                                    OutlinedButton(onClick = {
                                        worker.execute {
                                            NativeBridge.nativeRevokePeer(stateDir, peer.deviceId)
                                            if (prefs.getString("easyclipPeer", null) == peer.deviceId) {
                                                prefs.edit().remove("easyclipPeer").remove("easyclipSince").apply()
                                                context.mainExecutor.execute { easyClipId = null }
                                            }
                                            val refreshed = parsePeers(NativeBridge.nativeListPeers(stateDir))
                                            context.mainExecutor.execute {
                                                peers = refreshed
                                                statusText = "Revoked ${peer.name}"
                                            }
                                        }
                                    }) { Text("Forget") }
                                    }
                                }
                            }
                        }
                    }
                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                    LinkIcon(aqua, 24.dp)
                                    Text("Pair device", fontSize = 19.sp, fontWeight = FontWeight.Bold, color = txt)
                                }
                                Text("Enter the code shown in EasyConnect on your PC. Use the same Wi-Fi network.", color = sub)
                                OutlinedTextField(
                                    value = codeInput,
                                    onValueChange = { codeInput = it.filter { c -> c in '0'..'9' }.take(8) },
                                    label = { Text("8-digit code") }, singleLine = true,
                                    keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(
                                        keyboardType = androidx.compose.ui.text.input.KeyboardType.NumberPassword),
                                    modifier = Modifier.fillMaxWidth()
                                )
                                Text("Enter PC address manually", color = aqua, modifier = Modifier.clickable { manual = !manual }.padding(vertical = 6.dp))
                                if (manual) OutlinedTextField(serverAddress, { serverAddress = it }, singleLine = true,
                                    label = { Text("PC address and port") })
                                Button(
                                    enabled = !pairingActive && codeInput.length == 8,
                                    shape = RoundedCornerShape(22.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = accent),
                                    onClick = {
                                        val payload = codeInput
                                        val address = if (manual) serverAddress.trim() else ""
                                        onMulticastNeeded(true)
                                        pairingActive = true
                                        statusText = "Finding your PC…"
                                        worker.execute {
                                            val res = JSONObject(NativeBridge.nativePairJoin(stateDir, payload, address))
                                            val refreshed = parsePeers(NativeBridge.nativeListPeers(stateDir))
                                            context.mainExecutor.execute {
                                                pairingActive = false
                                                peers = refreshed
                                                statusText = if (res.optBoolean("ok")) res.optString("message")
                                                    else "Pair failed: ${res.optString("message")}"
                                                codeInput = ""
                                            }
                                        }
                                    },
                                ) {
                                    Text(if (pairingActive) "Connecting…" else "Pair device")
                                }
                            }
                        }
                    }

                }

                if (page == 4) {
                    item { PageHeader("Settings", statusText, txt, sub, aqua) }
                    val options = listOf(
                        "Appearance" to if (isDark) "Dark · Glass" else "Light · Glass",
                        "Performance" to if (performance) "High Performance" else "Balanced",
                        "Storage" to if (internal) "Private internal storage" else "Downloads",
                        "Startup & background" to if (background) "Receive while minimized" else "Only while open",
                        "Privacy & visibility" to if (receive) "Paired devices" else "Receiving off",
                        "Notifications" to if (alerts) "Transfer requests and completion" else "Off",
                        "Clipboard" to if (!clipboard) "Off" else syncPeer?.let { "EasyClip · ${it.name}" } ?: "Manual sharing",
                        "About" to "EasyConnect"
                    )
                    items(options) { (name, detail) ->
                        GlassCard(cardBg, borderCol, onClick = { settingsPanel = name }) {
                            Column(Modifier.animateContentSize().padding(horizontal = 16.dp, vertical = 10.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                                    when (name) {
                                        "Storage" -> FolderSmallIcon(aqua, 23.dp)
                                        "Clipboard" -> ClipIcon(aqua, 23.dp)
                                        "Privacy & visibility" -> NavGlyph("Devices", aqua, 23.dp)
                                        else -> PreferenceIcon(name, aqua)
                                    }
                                    Column(Modifier.weight(1f)) {
                                        Text(name, fontSize = 16.sp, fontWeight = FontWeight.Bold, color = txt)
                                        Text(detail, fontSize = 12.sp, color = sub)
                                    }
                                    ChevronIcon(sub, 14.dp)
                                }

                            }
                        }
                    }
                }
                item { Spacer(Modifier.height(10.dp)) }
            }
            }
        }
    }
    }
}

private val LocalReduceMotion = staticCompositionLocalOf { false }

/**
 * Apple-design instant pointer-down tactile press scale (critically damped, interruptible).
 * Honors [LocalReduceMotion] strictly.
 */
private fun Modifier.applePressScale(
    interactionSource: MutableInteractionSource,
    pressedScale: Float = 0.965f,
): Modifier = composed {
    val reduceMotion = LocalReduceMotion.current
    val pressed by interactionSource.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed && !reduceMotion) pressedScale else 1f,
        animationSpec = spring(dampingRatio = 1f, stiffness = 900f),
        label = "applePressScale",
    )
    this.graphicsLayer {
        scaleX = scale
        scaleY = scale
    }
}

private data class SendStats(val peer: String, val total: Long, val sent: Long = 0L,
    val speed: Double = 0.0, val elapsed: Long = 0L, val finished: Boolean = false)

private fun amount(bytes: Long) = when {
    bytes >= 1_000_000_000 -> "%.2f GB".format(bytes / 1e9)
    bytes >= 1_000_000 -> "%.1f MB".format(bytes / 1e6)
    bytes >= 1000 -> "%.1f KB".format(bytes / 1000.0)
    else -> "$bytes B"
}

@Composable
private fun SendBanner(stats: SendStats, bg: Color, aqua: Color, txt: Color, sub: Color, dismiss: () -> Unit) {
    val reduceMotion = LocalReduceMotion.current
    val haptic = LocalHapticFeedback.current
    LaunchedEffect(stats.finished) {
        if (stats.finished) {
            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
        }
    }
    val fraction = if (stats.finished) 1f else (stats.sent.toFloat() / stats.total.coerceAtLeast(1)).coerceIn(0f, 1f)
    val progress by animateFloatAsState(
        targetValue = fraction,
        animationSpec = if (reduceMotion) tween(1) else spring(dampingRatio = 1f, stiffness = 260f),
        label = "Sent bytes",
    )
    val pulse = if (!stats.finished && !reduceMotion) {
        val inf = rememberInfiniteTransition(label = "sendPulse")
        inf.animateFloat(
            initialValue = 0.35f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(tween(900), RepeatMode.Reverse),
            label = "pulseAlpha",
        ).value
    } else 1f

    GlassCard(bg, aqua) {
        Column(Modifier.fillMaxWidth().animateContentSize(spring(dampingRatio = 1f, stiffness = 420f)).padding(16.dp), verticalArrangement = Arrangement.spacedBy(11.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(
                    Modifier
                        .size(36.dp)
                        .background(aqua.copy(alpha = if (stats.finished) .22f else .14f * pulse + .06f), CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    AnimatedContent(
                        targetState = stats.finished,
                        transitionSpec = {
                            if (reduceMotion) EnterTransition.None togetherWith ExitTransition.None
                            else (scaleIn(spring(dampingRatio = 0.72f, stiffness = 460f)) + fadeIn(tween(150))) togetherWith fadeOut(tween(100))
                        },
                        label = "sendStateIcon",
                    ) { done ->
                        if (done) Text("✓", color = aqua, fontSize = 18.sp, fontWeight = FontWeight.Bold)
                        else SendIcon(aqua, 20.dp)
                    }
                }
                Column(Modifier.weight(1f)) {
                    Text(if (stats.finished) "Sent to ${stats.peer}" else "Sending to ${stats.peer}",
                        fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, color = txt, fontWeight = FontWeight.Bold)
                    Text(if (stats.finished) amount(stats.sent) else "${amount(stats.sent)} of ${amount(stats.total)}", color = sub, fontSize = 13.sp)
                }
                if (stats.finished) androidx.compose.material3.TextButton(onClick = dismiss) { Text("Done", color = aqua) }
                else Text("${(fraction * 100).toInt()}%", fontWeight = FontWeight.Bold, color = aqua, fontSize = 18.sp)
            }
            val bar = Modifier.fillMaxWidth().height(7.dp).clip(CircleShape)
            if (!stats.finished && stats.sent == 0L) androidx.compose.material3.LinearProgressIndicator(
                modifier = bar, color = aqua, trackColor = aqua.copy(alpha = .14f))
            else Box(bar.background(aqua.copy(alpha = .12f))) {
                Box(Modifier.fillMaxWidth(progress).height(7.dp).background(tealFill(), CircleShape))
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(when {
                    stats.finished && stats.speed > 0 -> "Avg %.1f MB/s".format(stats.speed)
                    stats.finished -> "Complete"
                    stats.speed > 0 -> "%.1f MB/s".format(stats.speed)
                    stats.sent > 0 -> "Sending…"
                    else -> "Connecting…"
                },
                    color = aqua, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                Text(when {
                    stats.finished -> "%.2f s transfer".format(stats.elapsed / 1000.0)
                    fraction == 1f -> "Verifying"
                    stats.speed > 0 -> "About ${kotlin.math.ceil((stats.total - stats.sent) / (stats.speed * 1e6)).toLong()} s left"
                    stats.sent > 0 -> "Estimating…"
                    else -> "Waiting for device"
                }, fontSize = 13.sp, color = sub)
            }
        }
    }
}

@Composable
private fun OptionSwitch(title: String, checked: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), fontSize = 15.sp)
        androidx.compose.material3.Switch(checked, onCheckedChange = change)
    }
}

@Composable
private fun GlassCard(
    bg: Color,
    border: Color,
    onClick: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val interaction = remember { MutableInteractionSource() }
    val haptic = LocalHapticFeedback.current
    val mod = Modifier
        .fillMaxWidth()
        .let { if (onClick != null) it.applePressScale(interaction) else it }
        .glassSurface(bg, border, 18.dp)
        .let {
            if (onClick != null) {
                it.clickable(interactionSource = interaction, indication = null) {
                    haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onClick()
                }
            } else it
        }
    Box(modifier = mod) { content() }
}

@Composable
private fun QuickTile(
    modifier: Modifier,
    label: String,
    bg: Color,
    border: Color,
    txt: Color,
    onClick: () -> Unit,
    icon: @Composable () -> Unit,
) {
    val interaction = remember { MutableInteractionSource() }
    val haptic = LocalHapticFeedback.current
    Column(
        modifier = modifier
            .heightIn(min = 89.dp)
            .applePressScale(interaction, pressedScale = 0.955f)
            .glassSurface(bg, border, 18.dp)
            .clickable(interactionSource = interaction, indication = null) {
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onClick()
            }
            .padding(8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        icon()
        Spacer(Modifier.height(6.dp))
        Text(
            label,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            color = txt,
            lineHeight = 14.sp,
        )
    }
}

@Composable
private fun BottomNavItem(
    label: String,
    selected: Boolean,
    aqua: Color,
    sub: Color,
    onClick: () -> Unit,
) {
    val reduceMotion = LocalReduceMotion.current
    val interaction = remember { MutableInteractionSource() }
    val haptic = LocalHapticFeedback.current
    val col by animateColorAsState(
        targetValue = if (selected) Color.White else sub,
        animationSpec = if (reduceMotion) tween(1) else spring(dampingRatio = 1f, stiffness = 420f),
        label = "tab",
    )
    val pillBg by animateColorAsState(
        targetValue = if (selected) EcPalette.DarkAccent else Color.Transparent,
        animationSpec = if (reduceMotion) tween(1) else spring(dampingRatio = 1f, stiffness = 420f),
        label = "tabBg",
    )
    val iconScale by animateFloatAsState(
        targetValue = if (selected && !reduceMotion) 1.07f else 1f,
        animationSpec = spring(dampingRatio = 0.72f, stiffness = 460f),
        label = "tabIconScale",
    )
    Column(
        modifier = Modifier
            .applePressScale(interaction, pressedScale = 0.94f)
            .clip(RoundedCornerShape(14.dp))
            .background(pillBg)
            .clickable(interactionSource = interaction, indication = null) {
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onClick()
            }
            .padding(horizontal = 4.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.graphicsLayer { scaleX = iconScale; scaleY = iconScale }) {
            NavGlyph(label, if (selected) Color.White else aqua, 21.dp)
        }
        Spacer(Modifier.height(2.dp))
        Text(label, fontSize = 11.sp, color = col, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal)
    }
}

private fun tealFill() = Brush.verticalGradient(
    listOf(Color(0xFF32D6CB), Color(0xFF009E99), Color(0xFF007775))
)

private fun Modifier.glassSurface(base: Color, edge: Color, radius: Dp): Modifier {
    val shape = RoundedCornerShape(radius)
    val shine = if (base.red > .5f) .60f else .20f
    return clip(shape)
        .background(base)
        .background(Brush.verticalGradient(listOf(Color.White.copy(alpha = shine * .45f), Color.Transparent,
            Color.Transparent, Color.White.copy(alpha = shine * .4f))))
        .background(Brush.linearGradient(listOf(Color.White.copy(alpha = shine), Color.Transparent,
            Color(0x1150D7D6), Color.White.copy(alpha = shine / 2))))
        .border(1.dp, Brush.linearGradient(listOf(Color.White.copy(alpha = .92f), edge, edge.copy(alpha = .38f), edge)), shape)
}

@Composable
private fun ReferenceArt(resource: Int, modifier: Modifier) {
    Image(painterResource(resource), contentDescription = null, contentScale = ContentScale.FillBounds,
        modifier = modifier.graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
            .drawWithContent {
                drawContent()
                val fade = if (resource == R.drawable.wave_dark || resource == R.drawable.wave_light) .26f else .08f
                val edges = arrayOf(0f to Color.Transparent, fade to Color.Black, 1f - fade to Color.Black, 1f to Color.Transparent)
                drawRect(Brush.horizontalGradient(*edges), blendMode = BlendMode.DstIn)
                drawRect(Brush.verticalGradient(*edges), blendMode = BlendMode.DstIn)
            })
}

@Composable
private fun PreferenceIcon(name: String, color: Color) {
    Canvas(Modifier.size(23.dp)) {
        val w = size.width
        val stroke = Stroke(1.8.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (name) {
            "Startup & background" -> {
                drawArc(color, -55f, 290f, false, Offset(w*.09f,w*.1f), Size(w*.82f,w*.82f), style = stroke)
                drawLine(color, Offset(w*.5f,0f), Offset(w*.5f,w*.42f), stroke.width, StrokeCap.Round)
            }
            "Performance" -> {
                val bolt = Path().apply {
                    moveTo(.6f*w, .04f*w); lineTo(.12f*w,.56f*w); lineTo(.45f*w,.56f*w)
                    lineTo(.36f*w,.96f*w); lineTo(.88f*w,.41f*w); lineTo(.55f*w,.41f*w); close()
                }
                drawPath(bolt, color, style = stroke)
            }
            "Notifications" -> {
                val bell = Path().apply {
                    moveTo(.1f*w,.75f*w)
                    cubicTo(.3f*w,.55f*w,0f,.12f*w,.5f*w,.12f*w)
                    cubicTo(w,.12f*w,.7f*w,.55f*w,.9f*w,.75f*w)
                    close()
                }
                drawPath(bell,color,style=stroke)
                drawCircle(color,.07f*w,Offset(.5f*w,.91f*w))
            }
            "Appearance" -> {
                drawArc(color, 90f, 290f, false, Offset(.06f*w,.06f*w),Size(.88f*w,.88f*w),style=stroke)
                val notch = Path().apply {
                    moveTo(.5f*w,.94f*w); cubicTo(.24f*w,.72f*w,.44f*w,.52f*w,.91f*w,.65f*w)
                }
                drawPath(notch,color,style=stroke)
                drawCircle(color,.064f*w,Offset(.26f*w,.48f*w))
                drawCircle(color,.064f*w,Offset(.44f*w,.28f*w))
                drawCircle(color,.064f*w,Offset(.7f*w,.36f*w))
            }
            else -> {
                drawCircle(color, .44f*w, style=stroke)
                drawCircle(color,.06f*w,Offset(.5f*w,.3f*w))
                drawLine(color,Offset(.5f*w,.48f*w),Offset(.5f*w,.72f*w),stroke.width,StrokeCap.Round)
            }
        }
    }
}

@Composable
private fun NavGlyph(label: String, color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val w = size.width; val h = size.height
        val s = Stroke(width = 1.9.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (label) {
            "Activity" -> {
                val path = Path().apply {
                    moveTo(0f, h * 0.55f); lineTo(w * 0.25f, h * 0.55f); lineTo(w * 0.42f, h * 0.2f)
                    lineTo(w * 0.6f, h * 0.85f); lineTo(w * 0.78f, h * 0.55f); lineTo(w, h * 0.55f)
                }
                drawPath(path, color, style = s)
            }
            "Transfers" -> {
                val arrows = Path().apply {
                    moveTo(w*.09f,h*.36f); lineTo(w*.3f,h*.15f); lineTo(w*.48f,h*.36f)
                    moveTo(w*.52f,h*.64f); lineTo(w*.7f,h*.85f); lineTo(w*.91f,h*.64f)
                }
                drawPath(arrows,color,style=s)
                drawLine(color, Offset(w * 0.3f, h * 0.15f), Offset(w * 0.3f, h * 0.85f), 1.9.dp.toPx(), StrokeCap.Round)
                drawLine(color, Offset(w * 0.7f, h * 0.15f), Offset(w * 0.7f, h * 0.85f), 1.9.dp.toPx(), StrokeCap.Round)
            }
            "Devices" -> {
                drawRoundRect(color, Offset(2f, 3f), Size(w - 4f, h * 0.65f), CornerRadius(3f, 3f), style = s)
                drawLine(color, Offset(0f, h * 0.86f), Offset(w, h * 0.86f), 2.dp.toPx(), StrokeCap.Round)
            }
            else -> {
                val gear = Path()
                repeat(32) { index ->
                    val angle = index * Math.PI / 16
                    val radius = if (index % 4 in 1..2) .45f else .35f
                    val x = w * (.5f + radius * kotlin.math.cos(angle).toFloat())
                    val y = h * (.5f + radius * kotlin.math.sin(angle).toFloat())
                    if (index == 0) gear.moveTo(x,y) else gear.lineTo(x,y)
                }
                gear.close()
                drawPath(gear,color,style=s)
                drawCircle(color, radius = w * .13f, style = s)
            }
        }
    }
}

@Composable
private fun SendIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val path = Path().apply {
            moveTo(size.width * 0.1f, size.height * 0.5f)
            lineTo(size.width * 0.9f, size.height * 0.12f)
            lineTo(size.width * 0.58f, size.height * 0.9f)
            lineTo(size.width * 0.44f, size.height * 0.56f)
            close()
            moveTo(size.width*.44f, size.height*.56f)
            lineTo(size.width*.9f, size.height*.12f)
        }
        drawPath(path, color, style = Stroke(2.dp.toPx(), join = StrokeJoin.Round))
    }
}

@Composable
private fun QrIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val w = size.width
        val style = Stroke(2.dp.toPx(),cap=StrokeCap.Round,join=StrokeJoin.Round)
        for (i in listOf(.05f,.95f)) for (j in listOf(.05f,.95f)) {
            val x = if (i < .5f) 1 else -1
            val y = if (j < .5f) 1 else -1
            val corner = Path().apply {
                moveTo((i + x*.2f)*w, j*w)
                lineTo(i*w,j*w)
                lineTo(i*w,(j + y*.2f)*w)
            }
            drawPath(corner,color,style=style)
            drawRoundRect(color,Offset((i+x*.14f)*w - if(x<0) .22f*w else 0f,
                (j+y*.14f)*w - if(y<0) .22f*w else 0f), Size(.22f*w,.22f*w),CornerRadius(3f),style=style)
        }
    }
}

@Composable
private fun ChevronIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val p = Path().apply {
            moveTo(size.width * 0.3f, size.height * 0.2f)
            lineTo(size.width * 0.7f, size.height * 0.5f)
            lineTo(size.width * 0.3f, size.height * 0.8f)
        }
        drawPath(p, color, style = Stroke(2.3.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}

@Composable
private fun PhotoIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        drawRoundRect(color, Offset(1f, 2f), Size(size.width - 2f, size.height - 4f), CornerRadius(4f, 4f), style = Stroke(2.dp.toPx()))
        drawCircle(color, radius = size.width * 0.1f, center = Offset(size.width * 0.32f, size.height * 0.35f))
        val p = Path().apply {
            moveTo(3f, size.height * 0.78f); lineTo(size.width * 0.42f, size.height * 0.46f)
            lineTo(size.width * 0.65f, size.height * 0.68f); lineTo(size.width * 0.8f, size.height * 0.54f)
            lineTo(size.width - 3f, size.height * 0.78f)
        }
        drawPath(p, color, style = Stroke(1.8.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}

@Composable
private fun FolderSmallIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val p = Path().apply {
            moveTo(2f, size.height * 0.22f); lineTo(size.width * 0.4f, size.height * 0.22f)
            lineTo(size.width * 0.5f, size.height * 0.34f); lineTo(size.width - 2f, size.height * 0.34f)
            lineTo(size.width - 2f, size.height * 0.82f); lineTo(2f, size.height * 0.82f); close()
        }
        drawPath(p, color, style = Stroke(2.dp.toPx(), join = StrokeJoin.Round))
    }
}

@Composable
private fun ClipIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        drawRoundRect(color, Offset(4f, 5f), Size(size.width - 8f, size.height - 7f), CornerRadius(3f, 3f), style = Stroke(2.dp.toPx()))
        drawRoundRect(color, Offset(size.width * 0.3f, 2f), Size(size.width * 0.4f, 6f), CornerRadius(2f, 2f), style = Stroke(2f))
    }
}

@Composable
private fun LinkIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz).graphicsLayer { rotationZ = -45f }) {
        drawRoundRect(color, Offset(2f, size.height * 0.34f), Size(size.width * 0.55f, size.height * 0.32f), CornerRadius(8f, 8f), style = Stroke(2.dp.toPx()))
        drawRoundRect(color, Offset(size.width * 0.43f, size.height * 0.34f), Size(size.width * 0.55f, size.height * 0.32f), CornerRadius(8f, 8f), style = Stroke(2.dp.toPx()))
    }
}

private fun parsePeers(json: String): List<PeerItem> = runCatching {
    val arr = JSONArray(json)
    buildList {
        for (i in 0 until arr.length()) {
            val o = arr.getJSONObject(i)
            add(
                PeerItem(
                    deviceId = o.getString("device_id"),
                    name = o.getString("name"),
                    os = o.optString("os", "unknown"),
                    alwaysReceive = o.optBoolean("always_receive"),
                    receiveText = o.optBoolean("receive_text"),
                    lastAddr = if (o.isNull("last_addr")) null else o.optString("last_addr"),
                )
            )
        }
    }
}.getOrDefault(emptyList())

private fun queryUriMeta(context: Context, uri: Uri): Pair<String, Long> = runCatching {
    context.contentResolver.query(
        uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null,
    )?.use { cursor ->
        if (cursor.moveToFirst()) {
            val name = cursor.getString(0)?.replace(Regex("[^a-zA-Z0-9._-]"), "_")?.ifBlank { null } ?: "shared_file"
            val size = if (cursor.isNull(1)) -1L else cursor.getLong(1)
            return@use name to size
        }
        "shared_file" to -1L
    } ?: ("shared_file" to -1L)
}.getOrDefault("shared_file" to -1L)

private fun copyUriToCache(context: Context, uri: Uri): File? = runCatching {
    val input = context.contentResolver.openInputStream(uri) ?: return null
    input.use {
        val outFile = File.createTempFile("ec-send-", ".tmp", context.cacheDir)
        try {
            FileOutputStream(outFile).use { output -> input.copyTo(output, 256 * 1024) }
            outFile
        } catch (e: Exception) {
            outFile.delete()
            throw e
        }
    }
}.getOrNull()

private fun readThermalLabel(context: Context): String = runCatching {
    val thermal = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager
        when (pm?.currentThermalStatus) {
            PowerManager.THERMAL_STATUS_NONE -> "none"
            PowerManager.THERMAL_STATUS_LIGHT -> "light"
            PowerManager.THERMAL_STATUS_MODERATE -> "mod"
            PowerManager.THERMAL_STATUS_SEVERE -> "severe"
            PowerManager.THERMAL_STATUS_CRITICAL -> "crit"
            else -> "unk"
        }
    } else "n/a"
    val batt = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
    val tenths = batt?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, -1) ?: -1
    "therm=$thermal temp=${if (tenths >= 0) "${tenths / 10.0}C" else "n/a"}"
}.getOrDefault("therm=err temp=n/a")

@Composable
private fun PageHeader(title: String, status: String, text: Color, secondary: Color, aqua: Color) {
    Column(Modifier.padding(start = 6.dp, bottom = 6.dp)) {
        Text(title, fontSize = 30.sp, fontWeight = FontWeight.Bold, color = text)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(aqua))
            Text(status, color = secondary, fontSize = 15.sp)
        }
    }
}

private data class ActivityRow(val peer: String, val sent: Boolean, val whenMs: Long, val status: String, val summary: String, val rate: String) {
    private val local = java.time.Instant.ofEpochMilli(whenMs).atZone(java.time.ZoneId.systemDefault())
    val day = when (local.toLocalDate()) {
        java.time.LocalDate.now() -> "Today"
        java.time.LocalDate.now().minusDays(1) -> "Yesterday"
        else -> local.toLocalDate().toString()
    }
    val time = local.format(java.time.format.DateTimeFormatter.ofPattern("h:mm a"))
}

private fun loadActivity(stateDir: String, names: Map<String, String>): List<ActivityRow> {
    val file = File(stateDir, "easyconnect.db")
    if (!file.exists()) return emptyList()
    val cutoff = System.currentTimeMillis() / 1000 - 7 * 86400
    return android.database.sqlite.SQLiteDatabase.openDatabase(
        file.absolutePath, null, android.database.sqlite.SQLiteDatabase.OPEN_READONLY
    ).use { db ->
        db.rawQuery(
            """SELECT peer_id,direction,completed_at_unix,status,item_count,total_bytes,bytes_per_sec
               FROM transfer_history WHERE completed_at_unix >= ? ORDER BY completed_at_unix DESC""",
            arrayOf(cutoff.toString())
        ).use { rows ->
            buildList {
                while (rows.moveToNext()) {
                    val sent = rows.getString(1) == "send"
                    val peer = names[rows.getString(0)] ?: "Unknown device"
                    val count = rows.getInt(4)
                    val size = "%.2f MB".format(rows.getLong(5) / 1_000_000.0)
                    add(ActivityRow(if (sent) "Sent to $peer" else "Received from $peer", sent,
                        rows.getLong(2) * 1000, rows.getString(3),
                        if (count == 1) "1 item · $size" else "$count items · $size",
                        if (rows.isNull(6)) "Speed unavailable" else "Avg %.1f MB/s".format(rows.getLong(6) / 1e6)))
                }
            }
        }
    }
}

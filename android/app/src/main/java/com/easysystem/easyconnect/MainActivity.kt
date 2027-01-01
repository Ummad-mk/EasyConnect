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
)

private object EcPalette {
    val LightBgTop = Color(0xFFE7F6F5)
    val LightBgBot = Color(0xFFF3FAFA)
    val LightCard = Color(0xEBFFFFFF)
    val LightTile = Color(0xFFF4FAFA)
    val LightBorder = Color(0x1A004B50)
    val LightText = Color(0xFF1A2B2F)
    val LightSub = Color(0xFF5D7378)
    val LightAccent = Color(0xFF008B8D)

    val DarkBgTop = Color(0xFF0B2228)
    val DarkBgBot = Color(0xFF071317)
    val DarkCard = Color(0xDB132A30)
    val DarkTile = Color(0xE018363E)
    val DarkBorder = Color(0x3364E2CF)
    val DarkText = Color(0xFFEDF5F6)
    val DarkSub = Color(0xFF9BB6BC)
    val DarkAccent = Color(0xFF008F95)
    val DarkAqua = Color(0xFF5AE0CD)
}

class MainActivity : ComponentActivity() {
    private val worker = Executors.newSingleThreadExecutor()
    private var multicastLock: WifiManager.MulticastLock? = null
    private var sharedUrisState = mutableStateOf<List<Uri>>(emptyList())
    private var sharedTextState = mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Notifications.ensureChannels(this)
        captureShareIntent(intent)

        val stateDir = File(filesDir, "easyconnect").apply { mkdirs() }.absolutePath
        val inboxDir = File(getExternalFilesDir(null) ?: filesDir, "Received")
            .apply { mkdirs() }
            .absolutePath

        val prefs = getSharedPreferences("easyconnect_ui", Context.MODE_PRIVATE)
        val hasSavedTheme = prefs.contains("dark_mode")

        setContent {
            val sysDark = isSystemInDarkTheme()
            var isDark by remember {
                mutableStateOf(if (hasSavedTheme) prefs.getBoolean("dark_mode", sysDark) else sysDark)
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
        NativeBridge.nativeStopListener()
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
    var listenerPort by remember { mutableIntStateOf(0) }
    var qrInput by remember { mutableStateOf("") }
    var statusText by remember { mutableStateOf("Ready") }
    var peers by remember { mutableStateOf<List<PeerItem>>(emptyList()) }
    var pendingTarget by remember { mutableStateOf<PeerItem?>(null) }
    var pairingActive by remember { mutableStateOf(false) }
    var pairPrompt by remember { mutableStateOf<Pair<String, String>?>(null) }
    var offerPrompt by remember { mutableStateOf<Triple<String, Int, Long>?>(null) }
    var activeTab by remember { mutableIntStateOf(2) } // 0=Activity, 1=Transfers, 2=Send, 3=Devices, 4=Settings
    val keystoreLabel = remember { KeystoreVault.statusLabel() }

    val cardBg = if (isDark) EcPalette.DarkCard else EcPalette.LightCard
    val tileBg = if (isDark) EcPalette.DarkTile else EcPalette.LightTile
    val borderCol = if (isDark) EcPalette.DarkBorder else EcPalette.LightBorder
    val txt = if (isDark) EcPalette.DarkText else EcPalette.LightText
    val sub = if (isDark) EcPalette.DarkSub else EcPalette.LightSub
    val accent = if (isDark) EcPalette.DarkAccent else EcPalette.LightAccent
    val aqua = if (isDark) EcPalette.DarkAqua else EcPalette.LightAccent

    fun refreshPeers() {
        worker.execute {
            val raw = NativeBridge.nativeListPeers(stateDir)
            val parsed = parsePeers(raw)
            context.mainExecutor.execute { peers = parsed }
        }
    }

    fun sendUrisToPeer(peer: PeerItem, uris: List<Uri>) {
        val addr = peer.lastAddr
        if (addr.isNullOrBlank()) {
            statusText = "No cached address for ${peer.name}. Re-pair or start listener."
            return
        }
        statusText = "Sending ${uris.size} item(s) to ${peer.name}..."
        worker.execute {
            val fds = ArrayList<Int>(uris.size)
            val names = ArrayList<String>(uris.size)
            val sizes = ArrayList<Long>(uris.size)
            val fallbackFiles = ArrayList<File>()
            try {
                for (uri in uris) {
                    val meta = queryUriMeta(context, uri)
                    val pfd = runCatching { context.contentResolver.openFileDescriptor(uri, "r") }.getOrNull()
                    val size = meta.second.takeIf { it >= 0L } ?: (pfd?.statSize ?: -1L)
                    if (pfd != null && size >= 0L) {
                        fds.add(pfd.detachFd())
                        names.add(meta.first)
                        sizes.add(size)
                    } else {
                        pfd?.close()
                        val copied = copyUriToCache(context, uri)
                        if (copied != null) fallbackFiles.add(copied)
                    }
                }
                val rawJson = if (fds.isNotEmpty()) {
                    NativeBridge.nativeSendFds(
                        stateDir, addr, peer.deviceId,
                        fds.toIntArray(), names.toTypedArray(), sizes.toLongArray(),
                    )
                } else if (fallbackFiles.isNotEmpty()) {
                    NativeBridge.nativeSendFile(stateDir, addr, peer.deviceId, fallbackFiles.first().absolutePath)
                } else {
                    """{"ok":false,"message":"Could not open selected file(s)"}"""
                }
                val res = JSONObject(rawJson)
                val msg = res.optString("message", "Done")
                val therm = readThermalLabel(context)
                context.mainExecutor.execute {
                    statusText = if (res.optBoolean("ok")) {
                        Notifications.notifyComplete(context, msg)
                        "$msg | $therm"
                    } else {
                        "Send failed: $msg"
                    }
                    onClearShared()
                }
            } finally {
                fallbackFiles.forEach { it.delete() }
            }
        }
    }

    fun sendClipboardToPeer(peer: PeerItem) {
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
        val peer = pendingTarget ?: peers.firstOrNull()
        if (uris.isNotEmpty() && peer != null) {
            sendUrisToPeer(peer, uris)
        } else if (uris.isNotEmpty()) {
            statusText = "Pair a device first to send files."
        }
    }

    val mediaPicker = rememberLauncherForActivityResult(ActivityResultContracts.GetMultipleContents()) { uris ->
        val peer = pendingTarget ?: peers.firstOrNull()
        if (uris.isNotEmpty() && peer != null) {
            sendUrisToPeer(peer, uris)
        }
    }

    LaunchedEffect(Unit) {
        worker.execute {
            val initJson = JSONObject(NativeBridge.nativeInit(stateDir, deviceName))
            val id = initJson.optString("device_id", "unknown")
            val peersList = parsePeers(NativeBridge.nativeListPeers(stateDir))
            context.mainExecutor.execute {
                deviceId = id
                peers = peersList
                statusText = "Ready"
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

    LaunchedEffect(listenerPort) {
        while (listenerPort > 0) {
            val raw = NativeBridge.nativePendingOffer()
            offerPrompt = if (raw.isNotBlank()) {
                runCatching { JSONObject(raw) }.getOrNull()?.let {
                    val peerName = it.optString("peer_name")
                    val cnt = it.optInt("item_count")
                    val totalBytes = it.optLong("total_bytes")
                    Notifications.notifyIncoming(context, peerName, cnt, totalBytes)
                    Triple(peerName, cnt, totalBytes)
                }
            } else {
                Notifications.cancelIncoming(context)
                null
            }
            kotlinx.coroutines.delay(500)
        }
        offerPrompt = null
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
        Scaffold(
            containerColor = Color.Transparent,
            bottomBar = {
                Surface(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 12.dp),
                    shape = RoundedCornerShape(28.dp),
                    color = cardBg,
                    tonalElevation = 8.dp,
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(1.dp, borderCol, RoundedCornerShape(28.dp))
                            .padding(horizontal = 8.dp, vertical = 6.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        BottomNavItem("Activity", activeTab == 0, aqua, sub) { activeTab = 0 }
                        BottomNavItem("Transfers", activeTab == 1, aqua, sub) { activeTab = 1 }
                        Box(
                            modifier = Modifier
                                .clip(RoundedCornerShape(18.dp))
                                .background(accent)
                                .clickable {
                                    if (activeTab == 2 && peers.isNotEmpty()) {
                                        pendingTarget = peers.first()
                                        filePicker.launch(arrayOf("*/*"))
                                    } else {
                                        activeTab = 2
                                    }
                                }
                                .padding(horizontal = 16.dp, vertical = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                SendIcon(Color.White, 18.dp)
                                Text("Send", color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                            }
                        }
                        BottomNavItem("Devices", activeTab == 3, aqua, sub) { activeTab = 3 }
                        BottomNavItem("Settings", activeTab == 4, aqua, sub) { activeTab = 4 }
                    }
                }
            }
        ) { padding ->
            LazyColumn(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(padding)
                    .padding(horizontal = 18.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                // Header with official logo + QR action (matching Images 1 & 2)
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
                                    .size(34.dp)
                                    .clip(RoundedCornerShape(9.dp)),
                            )
                            Text("EasyConnect", fontSize = 20.sp, fontWeight = FontWeight.Bold, color = txt)
                        }
                        Box(
                            modifier = Modifier
                                .size(40.dp)
                                .clip(RoundedCornerShape(12.dp))
                                .background(cardBg)
                                .border(1.dp, borderCol, RoundedCornerShape(12.dp))
                                .clickable { activeTab = 3 },
                            contentAlignment = Alignment.Center,
                        ) {
                            QrIcon(aqua, 20.dp)
                        }
                    }
                }

                // SEND TAB (EXACT match to Images 1 & 2)
                if (activeTab == 2) {
                    item {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text("Send files", fontSize = 30.sp, fontWeight = FontWeight.Bold, color = txt)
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
                                Text(statusText, fontSize = 14.sp, color = sub, maxLines = 1)
                            }
                        }
                    }

                    // Connected PC card
                    val primaryPeer = peers.firstOrNull()
                    if (primaryPeer != null) {
                        item {
                            GlassCard(cardBg, borderCol, onClick = {
                                if (sharedUris.isNotEmpty()) {
                                    sendUrisToPeer(primaryPeer, sharedUris)
                                } else {
                                    pendingTarget = primaryPeer
                                    filePicker.launch(arrayOf("*/*"))
                                }
                            }) {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                                    ) {
                                        LaptopHero(isDark, aqua)
                                        Column {
                                            Text(primaryPeer.name, fontSize = 17.sp, fontWeight = FontWeight.Bold, color = txt)
                                            Text(
                                                "${primaryPeer.os.replaceFirstChar { it.uppercase() }} · Connected",
                                                fontSize = 13.sp,
                                                color = sub,
                                            )
                                        }
                                    }
                                    ChevronIcon(sub, 16.dp)
                                }
                            }
                        }
                    }

                    // Large frosted folder hero card + Choose files + 3 quick tiles
                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 18.dp, vertical = 22.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(18.dp),
                            ) {
                                FolderHeroIllustration(isDark)

                                Button(
                                    onClick = {
                                        val peer = peers.firstOrNull()
                                        if (sharedUris.isNotEmpty() && peer != null) {
                                            sendUrisToPeer(peer, sharedUris)
                                        } else {
                                            pendingTarget = peer
                                            filePicker.launch(arrayOf("*/*"))
                                        }
                                    },
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(52.dp),
                                    shape = RoundedCornerShape(26.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = accent),
                                ) {
                                    Text(
                                        if (sharedUris.size > 1) "Send ${sharedUris.size} files" else "Choose files",
                                        fontSize = 16.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = Color.White,
                                    )
                                    Spacer(Modifier.width(8.dp))
                                    ChevronIcon(Color.White, 14.dp)
                                }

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
                                            pendingTarget = peers.firstOrNull()
                                            mediaPicker.launch("image/*")
                                        },
                                    ) { PhotoIcon(aqua, 24.dp) }
                                    QuickTile(
                                        modifier = Modifier.weight(1f),
                                        label = "Folders",
                                        bg = tileBg,
                                        border = borderCol,
                                        txt = txt,
                                        onClick = {
                                            pendingTarget = peers.firstOrNull()
                                            filePicker.launch(arrayOf("*/*"))
                                        },
                                    ) { FolderSmallIcon(aqua, 24.dp) }
                                    QuickTile(
                                        modifier = Modifier.weight(1f),
                                        label = "Clipboard",
                                        bg = tileBg,
                                        border = borderCol,
                                        txt = txt,
                                        onClick = {
                                            val peer = peers.firstOrNull()
                                            if (peer != null) sendClipboardToPeer(peer)
                                            else statusText = "Pair a device first"
                                        },
                                    ) { ClipIcon(aqua, 24.dp) }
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

                // ACTIVITY TAB
                if (activeTab == 0) {
                    item { Text("Activity", fontSize = 28.sp, fontWeight = FontWeight.Bold, color = txt) }
                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text("Latest status", fontWeight = FontWeight.SemiBold, color = txt)
                                Text(statusText, fontSize = 13.sp, color = sub)
                                Text("History retained locally for 7 days.", fontSize = 12.sp, color = sub)
                            }
                        }
                    }
                }

                // TRANSFERS TAB
                if (activeTab == 1) {
                    item { Text("Transfers", fontSize = 28.sp, fontWeight = FontWeight.Bold, color = txt) }
                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                Text(
                                    if (listenerPort > 0) "Receiver active on UDP $listenerPort" else "Receiver stopped",
                                    fontWeight = FontWeight.SemiBold,
                                    color = txt,
                                )
                                Text(statusText, fontSize = 13.sp, color = sub)
                                Button(
                                    onClick = {
                                        if (listenerPort == 0) {
                                            onMulticastNeeded(true)
                                            worker.execute {
                                                val bound = NativeBridge.nativeStartListener(stateDir, inboxDir, 0)
                                                context.mainExecutor.execute {
                                                    listenerPort = if (bound > 0) bound else 0
                                                    statusText = if (bound > 0) "Receiver active on port $bound" else "Failed to start"
                                                }
                                            }
                                        } else {
                                            NativeBridge.nativeStopListener()
                                            onMulticastNeeded(false)
                                            listenerPort = 0
                                            statusText = "Listener stopped"
                                        }
                                    },
                                    shape = RoundedCornerShape(22.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = accent),
                                ) {
                                    Text(if (listenerPort == 0) "Start Receiver" else "Stop Receiver")
                                }
                            }
                        }
                    }
                }

                // DEVICES TAB
                if (activeTab == 3) {
                    item { Text("Devices", fontSize = 28.sp, fontWeight = FontWeight.Bold, color = txt) }
                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                Text("Pair with Windows PC", fontWeight = FontWeight.SemiBold, color = txt)
                                OutlinedTextField(
                                    value = qrInput,
                                    onValueChange = { qrInput = it },
                                    label = { Text("Paste QR invite JSON") },
                                    modifier = Modifier.fillMaxWidth(),
                                    maxLines = 3,
                                )
                                Button(
                                    enabled = qrInput.trim().startsWith("{"),
                                    shape = RoundedCornerShape(22.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = accent),
                                    onClick = {
                                        val payload = qrInput.trim()
                                        pairingActive = true
                                        statusText = "Connecting over mTLS 1.3..."
                                        worker.execute {
                                            val res = JSONObject(NativeBridge.nativePairJoin(stateDir, payload))
                                            val refreshed = parsePeers(NativeBridge.nativeListPeers(stateDir))
                                            context.mainExecutor.execute {
                                                pairingActive = false
                                                peers = refreshed
                                                val code = res.optString("code")
                                                statusText = if (res.optBoolean("ok")) {
                                                    "${res.optString("message")} · Code: $code"
                                                } else {
                                                    "Pair failed: ${res.optString("message")}"
                                                }
                                                if (res.optBoolean("ok")) qrInput = ""
                                            }
                                        }
                                    },
                                ) {
                                    Text("Pair Device")
                                }
                            }
                        }
                    }
                    items(peers, key = { it.deviceId }) { peer ->
                        GlassCard(cardBg, borderCol) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text("${peer.name} (${peer.os})", fontWeight = FontWeight.SemiBold, color = txt)
                                Text(
                                    "${peer.deviceId} · ${peer.lastAddr ?: "no cached addr"}",
                                    fontFamily = FontFamily.Monospace,
                                    fontSize = 11.sp,
                                    color = sub,
                                )
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Button(
                                        onClick = {
                                            worker.execute {
                                                val ok = NativeBridge.nativeSetReceivePermission(stateDir, peer.deviceId, true)
                                                context.mainExecutor.execute {
                                                    statusText = if (ok) "Auto-accept enabled for ${peer.name}" else "Failed"
                                                }
                                            }
                                        },
                                        shape = RoundedCornerShape(18.dp),
                                        colors = ButtonDefaults.buttonColors(containerColor = accent),
                                    ) { Text("Auto-accept") }
                                    OutlinedButton(onClick = {
                                        worker.execute {
                                            NativeBridge.nativeRevokePeer(stateDir, peer.deviceId)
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

                // SETTINGS TAB — EXACTLY 2 THEMES: LIGHT & DARK!
                if (activeTab == 4) {
                    item { Text("Settings", fontSize = 28.sp, fontWeight = FontWeight.Bold, color = txt) }
                    item {
                        GlassCard(cardBg, borderCol) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(16.dp),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text("Theme", fontSize = 16.sp, fontWeight = FontWeight.SemiBold, color = txt)
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    if (!isDark) {
                                        Button(
                                            onClick = { onToggleTheme(false) },
                                            shape = RoundedCornerShape(20.dp),
                                            colors = ButtonDefaults.buttonColors(containerColor = accent),
                                        ) { Text("Light") }
                                        OutlinedButton(
                                            onClick = { onToggleTheme(true) },
                                            shape = RoundedCornerShape(20.dp),
                                        ) { Text("Dark", color = txt) }
                                    } else {
                                        OutlinedButton(
                                            onClick = { onToggleTheme(false) },
                                            shape = RoundedCornerShape(20.dp),
                                        ) { Text("Light", color = txt) }
                                        Button(
                                            onClick = { onToggleTheme(true) },
                                            shape = RoundedCornerShape(20.dp),
                                            colors = ButtonDefaults.buttonColors(containerColor = accent),
                                        ) { Text("Dark") }
                                    }
                                }
                            }
                        }
                    }
                    item {
                        GlassCard(cardBg, borderCol) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(deviceName, fontWeight = FontWeight.SemiBold, color = txt)
                                Text("ID: $deviceId", fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = sub)
                                Text("Keys: $keystoreLabel", fontSize = 12.sp, color = sub)
                                Text("Local transfers · No account or cloud required", fontSize = 12.sp, color = sub)
                            }
                        }
                    }
                }

                item { Spacer(Modifier.height(10.dp)) }
            }
        }
    }
}

@Composable
private fun GlassCard(
    bg: Color,
    border: Color,
    onClick: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val mod = Modifier
        .fillMaxWidth()
        .clip(RoundedCornerShape(22.dp))
        .background(bg)
        .border(1.dp, border, RoundedCornerShape(22.dp))
        .let { if (onClick != null) it.clickable { onClick() } else it }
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
    Column(
        modifier = modifier
            .height(92.dp)
            .clip(RoundedCornerShape(18.dp))
            .background(bg)
            .border(1.dp, border, RoundedCornerShape(18.dp))
            .clickable { onClick() }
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
    val col = if (selected) aqua else sub
    Column(
        modifier = Modifier
            .clip(RoundedCornerShape(14.dp))
            .clickable { onClick() }
            .padding(horizontal = 8.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        NavGlyph(label, col, 18.dp)
        Spacer(Modifier.height(2.dp))
        Text(label, fontSize = 10.sp, color = col, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal)
    }
}

@Composable
private fun FolderHeroIllustration(isDark: Boolean) {
    val back = if (isDark) Color(0xFF1A4952) else Color(0xFFCDEEEB)
    val sheet = if (isDark) Color(0xFF3CE0C9) else Color(0xFF4FD6C6)
    val front = if (isDark) Color(0xDD215560) else Color(0xEAFFFFFF)
    val edge = if (isDark) Color(0x667CEEE0) else Color(0x33008B8D)
    Box(modifier = Modifier.size(width = 160.dp, height = 112.dp)) {
        Box(
            Modifier
                .offset(x = 16.dp, y = 4.dp)
                .size(width = 56.dp, height = 24.dp)
                .clip(RoundedCornerShape(topStart = 10.dp, topEnd = 10.dp))
                .background(back)
        )
        Box(
            Modifier
                .offset(x = 16.dp, y = 16.dp)
                .size(width = 128.dp, height = 86.dp)
                .clip(RoundedCornerShape(18.dp))
                .background(back)
                .border(1.dp, edge, RoundedCornerShape(18.dp))
        )
        Box(
            Modifier
                .offset(x = 30.dp, y = 20.dp)
                .size(width = 100.dp, height = 74.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(sheet)
        )
        Box(
            Modifier
                .offset(x = 20.dp, y = 32.dp)
                .size(width = 120.dp, height = 70.dp)
                .clip(RoundedCornerShape(18.dp))
                .background(front)
                .border(1.2.dp, edge, RoundedCornerShape(18.dp))
        )
    }
}

@Composable
private fun LaptopHero(isDark: Boolean, aqua: Color) {
    Box(
        modifier = Modifier
            .size(54.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(if (isDark) Color(0xFF173840) else Color(0xFFE4F4F3)),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(30.dp)) {
            drawRoundRect(aqua, Offset(3f, 5f), Size(size.width - 6f, size.height - 12f), CornerRadius(3f, 3f), style = Stroke(2.2f))
            drawLine(aqua, Offset(0f, size.height - 4f), Offset(size.width, size.height - 4f), strokeWidth = 2.6f, cap = StrokeCap.Round)
        }
    }
}

@Composable
private fun NavGlyph(label: String, color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val w = size.width; val h = size.height
        val s = Stroke(width = 2.1f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (label) {
            "Activity" -> {
                val path = Path().apply {
                    moveTo(0f, h * 0.55f); lineTo(w * 0.25f, h * 0.55f); lineTo(w * 0.42f, h * 0.2f)
                    lineTo(w * 0.6f, h * 0.85f); lineTo(w * 0.78f, h * 0.55f); lineTo(w, h * 0.55f)
                }
                drawPath(path, color, style = s)
            }
            "Transfers" -> {
                drawLine(color, Offset(w * 0.3f, h * 0.15f), Offset(w * 0.3f, h * 0.85f), 2.1f, StrokeCap.Round)
                drawLine(color, Offset(w * 0.7f, h * 0.15f), Offset(w * 0.7f, h * 0.85f), 2.1f, StrokeCap.Round)
            }
            "Devices" -> {
                drawRoundRect(color, Offset(2f, 3f), Size(w - 4f, h * 0.65f), CornerRadius(3f, 3f), style = s)
                drawLine(color, Offset(0f, h * 0.86f), Offset(w, h * 0.86f), 2.2f, StrokeCap.Round)
            }
            else -> {
                drawCircle(color, radius = w * 0.32f, style = s)
                drawCircle(color, radius = w * 0.10f)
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
        }
        drawPath(path, color, style = Stroke(2.2f, join = StrokeJoin.Round))
    }
}

@Composable
private fun QrIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        val s = Stroke(2.1f)
        val q = size.width * 0.36f
        drawRoundRect(color, Offset(1f, 1f), Size(q, q), CornerRadius(2f, 2f), style = s)
        drawRoundRect(color, Offset(size.width - q - 1f, 1f), Size(q, q), CornerRadius(2f, 2f), style = s)
        drawRoundRect(color, Offset(1f, size.height - q - 1f), Size(q, q), CornerRadius(2f, 2f), style = s)
        drawRect(color, Offset(size.width - q + 2f, size.height - q + 2f), Size(q - 4f, q - 4f))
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
        drawPath(p, color, style = Stroke(2.4f, cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
}

@Composable
private fun PhotoIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        drawRoundRect(color, Offset(1f, 2f), Size(size.width - 2f, size.height - 4f), CornerRadius(4f, 4f), style = Stroke(2.2f))
        drawCircle(color, radius = size.width * 0.1f, center = Offset(size.width * 0.32f, size.height * 0.35f))
        val p = Path().apply {
            moveTo(3f, size.height * 0.78f); lineTo(size.width * 0.42f, size.height * 0.46f)
            lineTo(size.width * 0.65f, size.height * 0.68f); lineTo(size.width * 0.8f, size.height * 0.54f)
            lineTo(size.width - 3f, size.height * 0.78f)
        }
        drawPath(p, color, style = Stroke(2f, cap = StrokeCap.Round, join = StrokeJoin.Round))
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
        drawPath(p, color, style = Stroke(2.2f, join = StrokeJoin.Round))
    }
}

@Composable
private fun ClipIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        drawRoundRect(color, Offset(4f, 5f), Size(size.width - 8f, size.height - 7f), CornerRadius(3f, 3f), style = Stroke(2.2f))
        drawRoundRect(color, Offset(size.width * 0.3f, 2f), Size(size.width * 0.4f, 6f), CornerRadius(2f, 2f), style = Stroke(2f))
    }
}

@Composable
private fun LinkIcon(color: Color, sz: Dp) {
    Canvas(Modifier.size(sz)) {
        drawRoundRect(color, Offset(2f, size.height * 0.34f), Size(size.width * 0.55f, size.height * 0.32f), CornerRadius(8f, 8f), style = Stroke(2.2f))
        drawRoundRect(color, Offset(size.width * 0.43f, size.height * 0.34f), Size(size.width * 0.55f, size.height * 0.32f), CornerRadius(8f, 8f), style = Stroke(2.2f))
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
    val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
        ?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
        ?.replace(Regex("[^a-zA-Z0-9._-]"), "_")
        ?.ifBlank { null }
        ?: "shared_file"
    val outFile = File(context.cacheDir, name)
    context.contentResolver.openInputStream(uri)?.use { input ->
        FileOutputStream(outFile).use { output -> input.copyTo(output) }
    } ?: return null
    outFile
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

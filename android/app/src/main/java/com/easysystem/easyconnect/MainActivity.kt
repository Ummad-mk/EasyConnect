package com.easysystem.easyconnect

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.Surface
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.Color
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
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

        val easyConnectDark = darkColorScheme(
            primary = Color(0xFF008F95),
            onPrimary = Color(0xFFFFFFFF),
            secondary = Color(0xFF64E2CF),
            background = Color(0xFF0D1B22),
            onBackground = Color(0xFFE6F0F2),
            surface = Color(0xFF15343C),
            onSurface = Color(0xFFE6F0F2),
            surfaceVariant = Color(0xFF112830),
            onSurfaceVariant = Color(0xFFB4CBD0),
        )
        val easyConnectLight = lightColorScheme(
            primary = Color(0xFF008F95),
            onPrimary = Color(0xFFFFFFFF),
            secondary = Color(0xFF0B6F74),
            background = Color(0xFFF3F8F9),
            surface = Color(0xFFFFFFFF),
            onSurface = Color(0xFF0D1B22),
        )

        setContent {
            val dark = isSystemInDarkTheme()
            MaterialTheme(colorScheme = if (dark) easyConnectDark else easyConnectLight) {
                EasyConnectScreen(
                    stateDir = stateDir,
                    inboxDir = inboxDir,
                    worker = worker,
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
    var statusText by remember { mutableStateOf("Initializing local identity...") }
    var peers by remember { mutableStateOf<List<PeerItem>>(emptyList()) }
    var pendingTarget by remember { mutableStateOf<PeerItem?>(null) }
    var clipDraft by remember { mutableStateOf("") }
    var pairingActive by remember { mutableStateOf(false) }
    var pairPrompt by remember { mutableStateOf<Pair<String, String>?>(null) } // (peerName, code)
    var offerPrompt by remember { mutableStateOf<Triple<String, Int, Long>?>(null) } // (peerName, count, bytes)

    androidx.compose.runtime.LaunchedEffect(pairingActive) {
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

    androidx.compose.runtime.LaunchedEffect(listenerPort) {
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
        statusText = "Streaming ${uris.size} item(s) to ${peer.name}..."
        worker.execute {
            val fds = ArrayList<Int>(uris.size)
            val names = ArrayList<String>(uris.size)
            val sizes = ArrayList<Long>(uris.size)
            val fallbackFiles = ArrayList<File>()
            try {
                for (uri in uris) {
                    val meta = queryUriMeta(context, uri)
                    val pfd = runCatching {
                        context.contentResolver.openFileDescriptor(uri, "r")
                    }.getOrNull()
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
                        stateDir,
                        addr,
                        peer.deviceId,
                        fds.toIntArray(),
                        names.toTypedArray(),
                        sizes.toLongArray(),
                    )
                } else if (fallbackFiles.isNotEmpty()) {
                    NativeBridge.nativeSendFile(
                        stateDir,
                        addr,
                        peer.deviceId,
                        fallbackFiles.first().absolutePath,
                    )
                } else {
                    """{"ok":false,"message":"Could not open selected file(s)"}"""
                }
                val res = JSONObject(rawJson)
                val msg = res.optString("message", "Done")
                val connMs = res.optLong("connect_ms", -1L)
                val firstMs = res.optLong("first_byte_ms", -1L)
                val detail = buildString {
                    if (connMs >= 0) append(" | conn ${connMs}ms")
                    if (firstMs >= 0) append(" | first ${firstMs}ms")
                }
                context.mainExecutor.execute {
                    statusText = if (res.optBoolean("ok")) {
                        Notifications.notifyComplete(context, msg)
                        "$msg$detail"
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

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        val peer = pendingTarget
        if (uris.isNotEmpty() && peer != null) {
            sendUrisToPeer(peer, uris)
        }
    }

    androidx.compose.runtime.LaunchedEffect(Unit) {
        worker.execute {
            val initJson = JSONObject(NativeBridge.nativeInit(stateDir, deviceName))
            val id = initJson.optString("device_id", "unknown")
            val ok = initJson.optBoolean("ok")
            val peersList = parsePeers(NativeBridge.nativeListPeers(stateDir))
            context.mainExecutor.execute {
                deviceId = id
                peers = peersList
                statusText = if (ok) "Ready (mTLS 1.3 · zero backend)" else initJson.optString("error")
            }
        }
    }

    pairPrompt?.let { (peerName, code) ->
        AlertDialog(
            onDismissRequest = {
                NativeBridge.nativeConfirmPair(false)
                pairPrompt = null
            },
            title = { Text("Confirm Pairing Code") },
            text = {
                Text("Verify this 6-digit code matches '$peerName':\n\n$code")
            },
            confirmButton = {
                Button(onClick = {
                    NativeBridge.nativeConfirmPair(true)
                    pairPrompt = null
                }) {
                    Text("Codes match")
                }
            },
            dismissButton = {
                OutlinedButton(onClick = {
                    NativeBridge.nativeConfirmPair(false)
                    pairPrompt = null
                }) {
                    Text("Cancel")
                }
            },
        )
    }

    offerPrompt?.let { (peerName, count, totalBytes) ->
        val sizeMb = String.format("%.1f MB", totalBytes / 1_000_000.0)
        AlertDialog(
            onDismissRequest = {
                NativeBridge.nativeDecideOffer(false)
                offerPrompt = null
            },
            title = { Text("Incoming from $peerName") },
            text = { Text("Accept $count item(s) ($sizeMb)?") },
            confirmButton = {
                Button(onClick = {
                    NativeBridge.nativeDecideOffer(true)
                    offerPrompt = null
                }) {
                    Text("Accept")
                }
            },
            dismissButton = {
                OutlinedButton(onClick = {
                    NativeBridge.nativeDecideOffer(false)
                    offerPrompt = null
                }) {
                    Text("Decline")
                }
            },
        )
    }

    val keystoreLabel = remember { KeystoreVault.statusLabel() }
    var activeTab by remember { mutableIntStateOf(2) } // 0=Activity, 1=Active, 2=Send, 3=Devices, 4=Settings

    Scaffold(
        bottomBar = {
            // Q13: Adaptive floating glass bottom navigation with raised central Send action.
            Surface(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                shape = RoundedCornerShape(24.dp),
                color = MaterialTheme.colorScheme.surface.copy(alpha = 0.90f),
                tonalElevation = 6.dp,
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 6.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.SpaceEvenly,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val tabs = listOf("Activity", "Active", "Send", "Devices", "Settings")
                    tabs.forEachIndexed { idx, label ->
                        val isCenter = idx == 2
                        val selected = (activeTab == idx)
                        if (isCenter) {
                            Button(
                                onClick = {
                                    if (activeTab == 2 && peers.isNotEmpty()) {
                                        pendingTarget = peers.first()
                                        filePicker.launch(arrayOf("*/*"))
                                    } else {
                                        activeTab = idx
                                    }
                                },
                                shape = RoundedCornerShape(20.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = MaterialTheme.colorScheme.primary,
                                ),
                            ) {
                                Text(label, fontWeight = FontWeight.SemiBold)
                            }
                        } else {
                            OutlinedButton(
                                onClick = { activeTab = idx },
                                shape = RoundedCornerShape(16.dp),
                            ) {
                                Text(
                                    label,
                                    color = if (selected) {
                                        MaterialTheme.colorScheme.secondary
                                    } else {
                                        MaterialTheme.colorScheme.onSurfaceVariant
                                    },
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            }
                        }
                    }
                }
            }
        }
    ) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                Text(
                    "EasyConnect",
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    "Your devices. Your data. Your control.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            if (activeTab == 1 || activeTab == 4) item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(14.dp)) {
                        Text(deviceName, fontWeight = FontWeight.SemiBold)
                        Text(
                            "ID: $deviceId",
                            fontFamily = FontFamily.Monospace,
                            style = MaterialTheme.typography.bodySmall,
                        )
                        Text(
                            if (listenerPort > 0) "Listening on UDP $listenerPort" else "Listener stopped",
                            style = MaterialTheme.typography.bodySmall,
                        )
                        Text(
                            "Keys: $keystoreLabel",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(
                            "Local transfers · No account or cloud required",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Spacer(Modifier.height(8.dp))
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = {
                                if (listenerPort == 0) {
                                    onMulticastNeeded(true)
                                    worker.execute {
                                        val bound = NativeBridge.nativeStartListener(stateDir, inboxDir, 0)
                                        context.mainExecutor.execute {
                                            listenerPort = if (bound > 0) bound else 0
                                            statusText = if (bound > 0) {
                                                "Receiver active on port $bound"
                                            } else {
                                                "Failed to start listener"
                                            }
                                        }
                                    }
                                } else {
                                    NativeBridge.nativeStopListener()
                                    onMulticastNeeded(false)
                                    listenerPort = 0
                                    statusText = "Listener stopped"
                                }
                            }) {
                                Text(if (listenerPort == 0) "Start Receiver" else "Stop Receiver")
                            }
                            OutlinedButton(onClick = { refreshPeers() }) {
                                Text("Refresh")
                            }
                        }
                    }
                }
            }

            if (activeTab == 2 && (sharedUris.isNotEmpty() || !sharedText.isNullOrBlank())) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(modifier = Modifier.padding(14.dp)) {
                            Text(
                                if (sharedUris.size > 1) {
                                    "${sharedUris.size} shared files ready (single batch)"
                                } else {
                                    "Shared item ready to send"
                                },
                                fontWeight = FontWeight.SemiBold,
                            )
                            Text(
                                if (sharedUris.isNotEmpty()) {
                                    sharedUris.first().lastPathSegment ?: "${sharedUris.size} items"
                                } else {
                                    sharedText.orEmpty()
                                },
                                style = MaterialTheme.typography.bodySmall,
                            )
                            Text(
                                "Tap a paired device below to send.",
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            }

            if (activeTab == 0 || activeTab == 1 || activeTab == 2) item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(14.dp)) {
                        Text(if (activeTab == 0) "Recent Activity" else "Status", fontWeight = FontWeight.SemiBold)
                        Text(statusText, style = MaterialTheme.typography.bodySmall)
                        if (activeTab == 0) {
                            Spacer(Modifier.height(4.dp))
                            Text(
                                "History is retained locally for 7 days.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }

            if (activeTab == 3) item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(14.dp)) {
                        Text("Pair with Windows PC", fontWeight = FontWeight.SemiBold)
                        Spacer(Modifier.height(6.dp))
                        OutlinedTextField(
                            value = qrInput,
                            onValueChange = { qrInput = it },
                            label = { Text("Paste QR invite JSON") },
                            modifier = Modifier.fillMaxWidth(),
                            maxLines = 3,
                        )
                        Spacer(Modifier.height(8.dp))
                        Button(
                            enabled = qrInput.trim().startsWith("{"),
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

            if (activeTab == 2 || activeTab == 3) item {
                Text(
                    "Paired Devices (${peers.size})",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
            }

            if (activeTab == 2 || activeTab == 3) items(peers, key = { it.deviceId }) { peer ->
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(14.dp)) {
                        Text("${peer.name} (${peer.os})", fontWeight = FontWeight.SemiBold)
                        Text(
                            "${peer.deviceId} · ${peer.lastAddr ?: "no cached addr"}",
                            fontFamily = FontFamily.Monospace,
                            style = MaterialTheme.typography.bodySmall,
                        )
                        Spacer(Modifier.height(8.dp))
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = {
                                if (sharedUris.isNotEmpty()) {
                                    sendUrisToPeer(peer, sharedUris)
                                } else {
                                    pendingTarget = peer
                                    filePicker.launch(arrayOf("*/*"))
                                }
                            }) {
                                Text(if (sharedUris.size > 1) "Send ${sharedUris.size}" else "Send Files")
                            }
                            OutlinedButton(onClick = {
                                val addr = peer.lastAddr
                                val text = sharedText ?: clipDraft.ifBlank { "Hello from Android!" }
                                if (addr.isNullOrBlank()) {
                                    statusText = "No cached address for ${peer.name}"
                                } else {
                                    worker.execute {
                                        val res = JSONObject(
                                            NativeBridge.nativeSendClipboard(
                                                stateDir,
                                                addr,
                                                peer.deviceId,
                                                text,
                                            )
                                        )
                                        context.mainExecutor.execute {
                                            statusText = res.optString("message")
                                            if (sharedText != null) onClearShared()
                                        }
                                    }
                                }
                            }) {
                                Text("Send Clip")
                            }
                            OutlinedButton(onClick = {
                                worker.execute {
                                    val ok = NativeBridge.nativeSetReceivePermission(stateDir, peer.deviceId, true)
                                    context.mainExecutor.execute {
                                        statusText = if (ok) "Auto-receive enabled for ${peer.name}" else "Failed to update permission"
                                    }
                                }
                            }) {
                                Text("Auto")
                            }
                            OutlinedButton(onClick = {
                                worker.execute {
                                    NativeBridge.nativeRevokePeer(stateDir, peer.deviceId)
                                    val refreshed = parsePeers(NativeBridge.nativeListPeers(stateDir))
                                    context.mainExecutor.execute {
                                        peers = refreshed
                                        statusText = "Revoked ${peer.name}"
                                    }
                                }
                            }) {
                                Text("Revoke")
                            }
                        }
                    }
                }
            }
        }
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
        uri,
        arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
        null,
        null,
        null,
    )?.use { cursor ->
        if (cursor.moveToFirst()) {
            val name = cursor.getString(0)
                ?.replace(Regex("[^a-zA-Z0-9._-]"), "_")
                ?.ifBlank { null }
                ?: "shared_file"
            val size = if (cursor.isNull(1)) -1L else cursor.getLong(1)
            return@use name to size
        }
        "shared_file" to -1L
    } ?: ("shared_file" to -1L)
}.getOrDefault("shared_file" to -1L)

private fun copyUriToCache(context: Context, uri: Uri): File? = runCatching {
    val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
        ?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
        ?.replace(Regex("[^a-zA-Z0-9._-]"), "_")
        ?.ifBlank { null }
        ?: "shared_file"
    val outFile = File(context.cacheDir, name)
    context.contentResolver.openInputStream(uri)?.use { input ->
        FileOutputStream(outFile).use { output -> input.copyTo(output) }
    } ?: return null
    outFile
}.getOrNull()

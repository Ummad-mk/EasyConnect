package com.easysystem.easyconnect

object NativeBridge {
    init {
        System.loadLibrary("connect_mobile")
    }

    external fun nativeInit(stateDir: String, deviceName: String): String
    external fun nativeListPeers(stateDir: String): String
    external fun nativePairJoin(stateDir: String, qrJson: String): String
    external fun nativeSendFile(
        stateDir: String,
        targetAddr: String,
        peerId: String,
        filePath: String,
    ): String
    external fun nativeSendFd(
        stateDir: String,
        targetAddr: String,
        peerId: String,
        fd: Int,
        displayName: String,
        fileSize: Long,
    ): String
    external fun nativeSendFds(
        stateDir: String,
        targetAddr: String,
        peerId: String,
        fds: IntArray,
        displayNames: Array<String>,
        fileSizes: LongArray,
    ): String
    external fun nativeSendClipboard(
        stateDir: String,
        targetAddr: String,
        peerId: String,
        text: String,
    ): String
    external fun nativeRevokePeer(stateDir: String, deviceId: String): Boolean
    external fun nativeSetReceivePermission(stateDir: String, deviceId: String, allow: Boolean): Boolean
    external fun nativePendingPair(): String
    external fun nativeConfirmPair(accept: Boolean): Boolean
    external fun nativePendingOffer(): String
    external fun nativeDecideOffer(accept: Boolean): Boolean
    external fun nativeStartListener(stateDir: String, inboxDir: String, port: Int): Int
    external fun nativeStopListener()
}

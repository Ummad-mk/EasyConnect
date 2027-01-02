# Run on Windows after :app:assembleRelease. Keep signing material outside the checkout.
param([switch]$CreateKey)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$private = Join-Path $env:LOCALAPPDATA 'EasyConnectSigning'
$key = Join-Path $private 'release.p12'
$password = Join-Path $private 'password.dpapi'
$signer = Join-Path $env:ANDROID_HOME 'build-tools\35.0.0\apksigner.bat'
$inputApk = Join-Path $root 'android\app\build\outputs\apk\release\app-release-unsigned.apk'
$output = Join-Path $root 'target\installers'
$apk = Join-Path $output 'EasyConnect-0.1.0-Android-arm64.apk'
if (!(Test-Path -LiteralPath $inputApk) -or !(Test-Path -LiteralPath $signer)) {
    throw 'Build the unsigned release APK and install Android build tools 35.0.0 first.'
}
New-Item -ItemType Directory -Force -Path $output | Out-Null
try {
    if ($CreateKey) {
        if ((Test-Path $key) -or (Test-Path $password)) { throw 'Signing material already exists. Omit -CreateKey.' }
        New-Item -ItemType Directory -Force -Path $private | Out-Null
        $random = New-Object byte[] 32
        [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($random)
        $env:EC_APK_PASSWORD = [Convert]::ToBase64String($random)
        ConvertTo-SecureString $env:EC_APK_PASSWORD -AsPlainText -Force | ConvertFrom-SecureString | Set-Content $password
        keytool -genkeypair -alias easyconnect -keystore $key -storetype PKCS12 -storepass:env EC_APK_PASSWORD -keyalg RSA -keysize 3072 -validity 10950 -dname "CN=EasyConnect" -noprompt
        if ($LASTEXITCODE) { throw 'Key generation failed' }
    } else {
        $secret = Get-Content -LiteralPath $password | ConvertTo-SecureString
        $env:EC_APK_PASSWORD = [System.Net.NetworkCredential]::new('', $secret).Password
    }
    & $signer sign --ks $key --ks-key-alias easyconnect --ks-pass env:EC_APK_PASSWORD --v4-signing-enabled false --out $apk $inputApk
    if ($LASTEXITCODE) { throw 'APK signing failed' }
} finally {
    Remove-Item Env:EC_APK_PASSWORD -ErrorAction SilentlyContinue
}
& $signer verify --verbose --print-certs $apk
if ($LASTEXITCODE) { throw 'APK verification failed' }

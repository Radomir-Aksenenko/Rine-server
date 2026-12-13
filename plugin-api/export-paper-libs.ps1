# Exports the official Paper 26.3 paper-api jar and its transitive runtime dependencies
# into plugin-api/paper-libs/ using the local Paper-26.3 Gradle workspace.
$ErrorActionPreference = 'Stop'

$root = $PSScriptRoot
$paperRoot = Join-Path (Split-Path $root -Parent) 'Paper-26.3'
$libsOut = Join-Path $root 'paper-libs'

if (-not (Test-Path (Join-Path $paperRoot 'gradlew.bat'))) {
    throw "Paper-26.3 workspace not found at $paperRoot"
}

$initScript = Join-Path $env:TEMP "rine-export-paper-libs-$PID.gradle"
$manifestFile = Join-Path $env:TEMP "rine-paper-libs-$PID.txt"

$escapedManifest = $manifestFile.Replace('\', '\\')
$gradleBody = @'
allprojects { p ->
    p.afterEvaluate {
        if (p.path == ':paper-api') {
            p.tasks.register('rineExportRuntimeClasspath') {
                dependsOn(p.tasks.named('jar'))
                doLast {
                    def out = new File('__MANIFEST__')
                    def seen = new LinkedHashSet<String>()
                    seen.add(p.tasks.named('jar').get().archiveFile.get().asFile.absolutePath)
                    p.tasks.named('compileJava').get().classpath.files.each { f ->
                        if (f.name.endsWith('.jar')) {
                            seen.add(f.absolutePath)
                        }
                    }
                    def rt = p.configurations.findByName('runtimeClasspath')
                    if (rt != null) {
                        rt.files.each { f ->
                            if (f.name.endsWith('.jar')) {
                                seen.add(f.absolutePath)
                            }
                        }
                    }
                    out.text = seen.join(System.lineSeparator())
                }
            }
        }
    }
}
'@.Replace('__MANIFEST__', $escapedManifest)
[System.IO.File]::WriteAllText($initScript, $gradleBody, [System.Text.UTF8Encoding]::new($false))

Push-Location $paperRoot
try {
    $gradleArgs = @(':paper-api:rineExportRuntimeClasspath', '--init-script', $initScript, '--offline', '--no-daemon', '--no-configuration-cache')
    & .\gradlew.bat @gradleArgs
    if ($LASTEXITCODE -ne 0) {
        Write-Host "Offline gradle build failed; retrying online..."
        $gradleArgs = @(':paper-api:rineExportRuntimeClasspath', '--init-script', $initScript, '--no-daemon', '--no-configuration-cache')
        & .\gradlew.bat @gradleArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Gradle :paper-api:rineExportRuntimeClasspath failed with exit code $LASTEXITCODE"
        }
    }
} finally {
    Pop-Location
    Remove-Item -Force -ErrorAction SilentlyContinue $initScript
}

if (-not (Test-Path $manifestFile)) {
    throw "Gradle did not produce $manifestFile"
}

New-Item -ItemType Directory -Force $libsOut | Out-Null
Get-ChildItem -Path $libsOut -Filter '*.jar' -ErrorAction SilentlyContinue | Remove-Item -Force

$jars = Get-Content $manifestFile | Where-Object { $_.Trim() -ne '' }
$first = $true
$count = 0
foreach ($jar in $jars) {
    if (-not (Test-Path $jar)) { continue }
    if ($first) {
        Copy-Item $jar (Join-Path $libsOut 'paper-api-26.3.jar') -Force
        $first = $false
    } else {
        Copy-Item $jar (Join-Path $libsOut (Split-Path $jar -Leaf)) -Force
    }
    $count++
}
Remove-Item -Force -ErrorAction SilentlyContinue $manifestFile

# Copy paper-api runtime dependencies from local Gradle cache.
$gradleRoots = @()
if ($env:GRADLE_USER_HOME) { $gradleRoots += (Join-Path $env:GRADLE_USER_HOME 'caches\modules-2\files-2.1') }
$gradleRoots += (Join-Path $env:USERPROFILE '.gradle\caches\modules-2\files-2.1')
if (Test-Path 'E:\PC-Storage\Development\gradle-home\caches\modules-2\files-2.1') {
    $gradleRoots += 'E:\PC-Storage\Development\gradle-home\caches\modules-2\files-2.1'
}
$deps = @(
    'com.google.guava\guava\33.6.0-jre',
    'com.google.guava\failureaccess',
    'com.google.code.gson\gson\2.14.0',
    'org.yaml\snakeyaml\2.2',
    'org.joml\joml\1.10.9',
    'it.unimi.dsi\fastutil\8.5.18',
    'org.apache.logging.log4j\log4j-api\2.26.0',
    'org.slf4j\slf4j-api\2.0.17',
    'com.mojang\brigadier\1.3.11',
    'com.mojang\datafixerupper\10.0.21',
    'org.xerial\sqlite-jdbc',
    'com.mysql\mysql-connector-j',
    'net.md-5\bungeecord-chat',
    'net.kyori\adventure-api\5.2.0',
    'net.kyori\adventure-key\5.2.0',
    'net.kyori\adventure-text-minimessage\5.2.0',
    'net.kyori\adventure-text-serializer-gson\5.2.0',
    'net.kyori\adventure-text-serializer-json\5.2.0',
    'net.kyori\adventure-text-serializer-legacy\5.2.0',
    'net.kyori\adventure-text-serializer-plain\5.2.0',
    'net.kyori\adventure-text-logger-slf4j\5.2.0',
    'net.kyori\adventure-nbt\5.2.0',
    'net.kyori\option',
    'net.kyori\examination-api',
    'net.kyori\examination-string',
    'org.apache.commons\commons-lang3',
    'org.jspecify\jspecify\1.0.0',
    'org.jetbrains\annotations\26.1.0',
    'org.checkerframework\checker-qual\4.2.3',
    'com.mojang\authlib\10.0.77',
    'io.netty\netty-buffer\4.2.16.Final',
    'io.netty\netty-codec-base\4.2.16.Final',
    'io.netty\netty-common\4.2.16.Final',
    'io.netty\netty-handler\4.2.16.Final',
    'io.netty\netty-resolver\4.2.16.Final',
    'io.netty\netty-transport\4.2.16.Final',
    'org.ow2.asm\asm\9.9.1',
    'org.ow2.asm\asm-commons\9.9.1',
    'org.ow2.asm\asm-tree\9.9.1'
)
foreach ($rel in $deps) {
    $jarFile = $null
    foreach ($gradleCache in $gradleRoots) {
        $dir = Join-Path $gradleCache $rel
        if (-not (Test-Path $dir)) { continue }
        $jarFile = Get-ChildItem -Path $dir -Recurse -Filter '*.jar' |
            Where-Object { $_.Name -notmatch '-(sources|javadoc)\.jar$' } |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 1
        if ($jarFile) { break }
    }
    if ($jarFile) {
        Copy-Item $jarFile.FullName (Join-Path $libsOut $jarFile.Name) -Force
        $count++
    }
}
Write-Host "Exported $count JARs into $libsOut"

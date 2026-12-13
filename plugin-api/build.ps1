# Builds the Rine Paper 26.3 plugin API jar and example plugins.
# Outputs:
#   plugin-api/paper-libs/*.jar         official Paper 26.3 paper-api + runtime deps
#   plugin-api/rine-api.jar             embedded into crates/rine-plugin with include_bytes!
#   plugin-api/examples/hello.jar       classic Bukkit-style plugin
#   plugin-api/examples/paper-demo.jar  full Paper 26.3 plugin (MiniMessage, YamlConfig, ServicesManager, Scheduler)
#   plugin-api/examples/modern-paper-demo.jar paper-plugin.yml example (LifecycleEvents, Folia, Virtual GUI, Teams)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot

$jdk = if ($env:RINE_JDK) { $env:RINE_JDK } else { 'C:\Program Files\Java\jdk-25.0.4' }
$javac = Join-Path $jdk 'bin\javac.exe'
$jar = Join-Path $jdk 'bin\jar.exe'
if (-not (Test-Path $javac)) {
    $javac = 'javac'
    $jar = 'jar'
}

function Invoke-Checked([string]$exe, [string[]]$arguments) {
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) { throw "$exe failed with exit code $LASTEXITCODE" }
}

# 0. Ensure official paper-api-26.3.jar + runtime libs are exported
$paperLibs = Join-Path $root 'paper-libs'
if (-not (Test-Path (Join-Path $paperLibs 'paper-api-26.3.jar'))) {
    & (Join-Path $root 'export-paper-libs.ps1')
}
foreach ($asmPkg in @(
    @{ name = 'asm-9.9.1.jar'; rel = 'org.ow2.asm\asm\9.9.1' },
    @{ name = 'asm-commons-9.9.1.jar'; rel = 'org.ow2.asm\asm-commons\9.9.1' },
    @{ name = 'asm-tree-9.9.1.jar'; rel = 'org.ow2.asm\asm-tree\9.9.1' }
)) {
    $dest = Join-Path $paperLibs $asmPkg.name
    if (-not (Test-Path $dest)) {
        $roots = @()
        if ($env:GRADLE_USER_HOME) { $roots += (Join-Path $env:GRADLE_USER_HOME 'caches\modules-2\files-2.1') }
        $roots += (Join-Path $env:USERPROFILE '.gradle\caches\modules-2\files-2.1')
        if (Test-Path 'E:\PC-Storage\Development\gradle-home\caches\modules-2\files-2.1') {
            $roots += 'E:\PC-Storage\Development\gradle-home\caches\modules-2\files-2.1'
        }
        foreach ($r in $roots) {
            $dir = Join-Path $r $asmPkg.rel
            if (-not (Test-Path $dir)) { continue }
            $hit = Get-ChildItem -Path $dir -Recurse -Filter $asmPkg.name | Select-Object -First 1
            if ($hit) {
                Copy-Item $hit.FullName $dest -Force
                break
            }
        }
    }
}
$paperCp = (Get-ChildItem -Path $paperLibs -Filter '*.jar' | ForEach-Object { $_.FullName }) -join [IO.Path]::PathSeparator

# 1. Generate CraftBukkit forwarding base classes from official paper-api-26.3.jar
$genDir = Join-Path $root 'gen-src'
$toolsOut = Join-Path $root 'out-tools'
if (Test-Path $genDir) { Remove-Item -Recurse -Force $genDir }
if (Test-Path $toolsOut) { Remove-Item -Recurse -Force $toolsOut }
New-Item -ItemType Directory -Force $genDir | Out-Null
New-Item -ItemType Directory -Force $toolsOut | Out-Null

$javaExe = Join-Path $jdk 'bin\java.exe'
if (-not (Test-Path $javaExe)) { $javaExe = 'java' }
Invoke-Checked $javac @('-encoding', 'UTF-8', '--release', '21', '-cp', $paperCp, '-d', $toolsOut, (Join-Path $root 'tools\CraftBaseGen.java'))
Invoke-Checked $javaExe @('-cp', "$toolsOut$([IO.Path]::PathSeparator)$paperCp", 'CraftBaseGen', $genDir)
Remove-Item -Recurse -Force $toolsOut

# 2. rine-api: compile src/rine/api/*.java + gen-src/**/*.java + paper-bridge/src/**/*.java against paper-libs
$out = Join-Path $root 'out'
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null

$rineApiSources = @(Get-ChildItem -Path (Join-Path $root 'src\rine\api') -Recurse -Filter *.java | ForEach-Object { $_.FullName })
$genSources = @(Get-ChildItem -Path $genDir -Recurse -Filter *.java | ForEach-Object { $_.FullName })
$bridgeSources = @(Get-ChildItem -Path (Join-Path $root 'paper-bridge\src') -Recurse -Filter *.java | ForEach-Object { $_.FullName })
$argFile = Join-Path $root 'out-sources.txt'
$allSources = ($rineApiSources + $genSources + $bridgeSources) | ForEach-Object { '"' + $_.Replace('\', '\\') + '"' }
[System.IO.File]::WriteAllLines($argFile, $allSources, [System.Text.UTF8Encoding]::new($false))
try {
    Invoke-Checked $javac @('-encoding', 'UTF-8', '--release', '21', '-Xlint:-options', '-cp', $paperCp, '-d', $out, "@$argFile")
} finally {
    Remove-Item -Force -ErrorAction SilentlyContinue $argFile
}

$resDir = Join-Path $root 'paper-bridge\resources'
if (Test-Path $resDir) {
    Copy-Item -Recurse -Force (Join-Path $resDir '*') $out
}

$apiJar = Join-Path $root 'rine-api.jar'
if (Test-Path $apiJar) { Remove-Item -Force $apiJar }
Invoke-Checked $jar @('--create', '--file', $apiJar, '-C', $out, '.')
Write-Host "built $apiJar"

$fullCp = "$apiJar$([IO.Path]::PathSeparator)$paperCp"

# 2. hello example plugin
$helloDir = Join-Path $root 'examples\hello'
$helloOut = Join-Path $helloDir 'out'
if (Test-Path $helloOut) { Remove-Item -Recurse -Force $helloOut }
New-Item -ItemType Directory -Force $helloOut | Out-Null

$helloSources = @(Get-ChildItem -Path (Join-Path $helloDir 'src') -Recurse -Filter *.java | ForEach-Object { $_.FullName })
Invoke-Checked $javac (@('-encoding', 'UTF-8', '--release', '21', '-cp', $fullCp, '-d', $helloOut) + $helloSources)
Copy-Item (Join-Path $helloDir 'plugin.yml') $helloOut

$helloJar = Join-Path $root 'examples\hello.jar'
if (Test-Path $helloJar) { Remove-Item -Force $helloJar }
Invoke-Checked $jar @('--create', '--file', $helloJar, '-C', $helloOut, '.')
Write-Host "built $helloJar"

# 3. paper-demo example plugin
$demoDir = Join-Path $root 'examples\paper-demo'
$demoOut = Join-Path $demoDir 'out'
if (Test-Path $demoOut) { Remove-Item -Recurse -Force $demoOut }
New-Item -ItemType Directory -Force $demoOut | Out-Null

$demoSources = @(Get-ChildItem -Path (Join-Path $demoDir 'src') -Recurse -Filter *.java | ForEach-Object { $_.FullName })
Invoke-Checked $javac (@('-encoding', 'UTF-8', '--release', '21', '-cp', $fullCp, '-d', $demoOut) + $demoSources)
Copy-Item (Join-Path $demoDir 'plugin.yml') $demoOut
Copy-Item (Join-Path $demoDir 'config.yml') $demoOut

$demoJar = Join-Path $root 'examples\paper-demo.jar'
if (Test-Path $demoJar) { Remove-Item -Force $demoJar }
Invoke-Checked $jar @('--create', '--file', $demoJar, '-C', $demoOut, '.')
Write-Host "built $demoJar"

# 4. nms-demo example plugin (ProtocolLib/GrimAC Netty, FAWE LevelChunkSection, Citizens NPC, CraftBukkit)
$nmsDir = Join-Path $root 'examples\nms-demo'
$nmsOut = Join-Path $nmsDir 'out'
if (Test-Path $nmsOut) { Remove-Item -Recurse -Force $nmsOut }
New-Item -ItemType Directory -Force $nmsOut | Out-Null

$nmsSources = @(Get-ChildItem -Path (Join-Path $nmsDir 'src') -Recurse -Filter *.java | ForEach-Object { $_.FullName })
Invoke-Checked $javac (@('-encoding', 'UTF-8', '--release', '21', '-cp', $fullCp, '-d', $nmsOut) + $nmsSources)
Copy-Item (Join-Path $nmsDir 'plugin.yml') $nmsOut

$nmsJar = Join-Path $root 'examples\nms-demo.jar'
if (Test-Path $nmsJar) { Remove-Item -Force $nmsJar }
Invoke-Checked $jar @('--create', '--file', $nmsJar, '-C', $nmsOut, '.')
Write-Host "built $nmsJar"

# 5. modern-paper-demo example plugin (paper-plugin.yml ONLY, LifecycleEvents.COMMANDS, Paper registries, Virtual GUI)
$modernDir = Join-Path $root 'examples\modern-paper-demo'
$modernOut = Join-Path $modernDir 'out'
if (Test-Path $modernOut) { Remove-Item -Recurse -Force $modernOut }
New-Item -ItemType Directory -Force $modernOut | Out-Null

$modernSources = @(Get-ChildItem -Path (Join-Path $modernDir 'src') -Recurse -Filter *.java | ForEach-Object { $_.FullName })
Invoke-Checked $javac (@('-encoding', 'UTF-8', '--release', '21', '-cp', $fullCp, '-d', $modernOut) + $modernSources)
Copy-Item (Join-Path $modernDir 'paper-plugin.yml') $modernOut

$modernJar = Join-Path $root 'examples\modern-paper-demo.jar'
if (Test-Path $modernJar) { Remove-Item -Force $modernJar }
Invoke-Checked $jar @('--create', '--file', $modernJar, '-C', $modernOut, '.')
Write-Host "built $modernJar"

# 6. legacy-nms-demo example plugin (ASM-generated v1_20_R3 / v1_16_R3 / InventoryView / Material.GRASS bytecode)
$legacyOut = Join-Path $root 'out-legacy-tool'
if (Test-Path $legacyOut) { Remove-Item -Recurse -Force $legacyOut }
New-Item -ItemType Directory -Force $legacyOut | Out-Null
Invoke-Checked $javac @('-encoding', 'UTF-8', '--release', '21', '-cp', $paperCp, '-d', $legacyOut, (Join-Path $root 'tools\LegacyDemoGen.java'))
$legacyJar = Join-Path $root 'examples\legacy-nms-demo.jar'
if (Test-Path $legacyJar) { Remove-Item -Force $legacyJar }
Invoke-Checked $javaExe @('-cp', "$legacyOut$([IO.Path]::PathSeparator)$paperCp", 'LegacyDemoGen', $legacyJar)
Remove-Item -Recurse -Force $legacyOut
Write-Host "built $legacyJar"

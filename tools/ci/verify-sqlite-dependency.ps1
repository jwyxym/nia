param(
	[string] $Nia = 'target/release/nia',
	[string] $Target = '',
	[switch] $Cross
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Resolve-Path "$PSScriptRoot/../..").Path
$binary = (Resolve-Path (Join-Path $repo $Nia)).Path
$llvm = $env:LLVM_SYS_231_PREFIX
$suffix = if ($IsWindows) { '.exe' } else { '' }
$run = Join-Path $repo ('target/sqlite-dependency-evidence/' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path "$run/toolchain/bin", "$run/toolchain/libexec" -Force | Out-Null
Start-Transcript "$run/verification.log" | Out-Null
try {
	Copy-Item "$repo/lib" "$run/toolchain/lib" -Recurse
	Copy-Item $binary "$run/toolchain/bin/nia$suffix"
	Copy-Item "$llvm/bin/ld.lld$suffix" "$run/toolchain/libexec/ld.lld$suffix"
	# Keep the unmodified Rust snapshot outside the Nia Cargo workspace:
	# Cargo otherwise inherits the compiler checkout's workspace/configuration.
	# Keep staged Cargo paths below legacy MSVC MAX_PATH as well.
	$tempRoot = if ($IsWindows) { [IO.Path]::GetPathRoot($repo) } else { [IO.Path]::GetTempPath() }
	$example = Join-Path $tempRoot ('ns-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
	Copy-Item "$repo/examples/build/sqlite-dependency" $example -Recurse
	Write-Host "Isolated SQLite source: $example"
	$compiler = "$run/toolchain/bin/nia$suffix"
	$consumer = "$example/consumer"
	if ($IsLinux -or $IsWindows) {
		# Explicit hosted runtime selection is consumer configuration, not a build script.
		$manifest = Get-Content "$consumer/nia.toml" -Raw
		$manifest.Replace('path = "src/main.nia"', "path = `"src/main.nia`"`nruntime = `"libc`"") | Set-Content "$consumer/nia.toml" -Encoding utf8
	}
	if (Test-Path "$consumer/build.nia") { throw 'Consumer must not have build.nia.' }
	$global = @('--resource-root', "$run/toolchain/lib")
	if ($Target) { $global += @('--target', $Target) }
	function Invoke-Nia([string] $Label, [string[]] $Arguments) {
		Write-Host "=== $Label ==="
		$lines = @(& $compiler @global @Arguments 2>&1)
		$code = $LASTEXITCODE
		$lines | ForEach-Object { Write-Host "$_" }
		$lines | Out-File "$run/$Label.log" -Encoding utf8
		if ($code -ne 0) { throw "$Label failed: $code" }
	}
	function Snapshot {
		if (-not (Test-Path "$consumer/build/out")) { return @() }
		return @(Get-ChildItem "$consumer/build/out" -File -Recurse | Where-Object Name -ne 'build-plan.bin' | Sort-Object FullName | ForEach-Object {
			"$($_.FullName)|$($_.LastWriteTimeUtc.Ticks)|$((Get-FileHash $_.FullName).Hash)"
		})
	}
	Invoke-Nia 'fresh-dry-run' @('build', 'consumer', '--root', $consumer, '--dry-run', '--print-plan')
	if (@(Snapshot).Count) { throw 'Fresh dry-run produced action outputs.' }
	Invoke-Nia 'fresh-build' @('build', 'consumer', '--root', $consumer, '--print-cache')
	$archives = @(Get-ChildItem "$consumer/build/out" -Recurse -File | Where-Object Name -in @('libsqlite_nia_native.a', 'sqlite_nia_native.lib'))
	if ($archives.Count -ne 1) { throw "Expected one SQLite archive, found $($archives.Count)." }
	Invoke-Nia 'repeat-build' @('build', 'consumer', '--root', $consumer, '--print-cache')
	if ($IsLinux) {
		# Preserve ELF relocations/TLS evidence even when startup traps before main.
		& readelf --headers --program-headers --relocs "$consumer/build/out/consumer" 2>&1 | Out-File "$run/elf-startup.log"
		if ($LASTEXITCODE -ne 0) { throw 'ELF inspection failed.' }
	}
	if ($Cross) {
		$executables = @(Get-ChildItem "$consumer/build/out" -Recurse -File | Where-Object Name -eq 'consumer')
		if ($executables.Count -ne 1) { throw 'Expected one cross executable.' }
		& file $executables[0].FullName | Tee-Object "$run/architecture.log"
		if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect cross executable.' }
		& qemu-aarch64 -L /usr/aarch64-linux-gnu $executables[0].FullName 2>&1 | Tee-Object "$run/cross-run.log"
		if ($LASTEXITCODE -ne 0) { throw 'SQLite cross executable failed under QEMU.' }
	} else {
		Invoke-Nia 'database-run' @('build', 'run-consumer', '--root', $consumer, '--print-cache')
	}
	$before = @(Snapshot) -join "`n"
	Invoke-Nia 'warm-dry-run' @('build', 'consumer', '--root', $consumer, '--dry-run', '--print-plan')
	if ($before -cne (@(Snapshot) -join "`n")) { throw 'Warm dry-run modified outputs.' }
	@("commit=$env:GITHUB_SHA", "run_id=$env:GITHUB_RUN_ID", "target=$Target", "cross=$Cross", 'database=actual bundled SQLite', 'consumer_build_script=absent', 'result=passed') | Set-Content "$run/result.txt"
} finally {
	Stop-Transcript | Out-Null
}

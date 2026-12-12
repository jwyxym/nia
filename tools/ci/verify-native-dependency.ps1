param(
	[string] $Nia = 'target/release/nia',
	[string] $ExampleRoot = 'examples/build/native-dependency',
	[string] $LlvmPrefix = $env:LLVM_SYS_231_PREFIX,
	[string] $EvidenceRoot = 'target/native-dependency-evidence'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path

function Resolve-RepositoryPath([string] $Path) {
	if ([IO.Path]::IsPathRooted($Path)) { return [IO.Path]::GetFullPath($Path) }
	return [IO.Path]::GetFullPath((Join-Path $repoRoot $Path))
}

$binary = Resolve-RepositoryPath $Nia
$examples = Resolve-RepositoryPath $ExampleRoot
$evidence = Resolve-RepositoryPath $EvidenceRoot
if (-not $LlvmPrefix) { throw 'LLVM_SYS_231_PREFIX or -LlvmPrefix must identify static LLVM 23.1.2.' }
$llvm = Resolve-RepositoryPath $LlvmPrefix
$suffix = if ($IsWindows) { '.exe' } else { '' }
foreach ($required in @($binary, "$llvm/bin/ld.lld$suffix", "$llvm/bin/llvm-config$suffix", "$repoRoot/lib/toolchain.meta", "$repoRoot/lib/std/nia.toml", "$repoRoot/lib/runtime/nia.toml")) {
	if (-not (Test-Path -LiteralPath $required -PathType Leaf)) { throw "Missing staging input: $required" }
}
if (-not (Test-Path -LiteralPath $examples -PathType Container)) { throw "Missing example root: $examples" }

# Never remove caller-owned outputs: each invocation gets a new isolated prefix and example copy.
$runRoot = Join-Path $evidence ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $runRoot -Force | Out-Null
Start-Transcript -LiteralPath (Join-Path $runRoot 'verification.log') | Out-Null
try {
	$llvmConfig = "$llvm/bin/llvm-config$suffix"
	$version = & $llvmConfig --version
	if ($LASTEXITCODE -ne 0 -or ($version -join '').Trim() -ne '23.1.2') { throw 'Expected LLVM 23.1.2.' }
	$mode = & $llvmConfig --shared-mode
	if ($LASTEXITCODE -ne 0 -or ($mode -join '').Trim() -ne 'static') { throw 'Expected static LLVM.' }

	# Match nia-toolchain's portable prefix and tools/release/package.{ps1,sh}.
	# Copy the entire resource tree, including the version/epoch manifest; never synthesize one.
	$stage = Join-Path $runRoot 'toolchain'
	New-Item -ItemType Directory -Path "$stage/bin", "$stage/libexec" | Out-Null
	Copy-Item -LiteralPath "$repoRoot/lib" -Destination "$stage/lib" -Recurse
	Copy-Item -LiteralPath $binary -Destination "$stage/bin/nia$suffix"
	Copy-Item -LiteralPath "$llvm/bin/ld.lld$suffix" -Destination "$stage/libexec/ld.lld$suffix"
	if ((Get-FileHash "$repoRoot/lib/toolchain.meta").Hash -ne (Get-FileHash "$stage/lib/toolchain.meta").Hash) {
		throw 'Staged toolchain manifest differs from the repository manifest.'
	}
	$compiler = "$stage/bin/nia$suffix"
	if (-not $IsWindows) {
		& chmod +x $compiler "$stage/libexec/ld.lld$suffix"
		if ($LASTEXITCODE -ne 0) { throw 'Failed to preserve staged executable permissions.' }
	}
	$work = Join-Path $runRoot 'example'
	Copy-Item -LiteralPath $examples -Destination $work -Recurse
	# A source checkout must not silently import warmed build artifacts into the fresh case.
	$existingBuilds = @(Get-ChildItem -LiteralPath $work -Directory -Recurse | Where-Object Name -eq 'build')
	if ($existingBuilds.Count -ne 0) { throw 'Example source contains build directories; use a clean checkout.' }

	function Invoke-Nia([string] $Label, [string[]] $Arguments) {
		Write-Host "=== $Label ==="
		Write-Host "nia $($Arguments -join ' ')"
		$lines = @(& $compiler --resource-root "$stage/lib" @Arguments 2>&1)
		$code = $LASTEXITCODE
		$lines | ForEach-Object { Write-Host "$_" }
		$lines | Out-File -LiteralPath (Join-Path $runRoot "$Label.log") -Encoding utf8
		if ($code -ne 0) { throw "$Label failed with exit code $code" }
		return ($lines -join "`n")
	}

	function Get-NativeSnapshot {
		$files = @(Get-ChildItem -LiteralPath $work -File -Recurse | Where-Object {
			$_.FullName -match '[/\\]build[/\\]out[/\\]' -and $_.Name -ne 'build-plan.bin'
		})
		return @($files | Sort-Object FullName | ForEach-Object {
			"$($_.FullName.Substring($work.Length))|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)|$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)"
		})
	}

	$null = Invoke-Nia 'version' -Arguments @('--version')
	$consumers = @('consumer', 'transitive', 'diamond')
	foreach ($name in $consumers) {
		if (-not (Test-Path -LiteralPath (Join-Path $work "$name/nia.toml") -PathType Leaf)) { throw "Missing consumer manifest: $name" }
	}
	foreach ($name in $consumers) {
		$consumer = Join-Path $work $name
		if (Test-Path -LiteralPath "$consumer/build.nia") { throw "Consumer must not contain build.nia: $name" }
		$freshBefore = @(Get-NativeSnapshot)
		$null = Invoke-Nia "$name-fresh-dry-run" @('build', 'consumer', '--root', $consumer, '--dry-run', '--print-plan', '--print-cache')
		if (($freshBefore -join "`n") -cne (@(Get-NativeSnapshot) -join "`n")) { throw "Fresh dry-run modified action outputs: $name" }
		$null = Invoke-Nia "$name-fresh" @('build', 'consumer', '--root', $consumer, '--print-cache')
		$built = @(Get-NativeSnapshot)
		$nativeArchives = @(Get-ChildItem -LiteralPath "$consumer/build/out" -File -Recurse | Where-Object Name -in @('native-bridge.a', 'native-bridge.lib'))
		if ($built.Count -eq 0 -or $nativeArchives.Count -eq 0) { throw "Fresh build produced no exported native archive: $name" }
		if ($nativeArchives.Count -ne 1) { throw "Expected one deduplicated bridge archive for $name, found $($nativeArchives.Count)" }
		# Native external actions may be intentionally uncacheable: retain decisions without requiring a hit.
		$null = Invoke-Nia "$name-repeat" @('build', 'consumer', '--root', $consumer, '--print-cache')
		# The sample's run step calls its executable and reports success via exit status (no stdout).
		$null = Invoke-Nia "$name-run" @('build', 'run-consumer', '--root', $consumer, '--print-cache')
		$before = @(Get-NativeSnapshot)
		$null = Invoke-Nia "$name-warm-dry-run" @('build', 'consumer', '--root', $consumer, '--dry-run', '--print-plan', '--print-cache')
		$after = @(Get-NativeSnapshot)
		if (($before -join "`n") -cne ($after -join "`n")) { throw "Warm dry-run modified action outputs: $name" }
		if (Test-Path -LiteralPath "$consumer/build.nia") { throw "Consumer build.nia unexpectedly appeared: $name" }
		# Next package is fresh independently, but dependency state may legitimately be shared.
		# Run fresh dry-run checks only against that consumer's outputs on later iterations.
	}
	@(
		"commit=$env:GITHUB_SHA"
		"run_id=$env:GITHUB_RUN_ID"
		"llvm=$($version -join '')"
		"consumers=$($consumers -join ',')"
		'manifest=verbatim repository lib/toolchain.meta'
		'consumer_build_scripts=absent'
		'result=passed'
	) | Set-Content -LiteralPath (Join-Path $runRoot 'result.txt') -Encoding utf8
	Write-Host "Verification evidence: $runRoot"
} finally {
	Stop-Transcript | Out-Null
}

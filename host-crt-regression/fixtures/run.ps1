param(
	[Parameter(Mandatory)][ValidateSet('baseline', 'fixed')][string]$Edition,
	[Parameter(Mandatory)][ValidateSet('aarch64-pc-windows-msvc', 'x86_64-pc-windows-msvc')][string]$Target,
	[Parameter(Mandatory)][string]$ArtifactRoot
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$out = (Resolve-Path -LiteralPath $ArtifactRoot).Path
$results = [Collections.Generic.List[object]]::new()
$machine = if ($Target.StartsWith('aarch64')) { 0xAA64 } else { 0x8664 }
$architecture = if ($Target.StartsWith('aarch64')) { 'arm64' } else { 'x64' }
$expectedSha = if ($Edition -eq 'baseline') { 'e2327dfc6658fdabdfddbeeea9d130139bd8b028' } else { 'ea8d688824cb7c0f62316a8bb39705e6fd3eefe9' }
function Record([string]$Name, [bool]$Passed, [string]$Detail) {
	$status = if ($Passed) { 'passed' } else { 'failed' }
	$results.Add([pscustomobject]@{ name = $Name; status = $status; detail = $Detail })
	Write-Host "[$status] ${Name}: $Detail"
}
function Tool([string]$Name, [string]$Program, [string[]]$Arguments) {
	$log = Join-Path $out "$Name.log"
	"$Program $($Arguments -join ' ')" | Set-Content $log
	& $Program @Arguments 2>&1 | Tee-Object -FilePath $log -Append | Out-Host
	$code = $LASTEXITCODE
	"Exit code: $code" | Add-Content $log
	return [int]$code
}
function RequireTool([string]$Name, [string]$Program, [string[]]$Arguments) {
	$code = Tool $Name $Program $Arguments
	if ($code -ne 0) { throw "$Name failed with exit $code; see $Name.log" }
	Record $Name $true 'Exit code 0'
}
function RunExe([string]$Name, [string]$Path, [string]$Marker) {
	try {
		$bytes = [IO.File]::ReadAllBytes($Path)
		if ($bytes.Length -lt 64 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) { throw 'Invalid DOS header' }
		$offset = [BitConverter]::ToInt32($bytes, 0x3C)
		if ($offset -lt 64 -or $offset -gt $bytes.Length - 26 -or [BitConverter]::ToUInt32($bytes, $offset) -ne 0x4550) { throw 'Invalid PE header' }
		$actual = [BitConverter]::ToUInt16($bytes, $offset + 4)
		if ($actual -ne $machine) { throw ('PE machine mismatch: 0x{0:X4}' -f $actual) }
		Record "$Name-architecture" $true ('PE machine 0x{0:X4}' -f $actual)
		$stdout = Join-Path $out "$Name.stdout.log"
		$stderr = Join-Path $out "$Name.stderr.log"
		$process = Start-Process -FilePath $Path -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
		if (-not $process.WaitForExit(30000)) {
			$process.Kill($true)
			$process.WaitForExit()
			throw 'Execution exceeded 30 seconds'
		}
		$process.WaitForExit()
		$text = (Get-Content $stdout -Raw) + (Get-Content $stderr -Raw)
		Write-Host $text
		if ($process.ExitCode -ne 0 -or $text -notmatch [regex]::Escape($Marker)) { throw "Exit $($process.ExitCode), expected marker $Marker" }
		Record $Name $true "Exit 0 and marker $Marker"
	} catch { Record $Name $false $_.Exception.Message }
}
function ExerciseMode([string]$Mode) {
	try {
		$objects = @(Get-ChildItem (Join-Path $out $Mode) -Recurse -File | Where-Object { $_.Extension -in '.o', '.obj' })
		if ($objects.Count -eq 0) { throw 'No objects found' }
		RequireTool "$Mode-headers" dumpbin.exe (@('/headers') + @($objects.FullName))
		foreach ($object in $objects) {
			$bytes = [IO.File]::ReadAllBytes($object.FullName)
			if ($bytes.Length -lt 20 -or [BitConverter]::ToUInt16($bytes, 0) -ne $machine) { throw "Wrong COFF architecture: $($object.Name)" }
		}
		RequireTool "$Mode-symbols" dumpbin.exe (@('/symbols') + @($objects.FullName))
		$symbols = Get-Content (Join-Path $out "$Mode-symbols.log")
		foreach ($symbol in @('memcpy', 'memmove', 'memset')) {
			$definitions = @($symbols | Where-Object { $_ -match "\bSECT\w+\b.*\bExternal\b.*\|\s*$symbol\s*$" })
			$undefined = @($symbols | Where-Object { $_ -match "\bUNDEF\b.*\bExternal\b.*\|\s*$symbol\s*$" })
			$valid = if ($Mode -eq 'host') { $definitions.Count -eq 0 -and $undefined.Count -gt 0 } else { $definitions.Count -gt 0 }
			Record "$Mode-$symbol-symbol" $valid "definitions=$($definitions.Count), undefined=$($undefined.Count)"
		}
		# Directly linking every emitted object is also a supported C interop use.
		$directExe = Join-Path $out "$Mode-direct.exe"
		$directCode = Tool "$Mode-direct-crt-link" cl.exe (@('/nologo', '/W4', (Join-Path $PSScriptRoot 'main.c')) + @($objects.FullName) + @("/Fo$(Join-Path $out "$Mode-direct-main.obj")", "/Fe$directExe", '/link', "/MACHINE:$architecture"))
		if ($Mode -eq 'host') {
			Record "$Mode-direct-crt-link" ($directCode -eq 0) "Expected direct-object CRT link success; exit $directCode"
			if ($directCode -eq 0) { RunExe "$Mode-direct-crt-run" $directExe 'C_NIA_OK' }
		} else {
			$text = Get-Content (Join-Path $out "$Mode-direct-crt-link.log") -Raw
			$matched = $directCode -ne 0 -and $text -match 'LNK1169' -and $text -match 'LNK2005[^\r\n]*\bmemcpy\b' -and $text -match 'LNK2005[^\r\n]*\bmemmove\b'
			if ($directCode -eq 0) {
				Record "$Mode-direct-crt-no-collision" $true 'No duplicate symbol in this link arrangement'
				RunExe "$Mode-direct-crt-run" $directExe 'C_NIA_OK'
			} else {
				Record "$Mode-direct-crt-memory-collision" $matched "Memory LNK2005/LNK1169 confirmed; exit $directCode"
			}
		}
		$addObjects = @(Get-ChildItem (Join-Path $out "$Mode-add") -Recurse -File | Where-Object { $_.Extension -in '.o', '.obj' })
		if ($addObjects.Count -eq 0) { throw 'No add-only objects' }
		$addLib = Join-Path $out "$Mode-add.lib"
		RequireTool "$Mode-add-archive" lib.exe (@('/nologo', "/MACHINE:$architecture", "/OUT:$addLib") + @($addObjects.FullName))
		$addExe = Join-Path $out "$Mode-add.exe"
		$addCode = Tool "$Mode-add-crt-link" cl.exe @('/nologo', '/W4', (Join-Path $PSScriptRoot 'add-only.c'), $addLib, "/Fo$(Join-Path $out "$Mode-add-main.obj")", "/Fe$addExe", '/link', '/VERBOSE:LIB', "/MACHINE:$architecture")
		if ($Mode -eq 'host') {
			Record "$Mode-add-crt-link" ($addCode -eq 0) "Host add-only CRT link exit $addCode"
			if ($addCode -eq 0) { RunExe "$Mode-add-crt-run" $addExe 'C_NIA_ADD_OK' }
		} else {
			$text = Get-Content (Join-Path $out "$Mode-add-crt-link.log") -Raw
			$collision = $addCode -ne 0 -and $text -match 'LNK1169' -and $text -match 'LNK2005[^\r\n]*\b(memcpy|memmove|memset)\b'
			Record "$Mode-add-crt-reproduced" $collision "Original add-only sample must reproduce memory LNK2005/LNK1169; exit $addCode"
		}
		$library = Join-Path $out "$Mode.lib"
		RequireTool "$Mode-archive" lib.exe (@('/nologo', "/MACHINE:$architecture", "/OUT:$library") + @($objects.FullName))
		$exe = Join-Path $out "$Mode-crt.exe"
		$code = Tool "$Mode-crt-link" cl.exe @('/nologo', '/W4', (Join-Path $PSScriptRoot 'main.c'), $library, "/Fo$(Join-Path $out "$Mode-main.obj")", "/Fe$exe", '/link', "/MACHINE:$architecture")
		if ($Mode -eq 'host') {
			Record "$Mode-crt-link" ($code -eq 0) "Expected successful default CRT link; exit $code"
			if ($code -eq 0) { RunExe "$Mode-crt-run" $exe 'C_NIA_OK' }
		} else {
			Record "$Mode-crt-archive-link" ($code -eq 0) "Archive extraction can avoid duplicate CRT symbols; exit $code"
			if ($code -eq 0) { RunExe "$Mode-crt-archive-run" $exe 'C_NIA_OK' }
			$bare = Join-Path $out "$Mode-bare.exe"
			RequireTool "$Mode-bare-link" cl.exe @('/nologo', '/W4', '/GS-', '/Zl', (Join-Path $PSScriptRoot 'main-bare.c'), $library, "/Fo$(Join-Path $out "$Mode-bare.obj")", "/Fe$bare", '/link', '/NODEFAULTLIB', '/ENTRY:mainCRTStartup', '/SUBSYSTEM:CONSOLE', 'kernel32.lib', "/MACHINE:$architecture")
			RunExe "$Mode-bare-run" $bare 'C_NIA_BARE_OK'
		}
	} catch { Record "$Mode-setup" $false $_.Exception.Message }
}
try {
	$manifest = Get-Content (Join-Path $out 'manifest.json') -Raw | ConvertFrom-Json
	if ($manifest.source_sha -ne $expectedSha -or $manifest.edition -ne $Edition -or $manifest.target -ne $Target -or $manifest.workflow_sha -ne $env:GITHUB_SHA -or $manifest.run_id -ne $env:GITHUB_RUN_ID -or $manifest.compile_ok -ne $true) { throw 'Artifact manifest does not match source SHA, edition, target and workflow run' }
	$modes = if ($Edition -eq 'fixed') { @('default', 'host', 'default-again') } else { @('default') }
	if ($manifest.modes -ne ($modes -join ',')) { throw 'Unexpected compile modes in manifest' }
	$environment = [ordered]@{ edition = $Edition; target = $Target; source_sha = $expectedSha; workflow_sha = $env:GITHUB_SHA; os_arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString(); process_arch = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString(); execution = $(if ($architecture -eq 'arm64') { 'native ARM64' } else { 'x64 emulation on ARM64' }) }
	$environment | ConvertTo-Json | Set-Content (Join-Path $out 'environment.json')
	if ($environment.os_arch -ne 'Arm64') { throw 'Native Windows ARM64 OS is required' }
	$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
	$vs = (& $vswhere -latest -products '*' -property installationPath | Select-Object -First 1)
	if (-not $vs) { throw 'Visual Studio not found' }
	$devcmd = Join-Path $vs 'Common7/Tools/VsDevCmd.bat'
	$variables = & cmd.exe /d /s /c "`"$devcmd`" -no_logo -arch=$architecture -host_arch=arm64 >nul && set"
	if ($LASTEXITCODE -ne 0) { throw 'VsDevCmd failed' }
	foreach ($line in $variables) {
		if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process') }
	}
	RunExe 'pure-nia' (Join-Path $out 'pure-nia.exe') 'PURE_NIA_OK'
	foreach ($mode in $modes) { ExerciseMode $mode }
} catch { Record 'setup' $false $_.Exception.Message }
finally {
	$results | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $out 'results.json')
	$summary = @("## $Edition / $Target", '', "Source: $expectedSha", '', '| Check | Status | Detail |', '| --- | --- | --- |')
	foreach ($result in $results) { $summary += "| $($result.name) | $($result.status) | $($result.detail.Replace('|', '\|')) |" }
	$summary | Set-Content (Join-Path $out 'summary.md')
	if ($env:GITHUB_STEP_SUMMARY) { $summary | Add-Content $env:GITHUB_STEP_SUMMARY }
}
if (@($results | Where-Object status -eq 'failed').Count -gt 0) { exit 1 }
exit 0
